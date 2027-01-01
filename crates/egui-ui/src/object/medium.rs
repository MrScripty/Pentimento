//! Water or air between the camera and the objects.
use crate::{
    asks::Asks,
    egui::Ui,
    widgets::{Dropdown, Entry, Section, Slider, Swatch, check},
};
use pentimento_frontend_core::{look::MEDIUMS, numbers::Range};
use pentimento_ipc::{LookCommand, LookState, Medium};

pub(crate) fn show(ui: &mut Ui, look: &LookState, asks: &mut Asks) {
    Section::new("Water and haze").show(ui, |ui| {
        let now = look.medium.as_ref();
        let kinds = MEDIUMS
            .iter()
            .enumerate()
            .map(|(i, (kind, label))| Entry::new(*kind, *label).line(i == 1));
        let kinds: Vec<_> = kinds.collect();
        let chosen = Dropdown::new("Water and haze").show(ui, Some(now.map(|m| m.kind)), &kinds);
        if let Some(kind) = chosen {
            asks.look(match kind {
                Some(kind) => LookCommand::StartMedium(kind),
                None => LookCommand::SetMedium(None),
            });
            return;
        }
        if let Some(now) = now {
            let mut next = now.clone();
            form(ui, now, &mut next);
            if next != *now {
                asks.look(LookCommand::SetMedium(Some(next)));
            }
        }
    });
}

fn form(ui: &mut Ui, now: &Medium, next: &mut Medium) {
    let set = |ui: &mut Ui, value: &mut f32, scale: f32, slider: Slider| {
        if let Some(asked) = slider.show(ui) {
            *value = asked / scale;
        }
    };
    let whole = Range::new(0.0, 100.0, 1.0);
    let far = |from| Range::new(from, 1000.0, 0.1).power(4.0);
    let slider = Slider::new("Visibility", now.visibility, far(0.1))
        .unit("m")
        .hint("How far one can see. Things farther away disappear, and the background with them.");
    set(ui, &mut next.visibility, 1.0, slider);
    let slider = Slider::new("Starts at", now.start, far(0.0)).unit("m");
    let slider = slider.hint("Everything closer to the camera stays clear.");
    set(ui, &mut next.start, 1.0, slider);
    if let Some(tint) = Swatch::new("Color that remains", now.tint).show(ui) {
        next.tint = tint;
    }
    let bright = Range::new(0.0, 400.0, 1.0).power(2.0);
    let slider = Slider::new("Scattering", now.scattering * 100.0, bright).unit("%").hint(
        "How bright the water or haze itself is. At 100 % distant things turn into their surroundings.",
    );
    set(ui, &mut next.scattering, 100.0, slider);
    let about = "Otherwise it shines in a color of your choice.";
    let around = now.color.is_none();
    if let Some(around) = check(ui, "Light of the surroundings", around, about) {
        next.color = (!around).then_some(now.tint);
    }
    if let Some(color) = now.color
        && let Some(color) = Swatch::new("Its own color", color).show(ui)
    {
        next.color = Some(color);
    }
    let slider = Slider::new("Glow toward lights", now.glow * 100.0, whole).unit("%");
    let slider = slider.hint("How much brighter it is when you look toward a directional light.");
    set(ui, &mut next.glow, 100.0, slider);
    let slider = Slider::new("Light shafts", now.shafts * 100.0, whole).unit("%");
    let slider = slider.hint("How clearly shadows, patterns and beams of lights are seen in it.");
    set(ui, &mut next.shafts, 100.0, slider);
    let slider = Slider::new("Particles", now.specks * 100.0, whole).unit("%");
    let slider = slider.hint("Fine particles that hang in the scene.");
    set(ui, &mut next.specks, 100.0, slider);
    if now.specks > 0.0 {
        let range = Range::new(0.1, 50.0, 0.1).power(3.0);
        let slider = Slider::new("Particle size", now.speck_size, range).unit("mm");
        set(ui, &mut next.speck_size, 1.0, slider);
        let range = Range::new(0.0, 10.0, 0.05).power(2.0);
        let slider = Slider::new("Particle drift", now.drift, range)
            .hint("At 0 they hang still. Saved pictures show the moment.");
        set(ui, &mut next.drift, 1.0, slider);
    }
}
