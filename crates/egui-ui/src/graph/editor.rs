//! What is chosen and under way in a graph, and every edit of it. The document belongs
//! to the renderer: an edit is handed over as a whole new graph.
use super::{add_node::AddNode, node::Socket, settings};
use crate::{
    asks::{Asks, SurfaceEdit},
    egui::{self, Rect, Ui},
    icons::Mark,
    pictures::Pictures,
    theme::MUTED,
    widgets::{IconButton, Tip, hint, within},
};
use pentimento_frontend_core::{
    graph_layout::{Area, NODE_WIDTH, NodeShape, Point, Shapes, View, cuts, ends_of, shapes},
    live_layers::EditedGraph,
    material_graph::{Catalog, GraphLink, MaterialGraph, NodeIds, ParamValue, Setting},
    pictures::Picture,
};
use pentimento_ipc::{SceneObjectCommand, UvLayerCommand};
use std::{collections::HashMap, sync::Arc};

/// Whose graph it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Subject {
    Layer(EditedGraph),
    /// The object of this name, as a whole.
    Object(String),
}

/// What the editor shows besides the graph.
pub(crate) struct Shown<'a> {
    pub(crate) catalog: &'a Catalog,
    pub(crate) subject: Subject,
    pub(crate) pictures: &'a HashMap<u32, Picture>,
    /// A stroke is under way, and nothing may change.
    pub(crate) locked: bool,
}
pub(crate) struct Areas {
    pub(crate) bar: Rect,
    pub(crate) canvas: Rect,
    pub(crate) aside: Rect,
}

/// What to send.
pub(crate) enum Edit {
    Graph(MaterialGraph, Option<String>),
    Undo,
    Redo,
}
impl Edit {
    pub(crate) fn send(self, asks: &mut Asks) {
        match self {
            Self::Graph(graph, run) => asks.graph(graph, run),
            Self::Undo => asks.layers(UvLayerCommand::Undo),
            Self::Redo => asks.layers(UvLayerCommand::Redo),
        }
    }
    /// The same for the graph of an object. The renderer undoes quick edits together.
    pub(crate) fn send_for_object(self, asks: &mut Asks) {
        match self {
            Self::Graph(graph, _) => asks.surface(SurfaceEdit::Graph(graph)),
            Self::Undo => asks.objects(SceneObjectCommand::Undo),
            Self::Redo => asks.objects(SceneObjectCommand::Redo),
        }
    }
}

/// What the pointer is doing. Places are in units of the canvas.
#[derive(Debug, Clone)]
pub(super) enum Gesture {
    /// From a place in the window.
    Pan {
        from: Point,
        view: View,
    },
    Move {
        from: Point,
        by: Point,
        moved: bool,
    },
    Box {
        from: Point,
        to: Point,
        keep: NodeIds,
    },
    Cut {
        from: Point,
        to: Point,
    },
    /// `lifted` is a link taken off its input, which goes when it is dropped anywhere
    /// else.
    Link {
        from: Socket,
        to: Point,
        lifted: Option<GraphLink>,
    },
}

pub(crate) struct Editor {
    /// Height of the pane, once the user set it.
    pub(super) height: Option<f32>,
    pub(super) view: View,
    pub(super) window: Point,
    /// The window in which everything is shown, until the user moves or zooms.
    shown_in: Option<Point>,
    pub(super) chosen: NodeIds,
    pub(super) chosen_link: Option<GraphLink>,
    pub(super) gesture: Option<Gesture>,
    /// A link begun with the keyboard, waiting for its other end.
    pub(super) pending: Option<Socket>,
    pub(super) menu: Option<AddNode>,
    pub(super) notice: String,
    /// A canvas that was clicked takes the Tab key; one that was reached with it lets
    /// it go on.
    pub(super) by_pointer: bool,
    /// The graph that the view and the choice belong to.
    framed: Option<Subject>,
    /// Copied nodes can be pasted into the graph of another layer.
    copied: Option<MaterialGraph>,
    pasted: u32,
}
impl Default for Editor {
    fn default() -> Self {
        let zoom = 1.0;
        Self {
            height: None,
            view: View { at: [0.0; 2], zoom },
            window: [0.0; 2],
            shown_in: None,
            chosen: NodeIds::new(),
            chosen_link: None,
            gesture: None,
            pending: None,
            menu: None,
            notice: String::new(),
            by_pointer: false,
            framed: None,
            copied: None,
            pasted: 0,
        }
    }
}

/// A graph while it is edited during one frame, so that later edits build on earlier
/// ones.
pub(super) struct Work<'a> {
    pub(super) shown: &'a Shown<'a>,
    pub(super) graph: &'a mut Arc<MaterialGraph>,
    pub(super) edits: &'a mut Vec<Edit>,
}

