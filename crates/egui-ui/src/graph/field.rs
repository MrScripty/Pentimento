//! The control of one setting, whichever kind the catalog says it is.
use super::ramp;
use crate::{
    egui::{self, Ui},
    icons::Mark,
    theme::ROW,
    widgets::{
        Alternative, Dropdown, Entry, IconButton, Slider, Swatch, TextAnswer, check, choice,
        text_field,
    },
};
use pentimento_frontend_core::{
    material_graph::{ChoiceOption, Control, ParamValue, Setting},
    numbers::Range,
};

const SEEDS: f32 = 100_000.0;

/// Gives the value that the user asked for.
pub(super) fn show(ui: &mut Ui, setting: &Setting, value: ParamValue) -> Option<ParamValue> {
    ui.push_id(&setting.key, |ui| field(ui, setting, value))
        .inner
}
fn field(ui: &mut Ui, setting: &Setting, value: ParamValue) -> Option<ParamValue> {
    let (label, hint) = (&*setting.label, &*setting.hint);
    match (&setting.control, value) {
        (Control::Seed, ParamValue::Number(seed)) => {
            self::seed(ui, label, seed).map(ParamValue::Number)
        }
        (
            Control::Number {
                min,
                max,
                step,
                power,
                unit,
                ..
            },
            ParamValue::Number(value),
        ) => {
            let range = Range::new(*min, *max, *step).power(*power);
            let slider = Slider::new(label, value, range).unit(unit).hint(hint);
            slider.show(ui).map(ParamValue::Number)
        }
        (Control::Toggle { .. }, ParamValue::Toggle(on)) => {
            check(ui, label, on, hint).map(ParamValue::Toggle)
        }
        (Control::Color { .. }, ParamValue::Triple(color)) => {
            let swatch = Swatch::new(label, color).with_field();
            swatch.show(ui).map(ParamValue::Triple)
        }
        (Control::Ramp { .. }, ParamValue::Ramp(stops)) => {
            ramp::show(ui, label, &stops).map(ParamValue::Ramp)
        }
        (Control::Choice { options, .. }, ParamValue::Choice(value)) => {
            named(ui, label, hint);
            choose(ui, label, options, &value).map(ParamValue::Choice)
        }
        (
            Control::Vector {
                min,
                max,
                step,
                unit,
                ..
            },
            ParamValue::Triple(value),
        ) => {
            named(ui, label, "");
            let range = Range::new(*min, *max, *step);
            let mut next = value;
            for (axis, name) in ["X", "Y", "Z"].into_iter().enumerate() {
                let slider = Slider::new(name, value[axis], range).unit(unit).hint(hint);
                next[axis] = slider.show(ui).unwrap_or(value[axis]);
            }
            (next != value).then_some(ParamValue::Triple(next))
        }
        (Control::Surface { label: follows } | Control::Link { label: follows }, _) => {
            named(ui, label, "");
            ui.label(follows);
            None
        }
        // A value of another kind than the catalog names cannot be shown.
        _ => None,
    }
}

fn named(ui: &mut Ui, label: &str, hint: &str) {
    let label = ui.colored_label(crate::theme::MUTED, label);
    if !hint.is_empty() {
        label.on_hover_text(hint);
    }
}
fn choose(ui: &mut Ui, label: &str, options: &[ChoiceOption], value: &str) -> Option<String> {
    let chosen = if options.len() <= 3 {
        let shown: Vec<_> = options
            .iter()
            .map(|o| Alternative::new(&*o.value, &o.label))
            .collect();
        choice(ui, label, Some(value), &shown)
    } else {
        let shown: Vec<_> = options
            .iter()
            .map(|o| Entry::new(&*o.value, &*o.label))
            .collect();
        Dropdown::new(label).show(ui, Some(value), &shown)
    };
    chosen.map(str::to_owned)
}

/// A number that only has to be another one, with a button that finds one.
fn seed(ui: &mut Ui, label: &str, seed: f32) -> Option<f32> {
    let mut asked = None;
    ui.horizontal(|ui| {
        let width = ui.available_width();
        let room = egui::vec2(width - 110.0 - ROW - 10.0, ROW);
        let line = egui::Layout::left_to_right(egui::Align::Center);
        ui.allocate_ui_with_layout(room, line, |ui| {
            ui.set_min_width(room.x);
            ui.label(label);
        });
        let text = format!("{seed}");
        if let TextAnswer::Entered(text) = text_field(ui, label, &text, 110.0, false) {
            let range = Range::new(0.0, SEEDS, 1.0);
            asked = range.typed(&text);
        }
        if IconButton::new(Mark::Reset, "Another variation").clicked(ui) {
            // Any number does, and no two presses happen at the same time.
            let time = ui.input(|i| i.time);
            let next = (time * 7919.0).fract() * 1000.0;
            let next = next.floor() as f32;
            asked = Some(if next == seed { next + 1.0 } else { next });
        }
    });
    asked
}
