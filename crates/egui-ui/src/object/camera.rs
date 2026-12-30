//! Exposure, colors and lens of the view, and what a picture of it needs.
use crate::{
    asks::Asks,
    egui::{self, Ui},
    file_dialog,
    state::{EguiUiRuntime, EguiUiSnapshot},
    theme::ROW,
    widgets::{Alternative, Dropdown, Entry, Section, Slider, Tip, check, choice, wide_action},
};
use pentimento_frontend_core::{
    files::FileOperation,
    look::{BOUNCE_HINT, SHADE_QUALITIES, TONES, bounce_notice, field_of_view, focal_length},
    numbers::Range,
};
use pentimento_ipc::{BounceChange, LookCommand, LookState, Renderer, UiToBevy};

pub(super) fn show(ui: &mut Ui, look: &LookState, asks: &mut Asks) {
    Section::new("Camera").show(ui, |ui| {
        let now = &look.view;
        let mut next = now.clone();
        let set = |ui: &mut Ui, value: &mut f32, slider: Slider| {
            *value = slider.show(ui).unwrap_or(*value);
        };
        let slider = Slider::new("Exposure value", now.exposure, Range::new(-2.0, 20.0, 0.1))
            .unit("EV")
            .hint("A higher value makes a darker picture. Daylight needs about 13, a lit room about 6.");
        set(ui, &mut next.exposure, slider);
        let tones = TONES.map(|(tone, label)| Entry::new(tone, label));
        if let Some(tone) = Dropdown::new("Colors").show(ui, Some(now.tone), &tones) {
            next.tone = tone;
        }
        let about = format!(
            "Longer lenses show less and flatten the depth. The view is {:.0}\u{b0} high.",
            now.field_of_view
        );
        let range = Range::new(8.0, 270.0, 1.0).power(2.0);
        let slider = Slider::new("Focal length", focal_length(now.field_of_view), range)
            .unit("mm")
            .hint(&about);
        if let Some(length) = slider.show(ui) {
            next.field_of_view = field_of_view(length);
        }
        let slider = Slider::new("Bloom", now.bloom, Range::new(0.0, 1.0, 0.01))
            .hint("Glow around bright places");
        set(ui, &mut next.bloom, slider);
        let about = "Blurs what is nearer or farther than the focus";
        if let Some(on) = check(ui, "Depth of field", now.depth_of_field, about) {
            next.depth_of_field = on;
        }
        if now.depth_of_field {
            let range = Range::new(0.1, 32.0, 0.1).power(3.0);
            let slider =
                Slider::new("Aperture f/", now.aperture, range).hint("A lower number blurs more.");
            set(ui, &mut next.aperture, slider);
            ui.horizontal(|ui| {
                let picking = look.picking_focus;
                let label = if picking {
                    "Click in the scene…"
                } else {
                    "Pick focus"
                };
                let width = (ui.available_width() - 5.0) / 2.0;
                let half = egui::vec2(width, ROW);
                let pick = egui::Button::new(label).selected(picking).min_size(half);
                if ui.add(pick).clicked() {
                    asks.look(LookCommand::PickFocus { active: !picking });
                }
                let automatic = egui::Button::new("Automatic").min_size(half);
                let automatic = ui.add_enabled(now.focus.is_some(), automatic);
                Tip::new("Automatic focus")
                    .hint("Keeps what the camera turns around in focus.")
                    .on(&automatic);
                if automatic.clicked() {
                    next.focus = None;
                }
            });
            if let (Some(focus), Some(next)) = (now.focus, &mut next.focus) {
                let range = Range::new(0.01, 200.0, 0.01).power(3.0);
                let slider = Slider::new("Focus distance", focus, range).unit("m");
                set(ui, next, slider);
            }
        }
        if next != *now {
            asks.look(LookCommand::SetView(next));
        }
        corners(ui, look, asks);
        bounce(ui,look,asks);
    });
}

