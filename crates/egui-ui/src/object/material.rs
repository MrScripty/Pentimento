//! The selected object's own material, below whatever is painted on it.
use crate::{
    asks::Asks,
    egui::Ui,
    widgets::{Section, Slider, Swatch, check, hint},
};
use pentimento_frontend_core::numbers::Range;
use pentimento_ipc::{LookCommand, LookState};

pub(super) fn show(ui: &mut Ui, look: &LookState, asks: &mut Asks) {
    let name = look.material.as_ref().map_or("", |m| &m.name);
    Section::new("Material").note(name).show(ui, |ui| {
        let Some(shown) = &look.material else {
            let several = look.selected > 1;
            return hint(
                ui,
                if several {
                    "Select a single object to change its material."
                } else {
                    "Select an object to change its material."
                },
            );
        };
        let mut next = shown.material.clone();
        let share = Range::new(0.0, 1.0, 0.01);
        let bar = |ui: &mut Ui, value: &mut f32, label: &str, hint: &str| {
            let asked = Slider::new(label, *value, share).hint(hint).show(ui);
            *value = asked.unwrap_or(*value);
        };
        if let Some(color) = Swatch::new("Color", next.color).show(ui) {
            next.color = color;
        }
        bar(ui, &mut next.metallic, "Metallic", "");
        bar(ui, &mut next.roughness, "Roughness", "");
        let about = "Strength of reflections on what is not metal. Most things have 0.5.";
        bar(ui, &mut next.reflectance, "Reflections", about);
        bar(ui, &mut next.opacity, "Opacity", "");
        let about = "A clear layer like varnish or car paint";
        bar(ui, &mut next.clearcoat, "Coat", about);
        if shown.material.clearcoat > 0.0 {
            bar(ui, &mut next.clearcoat_roughness, "Coat roughness", "");
        }
        let glow = Range::new(0.0, 1000.0, 0.1).power(4.0);
        let glow = Slider::new("Glow", next.emissive_strength, glow)
            .hint("Light the object gives off. 1 is white on the screen; more blooms.");
        next.emissive_strength = glow.show(ui).unwrap_or(next.emissive_strength);
        if shown.material.emissive_strength > 0.0 {
            if let Some(color) = Swatch::new("Glow color", next.emissive).show(ui) {
                next.emissive = color;
            }
        }
        if let Some(on) = check(ui, "Visible from both sides", next.double_sided, "") {
            next.double_sided = on;
        }
        if next != shown.material {
            asks.look(LookCommand::SetMaterial(next));
        }
    });
}
