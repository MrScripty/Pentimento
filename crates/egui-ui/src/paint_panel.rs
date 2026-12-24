use crate::{
    brush_panel,
    controls::{
        button, check, choose, mirror, paint, percent, pick, tool_button, toolbar_percent,
        toolbar_value,
    },
    egui, layers_panel, paint_color, paint_operations,
    state::{EguiUiRuntime, EguiUiSnapshot},
};
use pentimento_frontend_core::NativePaintState;
use pentimento_ipc::{
    AddPaintCanvasRequest, ColorSampleSource, PaintCommand, PaintFillArea, PaintTarget, PaintTool,
    UiToBevy, UvLayerBlendMode, UvLayerCommand,
};

/// Every paint tool, always in reach on the left.
pub(crate) fn strip(ui: &mut egui::Ui, snapshot: &EguiUiSnapshot, commands: &mut Vec<UiToBevy>) {
    let Some(state) = &snapshot.paint else { return };
    ui.add_enabled_ui(!state.target.active, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(2.0, 2.0);
            for tool in PaintTool::STRIP {
                let info = tool.info();
                let selected = state.settings.tools.tool == tool;
                let key = info.shortcut.as_deref();
                if tool_button(ui, selected, &info.label, &info.hint, key, &info.icon) {
                    paint(commands, PaintCommand::SelectTool { tool });
                }
            }
        });
    });
}

/// What the chosen tool offers, above the viewport.
pub(crate) fn toolbar(ui: &mut egui::Ui, snapshot: &EguiUiSnapshot, commands: &mut Vec<UiToBevy>) {
    let Some(state) = &snapshot.paint else { return };
    let target = &state.target;
    let layers = target.uv_layers.as_ref();
    let preview = layers.is_some_and(|s| s.projection_preview);
    let free = !target.active;
    ui.horizontal_wrapped(|ui| {
        for (mode, label, open) in [
            (
                PaintTarget::DirectUv,
                "3D surface",
                target.direct_available && !preview,
            ),
            (PaintTarget::Canvas, "Canvas", true),
        ] {
            let choice = egui::Button::selectable(target.mode == mode, label);
            if ui.add_enabled(free && open, choice).clicked() {
                paint(commands, PaintCommand::SetTarget { target: mode });
            }
        }
        ui.separator();
        if button(ui, free && state.can_undo, "Undo") {
            paint(commands, PaintCommand::Undo);
        }
        if button(ui, free && state.can_redo, "Redo") {
            paint(commands, PaintCommand::Redo);
        }
        if button(ui, target.active, "Cancel stroke") {
            paint(commands, PaintCommand::CancelStroke);
        }
        ui.separator();
        // The rest of the row, without a nested area that would not wrap.
        if target.active {
            ui.disable();
        }
        options(ui, snapshot, state, commands);
    });
}

