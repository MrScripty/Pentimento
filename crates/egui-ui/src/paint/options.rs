//! What the chosen paint tool offers, in reach along the top.
use super::operations;
use crate::{
    app::spring,
    asks::Asks,
    egui::{self, Ui},
    icons,
    state::{EguiUiRuntime, EguiUiSnapshot},
    theme::TEXT,
    toolbar,
    widgets::{Alternative, Dropdown, Entry, Slider, check, choice, hint, history, mirror, title},
};
use pentimento_frontend_core::numbers::Range;
use pentimento_ipc::{
    ColorSampleSource, PaintCommand, PaintFillArea, PaintFillSettings, PaintTarget, PaintTool,
};

const NAME: f32 = 74.0;

/// The mark and, on wide windows, the name of the current tool.
pub(crate) fn current_tool(ui: &mut Ui, icon: &str, label: &str) {
    let (_, rect) = ui.allocate_space(egui::vec2(18.0, 18.0));
    icons::draw(ui.painter(), rect, icon, egui::Stroke::new(1.3, TEXT));
    if !narrow(ui) {
        // Mostly the same width, so that the settings stay when another tool is chosen.
        let start = rect.right() + NAME;
        title(ui, label);
        ui.add_space((start - ui.cursor().left()).max(0.0));
    }
}
/// The width of a slider among the options: smaller where the window has less room.
pub(crate) fn wide(ui: &Ui) -> f32 {
    pentimento_frontend_core::workspace::option_width(ui.ctx().content_rect().width())
}
pub(crate) fn narrow(ui: &Ui) -> bool {
    pentimento_frontend_core::workspace::narrow(ui.ctx().content_rect().width())
}

pub(crate) fn show(
    ui: &mut Ui,
    state: &EguiUiSnapshot,
    runtime: &mut EguiUiRuntime,
    asks: &mut Asks,
) {
    let Some(paint) = &state.paint else { return };
    let locked = paint.target.active;
    ui.add_enabled_ui(!locked, |ui| {
        ui.horizontal(|ui| controls(ui, state, asks));
    });
    spring(ui, "end", |ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        ui.add_enabled_ui(!locked, |ui| {
            ui.horizontal(|ui| operations::menus(ui, state, paint, runtime, asks));
        });
        let [undo, redo] = toolbar::history(state).map(|can| can && !locked);
        if let Some(step) = history(ui, undo, redo) {
            toolbar::step(state, step, asks);
        }
    });
}

