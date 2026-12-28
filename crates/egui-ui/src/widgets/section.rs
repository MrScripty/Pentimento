//! Parts of the dock that fold, and cards beside the work.
use super::{IconButton, focus_ring, title, within};
use crate::{
    egui::{self, Sense, Ui, WidgetInfo, WidgetType},
    icons::{self, Mark},
    theme::{self, LINE, MUTED, TEXT},
};

/// One foldable part of the dock.
pub(crate) struct Section<'a> {
    title: &'a str,
    note: &'a str,
    open: bool,
    reveal: bool,
}
impl<'a> Section<'a> {
    pub(crate) fn new(title: &'a str) -> Self {
        Self {
            title,
            note: "",
            open: true,
            reveal: false,
        }
    }
    /// Starts folded.
    pub(crate) fn closed(self) -> Self {
        Self {
            open: false,
            ..self
        }
    }
    /// Open even if folded earlier, for a shortcut that focuses a child.
    pub(crate) fn reveal(self, reveal: bool) -> Self {
        Self { reveal, ..self }
    }
    pub(crate) fn note(self, note: &'a str) -> Self {
        Self { note, ..self }
    }
    pub(crate) fn show(self, ui: &mut Ui, contents: impl FnOnce(&mut Ui)) {
        self.show_with(ui, |_| {}, contents);
    }
    /// With buttons at the right of its title while it is open. They are added from
    /// the right to the left.
    pub(crate) fn show_with(
        self,
        ui: &mut Ui,
        actions: impl FnOnce(&mut Ui),
        contents: impl FnOnce(&mut Ui),
    ) {
        ui.push_id(self.title, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let state = ui.make_persistent_id("open");
            if self.reveal {
                ui.data_mut(|d| d.insert_temp(state, true));
            }
            let mut open = ui.data(|d| d.get_temp(state)).unwrap_or(self.open);
            let (_, head) = ui.allocate_space(egui::vec2(ui.available_width(), 31.0));
            // Below the buttons, which are added later.
            let response = ui.interact(head, ui.make_persistent_id("fold"), Sense::click());
            let name = self.title;
            response.widget_info(|| {
                WidgetInfo::selected(WidgetType::CollapsingHeader, true, open, name)
            });
            let mut free = head.right() - 6.0;
            if open {
                let place = head.shrink2(egui::vec2(6.0, 2.0));
                let layout = egui::Layout::right_to_left(egui::Align::Center);
                let (_, used) = within(ui, place, layout, |ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    actions(ui);
                });
                if used.width() > 1.0 {
                    free = used.left() - 4.0;
                }
            }
            let color = if response.hovered() {
                theme::STRONG
            } else {
                TEXT
            };
            let mark = if open { Mark::Down } else { Mark::Right };
            let left = egui::pos2(head.left() + 13.0, head.center().y);
            let mark_at = egui::Rect::from_center_size(left, egui::Vec2::splat(14.0));
            let painter = ui.painter();
            icons::draw(painter, mark_at, mark.path(), egui::Stroke::new(1.3, color));
            let at = egui::pos2(head.left() + 24.0, head.center().y);
            let start = egui::Align2::LEFT_CENTER;
            let title = theme::bold(painter, at, start, self.title, color);
            if !self.note.is_empty() {
                let left = title.right() + 10.0;
                let note = egui::WidgetText::from(self.note).into_galley(
                    ui,
                    Some(egui::TextWrapMode::Truncate),
                    (free - left).max(4.0),
                    theme::font(),
                );
                let at = egui::pos2(left, head.center().y - note.size().y / 2.0);
                painter.galley_with_override_text_color(at, note, MUTED);
            }
            focus_ring(ui, &response);
            if response.clicked() {
                open = !open;
                ui.data_mut(|d| d.insert_temp(state, open));
            }
            if open {
                let margin = egui::Margin {
                    left: 10,
                    right: 10,
                    top: 2,
                    bottom: 11,
                };
                egui::Frame::NONE.inner_margin(margin).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 5.0;
                    ui.set_width(ui.available_width());
                    contents(ui);
                });
            }
            let bottom = ui.min_rect().bottom();
            let line = egui::Stroke::new(1.0, LINE);
            ui.painter().hline(head.x_range(), bottom - 0.5, line);
        });
    }
}

/// Settings of one operation, beside the work so its result stays in view.
pub(crate) struct Card<'a> {
    pub(crate) title: &'a str,
    /// Upper right corner.
    pub(crate) at: egui::Pos2,
    pub(crate) width: f32,
}
impl Card<'_> {
    /// Gives whether the card stays open.
    pub(crate) fn show(self, ctx: &egui::Context, contents: impl FnOnce(&mut Ui)) -> bool {
        let id = egui::Id::new(("card", self.title));
        let mut open = true;
        let width = self.width;
        let shown = egui::Area::new(id)
            .order(egui::Order::Middle)
            .pivot(egui::Align2::RIGHT_TOP)
            .fixed_pos(self.at)
            .show(ctx, |ui| {
                let margin = egui::Margin {
                    left: 10,
                    right: 10,
                    top: 6,
                    bottom: 11,
                };
                egui::Frame::window(ui.style())
                    .fill(theme::PANEL)
                    .inner_margin(margin)
                    .show(ui, |ui| {
                        ui.set_width(width);
                        // An area is only given the room it had in the last frame. This
                        // starts the layout again, so it comes before the contents.
                        let room = (ctx.content_rect().bottom() - self.at.y - 60.0).max(80.0);
                        ui.set_max_height(room + 40.0);
                        ui.horizontal(|ui| {
                            title(ui, self.title);
                            let layout = egui::Layout::right_to_left(egui::Align::Center);
                            ui.with_layout(layout, |ui| {
                                if IconButton::new(Mark::Close, "Close").clicked(ui) {
                                    open = false;
                                }
                            });
                        });
                        egui::ScrollArea::vertical()
                            .max_height(room)
                            .show(ui, contents);
                    });
            });
        // Escape closes the card while something in it has the keyboard, or else the
        // pointer rests on it: otherwise the key belongs to the scene.
        let escape = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        let over = shown.response.contains_pointer() || ctx.memory(|m| m.focused().is_some());
        open && !(escape && over)
    }
}
