//! Every node there is, by group, with a search that is ready for typing.
use super::node::Socket;
use crate::{
    egui::{self, Key, Modifiers, Pos2, Sense, WidgetInfo, WidgetType},
    icons::{self, Mark},
    theme::{ACCENT, LINE, MUTED, ON_ACCENT, RAISED, TEXT, font},
    widgets::{hint, name_field},
};
use pentimento_frontend_core::{graph_layout::Point, material_graph::Catalog};

const WIDTH: f32 = 224.0;

pub(crate) struct AddNode {
    /// Where the node goes, in units of the canvas.
    pub(super) at: Point,
    /// Where the menu stands, unless that is where the node goes.
    pub(super) window: Option<Pos2>,
    /// The link that waits for the node.
    pub(super) link: Option<Socket>,
    search: String,
    chosen: usize,
    started: bool,
}
pub(super) enum Answer {
    Open,
    Closed,
    Picked(String),
}

impl AddNode {
    pub(super) fn new(at: Point, window: Option<Pos2>, link: Option<Socket>) -> Self {
        Self {
            at,
            window,
            link,
            search: String::new(),
            chosen: 0,
            started: false,
        }
    }

    pub(super) fn show(&mut self, ctx: &egui::Context, at: Pos2, catalog: &Catalog) -> Answer {
        let start = !std::mem::replace(&mut self.started, true);
        let found = catalog.found(&self.search);
        self.chosen = self.chosen.min(found.len().saturating_sub(1));
        let (mut picked, mut closed, mut moved) = (None, false, false);
        if !start {
            ctx.input_mut(|i| {
                let mut key = |key| i.consume_key(Modifiers::NONE, key);
                let count = found.len().max(1);
                if key(Key::ArrowDown) {
                    self.chosen = (self.chosen + 1) % count;
                    moved = true;
                }
                if key(Key::ArrowUp) {
                    self.chosen = (self.chosen + count - 1) % count;
                    moved = true;
                }
                if key(Key::Enter) {
                    picked = found.get(self.chosen).map(|n| n.kind.clone());
                }
                closed = key(Key::Escape) || key(Key::Tab);
            });
        }
        let area = egui::Area::new(egui::Id::new("add a node"))
            .order(egui::Order::Foreground)
            .fixed_pos(at)
            .constrain(true)
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style())
                    .fill(RAISED)
                    .inner_margin(6)
                    .show(ui, |ui| {
                        ui.set_width(WIDTH);
                        self.search(ui, start);
                        let clicked = self.list(ui, catalog, &found, moved);
                        picked = picked.take().or(clicked);
                        let about = found.get(self.chosen).map_or("", |n| &n.hint);
                        let size = egui::vec2(WIDTH, 34.0);
                        let line = egui::Layout::top_down(egui::Align::Min);
                        ui.allocate_ui_with_layout(size, line, |ui| {
                            ui.set_min_size(size);
                            ui.set_clip_rect(ui.max_rect().intersect(ui.clip_rect()));
                            ui.spacing_mut().item_spacing.y = 0.0;
                            hint(ui, about);
                        });
                    });
            });
        if let Some(kind) = picked {
            return Answer::Picked(kind);
        }
        let elsewhere =
            !start && ctx.input(|i| i.pointer.any_pressed()) && !area.response.contains_pointer();
        if closed || elsewhere {
            return Answer::Closed;
        }
        Answer::Open
    }

    fn search(&mut self, ui: &mut egui::Ui, start: bool) {
        ui.horizontal(|ui| {
            let (_, mark) = ui.allocate_space(egui::vec2(17.0, 26.0));
            let place = egui::Rect::from_center_size(mark.center(), egui::Vec2::splat(15.0));
            let stroke = egui::Stroke::new(1.3, MUTED);
            icons::draw(ui.painter(), place, Mark::Search.path(), stroke);
            let id = ui.make_persistent_id("search");
            let field = egui::TextEdit::singleline(&mut self.search)
                .id(id)
                .hint_text("Search nodes")
                .margin(egui::Margin::symmetric(6, 5))
                .desired_width(ui.available_width());
            let response = ui.add(field);
            name_field(ui, id, "Search nodes");
            if start {
                response.request_focus();
            }
            if response.changed() {
                self.chosen = 0;
            }
        });
    }

    fn list(
        &mut self,
        ui: &mut egui::Ui,
        catalog: &Catalog,
        found: &[&pentimento_frontend_core::material_graph::NodeInfo],
        moved: bool,
    ) -> Option<String> {
        let mut picked = None;
        let grouped = self.search.trim().is_empty();
        let hovering = ui.input(|i| i.pointer.is_moving());
        egui::ScrollArea::vertical()
            .auto_shrink([false; 2])
            .max_height(292.0)
            .min_scrolled_height(120.0)
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                if found.is_empty() {
                    hint(ui, "No node has this name.");
                }
                let mut group = "";
                for (index, node) in found.iter().enumerate() {
                    if grouped && node.group != group {
                        group = &node.group;
                        let label = catalog.groups.iter().find(|(key, _)| key == group);
                        ui.add_space(7.0);
                        let label = label.map_or(group, |(_, label)| label);
                        let label = egui::RichText::new(label).color(MUTED).size(12.0);
                        ui.horizontal(|ui| {
                            ui.add_space(6.0);
                            ui.label(label);
                        });
                        ui.add_space(2.0);
                    }
                    let (_, rect) = ui.allocate_space(egui::vec2(ui.available_width(), 24.0));
                    let id = ui.make_persistent_id(&node.kind);
                    // The search keeps the keyboard.
                    let sense = Sense::CLICK;
                    let response = ui.interact(rect, id, sense);
                    if response.hovered() && hovering {
                        self.chosen = index;
                    }
                    let on = index == self.chosen;
                    response.widget_info(|| {
                        let kind = WidgetType::SelectableLabel;
                        WidgetInfo::selected(kind, true, on, &node.label)
                    });
                    let color = if on { ON_ACCENT } else { TEXT };
                    if on {
                        ui.painter().rect_filled(rect, 2.0, ACCENT);
                        if moved {
                            response.scroll_to_me(None);
                        }
                    }
                    let at = egui::pos2(rect.left() + 8.0, rect.center().y);
                    let start = egui::Align2::LEFT_CENTER;
                    ui.painter().text(at, start, &node.label, font(), color);
                    if response.clicked() {
                        picked = Some(node.kind.clone());
                    }
                }
            });
        ui.painter()
            .hline(ui.max_rect().x_range(), ui.cursor().top(), (1.0, LINE));
        picked
    }
}
