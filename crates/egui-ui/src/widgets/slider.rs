//! A bar that shows its value, moves by dragging anywhere and takes an exact number.
use super::{Tip, focus_ring, name_field, select_all, within};
use crate::{
    egui::{self, Key, Sense, Ui, WidgetInfo},
    theme::{self, FILL, MUTED, ROUND, ROW, TEXT, WELL},
};
use pentimento_frontend_core::numbers::Range;

/// How long a bar keeps showing where it was let go while the renderer has not
/// answered yet, in seconds. A refused value goes back after that.
const PATIENCE: f64 = 0.25;

pub(crate) struct Slider<'a> {
    label: &'a str,
    value: f32,
    range: Range,
    unit: &'a str,
    /// Stands behind the label and may change with the value.
    detail: &'a str,
    hint: &'a str,
    width: Option<f32>,
}

/// What a bar was dragged to.
#[derive(Clone, Copy)]
struct Dragged {
    to: f32,
    /// The accepted value before.
    from: f32,
    /// When it was let go.
    since: Option<f64>,
}

impl<'a> Slider<'a> {
    pub(crate) fn new(label: &'a str, value: f32, range: Range) -> Self {
        Self {
            label,
            value,
            range,
            unit: "",
            detail: "",
            hint: "",
            width: None,
        }
    }
    /// A share from 0 to 1 that is shown in percent.
    pub(crate) fn percent(ui: &mut Ui, label: &str, value: f32, hint: &str) -> Option<f32> {
        let slider = Slider::new(label, value * 100.0, Range::new(0.0, 100.0, 1.0));
        let changed = slider.unit("%").hint(hint).show(ui);
        changed.map(|v| v / 100.0)
    }
    pub(crate) fn unit(self, unit: &'a str) -> Self {
        Self { unit, ..self }
    }
    pub(crate) fn detail(self, detail: &'a str) -> Self {
        Self { detail, ..self }
    }
    pub(crate) fn hint(self, hint: &'a str) -> Self {
        Self { hint, ..self }
    }
    /// Takes this much of a line and not all that is left.
    pub(crate) fn width(self, width: f32) -> Self {
        let width = Some(width);
        Self { width, ..self }
    }

    /// Draws the bar and gives the value that the user asked for.
    pub(crate) fn show(self, ui: &mut Ui) -> Option<f32> {
        let width = self.width.unwrap_or_else(|| ui.available_width());
        let (_, rect) = ui.allocate_space(egui::vec2(width, ROW));
        let id = ui.make_persistent_id(("slider", self.label));
        let response = ui.interact(rect, id, Sense::click_and_drag());
        let now = ui.input(|i| i.time);
        let (range, enabled) = (self.range, ui.is_enabled());

        let drag_id = id.with("drag");
        let mut dragged: Option<Dragged> = ui.data(|d| d.get_temp(drag_id));
        if let Some(drag) = dragged {
            let settled = self.value != drag.from;
            let over = drag.since.is_some_and(|since| now - since > PATIENCE);
            if drag.since.is_some() && (settled || over) || !enabled {
                dragged = None;
            }
        }
        let shown = dragged.map_or(self.value, |drag| drag.to);

        // The number takes the end of the bar, as wide as its longest value.
        let font = theme::font();
        let measure = |text: String, color| ui.painter().layout_no_wrap(text, font.clone(), color);
        let unit = measure(self.unit.to_owned(), MUTED);
        let unit_width = unit.size().x + if self.unit.is_empty() { 8.0 } else { 11.0 };
        let longest = range.text(range.max.trunc()).len().max(3) as f32 + 1.0;
        let number = egui::Rect::from_min_max(
            egui::pos2(
                (rect.right() - unit_width - longest * 7.5).max(rect.left()),
                rect.top(),
            ),
            egui::pos2(rect.right() - unit_width, rect.bottom()),
        );

        let text_id = id.with("number");
        let typing: Option<String> = ui.data(|d| d.get_temp(text_id));
        let mut asked = None;
        let mut open = false;
        if enabled && typing.is_none() {
            let at = |x: f32| range.at((x - rect.left()) / rect.width());
            let pointer = response.interact_pointer_pos();
            if response.dragged_by(egui::PointerButton::Primary) {
                if let Some(pointer) = pointer {
                    let to = at(pointer.x);
                    if to != shown {
                        asked = Some(to);
                    }
                    let from = dragged.map_or(self.value, |drag| drag.from);
                    let since = None;
                    dragged = Some(Dragged { to, from, since });
                }
            } else if let Some(drag) = dragged.as_mut().filter(|drag| drag.since.is_none()) {
                drag.since = Some(now);
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_secs_f64(PATIENCE));
            }
            if response.clicked() {
                match pointer.filter(|p| p.x < number.left()) {
                    Some(pointer) => asked = Some(at(pointer.x)),
                    // On the number, or with the keyboard.
                    None => open = true,
                }
            }
            if response.has_focus() {
                asked = asked.or_else(|| keys(ui, id, range, shown));
            }
        }
        ui.data_mut(|d| match dragged {
            Some(drag) => {
                d.insert_temp(drag_id, drag);
            }
            None => d.remove::<Dragged>(drag_id),
        });

