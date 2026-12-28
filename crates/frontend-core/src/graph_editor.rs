//! Selection, gestures, clipboard and edits shared by native graph editors.
//! The caller supplies a renderer snapshot, performs one or more actions,
//! then forwards the edits in order. Only the state of the view lives here.
use crate::{
    graph_layout::{
        Area, NODE_WIDTH, NodeShape, Point, Shapes, View, cuts, ends_of, samples, shapes,
    },
    live_layers::EditedGraph,
    material_graph::{Catalog, GraphLink, MaterialGraph, NodeIds, ParamValue, Setting, SocketType},
    pictures::Picture,
};
use std::{collections::HashMap, sync::Arc};

pub const LEAST: f32 = 200.0;
pub const GRIP: f32 = 6.0;
pub const BAR: f32 = 36.0;
pub const SETTINGS: f32 = 264.0;

/// The graph that a pane shows, and whose it is.
pub struct Open<'a> {
    pub subject: Subject,
    pub title: String,
    pub catalog: &'a Catalog,
    pub graph: Arc<MaterialGraph>,
    pub pictures: &'a HashMap<u32, Picture>,
    /// A stroke is under way, and nothing may change.
    pub locked: bool,
}

impl<'a> Open<'a> {
    pub fn object(state: &'a crate::NativeUiState) -> Option<Self> {
        let (Some(graph), Some(catalog)) = (state.surface.shown(), &state.live.catalog) else {
            return None;
        };
        let name = state.surface.object();
        Some(Self {
            subject: Subject::Object(state.surface.identity().into()),
            title: format!("Material of {name}"),
            catalog,
            graph,
            pictures: &state.surface.pictures,
            locked: false,
        })
    }

    pub fn layer(state: &'a crate::NativeUiState) -> Option<Self> {
        let live = &state.live;
        let (Some(edited), Some(graph), Some(catalog)) =
            (live.editing(), live.graph(), &live.catalog)
        else {
            return None;
        };
        // A graph belongs to the layer that is being worked on.
        let layers = state.paint.as_ref().filter(|p| p.on_object());
        let object = layers.and_then(|p| p.target.uv_layers.as_ref()?.receiver);
        let row = crate::layer_rows(state).into_iter().find(|row| row.active);
        let row = row.filter(|row| row.id == edited.layer && object == Some(edited.mesh));
        let Some(row) = row else {
            return None;
        };
        let what = if edited.mask.is_none() {
            "Material"
        } else {
            "Mask"
        };
        Some(Self {
            subject: Subject::Layer(edited),
            title: format!("{what} of {}", row.name),
            catalog,
            graph,
            pictures: &live.pictures,
            locked: layers.is_some_and(|p| p.layers_held()) || row.locked,
        })
    }

    pub fn shown(&self) -> Shown<'a> {
        Shown {
            catalog: self.catalog,
            subject: self.subject.clone(),
            pictures: self.pictures,
            locked: self.locked,
        }
    }
}

pub fn pane_height(wanted: Option<f32>, window: f32) -> f32 {
    let most = (window - 200.0).max(LEAST);
    wanted.unwrap_or(window * 0.46).clamp(LEAST, most).round()
}
/// Whose graph it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Subject {
    Layer(EditedGraph),
    /// The selected object identified by its session handle.
    Object(String),
}

/// What the editor shows besides the graph.
pub struct Shown<'a> {
    pub catalog: &'a Catalog,
    pub subject: Subject,
    pub pictures: &'a HashMap<u32, Picture>,
    /// A stroke is under way, and nothing may change.
    pub locked: bool,
}
/// What to send.
pub enum Edit {
    Graph(MaterialGraph, Option<String>),
    Undo,
    Redo,
}
/// Half the side of the area that takes a press on a socket.
pub const REACH: f32 = 10.0;