fn controls(ui: &mut Ui, state: &EguiUiSnapshot, asks: &mut Asks) {
    let Some(paint) = &state.paint else { return };
    let (brush, on_object) = (&paint.settings, paint.on_object());
    let tools = &brush.tools;
    let tool = tools.tool;
    let object = paint.target.uv_layers.as_ref();
    let preview = object.is_some_and(|o| o.projection_preview);
    let surface = Alternative::new(PaintTarget::DirectUv, "3D surface")
        .hint("The brush lies on the surface and follows its curves.")
        .enabled(paint.target.direct_available && !preview);
    let canvas = Alternative::new(PaintTarget::Canvas, "Canvas")
        .hint("Paint a flat canvas, then project it onto the objects behind it.");
    let current = Some(paint.target.mode);
    if let Some(target) = choice(ui, "Paint on", current, &[surface, canvas]) {
        asks.paint(PaintCommand::SetTarget { target });
    }
    if let Some(info) = state.catalog.paint_tools.iter().find(|t| t.tool == tool) {
        current_tool(ui, &info.icon, &info.label);
    }

    let percent = |ui: &mut Ui, label: &str, value: f32, least: f32, hint: &str| {
        let slider = Slider::new(label, value * 100.0, Range::new(least, 100.0, 1.0));
        let asked = slider.unit("%").hint(hint).width(wide(ui)).show(ui);
        asked.map(|v| v / 100.0)
    };
    let (strokes, lays) = (tool.is_brush(), tool.uses_color());
    if strokes {
        // Small brushes are set more finely.
        let step = if brush.size < 10.0 { 0.1 } else { 1.0 };
        let slider = Slider::new("Size", brush.size, Range::new(1.0, 512.0, step).power(2.5))
            .unit(if on_object { "cm" } else { "px" })
            .hint("Width of the brush. [ and ] change it too.");
        if let Some(size) = slider.width(wide(ui)).show(ui) {
            asks.paint(PaintCommand::SetBrushSize { size });
        }
    }
    if tool != PaintTool::Picker {
        let label = if strokes && !lays && tool != PaintTool::Eraser {
            "Strength"
        } else {
            "Opacity"
        };
        let hint = "Most the whole stroke covers. Keys 1 to 0 set it.";
        if let Some(opacity) = percent(ui, label, brush.opacity, 0.0, hint) {
            asks.paint(PaintCommand::SetBrushOpacity { opacity });
        }
    }
    if strokes {
        let hint = "Paint each dab lays. Low flow builds up slowly.";
        if let Some(flow) = percent(ui, "Flow", brush.dynamics.flow, 1.0, hint) {
            let mut dynamics = brush.dynamics;
            dynamics.flow = flow;
            asks.dynamics(dynamics);
        }
    }
    match tool {
        PaintTool::Fill => fill(ui, state, on_object, tools.fill, asks),
        PaintTool::Gradient => gradient(ui, tools.fill, asks),
        PaintTool::Picker => {
            let sources = [
                Alternative::new(ColorSampleSource::VisibleLayers, "All layers"),
                Alternative::new(ColorSampleSource::ActiveLayer, "Active layer"),
            ];
            let current = Some(state.color_sampling.source);
            if let Some(source) = choice(ui, "Pick from", current, &sources) {
                asks.paint(PaintCommand::SetColorSampleSource { source });
            }
        }
        _ => {}
    }
    if lays {
        let modes = &state.catalog.blend_modes;
        let modes: Vec<_> = modes
            .iter()
            .map(|m| Entry::new(m.mode, &*m.label))
            .collect();
        let blending = Dropdown::new("Brush blending")
            .width(wide(ui))
            .hint("How new paint mixes with what is there.");
        if let Some(mode) = blending.show(ui, Some(tools.blend), &modes) {
            asks.paint(PaintCommand::SetBrushBlend { mode });
        }
    }
    if strokes {
        let hint = "The brush trails the pointer, which smooths shaky lines.";
        if let Some(amount) = percent(ui, "Steady", tools.stabilizer, 0.0, hint) {
            asks.paint(PaintCommand::SetStabilizer { amount });
        }
        if let Some(axes) = mirror_line(ui, tools.symmetry, !on_object) {
            asks.paint(PaintCommand::SetSymmetry { axes });
        }
    }
    if tool == PaintTool::Clone && !tools.clone_source {
        hint(ui, "Ctrl-click where to copy from.");
    }
}

/// The mirror switches, with their name on wide windows.
pub(crate) fn mirror_line(ui: &mut Ui, axes: [bool; 3], flat: bool) -> Option<[bool; 3]> {
    if !narrow(ui) {
        hint(ui, "Mirror");
    }
    ui.scope(|ui| mirror(ui, axes, flat)).inner
}

fn fill(
    ui: &mut Ui,
    state: &EguiUiSnapshot,
    on_object: bool,
    old: PaintFillSettings,
    asks: &mut Asks,
) {
    let mut new = old;
    let areas = state.catalog.fill_areas.iter();
    let areas: Vec<_> = areas
        .filter(|a| on_object || a.on_canvas)
        .map(|a| Entry::new(a.area, &*a.label))
        .collect();
    let menu = Dropdown::new("Fill area").width(wide(ui));
    new.area = menu.show(ui, Some(old.area), &areas).unwrap_or(old.area);
    if old.area == PaintFillArea::Similar {
        let slider = Slider::new(
            "Tolerance",
            old.tolerance * 100.0,
            Range::new(0.0, 100.0, 1.0),
        );
        if let Some(tolerance) = slider.unit("%").width(wide(ui)).show(ui) {
            new.tolerance = tolerance / 100.0;
        }
        let all = check(ui, "Judge all layers", old.sample_all, "");
        new.sample_all = all.unwrap_or(old.sample_all);
    }
    if new != old {
        asks.paint(PaintCommand::SetFill { fill: new });
    }
}
fn gradient(ui: &mut Ui, old: PaintFillSettings, asks: &mut Asks) {
    let mut new = old;
    let shapes = [
        Alternative::new(false, "Straight"),
        Alternative::new(true, "Round"),
    ];
    let radial = choice(ui, "Gradient shape", Some(old.radial), &shapes);
    new.radial = radial.unwrap_or(old.radial);
    let about = "End in nothing instead of the second color.";
    new.fade = check(ui, "Fade out", old.fade, about).unwrap_or(old.fade);
    if new != old {
        asks.paint(PaintCommand::SetFill { fill: new });
    }
}
