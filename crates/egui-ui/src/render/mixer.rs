//! The Light Mixer: how bright and which color each light has, seen without tracing again.
use crate::{
    asks::Asks,
    egui::{self, Ui},
    icons::Mark,
    theme::{ACTIVE, ROUND, ROW},
    widgets::{
        IconButton, Section, Slider, Swatch, check, hint, list_name, notice, strong_action, title,
        wide_action,
    },
};
use pentimento_frontend_core::{numbers::Range, render::mixed_groups};
use pentimento_ipc::{
    LightGain, LightMix, MixerState, RenderPageCommand, RenderPageState, UiToBevy,
};

#[derive(Clone, PartialEq)]
enum Source {
    Light(u32),
    Group(String),
}

pub(super) struct Mixer {
    samples: u32,
    /// Whose color is shown.
    open: Option<Source>,
}

impl Default for Mixer {
    fn default() -> Self {
        Self {
            samples: 64,
            open: None,
        }
    }
}

fn ask(asks: &mut Asks, command: RenderPageCommand) {
    asks.send(UiToBevy::RenderPage(command));
}

pub(super) fn show(ui: &mut Ui, page: &RenderPageState, own: &mut Mixer, asks: &mut Asks) {
    if !page.view.traced {
        return;
    }
    Section::new("Light Mixer").show(ui, |ui| match &page.mixer {
        None => {
            let about = "Traces each light for itself. Then their balance changes without tracing.";
            hint(ui, about);
            samples(ui, own);
            if wide_action(ui, true, "Open the Light Mixer") {
                let samples = own.samples;
                ask(asks, RenderPageCommand::CaptureLights { samples });
            }
        }
        Some(mixer) if !mixer.ready => {
            hint(
                ui,
                format!("Tracing the lights: {:.0} %", mixer.captured * 100.0),
            );
            if wide_action(ui, true, "Cancel") {
                ask(asks, RenderPageCommand::CloseMixer);
            }
        }
        Some(mixer) => mixed(ui, mixer, own, asks),
    });
}

fn samples(ui: &mut Ui, own: &mut Mixer) {
    let range = Range::new(1.0, 1024.0, 1.0).power(3.0);
    let slider = Slider::new("Samples of the mixer", own.samples as f32, range)
        .hint("Paths through each pixel. More of them take longer and leave less noise.");
    if let Some(samples) = slider.show(ui) {
        own.samples = samples.round() as u32;
    }
}

fn mixed(ui: &mut Ui, mixer: &MixerState, own: &mut Mixer, asks: &mut Asks) {
    if mixer.moved {
        notice(
            ui,
            "The camera looks elsewhere. Go back, or trace the lights again.",
        );
    } else if mixer.outdated {
        notice(ui, "The scene changed since the lights were traced.");
    }
    // The line stays when all is traced, so that nothing below it moves.
    let share = (mixer.captured * 100.0).floor();
    hint(ui, format!("{share:.0} % of the light is traced"));
    let mut next = mixer.mix.clone();
    for (group, lights) in mixed_groups(&mixer.lights) {
        if let Some(name) = group {
            let source = Source::Group(name.to_owned());
            let gain = mixer.mix.of_group(name);
            if let Some(gain) = channel(ui, name, source, gain, own) {
                next.set_group(name, gain);
            }
        }
        for light in lights {
            let gain = mixer.mix.of_light(light.id);
            if let Some(gain) = channel(ui, &light.name, Source::Light(light.id), gain, own) {
                next.set_light(light.id, gain);
            }
        }
    }
    title(ui, "Everything else");
    let strength = |ui: &mut Ui, label: &str, value: &mut f32, about: &str| {
        let slider = Slider::new(label, *value, strength())
            .unit("\u{d7}")
            .hint(about);
        *value = slider.show(ui).unwrap_or(*value);
    };
    let about = "The light of the sky or the image around the scene";
    strength(ui, "Surroundings strength", &mut next.surroundings, about);
    let about = "Materials that glow. They keep their own strength when the mix is applied.";
    strength(ui, "Glowing materials", &mut next.glow, about);
    let range = Range::new(-6.0, 6.0, 0.05);
    let slider = Slider::new("Exposure of the mix", next.exposure, range)
        .unit("EV")
        .hint("Brighter by this many stops");
    next.exposure = slider.show(ui).unwrap_or(next.exposure);
    if next != mixer.mix {
        ask(asks, RenderPageCommand::SetMix(next));
    }
    if strong_action(ui, mixer.mix != LightMix::default(), "Apply to the lights") {
        ask(asks, RenderPageCommand::ApplyMix);
    }
    if wide_action(ui, mixer.mix != LightMix::default(), "Reset the mix") {
        ask(asks, RenderPageCommand::SetMix(LightMix::default()));
    }
    samples(ui, own);
    if wide_action(ui, true, "Trace the lights again") {
        let samples = own.samples;
        ask(asks, RenderPageCommand::CaptureLights { samples });
    }
    if wide_action(ui, true, "Close without applying") {
        ask(asks, RenderPageCommand::CloseMixer);
    }
}

fn strength() -> Range {
    Range::new(0.0, LightMix::STRONGEST, 0.01).power(4.0)
}

/// One light or group: whether it is on, its strength and, once it is chosen, its color.
fn channel(
    ui: &mut Ui,
    name: &str,
    source: Source,
    gain: LightGain,
    own: &mut Mixer,
) -> Option<LightGain> {
    let mut next = gain;
    let id = match &source {
        Source::Light(id) => egui::Id::new(("mixed light", id)),
        Source::Group(name) => egui::Id::new(("mixed group", name)),
    };
    let open = own.open.as_ref() == Some(&source);
    ui.push_id(id, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            if open {
                let row = egui::vec2(ui.available_width(), ROW);
                let row = egui::Rect::from_min_size(ui.cursor().min, row);
                ui.painter().rect_filled(row, ROUND, ACTIVE);
            }
            let (mark, does) = match gain.enabled {
                true => (Mark::Eye, "Mute"),
                false => (Mark::ClosedEye, "Unmute"),
            };
            let label = format!("{does} {name}");
            let button = IconButton::new(mark, &label).on(gain.enabled).quiet();
            if button.clicked(ui) {
                next.enabled = !gain.enabled;
            }
            let width = ui.available_width();
            if list_name(ui, name, open, width, "Click for its color in the mix.").clicked() {
                own.open = (!open).then(|| source.clone());
            }
        });
        let label = format!("Strength of {name}");
        let slider = Slider::new(&label, gain.strength, strength()).unit("\u{d7}");
        next.strength = slider.show(ui).unwrap_or(next.strength);
        if open {
            if let Some(tint) = Swatch::new("Tint", gain.tint).show(ui) {
                next.tint = tint;
            }
            let about = "On top of the color that the light has. 6500 kelvin changes little.";
            if let Some(on) = check(ui, "Tint by temperature", gain.temperature.is_some(), about) {
                next.temperature = on.then_some(6500.0);
            }
            if let (Some(value), Some(next)) = (gain.temperature, &mut next.temperature) {
                let range = Range::new(1000.0, 20000.0, 50.0).power(2.0);
                let slider = Slider::new("Temperature of the tint", value, range).unit("K");
                *next = slider.show(ui).unwrap_or(*next);
            }
        }
    });
    (next != gain).then_some(next)
}