        let shown = dragged.map_or(self.value, |drag| drag.to);
        if ui.is_rect_visible(rect) {
            let strength = |color: egui::Color32| {
                let grey = if enabled { 1.0 } else { 0.45 };
                color.gamma_multiply(grey)
            };
            let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
            painter.rect_filled(rect, ROUND, WELL);
            let mut filled = rect;
            filled.set_width(rect.width() * range.travel(shown));
            painter.rect_filled(filled, ROUND, strength(FILL));
            if response.hovered() && enabled {
                let stroke = egui::Stroke::new(1.0, theme::EDGE);
                painter.rect_stroke(rect, ROUND, stroke, egui::StrokeKind::Inside);
                ui.set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
            }
            let middle = |galley: &egui::Galley| rect.center().y - galley.size().y / 2.0;
            let text = measure(range.text(shown), strength(TEXT));
            let text_left = number.right() - text.size().x;
            let mut label = self.label.to_owned();
            if !self.detail.is_empty() {
                label = format!("{label} {}", self.detail);
            }
            let name = egui::WidgetText::from(label).into_galley(
                ui,
                Some(egui::TextWrapMode::Truncate),
                (text_left - rect.left() - 14.0).max(8.0),
                font.clone(),
            );
            let at = egui::pos2(rect.left() + 8.0, middle(&name));
            painter.galley_with_override_text_color(at, name, strength(TEXT));
            let at = egui::pos2(number.right() + 3.0, middle(&unit));
            painter.galley_with_override_text_color(at, unit, strength(MUTED));
            if typing.is_none() {
                let at = egui::pos2(text_left, middle(&text));
                painter.galley(at, text, TEXT);
            }
            focus_ring(ui, &response);
        }
        response.widget_info(|| WidgetInfo {
            current_text_value: Some(format!("{} {}", range.text(shown), self.unit)),
            ..WidgetInfo::slider(enabled, shown.into(), self.label)
        });
        if !self.hint.is_empty() && dragged.is_none() && typing.is_none() {
            Tip::new(self.label).hint(self.hint).on(&response);
        }

        if open {
            let text = range.text(self.value);
            select_all(ui.ctx(), text_id, text.chars().count());
            ui.data_mut(|d| d.insert_temp(text_id, text));
            ui.memory_mut(|m| m.request_focus(text_id));
            ui.ctx().request_repaint();
        } else if let Some(text) = typing {
            asked = asked.or(self.type_number(ui, number, text_id, text));
        }
        asked.filter(|value| enabled && (*value != self.value || dragged.is_some()))
    }

    fn type_number(
        &self,
        ui: &mut Ui,
        place: egui::Rect,
        id: egui::Id,
        mut text: String,
    ) -> Option<f32> {
        let field = egui::TextEdit::singleline(&mut text)
            .id(id)
            .font(theme::font())
            .horizontal_align(egui::Align::Max)
            .vertical_align(egui::Align::Center)
            .frame(egui::Frame::NONE.fill(theme::PANEL))
            .desired_width(place.width())
            .min_size(place.size());
        let layout = egui::Layout::left_to_right(egui::Align::Center);
        let (response, _) = within(ui, place, layout, |ui| ui.add(field));
        name_field(ui, id, &format!("{} value", self.label));
        if !response.lost_focus() && response.has_focus() {
            ui.data_mut(|d| d.insert_temp(id, text));
            return None;
        }
        // Enter and Escape hand the keyboard back to the scene.
        ui.data_mut(|d| d.remove::<String>(id));
        if ui.input(|i| i.key_pressed(Key::Escape)) || text == self.range.text(self.value) {
            return None;
        }
        self.range.typed(&text)
    }
}

/// The value after the keys pressed while the bar has the keyboard.
fn keys(ui: &Ui, id: egui::Id, range: Range, value: f32) -> Option<f32> {
    let filter = egui::EventFilter {
        horizontal_arrows: true,
        vertical_arrows: true,
        ..Default::default()
    };
    ui.memory_mut(|m| m.set_focus_lock_filter(id, filter));
    let steps: f32 = ui.input(|i| {
        [
            (Key::ArrowRight, 1.0),
            (Key::ArrowUp, 1.0),
            (Key::ArrowLeft, -1.0),
            (Key::ArrowDown, -1.0),
            (Key::PageUp, 10.0),
            (Key::PageDown, -10.0),
        ]
        .map(|(key, by)| i.num_presses(key) as f32 * by)
        .iter()
        .sum()
    });
    (steps != 0.0).then(|| range.nudge(value, steps))
}
