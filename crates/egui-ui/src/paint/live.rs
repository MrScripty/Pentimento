//! What fills the active layer of an object by itself: its material and its masks.
use super::held;
use crate::{
    asks::Asks,
    egui::{self, Ui},
    graph::masks::{Asked, MaskList},
    state::EguiUiSnapshot,
    widgets::{Tip, hint, wide_button},
};
use pentimento_frontend_core::{
    LayerEdit, LayerRow, NativePaintState, layer_command, live_layers::EditedGraph,
};
use pentimento_ipc::LiveLayerCommand;
use std::sync::Arc;

pub(super) fn show(
    ui: &mut Ui,
    state: &EguiUiSnapshot,
    paint: &NativePaintState,
    row: &LayerRow,
    mesh: u32,
    list: &mut MaskList,
    asks: &mut Asks,
) {
    let Some(catalog) = &state.live.catalog else {
        return hint(ui, "Waiting for the renderer.");
    };
    let layer = row.id;
    let known = state.live.layer(mesh, layer);
    let masks = known.map(|l| l.masks.clone()).unwrap_or_else(Arc::default);
    let filled = row.live.is_some_and(|l| l.filled);
    let editing = state.live.editing();
    let graph = |mask| EditedGraph { mesh, layer, mask };
    ui.add_enabled_ui(!held(paint) && !row.locked, |ui| {
        if filled {
            let open = editing == Some(graph(None));
            let edit = egui::Button::new("Edit material").selected(open);
            if wide_button(ui, true, edit).clicked() {
                if open {
                    asks.close_graph();
                } else {
                    asks.open_graph(graph(None));
                }
            }
        }
        match list.show(ui, catalog, &masks) {
            Some(Asked::Change(masks, run)) => asks.masks(mesh, layer, masks, run),
            Some(Asked::EditGraph(mask)) => asks.open_graph(graph(Some(mask))),
            Some(Asked::AddGraph(masks, mask)) => {
                asks.masks(mesh, layer, masks, None);
                asks.open_graph(graph(Some(mask)));
            }
            None => {}
        }
        let button = |ui: &mut Ui, enabled: bool, label: &str, about: &str| {
            let response = wide_button(ui, enabled, egui::Button::new(label));
            Tip::new(label).hint(about).on(&response);
            response.clicked()
        };
        if filled && !row.mask.is_some_and(|m| m.painting) {
            let about = "Black hides the material and white brings it back.";
            if button(ui, true, "Paint where it shows", about) {
                let edit = if row.mask.is_some() {
                    LayerEdit::PaintMask(true)
                } else {
                    LayerEdit::AddMask
                };
                if let Some(command) = layer_command(true, layer, edit) {
                    asks.paint(command);
                }
            }
        }
        if row.live.is_some() {
            let ready = known.is_some_and(|l| !l.working);
            let about = "Turns this layer into ordinary paint and an ordinary mask, which no longer follow the shape.";
            if button(ui, ready, "Bake to paint", about) {
                asks.live_layer(LiveLayerCommand::Bake { layer_id: layer });
            }
        }
    });
    working(ui, known.is_some_and(|l| l.working));
}

/// Says that the object does not show the settings yet. Short work must not flicker,
/// and the panel must not jump.
fn working(ui: &mut Ui, working: bool) {
    const PATIENCE: f64 = 0.4;
    let id = ui.make_persistent_id("working since");
    let now = ui.input(|i| i.time);
    let since: Option<f64> = ui.data(|d| d.get_temp(id));
    if !working {
        ui.data_mut(|d| d.remove::<f64>(id));
    } else if since.is_none() {
        ui.data_mut(|d| d.insert_temp(id, now));
        let wait = std::time::Duration::from_secs_f64(PATIENCE);
        ui.ctx().request_repaint_after(wait);
    }
    let long = working && since.is_some_and(|since| now - since > PATIENCE);
    hint(ui, if long { "Working it out…" } else { " " });
}
