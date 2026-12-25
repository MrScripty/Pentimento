//! The painting workspace: its options, its tools, and the dock with what they work on.
use crate::{
    app::{Tool, tool_strip},
    asks::Asks,
    brushes,
    egui::{self, Rect, Ui},
    graph::masks::MaskList,
    height,
    state::{EguiUiRuntime, EguiUiSnapshot},
    widgets::Section,
};
use pentimento_frontend_core::{NativePaintState, colors::RecentColors, layer_rows};
use pentimento_ipc::PaintCommand;

mod brush;
mod canvas;
mod color;
mod gallery;
mod layers;
mod live;
mod material;
mod operations;
mod options;

pub(crate) use options::{current_tool, mirror_line, narrow, show as options, wide};

/// What is open or being typed while painting.
#[derive(Default)]
pub(crate) struct Paint {
    /// The card for exporting images was asked for elsewhere.
    pub(crate) exporting: bool,
    recent: RecentColors,
    operations: operations::Operations,
    /// The gallery of materials is open.
    choosing: Option<gallery::Gallery>,
    layers: layers::Layers,
    masks: MaskList,
    /// The object and layer that the open masks belong to.
    masks_of: Option<(u32, u32)>,
}
impl Paint {
    /// Closes everything. Recently used colors stay.
    pub(crate) fn leave(&mut self) {
        let recent = std::mem::take(&mut self.recent);
        *self = Self {
            recent,
            ..Self::default()
        };
    }
}

/// A stroke or other work holds the layers.
fn held(paint: &NativePaintState) -> bool {
    let object = paint.target.uv_layers.as_ref();
    let busy = object.is_some_and(|o| o.active);
    let blocked = object.is_some_and(|o| o.conflicted || o.projection_preview);
    paint.target.active || busy || paint.on_object() && blocked
}

pub(crate) fn strip(ui: &mut Ui, state: &EguiUiSnapshot, asks: &mut Asks) {
    let Some(paint) = &state.paint else { return };
    let tools: Vec<_> = state
        .catalog
        .paint_tools
        .iter()
        .map(|t| Tool {
            tool: t.tool,
            label: &t.label,
            hint: &t.hint,
            key: t.shortcut.as_deref(),
            icon: &t.icon,
            group: t.group as u8,
        })
        .collect();
    let current = paint.settings.tools.tool;
    if let Some(tool) = tool_strip(ui, current, !paint.target.active, &tools) {
        asks.paint(PaintCommand::SelectTool { tool });
    }
}

pub(crate) fn dock(
    ui: &mut Ui,
    state: &EguiUiSnapshot,
    runtime: &mut EguiUiRuntime,
    asks: &mut Asks,
) {
    let Some(paint) = &state.paint else { return };
    let on_object = paint.on_object();
    let locked = paint.target.active;
    if paint.paints_mask() {
        Section::new("Mask").show(ui, |ui| color::shade(ui, paint, asks));
    } else {
        Section::new("Color").show(ui, |ui| {
            color::picker(ui, paint, &mut runtime.paint.recent, asks);
        });
    }
    Section::new("Brushes").show(ui, |ui| brushes::shelf(ui, state, runtime, false, asks));
    Section::new("Brush settings").closed().show(ui, |ui| {
        ui.add_enabled_ui(!locked, |ui| brush::settings(ui, state, paint, asks));
    });
    if on_object {
        Section::new("Material").closed().show(ui, |ui| {
            ui.add_enabled_ui(!locked, |ui| material::show(ui, paint, asks));
        });
    } else {
        Section::new("Projection").show(ui, |ui| canvas::show(ui, state, paint, asks));
    }
    let object = paint.target.uv_layers.as_ref().filter(|_| on_object);
    let name = paint.target.target_name.as_deref().filter(|_| on_object);
    Section::new("Layers")
        .note(name.unwrap_or_default())
        .show(ui, |ui| layers::show(ui, state, paint, runtime, asks));

    if let Some(mesh) = object.and_then(|o| o.receiver) {
        live_layer(ui, state, paint, runtime, mesh, asks);
    }
    if on_object {
        height::show(ui, state, &mut runtime.height, !held(paint), asks);
    }
}

/// What fills the active layer or decides where it shows.
fn live_layer(
    ui: &mut Ui,
    state: &EguiUiSnapshot,
    paint: &NativePaintState,
    runtime: &mut EguiUiRuntime,
    mesh: u32,
    asks: &mut Asks,
) {
    let row = layer_rows(state).into_iter().find(|row| row.active);
    let Some(row) = row else { return };
    let of = Some((mesh, row.id));
    if runtime.paint.masks_of != of {
        runtime.paint.masks_of = of;
        runtime.paint.masks = MaskList::default();
    }
    let title = if row.live.is_some_and(|l| l.filled) {
        "Layer material"
    } else {
        "Automatic masks"
    };
    // A layer that fills itself unfolds when it is chosen.
    let section = Section::new(title);
    let section = if row.live.is_some() {
        section
    } else {
        section.closed()
    };
    ui.push_id((of, row.live.is_some()), |ui| {
        section.show(ui, |ui| {
            live::show(ui, state, paint, &row, mesh, &mut runtime.paint.masks, asks);
        });
    });
}

/// Settings of operations and the gallery, beside the work so its result stays in view.
pub(crate) fn cards(
    ctx: &egui::Context,
    scene: Rect,
    state: &EguiUiSnapshot,
    runtime: &mut EguiUiRuntime,
    asks: &mut Asks,
) {
    let Some(paint) = &state.paint else { return };
    let corner = scene.right_top() + egui::vec2(-10.0, 10.0);
    operations::card(ctx, corner, state, paint, runtime, asks);
    gallery::card(ctx, corner, state, paint, runtime, asks);
}
