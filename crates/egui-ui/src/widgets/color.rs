//! Choosing a color by hue, saturation and brightness, or as hex. The parts work in
//! sRGB; a `Swatch` takes and gives light, as the renderer keeps it.
use super::{Slider, TextAnswer, focus_ring, text_field};
use crate::{
    egui::{self, Color32, Key, Rect, Sense, Ui, WidgetInfo, WidgetType},
    theme::{self, EDGE, ROUND, ROW, TEXT, WELL},
};
use pentimento_frontend_core::{
    colors::{Hsv, Rgb, from_hsv, hsv_after, parse_hex, to_bytes, to_hex, to_linear, to_srgb},
    numbers::Range,
};

pub(crate) fn shown(color: Rgb) -> Color32 {
    let [r, g, b] = to_bytes(color);
    Color32::from_rgb(r, g, b)
}

/// What was picked while the renderer has not answered yet.
#[derive(Clone, Copy)]
struct Picked {
    hsv: Hsv,
    /// The accepted color before.
    of: [u8; 3],
    at: f64,
}
/// How long a pick stays without an answer, in seconds.
const PATIENCE: f64 = 0.25;

/// The hue, saturation and brightness of a color, with those of the last choice where
/// black, white and grey have none.
pub(crate) fn remembered_hsv(ui: &Ui, id: egui::Id, color: Rgb) -> Hsv {
    let (now, bytes) = (ui.input(|i| i.time), to_bytes(color));
    let known: Option<Picked> = ui.data(|d| d.get_temp(id));
    if let Some(known) = known {
        let waiting = known.of == bytes && now - known.at < PATIENCE;
        if waiting || to_bytes(from_hsv(known.hsv)) == bytes {
            return known.hsv;
        }
    }
    let hsv = hsv_after(known.map(|k| k.hsv).unwrap_or_default(), color);
    let (of, at) = (bytes, now);
    ui.data_mut(|d| d.insert_temp(id, Picked { hsv, of, at }));
    hsv
}
pub(crate) fn remember_hsv(ui: &Ui, id: egui::Id, hsv: Hsv, accepted: Rgb) {
    let (at, of) = (ui.input(|i| i.time), to_bytes(accepted));
    ui.data_mut(|d| d.insert_temp(id, Picked { hsv, of, at }));
    ui.ctx()
        .request_repaint_after(std::time::Duration::from_secs_f64(PATIENCE));
}

/// Hex of a color, which can be typed.
pub(crate) fn hex_field(ui: &mut Ui, name: &str, color: Rgb, width: f32) -> Option<Rgb> {
    match text_field(ui, name, &to_hex(color), width, false) {
        TextAnswer::Entered(text) => parse_hex(&text),
        _ => None,
    }
}