fn bounce(ui: &mut Ui, look: &LookState, asks: &mut Asks) {
    let setting = look.bounce;
    if let Some(enabled) = check(ui, "Bounced light", setting.enabled, BOUNCE_HINT) {
        asks.look(LookCommand::AdjustBounce(BounceChange::Enabled(enabled)));
    }
    if look.bounce.enabled {
        let resolution: fn(u32) -> BounceChange = BounceChange::Resolution;
        for (label, value, min, max, change) in [
            ("Grid resolution", setting.resolution, 4., 40., resolution),
            ("Rays per probe", setting.rays, 8., 256., BounceChange::Rays),
        ] {
            if let Some(v) = Slider::new(label, value as f32, Range::new(min, max, 1.)).show(ui) {
                asks.look(LookCommand::AdjustBounce(change(v.round() as u32)));
            }
        }
        if let Some(v) = Slider::new(
            "Bounce strength",
            setting.strength,
            Range::new(0., 4., 0.01),
        )
        .show(ui)
        {
            asks.look(LookCommand::AdjustBounce(BounceChange::Strength(v)));
        }
        if let Some(text) = bounce_notice(look.bounce_status) {
            ui.label(text);
        }
    }
}

fn corners(ui: &mut Ui, look: &LookState, asks: &mut Asks) {
    let now = &look.ambient_occlusion;
    let mut next = now.clone();
    let about = "Darkens creases and places where things touch";
    if let Some(on) = check(ui, "Shade corners", now.enabled, about) {
        next.enabled = on;
    }
    if now.enabled {
        let levels = (0..).zip(SHADE_QUALITIES);
        let qualities: Vec<_> = levels.map(|(i, label)| Entry::new(i, label)).collect();
        let chosen = Dropdown::new("Quality").show(ui, Some(now.quality_level), &qualities);
        next.quality_level = chosen.unwrap_or(next.quality_level);
        let range = Range::new(0.0625, 4.0, 0.01).power(2.0);
        let slider = Slider::new("Thickness", now.constant_object_thickness, range)
            .unit("m")
            .hint("How thick objects are taken to be");
        if let Some(thickness) = slider.show(ui) {
            next.constant_object_thickness = thickness;
        }
    }
    if next != *now {
        asks.send(UiToBevy::UpdateAmbientOcclusion(next));
    }
}

pub(super) fn present(
    ui: &mut Ui,
    state: &EguiUiSnapshot,
    look: &LookState,
    runtime: &mut EguiUiRuntime,
    asks: &mut Asks,
) {
    Section::new("Present").closed().show(ui, |ui| {
        let table = look.turntable.unwrap_or(runtime.object.turntable);
        let mut next = table;
        let about = "Turns slowly to show all sides. Nothing in the project changes.";
        let on = look.turntable.is_some();
        if let Some(on) = check(ui, "Turntable", on, about) {
            asks.look(LookCommand::SetTurntable(on.then_some(table)));
        }
        let what = [
            Alternative::new(false, "Camera"),
            Alternative::new(true, "Lights"),
        ];
        if let Some(lights) = choice(ui, "What turns", Some(table.lights), &what) {
            next.lights = lights;
        }
        let range = Range::new(2.0, 120.0, 1.0).power(2.0);
        let slider = Slider::new("One turn takes", table.seconds, range).unit("s");
        next.seconds = slider.show(ui).unwrap_or(next.seconds);
        if next != table {
            runtime.object.turntable = next;
            if on {
                asks.look(LookCommand::SetTurntable(Some(next)));
            }
        }
        let mut output = look.render;
        let methods = [
            Alternative::new(Renderer::Viewport, "Viewport"),
            Alternative::new(Renderer::PathTracer, "Path tracer"),
        ];
        if let Some(renderer) = choice(ui, "Renderer", Some(output.renderer), &methods) {
            output.renderer = renderer;
        }
        if output.renderer == Renderer::PathTracer {
            for (label, value, min, max, power) in [
                ("Samples", &mut output.samples, 1., 1024., 3.),
                ("Bounces", &mut output.bounces, 0., 32., 1.),
                ("Seed", &mut output.seed, 0., 65535., 1.),
            ] {
                let range = Range::new(min, max, 1.).power(power);
                if let Some(next) = Slider::new(label, *value as f32, range).show(ui) {
                    *value = next.round() as u32;
                }
            }
            let about = "Averages light on the same surface once all paths are traced.";
            if let Some(on) = check(ui, "Noise reduction", output.denoise, about) {
                output.denoise = on;
            }
        }
        if output != look.render {
            asks.look(LookCommand::SetRender(output));
        }
        let ready = state.project.available && !state.project.active;
        let label = if look.busy {
            "Making the picture…"
        } else {
            "Save picture…"
        };
        if wide_action(ui, ready && !look.busy, label) {
            file_dialog::ask(FileOperation::Render, state, runtime);
        }
    });
}
