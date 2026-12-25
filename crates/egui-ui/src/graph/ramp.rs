//! Colors along a line. A click on the bar adds one, and dragging moves it.
use crate::{
    egui::{self, Key, Rect, Sense, Ui, WidgetInfo},
    icons::Mark,
    theme::{ACCENT, LINE},
    widgets::{IconButton, Slider, Swatch, Tip, gradient, shown},
};
use pentimento_frontend_core::{colors::to_srgb, material_graph::RampStop, numbers::Range};

const MOST: usize = 16;

fn color_at(stops: &[RampStop], place: f32) -> [f32; 3] {
    let next = stops.iter().position(|s| s.at > place);
    match next {
        Some(0) => stops[0].color,
        None => stops[stops.len() - 1].color,
        Some(next) => {
            let (a, b) = (stops[next - 1], stops[next]);
            let share = (place - a.at) / (b.at - a.at).max(1e-6);
            std::array::from_fn(|i| a.color[i] + (b.color[i] - a.color[i]) * share)
        }
    }
}
fn thousandths(place: f32) -> f32 {
    (place.clamp(0.0, 1.0) * 1000.0).round() / 1000.0
}
/// Moves a stop, which keeps its place in the list and so cannot pass a neighbor.
fn moved(stops: &[RampStop], index: usize, at: f32) -> Vec<RampStop> {
    let low = index.checked_sub(1).map_or(0.0, |i| stops[i].at);
    let high = stops.get(index + 1).map_or(1.0, |s| s.at);
    let mut stops = stops.to_vec();
    stops[index].at = thousandths(at.clamp(low, high.max(low)));
    stops
}
/// Adds the color that is there already. Gives the place of the new stop in the list.
fn added(stops: &[RampStop], at: f32) -> (Vec<RampStop>, usize) {
    let index = stops.iter().filter(|s| s.at <= at).count();
    let color = color_at(stops, at);
    let mut stops = stops.to_vec();
    let at = thousandths(at);
    stops.insert(index, RampStop { at, color });
    (stops, index)
}

