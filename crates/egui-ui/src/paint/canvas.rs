//! Getting the canvas onto the objects behind it.
use crate::{
    add_menu::new_canvas,
    asks::Asks,
    egui::Ui,
    state::EguiUiSnapshot,
    widgets::{check, hint, strong_action, wide_action},
};
use pentimento_frontend_core::NativePaintState;
use pentimento_ipc::{PaintCommand, UvLayerCommand};

pub(super) fn show(ui: &mut Ui, state: &EguiUiSnapshot, paint: &NativePaintState, asks: &mut Asks) {
    let busy = paint.target.active;
    let object = paint.target.uv_layers.as_ref();
    if strong_action(ui, !busy, "Project onto objects") {
        asks.paint(PaintCommand::ProjectToScene);
    }
    if let Some(object) = object {
        if object.can_undo && !object.projection_preview {
            let name = object
                .receivers
                .iter()
                .find(|r| Some(r.mesh_id) == object.receiver)
                .map_or("the object", |r| &r.name);
            let label = format!("Undo last change on {name}");
            if wide_action(ui, !busy && !object.active, &label) {
                asks.layers(UvLayerCommand::Undo);
            }
        }
        if object.projection_preview && wide_action(ui, true, "Discard preview") {
            asks.paint(PaintCommand::CancelUvProjection);
        }
    }
    let conflicted = object.is_some_and(|o| o.conflicted);
    ui.add_enabled_ui(!busy && !conflicted, |ui| {
        let on = state.live_projection;
        if let Some(enabled) = check(ui, "Project while painting", on, "") {
            asks.paint(PaintCommand::SetLiveProjection { enabled });
        }
    });
    let about = "Hide it to see the objects while still painting on it.";
    if let Some(visible) = check(ui, "Show canvas", paint.source_visible, about) {
        asks.paint(PaintCommand::SetSourceVisible { visible });
    }
    if wide_action(ui, !busy, "New canvas in this view") {
        new_canvas(asks);
    }
    hint(
        ui,
        "Projected paint lands on the active layer of each object the canvas covers. While painting, only the selected object shows it.",
    );
}