impl Editor {
    /// Forgets what is under way. The height and copied nodes stay.
    pub(crate) fn leave(&mut self) {
        *self = Self {
            height: self.height,
            copied: self.copied.take(),
            ..Self::default()
        };
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "what an editor shows and changes"
    )]
    pub(crate) fn show(
        &mut self,
        ui: &mut Ui,
        areas: Areas,
        shown: &Shown,
        graph: &mut Arc<MaterialGraph>,
        textures: &mut Pictures,
        edits: &mut Vec<Edit>,
        owner: impl FnOnce(&mut Ui),
    ) {
        self.window = areas.canvas.size().into();
        self.follow(shown, graph);
        let mut work = Work {
            shown,
            graph,
            edits,
        };
        let line = egui::Layout::left_to_right(egui::Align::Center);
        let bar = areas.bar.shrink2(egui::vec2(8.0, 0.0));
        within(ui, bar, line, |ui| {
            self.bar(ui, &mut work, owner);
        });
        self.canvas(ui, areas.canvas, &mut work, textures);
        let down = egui::Layout::top_down(egui::Align::Min);
        within(ui, areas.aside, down, |ui| {
            ui.set_clip_rect(areas.aside.intersect(ui.clip_rect()));
            self.aside(ui, &mut work, textures);
        });
        self.add_menu(ui, areas.canvas, &mut work);
    }

    /// Shows another graph from its beginning, and forgets numbers of nodes that an
    /// undo took away.
    fn follow(&mut self, shown: &Shown, graph: &MaterialGraph) {
        let new = self.framed.as_ref() != Some(&shown.subject);
        if new {
            self.leave();
            self.framed = Some(shown.subject.clone());
            let end = graph.nodes.iter().find(|n| shown.catalog.is_end(n));
            self.chosen = end.map(|n| n.id).into_iter().collect();
        }
        if self.shown_in != Some(self.window) && (new || self.shown_in.is_some()) {
            self.frame(&shapes(graph, shown.catalog, true), false);
        }
        self.chosen.retain(|id| graph.node(*id).is_some());
        let there = |link: &GraphLink| graph.links.contains(link);
        self.chosen_link = self.chosen_link.take().filter(there);
    }

    /// Shows all nodes, or only the chosen ones.
    pub(super) fn frame(&mut self, shapes: &Shapes, only_chosen: bool) {
        let kept = shapes
            .iter()
            .filter(|(id, _)| !only_chosen || self.chosen.contains(id));
        let area = Area::around(kept.map(|(_, shape)| shape.area()));
        self.view = View::framing(area, self.window);
        self.shown_in = (!only_chosen).then_some(self.window);
    }
    /// Shows another part, which then stays when the pane gets another size.
    pub(super) fn look(&mut self, view: View) {
        self.view = view;
        self.shown_in = None;
    }

    pub(super) fn commit(&mut self, work: &mut Work, next: MaterialGraph, run: Option<String>) {
        self.notice.clear();
        if work.shown.locked || next == **work.graph {
            return;
        }
        *work.graph = Arc::new(next.clone());
        work.edits.push(Edit::Graph(next, run));
    }
    pub(super) fn choose(&mut self, id: u32, add: bool) {
        self.chosen_link = None;
        let there = self.chosen.contains(&id);
        if !add {
            self.chosen.clear();
        }
        if add && there {
            self.chosen.remove(&id);
        } else {
            self.chosen.insert(id);
        }
    }

    /// Whether something chosen may be deleted and copied; the end may not.
    fn can_change(&self, work: &Work) -> bool {
        let nodes = self.chosen.iter().filter_map(|id| work.graph.node(*id));
        nodes.into_iter().any(|n| !work.shown.catalog.is_end(n))
    }
    pub(super) fn remove(&mut self, work: &mut Work) {
        if let Some(link) = self.chosen_link.take() {
            self.commit(work, work.graph.without_links(&[link]), None);
        } else {
            let next = work.graph.without_nodes(work.shown.catalog, &self.chosen);
            self.commit(work, next, None);
        }
    }
    pub(super) fn copy(&mut self, work: &Work) {
        if self.can_change(work) {
            self.copied = Some(work.graph.copied(work.shown.catalog, &self.chosen));
            self.pasted = 0;
        }
    }
    fn paste_nodes(&mut self, work: &mut Work, from: &MaterialGraph, by: f32) {
        let catalog = work.shown.catalog;
        match work.graph.with_copies(catalog, from, [by; 2]) {
            Some((next, ids)) => {
                self.commit(work, next, None);
                self.chosen_link = None;
                self.chosen = ids;
            }
            None if !from.nodes.is_empty() => self.notice = full(catalog),
            None => {}
        }
    }
    pub(super) fn duplicate(&mut self, work: &mut Work) {
        let copies = work.graph.copied(work.shown.catalog, &self.chosen);
        self.paste_nodes(work, &copies, 28.0);
    }
    pub(super) fn paste(&mut self, work: &mut Work) {
        if let Some(copied) = self.copied.take() {
            self.pasted += 1;
            self.paste_nodes(work, &copied, 28.0 * self.pasted as f32);
            self.copied = Some(copied);
        }
    }
    pub(super) fn nudge(&mut self, work: &mut Work, by: Point) {
        let next = work.graph.moved(&self.chosen, by);
        self.commit(work, next, Some("nudge".into()));
    }

    /// The socket a link is being drawn from.
    pub(super) fn linking(&self) -> Option<&Socket> {
        match &self.gesture {
            Some(Gesture::Link { from, .. }) => Some(from),
            _ => self.pending.as_ref(),
        }
    }
    /// Joins two sockets, or says why that cannot be.
    pub(super) fn join(&mut self, work: &mut Work, on: &MaterialGraph, a: &Socket, b: &Socket) {
        let catalog = work.shown.catalog;
        match a.joined(b).and_then(|link| on.with_link(catalog, link)) {
            Ok(next) => self.commit(work, next, None),
            Err(why) => self.notice = why.into(),
        }
    }
    /// A socket was chosen with the keyboard: the first begins a link, and the second
    /// ends it.
    pub(super) fn socket_key(&mut self, work: &mut Work, socket: Socket) {
        match self.pending.take() {
            Some(from) => {
                let graph = work.graph.clone();
                self.join(work, &graph, &from, &socket);
            }
            None => {
                self.pending = Some(socket);
                self.notice = "Choose the other end of the link, or press Escape.".into();
            }
        }
    }

    /// Ends what the pointer was doing.
    pub(super) fn finish(&mut self, work: &mut Work, shapes: &Shapes, under: Under, at: Point) {
        match self.gesture.take() {
            Some(Gesture::Move {
                by, moved: true, ..
            }) => {
                let next = work.graph.moved(&self.chosen, by);
                self.commit(work, next, None);
            }
            Some(Gesture::Cut { from, to }) => {
                let crossed =
                    |l: &&GraphLink| ends_of(l, shapes).is_some_and(|ends| cuts([from, to], ends));
                let gone: Vec<_> = work.graph.links.iter().filter(crossed).cloned().collect();
                self.commit(work, work.graph.without_links(&gone), None);
            }
            Some(Gesture::Link { from, lifted, .. }) => {
                self.drop_link(work, from, lifted, under, at);
            }
            _ => {}
        }
    }
    fn drop_link(
        &mut self,
        work: &mut Work,
        from: Socket,
        lifted: Option<GraphLink>,
        under: Under,
        at: Point,
    ) {
        let without = match &lifted {
            Some(link) => work.graph.without_links(std::slice::from_ref(link)),
            None => (**work.graph).clone(),
        };
        match under {
            Under::Socket(socket) if socket == from => {}
            // Put back where it was.
            Under::Socket(socket) if lifted.is_some() && from.joined(&socket).ok() == lifted => {}
            Under::Socket(socket) => self.join(work, &without, &from, &socket),
            _ if lifted.is_some() => self.commit(work, without, None),
            // A link dropped on nothing asks what should be there.
            Under::Nothing | Under::Link(_) => {
                self.menu = Some(AddNode::new(at, None, Some(from)));
            }
            Under::Node(_) => {}
        }
    }

    /// Adds a node at the place of the menu and links it to where the menu came from.
    pub(super) fn add(&mut self, work: &mut Work, kind: &str, at: Point, link: Option<Socket>) {
        let catalog = work.shown.catalog;
        // A node put at the start of a link lies to its left.
        let left = link.as_ref().is_some_and(|s| !s.output);
        let place = [at[0] - if left { NODE_WIDTH } else { 0.0 }, at[1] - 20.0];
        let Some((mut next, id)) = work.graph.with_node(catalog, kind, place) else {
            self.notice = full(catalog);
            return;
        };
        if let Some(from) = link {
            let sockets = next
                .node(id)
                .and_then(|node| NodeShape::new(&next, catalog, node, false))
                .map(|shape| Socket::all(&shape))
                .unwrap_or_default();
            // By its first socket of the same type, or else its first one.
            let mut fitting = sockets.iter().filter(|s| s.output != from.output);
            let first = fitting.clone().next();
            let same = fitting.find(|s| s.socket == from.socket).or(first);
            let joined = same.and_then(|s| from.joined(s).ok());
            if let Some(joined) = joined.and_then(|link| next.with_link(catalog, link).ok()) {
                next = joined;
            }
        }
        self.commit(work, next, None);
        self.chosen_link = None;
        self.chosen = [id].into();
    }

    fn bar(&mut self, ui: &mut Ui, work: &mut Work, owner: impl FnOnce(&mut Ui)) {
        ui.spacing_mut().item_spacing.x = 4.0;
        let add = ui.button("Add node");
        Tip::new("Add a node")
            .hint("Right click, Shift+A or Tab does it at the pointer.")
            .on(&add);
        if add.clicked() {
            let [w, h] = self.window;
            let at = self.view.canvas([(w - NODE_WIDTH) / 2.0, h / 2.0 - 60.0]);
            let below = add.rect.left_bottom() + egui::vec2(0.0, 4.0);
            self.menu = Some(AddNode::new(at, Some(below), None));
        }
        let mut tool = |mark, label: &str, key: &str, enabled: bool| {
            let button = IconButton::new(mark, label).enabled(enabled);
            button.tip(Tip::new(label).key(key)).clicked(ui)
        };
        let can_change = self.can_change(work);
        let can_delete = can_change || self.chosen_link.is_some();
        if tool(Mark::Duplicate, "Duplicate", "Ctrl+D", can_change) {
            self.duplicate(work);
        }
        if tool(Mark::Trash, "Delete", "Delete", can_delete) {
            self.remove(work);
        }
        if tool(Mark::Frame, "Show everything", "Home", true) {
            let graph = work.graph.clone();
            self.frame(&shapes(&graph, work.shown.catalog, true), false);
        }
        if tool(Mark::Undo, "Undo", "Ctrl+Z", true) {
            work.edits.push(Edit::Undo);
        }
        if tool(Mark::Redo, "Redo", "Ctrl+Shift+Z", true) {
            work.edits.push(Edit::Redo);
        }
        let end = egui::Layout::right_to_left(egui::Align::Center);
        ui.with_layout(end, |ui| {
            owner(ui);
            let line = egui::Layout::left_to_right(egui::Align::Center);
            ui.with_layout(line, |ui| {
                ui.add_space(8.0);
                let notice = egui::RichText::new(&self.notice).color(MUTED);
                ui.add(egui::Label::new(notice).truncate());
            });
        });
    }

    fn aside(&mut self, ui: &mut Ui, work: &mut Work, textures: &mut Pictures) {
        egui::ScrollArea::vertical()
            .id_salt("node settings")
            .auto_shrink([false; 2])
            .show(ui, |ui| {
                let margin = egui::Margin::symmetric(10, 8);
                egui::Frame::NONE.inner_margin(margin).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 5.0;
                    let mut chosen = self.chosen.iter();
                    let one = chosen.next().filter(|_| chosen.next().is_none()).copied();
                    let graph = work.graph.clone();
                    let Some(node) = one.and_then(|id| graph.node(id)) else {
                        return match self.chosen.len() {
                            0 => hint(ui, "Choose a node to see its settings."),
                            count => hint(ui, format!("{count} nodes chosen.")),
                        };
                    };
                    let picture = work.shown.pictures.get(&node.id);
                    let asked = ui.push_id(node.id, |ui| {
                        settings::show(ui, work.shown.catalog, &graph, node, picture, textures)
                    });
                    match asked.inner {
                        Some(settings::Asked::Set(setting, value)) => {
                            self.set(work, node.id, setting, value);
                        }
                        Some(settings::Asked::Unlink(link)) => {
                            self.commit(work, graph.without_links(&[link]), None);
                        }
                        Some(settings::Asked::Reset) => {
                            self.commit(work, graph.with_reset(node.id), None);
                        }
                        None => {}
                    }
                });
            });
    }
    fn set(&mut self, work: &mut Work, id: u32, setting: &Setting, value: ParamValue) {
        let next = work.graph.with_value(id, setting, value);
        self.commit(work, next, Some(format!("{id}:{}", setting.key)));
    }
}

/// What lies under the pointer.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Under {
    Socket(Socket),
    Node(u32),
    Link(GraphLink),
    Nothing,
}

fn full(catalog: &Catalog) -> String {
    format!("A material can have at most {} nodes.", catalog.max_nodes)
}
#[cfg(test)]
impl Editor {
    pub(crate) fn chosen_count(&self) -> usize {
        self.chosen.len()
    }
}
