//! The Render page: traced light in the view, and what makes the look of the scene.
use crate::{
    app::{spring, tool_strip},
    asks::Asks,
    egui::{self, Key, Modifiers, Ui},
    file_dialog,
    object::{camera, lights, material, medium, surroundings},
    state::{EguiUiRuntime, EguiUiSnapshot},
    theme::ACCENT,
    toolbar,
    widgets::{
        Alternative, Dropdown, Entry, Section, Slider, check, choice, hint, history, notice,
        toggle_action, wide_action,
    },
};
use pentimento_frontend_core::{
    files::FileOperation,
    numbers::Range,
    render::{COARSENESS, RENDER_TOOLS, SAMPLES, progress},
};
use pentimento_ipc::{
    EditMode, LookCommand, LookState, RenderPageCommand, RenderPageState, Renderer, TraceDevice,
    TracedView, UiToBevy,
};

/// F12 opens and leaves the page. V changes between traced light and the modeling view.
pub(crate) fn keys(
    ctx: &egui::Context,
    state: &EguiUiSnapshot,
    runtime: &EguiUiRuntime,
    asks: &mut Asks,
) {
    if runtime.modal_open() || ctx.egui_wants_keyboard_input() {
        return;
    }
    let pressed = |key| ctx.input_mut(|i| i.consume_key(Modifiers::NONE, key));
    let open = state.edit_mode == EditMode::Render;
    if pressed(Key::F12) {
        let mode = if open {
            EditMode::None
        } else {
            EditMode::Render
        };
        asks.send(UiToBevy::SetEditMode { mode });
    }
    if open
        && let Some(page) = &state.render_page
        && pressed(Key::V)
    {
        let traced = !page.view.traced;
        set(
            asks,
            TracedView {
                traced,
                ..page.view
            },
        );
    }
}

fn set(asks: &mut Asks, view: TracedView) {
    asks.send(UiToBevy::RenderPage(RenderPageCommand::SetView(view)));
}

pub(crate) fn strip(ui: &mut Ui, page: &RenderPageState, asks: &mut Asks) {
    if let Some(tool) = tool_strip(ui, page.tool, true, &RENDER_TOOLS) {
        asks.send(UiToBevy::RenderPage(RenderPageCommand::SetTool(tool)));
    }
}

pub(crate) fn options(
    ui: &mut Ui,
    state: &EguiUiSnapshot,
    page: &RenderPageState,
    asks: &mut Asks,
) {
    let now = page.view;
    let mut next = now;
    let views = [
        Alternative::new(true, "Traced").hint("Light as it is in pictures. V changes the view."),
        Alternative::new(false, "Modeling").hint("The fast view of the other pages"),
    ];
    if let Some(traced) = choice(ui, "View", Some(now.traced), &views) {
        next.traced = traced;
    }
    if now.traced {
        if toggle_action(ui, now.paused, "Pause") {
            next.paused = !now.paused;
        }
        if ui.button("Restart").clicked() {
            asks.send(UiToBevy::RenderPage(RenderPageCommand::Restart));
        }
        let devices: Vec<_> = page
            .devices
            .iter()
            .map(|device| match device {
                TraceDevice::Cpu => Entry::new(*device, "Processor"),
                TraceDevice::Gpu => Entry::new(*device, "Graphics card"),
            })
            .collect();
        if devices.len() > 1 {
            let device = Dropdown::new("Device").show(ui, Some(now.device), &devices);
            next.device = device.unwrap_or(next.device);
        }
        let samples: Vec<_> = SAMPLES
            .map(|count| Entry::new(count, format!("{count} samples")))
            .to_vec();
        let custom = format!("{} samples", now.samples);
        let count = Dropdown::new("Samples of the view")
            .placeholder(&custom)
            .hint("Paths through each pixel until the picture rests")
            .show(ui, Some(now.samples), &samples);
        next.samples = count.unwrap_or(next.samples);
        let sizes = COARSENESS.map(|(size, label)| Entry::new(size, label));
        let size = Dropdown::new("Resolution of the view")
            .placeholder("Coarse")
            .hint("Fewer pixels clear up sooner.")
            .show(ui, Some(now.coarseness), &sizes);
        next.coarseness = size.unwrap_or(next.coarseness);
        if now.region.is_some() && ui.button("Trace everything").clicked() {
            next.region = None;
        }
    }
    if next != now {
        set(asks, next);
    }
    spring(ui, "end", |ui| {
        hint(ui, progress(&page.progress, now.samples));
        let [undo, redo] = toolbar::history(state);
        if let Some(step) = history(ui, undo, redo) {
            toolbar::step(state, step, asks);
        }
    });
}