/// A color as a small area that opens its numbers below it.
pub(crate) struct Swatch<'a> {
    label: &'a str,
    color: Rgb,
    field: bool,
}
impl<'a> Swatch<'a> {
    pub(crate) fn new(label: &'a str, light: Rgb) -> Self {
        let (color, field) = (to_srgb(light), false);
        Self {
            label,
            color,
            field,
        }
    }
    /// Opens a field to pick from instead of three bars.
    pub(crate) fn with_field(self) -> Self {
        Self {
            field: true,
            ..self
        }
    }
    pub(crate) fn show(self, ui: &mut Ui) -> Option<Rgb> {
        ui.push_id(("swatch", self.label), |ui| {
            let id = ui.make_persistent_id("open");
            let mut open = ui.data(|d| d.get_temp(id)).unwrap_or(false);
            let mut asked = None;
            ui.horizontal(|ui| {
                let width = (ui.available_width() - 80.0).max(40.0);
                let (_, rect) = ui.allocate_space(egui::vec2(width, ROW));
                let response = ui.interact(rect, id, Sense::click());
                let name = format!("{}: {}", self.label, to_hex(self.color));
                response.widget_info(|| {
                    WidgetInfo::selected(WidgetType::ColorButton, ui.is_enabled(), open, &name)
                });
                let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
                painter.rect_filled(rect, ROUND, WELL);
                if response.hovered() {
                    let stroke = egui::Stroke::new(1.0, EDGE);
                    painter.rect_stroke(rect, ROUND, stroke, egui::StrokeKind::Inside);
                }
                let left = egui::pos2(rect.left() + 6.0, rect.center().y - 8.0);
                let chip = Rect::from_min_size(left, egui::vec2(28.0, 16.0));
                color_area(&painter, chip, shown(self.color));
                let at = egui::pos2(chip.right() + 8.0, rect.center().y);
                let start = egui::Align2::LEFT_CENTER;
                painter.text(at, start, self.label, theme::font(), TEXT);
                focus_ring(ui, &response);
                if response.clicked() {
                    open = !open;
                    ui.data_mut(|d| d.insert_temp(id, open));
                }
                let name = format!("{} as hex", self.label);
                asked = hex_field(ui, &name, self.color, 72.0);
            });
            if open {
                let hsv_id = id.with("hsv");
                let hsv = remembered_hsv(ui, hsv_id, self.color);
                let picked = if self.field {
                    hue_field(ui, hsv).0
                } else {
                    hsv_bars(ui, hsv)
                };
                if let Some(picked) = picked {
                    remember_hsv(ui, hsv_id, picked, self.color);
                    asked = Some(from_hsv(picked));
                }
            }
            asked.map(to_linear)
        })
        .inner
    }
}
fn hsv_bars(ui: &mut Ui, hsv: Hsv) -> Option<Hsv> {
    let share = Range::new(0.0, 1.0, 0.01);
    let hue = Slider::new("Hue", hsv[0], Range::new(0.0, 359.0, 1.0));
    let asked = [
        hue.unit("\u{b0}").show(ui),
        Slider::new("Saturation", hsv[1], share).show(ui),
        Slider::new("Brightness", hsv[2], share).show(ui),
    ];
    let mut next = hsv;
    for (value, asked) in next.iter_mut().zip(asked) {
        *value = asked.unwrap_or(*value);
    }
    (next != hsv).then_some(next)
}

/// A flat color with an edge that shows on dark and light grounds.
pub(crate) fn color_area(painter: &egui::Painter, rect: Rect, color: Color32) {
    painter.rect(
        rect,
        2.0,
        color,
        egui::Stroke::new(1.0, EDGE),
        egui::StrokeKind::Inside,
    );
}

/// A field of saturation and brightness with a bar of hues below it. Gives what was
/// picked, and whether the pointer was let go.
pub(crate) fn hue_field(ui: &mut Ui, hsv: Hsv) -> (Option<Hsv>, bool) {
    let mut next = hsv;
    let width = ui.available_width();
    let (_, field) = ui.allocate_space(egui::vec2(width, 132.0));
    let name = format!(
        "Saturation {:.0}%, brightness {:.0}%",
        hsv[1] * 100.0,
        hsv[2] * 100.0
    );
    let on_field = drag_area(ui, field, "Saturation and brightness", &name, hsv[1]);
    if let Some([x, y]) = on_field.at {
        (next[1], next[2]) = (x, 1.0 - y);
    }
    if let Some([x, y]) = on_field.keys {
        next[1] = (next[1] + x * 0.01).clamp(0.0, 1.0);
        next[2] = (next[2] + y * 0.01).clamp(0.0, 1.0);
    }
    let (_, bar) = ui.allocate_space(egui::vec2(width, 14.0));
    let name = format!("{:.0} degrees", hsv[0]);
    let on_bar = drag_area(ui, bar, "Hue", &name, hsv[0]);
    if let Some([x, _]) = on_bar.at {
        next[0] = (x * 360.0).min(359.9);
    }
    if let Some([x, y]) = on_bar.keys {
        next[0] = (next[0] + x + y).rem_euclid(360.0);
    }

    let strength = if ui.is_enabled() { 1.0 } else { 0.5 };
    let dim = |color: Color32| color.gamma_multiply(strength);
    let painter = ui.painter();
    let pure = shown(from_hsv([next[0], 1.0, 1.0]));
    let white = dim(Color32::WHITE);
    gradient(painter, field, [white, dim(pure)], false);
    gradient(
        painter,
        field,
        [Color32::TRANSPARENT, dim(Color32::BLACK)],
        true,
    );
    let steps = 6;
    for step in 0..steps {
        let side = |s: usize| {
            let x = bar.left() + bar.width() * s as f32 / steps as f32;
            (x, dim(shown(from_hsv([60.0 * s as f32 % 360.0, 1.0, 1.0]))))
        };
        let ((left, from), (right, to)) = (side(step), side(step + 1));
        let part = Rect::from_x_y_ranges(left..=right, bar.y_range());
        gradient(painter, part, [from, to], false);
    }
    let at = egui::pos2(
        field.left() + field.width() * next[1],
        field.bottom() - field.height() * next[2],
    );
    painter.circle_filled(at, 5.0, shown(from_hsv(next)));
    painter.circle_stroke(at, 6.0, egui::Stroke::new(2.0, Color32::WHITE));
    painter.circle_stroke(at, 7.5, egui::Stroke::new(1.0, Color32::BLACK));
    let x = bar.left() + bar.width() * next[0] / 360.0;
    let mark = Rect::from_center_size(
        egui::pos2(x, bar.center().y),
        egui::vec2(6.0, bar.height() + 2.0),
    );
    let outside = egui::StrokeKind::Outside;
    painter.rect_stroke(mark, 2.0, egui::Stroke::new(2.0, Color32::WHITE), outside);
    let around = mark.expand(2.0);
    painter.rect_stroke(around, 3.0, egui::Stroke::new(1.0, Color32::BLACK), outside);
    ((next != hsv).then_some(next), on_field.done || on_bar.done)
}