fn options(
    ui: &mut egui::Ui,
    snapshot: &EguiUiSnapshot,
    state: &NativePaintState,
    commands: &mut Vec<UiToBevy>,
) {
    let settings = &state.settings;
    let tools = &settings.tools;
    let tool = tools.tool;
    let flat = !state.on_object();
    if tool.is_brush() {
        let label = if flat { "Size (px)" } else { "Size (cm)" };
        if let Some(size) = toolbar_value(ui, settings.size, 1.0..=512.0, label) {
            paint(commands, PaintCommand::SetBrushSize { size });
        }
    }
    if tool != PaintTool::Picker {
        let label = if matches!(
            tool,
            PaintTool::Brush | PaintTool::Eraser | PaintTool::Fill | PaintTool::Gradient
        ) {
            "Opacity"
        } else {
            "Strength"
        };
        if let Some(opacity) = toolbar_percent(ui, settings.opacity, label) {
            paint(commands, PaintCommand::SetBrushOpacity { opacity });
        }
    }
    if tool.is_brush() {
        let dynamics = settings.dynamics;
        if let Some(flow) = toolbar_percent(ui, dynamics.flow, "Flow") {
            brush_panel::set_dynamics(commands, pentimento_ipc::PaintDynamics { flow, ..dynamics });
        }
    }
    let mut fill = tools.fill;
    match tool {
        PaintTool::Fill => {
            let areas = PaintFillArea::ALL
                .into_iter()
                .filter(|a| !flat || a.on_canvas())
                .map(|a| (a, a.label()));
            if let Some(area) = choose(ui, "Fill", fill.area, areas) {
                fill.area = area;
            }
            if tools.fill.area == PaintFillArea::Similar {
                if let Some(tolerance) = toolbar_percent(ui, fill.tolerance, "Tolerance") {
                    fill.tolerance = tolerance;
                }
                ui.checkbox(&mut fill.sample_all, "Judge all layers");
            }
        }
        PaintTool::Gradient => {
            if let Some(radial) = pick(ui, fill.radial, [(false, "Straight"), (true, "Round")]) {
                fill.radial = radial;
            }
            ui.checkbox(&mut fill.fade, "Fade out");
        }
        PaintTool::Picker => {
            let sources = [
                (ColorSampleSource::VisibleLayers, "All layers"),
                (ColorSampleSource::ActiveLayer, "Active layer"),
            ];
            if let Some(source) = pick(ui, snapshot.color_sampling.source, sources) {
                paint(commands, PaintCommand::SetColorSampleSource { source });
            }
        }
        PaintTool::Clone if !tools.clone_source => {
            ui.label("Ctrl-click where to copy from.");
        }
        _ => {}
    }
    if fill != tools.fill {
        paint(commands, PaintCommand::SetFill { fill });
    }
    if tool.uses_color() {
        let modes = UvLayerBlendMode::ALL.map(|mode| (mode, mode.label()));
        if let Some(mode) = choose(ui, "Mix", tools.blend, modes) {
            paint(commands, PaintCommand::SetBrushBlend { mode });
        }
    }
    if tool.is_brush() {
        if let Some(amount) = toolbar_percent(ui, tools.stabilizer, "Steady") {
            paint(commands, PaintCommand::SetStabilizer { amount });
        }
        if let Some(axes) = mirror(ui, tools.symmetry, flat) {
            paint(commands, PaintCommand::SetSymmetry { axes });
        }
    }
}

pub(crate) fn show(
    ui: &mut egui::Ui,
    snapshot: &EguiUiSnapshot,
    runtime: &mut EguiUiRuntime,
    commands: &mut Vec<UiToBevy>,
) {
    let Some(state) = &snapshot.paint else {
        ui.label("Waiting for paint settings…");
        return;
    };
    let free = !state.target.active;
    let section = |title: &str, open: bool| {
        egui::CollapsingHeader::new(egui::RichText::new(title).strong())
            .id_salt(title)
            .default_open(open)
    };
    section("Color", true).show_unindented(ui, |ui| {
        ui.add_enabled_ui(free, |ui| color(ui, state, runtime, free, commands));
    });
    section("Layers", true).show_unindented(ui, |ui| {
        layers_panel::show(ui, snapshot, runtime, commands);
    });
    section("Brushes", true).show_unindented(ui, |ui| {
        brush_panel::shelf(ui, snapshot, runtime, false, commands);
    });
    section("Brush settings", false).show_unindented(ui, |ui| {
        ui.add_enabled_ui(free, |ui| brush_panel::settings(ui, state, commands));
    });
    if state.on_object() {
        section("Material", false).show_unindented(ui, |ui| {
            ui.add_enabled_ui(free, |ui| material(ui, state, commands));
        });
    } else {
        section("Canvas", true).show_unindented(ui, |ui| {
            canvas(ui, snapshot, state, commands);
        });
    }
    section("Whole layer", false).show_unindented(ui, |ui| {
        ui.add_enabled_ui(free, |ui| {
            paint_operations::show(ui, state, runtime, commands);
        });
    });
    if let Some(notice) = &state.target.notice {
        ui.label(notice);
    }
    ui.separator();
    ui.small("[ and ]: size · Shift-click: straight line · Alt-click: pick color · X: swap colors · Escape: cancel the stroke");
    ui.small("Middle-drag: orbit · Shift+middle: pan · Scroll: zoom");
}