pub(super) fn show(ui: &mut Ui, label: &str, stops: &[RampStop]) -> Option<Vec<RampStop>> {
    if stops.is_empty() {
        return None;
    }
    let memory = ui.make_persistent_id("chosen");
    let chosen: usize = ui.data(|d| d.get_temp(memory)).unwrap_or(0);
    let mut chosen = chosen.min(stops.len() - 1);
    let mut asked = None;
    let mut remove = false;
    ui.horizontal(|ui| {
        ui.label(label);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            let trash = IconButton::new(Mark::Trash, "Remove this color");
            remove = trash.enabled(stops.len() > 1).clicked(ui);
            let tip = Tip::new("Add a color").hint("Or click on the bar.");
            let add = IconButton::new(Mark::Add, "Add a color").tip(tip);
            if add.enabled(stops.len() < MOST).clicked(ui) {
                let at = stops[chosen].at;
                let end = if at < 1.0 { 1.0 } else { 0.0 };
                let next = stops.get(chosen + 1).map_or(end, |s| s.at);
                let (next, index) = added(stops, (at + next) / 2.0);
                (asked, chosen) = (Some(next), index);
            }
        });
    });

    let (_, bar) = ui.allocate_space(egui::vec2(ui.available_width(), 26.0));
    let line = bar.shrink2(egui::vec2(6.0, 4.0));
    let place = |x: f32| ((x - line.left()) / line.width()).clamp(0.0, 1.0);
    let id = ui.make_persistent_id("bar");
    // Adding by keyboard is what the button above does.
    let response = ui.interact(bar, id, Sense::CLICK);
    if response.clicked() && stops.len() < MOST {
        if let Some(pointer) = response.interact_pointer_pos() {
            let (next, index) = added(stops, place(pointer.x));
            (asked, chosen) = (Some(next), index);
        }
    }
    // Colors mix as light, so each part is worked out.
    let parts = 32;
    for part in 0..parts {
        let side = |i: usize| {
            let share = i as f32 / parts as f32;
            let color = shown(to_srgb(color_at(stops, share)));
            (line.left() + line.width() * share, color)
        };
        let ((left, from), (right, to)) = (side(part), side(part + 1));
        let area = Rect::from_x_y_ranges(left..=right, line.y_range());
        gradient(ui.painter(), area, [from, to], false);
    }
    for (index, stop) in stops.iter().enumerate() {
        let x = line.left() + line.width() * stop.at;
        let knob = egui::pos2(x, bar.center().y);
        let knob = Rect::from_center_size(knob, egui::vec2(11.0, bar.height()));
        let id = ui.make_persistent_id(("stop", index));
        let response = ui.interact(knob, id, Sense::click_and_drag());
        let name = format!("Color {}", index + 1);
        response.widget_info(|| WidgetInfo::slider(ui.is_enabled(), stop.at.into(), &name));
        if response.is_pointer_button_down_on() || response.gained_focus() {
            chosen = index;
        }
        if response.dragged() {
            if let Some(pointer) = response.interact_pointer_pos() {
                asked = Some(moved(stops, index, place(pointer.x)));
            }
        }
        if response.has_focus() {
            let (by, delete) = keys(ui, id);
            remove |= delete;
            if by != 0.0 {
                asked = Some(moved(stops, index, stop.at + by));
            }
        }
        let edge = if index == chosen {
            ACCENT
        } else {
            egui::Color32::WHITE
        };
        let painter = ui.painter();
        let inside = egui::StrokeKind::Inside;
        painter.rect(
            knob.shrink(1.0),
            2.0,
            shown(to_srgb(stop.color)),
            egui::Stroke::new(2.0, edge),
            inside,
        );
        painter.rect_stroke(knob, 3.0, egui::Stroke::new(1.0, LINE), inside);
    }

    let stop = stops[chosen.min(stops.len() - 1)];
    let slider = Slider::new("Place", stop.at, Range::new(0.0, 1.0, 0.001));
    if let Some(at) = slider.show(ui) {
        asked = Some(moved(stops, chosen.min(stops.len() - 1), at));
    }
    let name = format!("Color {}", chosen + 1);
    let swatch = Swatch::new(&name, stop.color).with_field();
    if let Some(color) = swatch.show(ui) {
        let mut next = stops.to_vec();
        next[chosen.min(stops.len() - 1)].color = color;
        asked = Some(next);
    }
    if remove && stops.len() > 1 {
        let mut next = stops.to_vec();
        next.remove(chosen.min(stops.len() - 1));
        chosen = chosen.saturating_sub(1);
        asked = Some(next);
    }
    ui.data_mut(|d| d.insert_temp(memory, chosen));
    asked
}

/// How far the arrow keys move a stop, and whether to remove it.
fn keys(ui: &Ui, id: egui::Id) -> (f32, bool) {
    let filter = egui::EventFilter {
        horizontal_arrows: true,
        vertical_arrows: true,
        ..Default::default()
    };
    ui.memory_mut(|m| m.set_focus_lock_filter(id, filter));
    ui.input(|i| {
        let count = |key| i.num_presses(key) as f32;
        let right = count(Key::ArrowRight) + count(Key::ArrowUp);
        let left = count(Key::ArrowLeft) + count(Key::ArrowDown);
        let step = if i.modifiers.shift { 0.1 } else { 0.01 };
        let delete = i.key_pressed(Key::Delete) || i.key_pressed(Key::Backspace);
        ((right - left) * step, delete)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ramp() -> Vec<RampStop> {
        let stop = |at, grey| RampStop {
            at,
            color: [grey; 3],
        };
        vec![stop(0.0, 0.0), stop(0.5, 1.0), stop(1.0, 0.0)]
    }

    #[test]
    fn a_new_stop_takes_the_color_of_its_place() {
        let (stops, index) = added(&ramp(), 0.25);
        assert_eq!((stops.len(), index), (4, 1));
        assert_eq!(stops[1].color, [0.5; 3]);
        assert_eq!(color_at(&ramp(), 1.0), [0.0; 3]);
    }

    #[test]
    fn a_stop_does_not_pass_its_neighbors() {
        assert_eq!(moved(&ramp(), 1, 1.7)[1].at, 1.0);
        assert_eq!(moved(&ramp(), 1, -1.0)[1].at, 0.0);
        assert_eq!(moved(&ramp(), 0, 0.12345)[0].at, 0.123);
        assert_eq!(moved(&ramp(), 2, 0.2)[2].at, 0.5);
    }
}