pub(crate) fn dock(
    ui: &mut Ui,
    state: &EguiUiSnapshot,
    runtime: &mut EguiUiRuntime,
    asks: &mut Asks,
) {
    let page = state.render_page.as_ref();
    if let Some(message) = page.and_then(|page| page.progress.message.as_deref()) {
        Section::new("Traced view").show(ui, |ui| notice(ui, message));
    }
    let Some(look) = &state.look else {
        Section::new("Picture").show(ui, |ui| hint(ui, "Waiting for the renderer."));
        return;
    };
    picture(ui, state, look, runtime, asks);
    lights::show(ui, state, look, runtime, asks);
    surroundings::show(ui, state, look, runtime, asks);
    medium::show(ui, look, asks);
    camera::show(ui, look, asks);
    material::show(ui, state, look, &mut runtime.object, asks);
    camera::turntable(ui, look, runtime, asks);
}

/// How pictures are made. What decides about light also holds for the traced view.
fn picture(
    ui: &mut Ui,
    state: &EguiUiSnapshot,
    look: &LookState,
    runtime: &mut EguiUiRuntime,
    asks: &mut Asks,
) {
    Section::new("Picture").show(ui, |ui| {
        let mut output = look.render;
        let methods = [
            Alternative::new(Renderer::PathTracer, "Path tracer"),
            Alternative::new(Renderer::Viewport, "Viewport"),
        ];
        if let Some(renderer) = choice(ui, "Renderer", Some(output.renderer), &methods) {
            output.renderer = renderer;
        }
        let number = |ui: &mut Ui, label: &str, value: &mut u32, range: Range, about: &str| {
            let slider = Slider::new(label, *value as f32, range).hint(about);
            if let Some(next) = slider.show(ui) {
                *value = next.round() as u32;
            }
        };
        if output.renderer == Renderer::PathTracer {
            let range = Range::new(1., 1024., 1.).power(3.);
            let about = "Paths through each pixel of a saved picture";
            number(ui, "Samples", &mut output.samples, range, about);
        }
        let about = "How often light goes on from surface to surface, also in the traced view";
        let range = Range::new(0., 32., 1.);
        number(ui, "Bounces", &mut output.bounces, range, about);
        let range = Range::new(0., 65535., 1.);
        let about = "Another seed gives other noise.";
        number(ui, "Seed", &mut output.seed, range, about);
        let about = "Averages light on the same surface, in pictures and in the traced view.";
        if let Some(on) = check(ui, "Noise reduction", output.denoise, about) {
            output.denoise = on;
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

/// The outline of the region that is traced, or of the one being drawn.
pub(crate) fn region(ctx: &egui::Context, scene: egui::Rect, page: &RenderPageState) {
    let drawn = page
        .dragged
        .or(page.view.region.filter(|_| page.view.traced));
    let Some([left, top, right, bottom]) = drawn else {
        return;
    };
    let window = ctx.viewport_rect();
    let at = |x, y| window.lerp_inside(egui::vec2(x, y));
    let outline = egui::Rect::from_min_max(at(left, top), at(right, bottom));
    let painter = ctx.layer_painter(egui::LayerId::background());
    let stroke = egui::Stroke::new(1.0, ACCENT);
    painter
        .with_clip_rect(scene)
        .rect_stroke(outline, 0.0, stroke, egui::StrokeKind::Outside);
}