fn color(
    ui: &mut egui::Ui,
    state: &NativePaintState,
    runtime: &mut EguiUiRuntime,
    enabled: bool,
    commands: &mut Vec<UiToBevy>,
) {
    let settings = &state.settings;
    if state.paints_mask() {
        // The renderer reads a color on a mask as its brightness.
        let [r, g, b, _] = settings.color;
        let shade = r * 0.2126 + g * 0.7152 + b * 0.0722;
        if let Some(v) = percent(ui, shade, 0.0..=100.0, "Shows the layer") {
            let color = [v, v, v, 1.0];
            paint(commands, PaintCommand::SetBrushColor { color });
        }
        ui.small(
            "You are painting the mask of the active layer. Click its mask again to paint color.",
        );
        return;
    }
    paint_color::edit(ui, settings, runtime, enabled, commands);
    ui.horizontal(|ui| {
        ui.label("Second color");
        let [r, g, b, _] = settings.tools.secondary;
        let mut rgb = [r, g, b];
        if ui.color_edit_button_rgb(&mut rgb).changed() {
            let color = [rgb[0], rgb[1], rgb[2], 1.0];
            paint(commands, PaintCommand::SetSecondaryColor { color });
        }
        if ui.button("Swap colors").clicked() {
            paint(commands, PaintCommand::SwapColors);
        }
    });
}

fn material(ui: &mut egui::Ui, state: &NativePaintState, commands: &mut Vec<UiToBevy>) {
    let old = state.settings.tools.material;
    let mut new = old;
    ui.checkbox(&mut new.color, "Paint color");
    for (value, start, on, label) in [
        (&mut new.roughness, 0.5, "Paint roughness", "Roughness"),
        (&mut new.metallic, 1.0, "Paint metal", "Metal"),
    ] {
        if let Some(on) = check(ui, value.is_some(), on) {
            *value = on.then_some(start);
        }
        if let Some(edited) = value.and_then(|v| percent(ui, v, 0.0..=100.0, label)) {
            *value = Some(edited);
        }
    }
    if new != old {
        paint(commands, PaintCommand::SetMaterial { material: new });
    }
}

/// Getting the canvas onto the objects behind it.
fn canvas(
    ui: &mut egui::Ui,
    snapshot: &EguiUiSnapshot,
    state: &NativePaintState,
    commands: &mut Vec<UiToBevy>,
) {
    let free = !state.target.active;
    let object = state.target.uv_layers.as_ref();
    let conflicted = object.is_some_and(|s| s.conflicted);
    let preview = object.is_some_and(|s| s.projection_preview);
    if button(ui, free && !conflicted, "Project onto objects") {
        paint(commands, PaintCommand::ProjectToScene);
    }
    if preview && ui.button("Discard preview").clicked() {
        paint(commands, PaintCommand::CancelUvProjection);
    }
    if let Some(object) = object.filter(|o| o.can_undo && !o.projection_preview) {
        let receiver = object
            .receivers
            .iter()
            .find(|r| Some(r.mesh_id) == object.receiver);
        let name = receiver.map_or("the object", |r| r.name.as_str());
        let label = format!("Undo last change on {name}");
        if button(ui, free && !object.active, &label) {
            let command = UvLayerCommand::Undo;
            paint(commands, PaintCommand::UvLayers { command });
        }
    }
    ui.add_enabled_ui(free && !conflicted, |ui| {
        if let Some(enabled) = check(ui, snapshot.live_projection, "Project while painting") {
            paint(commands, PaintCommand::SetLiveProjection { enabled });
        }
    });
    if let Some(visible) = check(ui, state.source_visible, "Show canvas") {
        paint(commands, PaintCommand::SetSourceVisible { visible });
    }
    if button(ui, free, "New canvas in this view") {
        commands.push(UiToBevy::AddPaintCanvas(AddPaintCanvasRequest {
            width: None,
            height: None,
        }));
    }
    ui.small("Projected paint lands on the active layer of each object the canvas covers. While painting, only the selected object shows it.");
}