/// One end of a link.
#[derive(Debug, Clone, PartialEq)]
pub struct Socket {
    pub node: u32,
    /// At the right side of its node.
    pub output: bool,
    pub key: String,
    pub socket: SocketType,
}
impl Socket {
    /// The sockets of a node from above, outputs first.
    pub fn all(shape: &NodeShape) -> Vec<Self> {
        let node = shape.node.id;
        let outputs = shape.info.outputs.iter().map(|o| (true, &o.key, o.socket));
        let inputs = shape.inputs.iter().map(|s| {
            let socket = s.socket.unwrap_or(SocketType::Value);
            (false, &s.key, socket)
        });
        outputs
            .chain(inputs)
            .map(|(output, key, socket)| Self {
                node,
                output,
                key: key.clone(),
                socket,
            })
            .collect()
    }
    /// The link between two sockets, or why there cannot be one.
    pub fn joined(&self, other: &Self) -> Result<GraphLink, &'static str> {
        let (from, to) = match (self.output, other.output) {
            (true, false) => (self, other),
            (false, true) => (other, self),
            (true, true) => return Err("Two outputs cannot be linked."),
            (false, false) => return Err("Two inputs cannot be linked."),
        };
        Ok(GraphLink {
            from: from.node,
            output: from.key.clone(),
            to: to.node,
            input: to.key.clone(),
        })
    }
    pub fn linked(&self, graph: &MaterialGraph) -> bool {
        graph.links.iter().any(|l| {
            if self.output {
                l.from == self.node && l.output == self.key
            } else {
                l.to == self.node && l.input == self.key
            }
        })
    }
}

/// Where the socket in a row lies, in units of the canvas.
pub fn place(shape: &NodeShape, row: usize) -> Point {
    let outputs = shape.info.outputs.len();
    if row < outputs {
        shape.output(row)
    } else {
        shape.input(row - outputs)
    }
}

/// How far the pointer has to go before a press moves a node, in points.
const STILL: f32 = 3.0;

/// The nodes in the order they are drawn: chosen ones on top.
pub fn stacked(graph: &MaterialGraph, editor: &Editor) -> Vec<u32> {
    let mut ids: Vec<u32> = graph.nodes.iter().map(|n| n.id).collect();
    ids.sort_by_key(|id| editor.chosen.contains(id));
    ids
}

/// What the pointer is doing. Places are in units of the canvas.
#[derive(Debug, Clone)]
pub enum Gesture {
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

pub struct Editor {
    /// Height of the pane, once the user set it.
    pub height: Option<f32>,
    pub view: View,
    pub window: Point,
    /// The window in which everything is shown, until the user moves or zooms.
    shown_in: Option<Point>,
    pub chosen: NodeIds,
    pub chosen_link: Option<GraphLink>,
    pub gesture: Option<Gesture>,
    /// A link begun with the keyboard, waiting for its other end.
    pub pending: Option<Socket>,
    pub notice: String,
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
            notice: String::new(),
            framed: None,
            copied: None,
            pasted: 0,
        }
    }
}

/// A graph while it is edited during one frame, so that later edits build on earlier
/// ones.
pub struct Work<'a> {
    pub shown: &'a Shown<'a>,
    pub graph: &'a mut Arc<MaterialGraph>,
    pub edits: &'a mut Vec<Edit>,
}

impl Editor {
    /// Forgets what is under way. The height and copied nodes stay.
    pub fn leave(&mut self) {
        *self = Self {
            height: self.height,
            copied: self.copied.take(),
            ..Self::default()
        };
    }

    /// Shows another graph from its beginning, and forgets numbers of nodes that an
    /// undo took away.
    pub fn follow(&mut self, shown: &Shown, graph: &MaterialGraph, window: Point) -> bool {
        let new = self.framed.as_ref() != Some(&shown.subject);
        if new {
            self.leave();
            self.framed = Some(shown.subject.clone());
            let end = graph.nodes.iter().find(|n| shown.catalog.is_end(n));
            self.chosen = end.map(|n| n.id).into_iter().collect();
        }
        self.window = window;
        if self.shown_in != Some(self.window) && (new || self.shown_in.is_some()) {
            self.frame(&shapes(graph, shown.catalog, true), false);
        }
        self.chosen.retain(|id| graph.node(*id).is_some());
        let there = |link: &GraphLink| graph.links.contains(link);
        self.chosen_link = self.chosen_link.take().filter(there);
        new
    }

    /// Shows all nodes, or only the chosen ones.
    pub fn frame(&mut self, shapes: &Shapes, only_chosen: bool) {
        let kept = shapes
            .iter()
            .filter(|(id, _)| !only_chosen || self.chosen.contains(id));
        let area = Area::around(kept.map(|(_, shape)| shape.area()));
        self.view = View::framing(area, self.window);
        self.shown_in = (!only_chosen).then_some(self.window);
    }
    /// Shows another part, which then stays when the pane gets another size.
    pub fn look(&mut self, view: View) {
        self.view = view;
        self.shown_in = None;
    }

