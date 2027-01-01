//! The Render page: traced light in the view, and what makes the look of the scene.
use crate::{
    app::{spring, tool_strip},
    asks::Asks,
    egui::{self, Key, Modifiers, Ui},
    file_dialog,
    object::{camera, lights, material, medium, surroundings},
    state::{EguiUiRuntime, EguiUiSnapshot},
    theme::{ACCENT, TEXT},
    toolbar,
    widgets::{
        Alternative, Dropdown, Entry, Section, Slider, check, choice, hint, history, notice,
        toggle_action, wide_action,
    },
};
use pentimento_frontend_core::{
    files::FileOperation,
    numbers::Range,
    render::{COARSENESS, PASSES, PICTURE_SIZES, RENDER_TOOLS, SAMPLES, picture_edges, progress},
};
use pentimento_ipc::{
    EditMode, LookCommand, LookState, RenderPageCommand, RenderPageState, Renderer, TraceDevice,
    TracedView, UiToBevy,
};

mod cameras;
mod mixer;
mod queue;
mod snapshots;

/// What was chosen on this page without changing the scene.
#[derive(Default)]
pub(crate) struct Page {
    /// Show which part of the view a saved picture has.
    frame: bool,
    cameras: cameras::Cameras,
    mixer: mixer::Mixer,
    snapshots: snapshots::Snapshots,
}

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
        if page.mixer.is_none() {
            let passes = PASSES.map(|(pass, label)| Entry::new(pass, label));
            let pass = Dropdown::new("Shown part")
                .hint("One part of the picture for itself, without tracing anew")
                .show(ui, Some(now.pass), &passes);
            next.pass = pass.unwrap_or(next.pass);
        }
        if now.region.is_some() && ui.button("Trace everything").clicked() {
            next.region = None;
        }
    }
    if next != now {
        set(asks, next);
    }
    spring(ui, "end", |ui| {
        // The mixer shows a view with samples of its own.
        let ready = page.mixer.as_ref().is_some_and(|mixer| mixer.ready);
        let samples = if ready {
            page.progress.samples
        } else {
            now.samples
        };
        hint(ui, progress(&page.progress, samples));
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
    if let Some(page) = page {
        mixer::show(ui, page, &mut runtime.render.mixer, asks);
        snapshots::show(ui, page, &mut runtime.render.snapshots, asks);
    }
    picture(ui, state, look, runtime, asks);
    queue::show(ui, state, runtime, asks);
    cameras::show(ui, look, &mut runtime.render.cameras, asks);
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
        let size = [output.width, output.height];
        let sizes = PICTURE_SIZES.map(|(size, label)| Entry::new(size, label));
        let custom = format!("{} \u{d7} {}", size[0], size[1]);
        let preset = Dropdown::new("Size of the picture").placeholder(&custom);
        if let Some(size) = preset.show(ui, Some(size), &sizes) {
            [output.width, output.height] = size;
        }
        let range = Range::new(16., 8192., 1.).power(2.);
        number(ui, "Picture width", &mut output.width, range, "Pixels");
        number(ui, "Picture height", &mut output.height, range, "Pixels");
        let about = "Leaves out the background and the ground";
        if let Some(on) = check(ui, "Transparent background", output.transparent, about) {
            output.transparent = on;
        }
        let about = "Darkens what a saved picture does not have";
        if let Some(on) = check(ui, "Show the frame", runtime.render.frame, about) {
            runtime.render.frame = on;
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

/// What lies over the scene: the frame of the picture, the traced region and the divider
/// of a comparison.
pub(crate) fn overlay(
    ctx: &egui::Context,
    scene: egui::Rect,
    state: &EguiUiSnapshot,
    page: &RenderPageState,
    runtime: &EguiUiRuntime,
    asks: &mut Asks,
) {
    if let Some(look) = &state.look
        && runtime.render.frame
    {
        frame(ctx, scene, [look.render.width, look.render.height]);
    }
    region(ctx, scene, page);
    if page.view.traced
        && let Some(comparison) = page.comparison
    {
        snapshots::divider(ctx, scene, comparison, asks);
    }
}

fn frame(ctx: &egui::Context, scene: egui::Rect, picture: [u32; 2]) {
    let window = ctx.viewport_rect();
    let [left, right] = picture_edges(window.size().into(), picture);
    let (left, right) = (window.left() + left, window.left() + right);
    let painter = ctx.layer_painter(egui::LayerId::background());
    let painter = painter.with_clip_rect(scene);
    let beside = |from: f32, to: f32| {
        egui::Rect::from_x_y_ranges(from.min(to)..=to.max(from), window.y_range())
    };
    if left > scene.left() {
        let dark = egui::Color32::from_black_alpha(150);
        painter.rect_filled(beside(scene.left(), left), 0.0, dark);
        painter.rect_filled(beside(right, scene.right()), 0.0, dark);
    }
    let stroke = egui::Stroke::new(1.0, TEXT);
    painter.vline(left, window.y_range(), stroke);
    painter.vline(right, window.y_range(), stroke);
}

/// The outline of the region that is traced, or of the one being drawn.
fn region(ctx: &egui::Context, scene: egui::Rect, page: &RenderPageState) {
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
