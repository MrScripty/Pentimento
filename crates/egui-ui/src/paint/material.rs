//! Which surface properties a stroke lays on an object.
use crate::{
    asks::Asks,
    egui::Ui,
    widgets::{Alternative, Slider, check, choice, hint},
};
use pentimento_frontend_core::{NativePaintState, numbers::Range};
use pentimento_ipc::PaintCommand;

pub(super) fn show(ui: &mut Ui, paint: &NativePaintState, asks: &mut Asks) {
    let old = paint.settings.tools.material;
    let mut new = old;
    if let Some(color) = check(ui, "Paint color", old.color, "") {
        new.color = color;
    }
    let property =
        |ui: &mut Ui, value: &mut Option<f32>, name: &str, start, slider: Slider, scale: f32| {
            let on = value.is_some();
            if let Some(on) = check(ui, name, on, "") {
                *value = on.then_some(start);
            }
            if on
                && value.is_some()
                && let Some(asked) = slider.show(ui)
            {
                *value = Some(asked / scale);
            }
        };
    let whole = Range::new(0.0, 100.0, 1.0);
    let percent = |label, value: Option<f32>| {
        Slider::new(label, value.unwrap_or(0.0) * 100.0, whole).unit("%")
    };
    let rough = percent("Roughness", old.roughness).hint("0% is polished, 100% is matte.");
    let name = "Paint roughness";
    property(ui, &mut new.roughness, name, 0.5, rough, 100.0);
    let metal = percent("Metal", old.metallic);
    property(ui, &mut new.metallic, "Paint metal", 1.0, metal, 100.0);
    // Heights are kept in centimetres and shown in millimetres.
    let range = Range::new(-100.0, 100.0, 0.1);
    let height = Slider::new("Height", old.height.unwrap_or(0.0) * 10.0, range)
        .unit("mm")
        .hint("Below zero digs in. Hold Ctrl while painting to turn it around.");
    property(ui, &mut new.height, "Paint height", 0.5, height, 10.0);
    if old.height.is_some() {
        let strokes = [
            Alternative::new(false, "Add up"),
            Alternative::new(true, "Make level"),
        ];
        if let Some(level) = choice(ui, "Strokes", Some(old.level), &strokes) {
            new.level = level;
        }
        hint(ui, "Smudge, Blur, Sharpen and Clone work on height too.");
    }
    if new != old {
        asks.paint(PaintCommand::SetMaterial { material: new });
    }
}
