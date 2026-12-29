//! egui presentation of the shared native graph editor.
use super::{add_node::AddNode, settings};
use crate::{
    asks::{Asks, SurfaceEdit},
    egui::{self, Rect, Ui},
    icons::Mark,
    pictures::Pictures,
    theme::MUTED,
    widgets::{IconButton, Tip, hint, within},
};
pub(super) use pentimento_frontend_core::graph_editor::{Edit, Gesture, Shown, Work};
use pentimento_frontend_core::{
    graph_editor::Editor as GraphEditor,
    graph_layout::{NODE_WIDTH, shapes},
    material_graph::MaterialGraph,
};
use pentimento_ipc::{SceneObjectCommand, UvLayerCommand};
use std::sync::Arc;

pub(crate) struct Areas {
    pub(crate) bar: Rect,
    pub(crate) canvas: Rect,
    pub(crate) aside: Rect,
}

pub(super) fn send(edit: Edit, object: bool, asks: &mut Asks) {
    if object {
        match edit {
            Edit::Graph(graph, _) => asks.surface(SurfaceEdit::Graph(graph)),
            Edit::Undo => asks.objects(SceneObjectCommand::Undo),
            Edit::Redo => asks.objects(SceneObjectCommand::Redo),
        }
    } else {
        match edit {
            Edit::Graph(graph, run) => asks.graph(graph, run),
            Edit::Undo => asks.layers(UvLayerCommand::Undo),
            Edit::Redo => asks.layers(UvLayerCommand::Redo),
        }
    }
}

#[derive(Default)]
pub(crate) struct Editor {
    pub(super) state: GraphEditor,
    pub(super) menu: Option<AddNode>,
    pub(super) by_pointer: bool,
}

impl Editor {
    pub(crate) fn leave(&mut self) {
        self.state.leave();
        self.menu = None;
        self.by_pointer = false;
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
        if self.state.follow(shown, graph, areas.canvas.size().into()) {
            self.menu = None;
            self.by_pointer = false;
        }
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

    fn bar(&mut self, ui: &mut Ui, work: &mut Work, owner: impl FnOnce(&mut Ui)) {
        ui.spacing_mut().item_spacing.x = 4.0;
        let add = ui.button("Add node");
        Tip::new("Add a node")
            .hint("Right click, Shift+A or Tab does it at the pointer.")
            .on(&add);
        if add.clicked() {
            let [w, h] = self.state.window;
            let at = self
                .state
                .view
                .canvas([(w - NODE_WIDTH) / 2.0, h / 2.0 - 60.0]);
            let below = add.rect.left_bottom() + egui::vec2(0.0, 4.0);
            self.menu = Some(AddNode::new(at, Some(below), None));
        }
        let mut tool = |mark, label: &str, key: &str, enabled: bool| {
            let button = IconButton::new(mark, label).enabled(enabled);
            button.tip(Tip::new(label).key(key)).clicked(ui)
        };
        let can_change = self.state.can_change(work);
        let can_delete = can_change || self.state.chosen_link.is_some();
        if tool(Mark::Duplicate, "Duplicate", "Ctrl+D", can_change) {
            self.state.duplicate(work);
        }
        if tool(Mark::Trash, "Delete", "Delete", can_delete) {
            self.state.remove(work);
        }
        if tool(Mark::Frame, "Show everything", "Home", true) {
            let graph = work.graph.clone();
            self.state
                .frame(&shapes(&graph, work.shown.catalog, true), false);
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
                let notice = egui::RichText::new(&self.state.notice).color(MUTED);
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
                    let mut chosen = self.state.chosen.iter();
                    let one = chosen.next().filter(|_| chosen.next().is_none()).copied();
                    let graph = work.graph.clone();
                    let Some(node) = one.and_then(|id| graph.node(id)) else {
                        return match self.state.chosen.len() {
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
                            self.state.set(work, node.id, setting, value);
                        }
                        Some(settings::Asked::Unlink(link)) => {
                            self.state.commit(work, graph.without_links(&[link]), None);
                        }
                        Some(settings::Asked::Reset) => {
                            self.state.commit(work, graph.with_reset(node.id), None);
                        }
                        None => {}
                    }
                });
            });
    }
}
#[cfg(test)]
impl Editor {
    pub(crate) fn chosen_count(&self) -> usize {
        self.state.chosen.len()
    }
}
