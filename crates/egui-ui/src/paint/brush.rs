//! Everything that makes up a paint brush.
use crate::{
    asks::Asks,
    egui::Ui,
    state::EguiUiSnapshot,
    widgets::{Dropdown, Entry, Slider, check, heading},
};
use pentimento_frontend_core::{NativePaintState, numbers::Range};
use pentimento_ipc::PaintCommand;

pub(super) fn settings(
    ui: &mut Ui,
    state: &EguiUiSnapshot,
    paint: &NativePaintState,
    asks: &mut Asks,
) {
    let brush = &paint.settings;
    let old = brush.dynamics;
    let mut new = old;
    let tips: Vec<_> = state
        .catalog
        .paint_tips
        .iter()
        .map(|t| Entry::new(t.tip, format!("{} tip", t.label)))
        .collect();
    if let Some(tip) = Dropdown::new("Tip").show(ui, Some(old.tip), &tips) {
        new.tip = tip;
    }
    let share = |ui: &mut Ui, value: &mut f32, range: Range, label: &str, hint: &str| {
        let slider = Slider::new(label, *value * 100.0, range)
            .unit("%")
            .hint(hint);
        let asked = slider.show(ui);
        *value = asked.map_or(*value, |v| v / 100.0);
        asked.is_some()
    };
    let whole = Range::new(0.0, 100.0, 1.0);
    let from = |least| Range::new(least, 100.0, 1.0);
    let mut hardness = brush.hardness;
    if share(ui, &mut hardness, whole, "Hardness", "") {
        asks.paint(PaintCommand::SetBrushHardness { hardness });
    }
    let mut spacing = brush.spacing;
    let about = "Distance between dabs, as a share of the brush width.";
    if share(ui, &mut spacing, from(1.0), "Spacing", about) {
        asks.paint(PaintCommand::SetBrushSpacing { spacing });
    }
    share(ui, &mut new.roundness, from(5.0), "Roundness", "");
    let angle = Slider::new("Angle", old.angle, Range::new(-180.0, 180.0, 1.0));
    new.angle = angle.unit("\u{b0}").show(ui).unwrap_or(new.angle);
    let switch = |ui: &mut Ui, on: &mut bool, label: &str| {
        *on = check(ui, label, *on, "").unwrap_or(*on);
    };
    switch(ui, &mut new.follow_path, "Turn with the stroke");
    heading(ui, "Variation");
    let far = Range::new(0.0, 400.0, 1.0).power(2.0);
    let about = "How far dabs stray sideways, in brush widths.";
    share(ui, &mut new.scatter, far, "Scatter", about);
    share(ui, &mut new.size_jitter, whole, "Size jitter", "");
    share(ui, &mut new.flow_jitter, whole, "Flow jitter", "");
    share(ui, &mut new.angle_jitter, whole, "Angle jitter", "");
    share(ui, &mut new.color_jitter, whole, "Color jitter", "");
    heading(ui, "Paper grain");
    let about = "Texture fixed to the surface that breaks up the paint.";
    share(ui, &mut new.grain, whole, "Grain", about);
    ui.add_enabled_ui(old.grain > 0.0, |ui| {
        let range = Range::new(0.5, 64.0, 0.5).power(2.0);
        let unit = if paint.on_object() { "cm" } else { "px" };
        let slider = Slider::new("Grain size", old.grain_scale, range).unit(unit);
        new.grain_scale = slider.show(ui).unwrap_or(new.grain_scale);
    });
    heading(ui, "Pen pressure");
    switch(ui, &mut new.pressure_size, "Changes size");
    switch(ui, &mut new.pressure_flow, "Changes flow");
    if new != old {
        asks.dynamics(new);
    }
}