    pub fn commit(&mut self, work: &mut Work, next: MaterialGraph, run: Option<String>) {
        self.notice.clear();
        if work.shown.locked || next == **work.graph {
            return;
        }
        *work.graph = Arc::new(next.clone());
        work.edits.push(Edit::Graph(next, run));
    }
    pub fn choose(&mut self, id: u32, add: bool) {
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
    pub fn can_change(&self, work: &Work) -> bool {
        let nodes = self.chosen.iter().filter_map(|id| work.graph.node(*id));
        nodes.into_iter().any(|n| !work.shown.catalog.is_end(n))
    }
    pub fn remove(&mut self, work: &mut Work) {
        if let Some(link) = self.chosen_link.take() {
            self.commit(work, work.graph.without_links(&[link]), None);
        } else {
            let next = work.graph.without_nodes(work.shown.catalog, &self.chosen);
            self.commit(work, next, None);
        }
    }
    pub fn copy(&mut self, work: &Work) {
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
    pub fn duplicate(&mut self, work: &mut Work) {
        let copies = work.graph.copied(work.shown.catalog, &self.chosen);
        self.paste_nodes(work, &copies, 28.0);
    }
    pub fn paste(&mut self, work: &mut Work) {
        if let Some(copied) = self.copied.take() {
            self.pasted = self.pasted.saturating_add(1);
            self.paste_nodes(work, &copied, 28.0 * self.pasted as f32);
            self.copied = Some(copied);
        }
    }
    pub fn nudge(&mut self, work: &mut Work, by: Point) {
        let next = work.graph.moved(&self.chosen, by);
        self.commit(work, next, Some("nudge".into()));
    }

    /// The socket a link is being drawn from.
    pub fn linking(&self) -> Option<&Socket> {
        match &self.gesture {
            Some(Gesture::Link { from, .. }) => Some(from),
            _ => self.pending.as_ref(),
        }
    }
    /// Joins two sockets, or says why that cannot be.
    pub fn join(&mut self, work: &mut Work, on: &MaterialGraph, a: &Socket, b: &Socket) {
        let catalog = work.shown.catalog;
        match a.joined(b).and_then(|link| on.with_link(catalog, link)) {
            Ok(next) => self.commit(work, next, None),
            Err(why) => self.notice = why.into(),
        }
    }
    /// A socket was chosen with the keyboard: the first begins a link, and the second
    /// ends it.
    pub fn socket_key(&mut self, work: &mut Work, socket: Socket) {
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
    pub fn finish(&mut self, work: &mut Work, shapes: &Shapes, under: Under) -> Option<Socket> {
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
                return self.drop_link(work, from, lifted, under);
            }
            _ => {}
        }
        None
    }
    fn drop_link(
        &mut self,
        work: &mut Work,
        from: Socket,
        lifted: Option<GraphLink>,
        under: Under,
    ) -> Option<Socket> {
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
                return Some(from);
            }
            Under::Node(_) => {}
        }
        None
    }

    /// Adds a node at the place of the menu and links it to where the menu came from.
    pub fn add(&mut self, work: &mut Work, kind: &str, at: Point, link: Option<Socket>) {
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

    /// Temporary geometry during a drag. No document edit until release.
    pub fn preview(&self, graph: &MaterialGraph) -> Option<MaterialGraph> {
        match &self.gesture {
            Some(Gesture::Move { by, moved, .. }) if *moved => Some(graph.moved(&self.chosen, *by)),
            Some(Gesture::Link {
                lifted: Some(link), ..
            }) => Some(graph.without_links(std::slice::from_ref(link))),
            _ => None,
        }
    }
    pub fn press(
        &mut self,
        graph: &MaterialGraph,
        shapes: &Shapes,
        at: Point,
        shift: bool,
        cut: bool,
    ) {
        self.pending = None;
        self.gesture = match self.under(at, graph, shapes) {
            Under::Socket(socket) => {
                let link = graph.link_into(socket.node, &socket.key);
                let lifted = link.filter(|_| !socket.output).cloned();
                // A linked input gives its link, which goes on from the other end.
                let from = lifted.as_ref().and_then(|link| {
                    let sockets = Socket::all(shapes.get(&link.from)?);
                    let mut sockets = sockets.into_iter();
                    sockets.find(|s| s.output && s.key == link.output)
                });
                let from = from.unwrap_or(socket);
                Some(Gesture::Link {
                    from,
                    to: at,
                    lifted,
                })
            }
            Under::Node(id) => {
                if shift || !self.chosen.contains(&id) {
                    self.choose(id, shift);
                }
                self.chosen_link = None;
                Some(Gesture::Move {
                    from: at,
                    by: [0.0; 2],
                    moved: false,
                })
            }
            _ if cut => Some(Gesture::Cut { from: at, to: at }),
            Under::Link(link) => {
                self.chosen.clear();
                self.chosen_link = Some(link);
                None
            }
            Under::Nothing => {
                self.chosen_link = None;
                if !shift {
                    self.chosen.clear();
                }
                let keep = self.chosen.clone();
                Some(Gesture::Box {
                    from: at,
                    to: at,
                    keep,
                })
            }
        };
    }

    /// Move in the canvas window, relative to its upper left corner.
    pub fn drag(&mut self, local: Point, shapes: &Shapes) {
        let at = self.view.canvas(local);
        let zoom = self.view.zoom;
        match &mut self.gesture {
            None => return,
            Some(Gesture::Pan { from, view }) => {
                let view = view.panned([local[0] - from[0], local[1] - from[1]]);
                self.look(view);
            }
            Some(Gesture::Move { from, by, moved }) => {
                *by = [at[0] - from[0], at[1] - from[1]];
                *moved |= (by[0].hypot(by[1])) * zoom > STILL;
            }
            Some(Gesture::Cut { to, .. } | Gesture::Link { to, .. }) => *to = at,
            Some(Gesture::Box { from, to, keep }) => {
                *to = at;
                let area = Area::between(*from, at);
                let small = (0..2).all(|i| area.max[i] - area.min[i] < 2.0);
                self.chosen = keep.clone();
                if !small {
                    let touched = shapes.iter().filter(|(_, s)| s.area().touches(&area));
                    self.chosen.extend(touched.map(|(id, _)| *id));
                }
            }
        }
    }
    pub fn under(&self, at: Point, graph: &MaterialGraph, shapes: &Shapes) -> Under {
        let stacked = stacked(graph, self);
        for shape in stacked.iter().rev().filter_map(|id| shapes.get(id)) {
            let near = |row: &usize| {
                let socket = place(shape, *row);
                (at[0] - socket[0]).hypot(at[1] - socket[1]) <= REACH
            };
            let rows = shape.info.outputs.len() + shape.inputs.len();
            if let Some(row) = (0..rows).find(near) {
                return Under::Socket(Socket::all(shape).swap_remove(row));
            }
            let area = shape.area();
            if (0..2).all(|i| (area.min[i]..=area.max[i]).contains(&at[i])) {
                return Under::Node(shape.node.id);
            }
        }

        let reach = 5.5_f32.max(4.0 / self.view.zoom);
        let close = |link: &&GraphLink| {
            let Some(ends) = ends_of(link, shapes) else {
                return false;
            };
            let curve = crate::graph_layout::curve(ends);
            if (0..2).any(|i| {
                curve.iter().all(|p| p[i] < at[i] - reach)
                    || curve.iter().all(|p| p[i] > at[i] + reach)
            }) {
                return false;
            }
            samples(curve)
                .windows(2)
                .any(|p| distance(at, p[0], p[1]) <= reach)
        };
        graph
            .links
            .iter()
            .rev()
            .find(close)
            .cloned()
            .map_or(Under::Nothing, Under::Link)
    }
    pub fn set(&mut self, work: &mut Work, id: u32, setting: &Setting, value: ParamValue) {
        let next = work.graph.with_value(id, setting, value);
        self.commit(work, next, Some(format!("{id}:{}", setting.key)));
    }
}

/// What lies under the pointer.
#[derive(Debug, Clone, PartialEq)]
pub enum Under {
    Socket(Socket),
    Node(u32),
    Link(GraphLink),
    Nothing,
}

fn full(catalog: &Catalog) -> String {
    catalog.max_nodes.map_or_else(
        || "There is no free node number, or the node is unavailable.".to_owned(),
        |n| format!("This renderer accepts at most {n} nodes."),
    )
}

fn distance(point: Point, from: Point, to: Point) -> f32 {
    let along = [0, 1].map(|i| to[i] - from[i]);
    let delta = [0, 1].map(|i| point[i] - from[i]);
    let squared = along[0] * along[0] + along[1] * along[1];
    let share = ((delta[0] * along[0] + delta[1] * along[1]) / squared.max(1e-6)).clamp(0., 1.);
    let [x, y] = [0, 1].map(|i| delta[i] - along[i] * share);
    x.hypot(y)
}