struct Dragged {
    /// Where the pointer holds the area, from 0 to 1.
    at: Option<[f32; 2]>,
    /// Steps of the arrow keys, ten of them with Shift.
    keys: Option<[f32; 2]>,
    done: bool,
}
fn drag_area(ui: &mut Ui, rect: Rect, name: &str, value: &str, number: f32) -> Dragged {
    let id = ui.make_persistent_id(name);
    // A press counts at once, so that a click picks, too.
    let response = ui.interact(rect, id, Sense::click_and_drag());
    response.widget_info(|| WidgetInfo {
        current_text_value: Some(value.to_owned()),
        ..WidgetInfo::slider(ui.is_enabled(), number.into(), name)
    });
    focus_ring(ui, &response);
    let held = response.is_pointer_button_down_on() || response.clicked();
    let pointer = held.then(|| response.interact_pointer_pos()).flatten();
    let at = pointer.map(|p| {
        let share = (p - rect.min) / rect.size();
        [share.x.clamp(0.0, 1.0), share.y.clamp(0.0, 1.0)]
    });
    let mut keys = None;
    if response.has_focus() {
        let filter = egui::EventFilter {
            horizontal_arrows: true,
            vertical_arrows: true,
            ..Default::default()
        };
        ui.memory_mut(|m| m.set_focus_lock_filter(id, filter));
        keys = ui.input(|i| {
            let count = |key| i.num_presses(key) as f32;
            let x = count(Key::ArrowRight) - count(Key::ArrowLeft);
            let y = count(Key::ArrowUp) - count(Key::ArrowDown);
            let by = if i.modifiers.shift { 10.0 } else { 1.0 };
            (x != 0.0 || y != 0.0).then_some([x * by, y * by])
        });
    }
    Dragged {
        at,
        keys,
        done: response.clicked() || response.drag_stopped(),
    }
}

/// Two colors that run into each other, from the left or from the top.
pub(crate) fn gradient(painter: &egui::Painter, rect: Rect, [from, to]: [Color32; 2], down: bool) {
    let mut mesh = egui::Mesh::default();
    let [top_right, bottom_left] = if down { [from, to] } else { [to, from] };
    mesh.colored_vertex(rect.left_top(), from);
    mesh.colored_vertex(rect.right_top(), top_right);
    mesh.colored_vertex(rect.right_bottom(), to);
    mesh.colored_vertex(rect.left_bottom(), bottom_left);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    painter.add(mesh);
}
