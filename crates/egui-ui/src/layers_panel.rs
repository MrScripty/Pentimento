//! The stack of layers of the canvas or of the painted object.
use crate::{
    controls::{button, check, choose, paint, percent},
    egui,
    state::{EguiUiRuntime, EguiUiSnapshot},
};
use pentimento_frontend_core::{
    LayerEdit, LayerRow, add_layer, add_material, layer_command, layer_rows,
};
use pentimento_ipc::{UiToBevy, UvLayerBlendMode, UvLayerCommand, UvLayerState};

fn object(commands: &mut Vec<UiToBevy>, command: UvLayerCommand) {
    paint(commands, pentimento_ipc::PaintCommand::UvLayers { command });
}

pub(crate) fn show(
    ui: &mut egui::Ui,
    snapshot: &EguiUiSnapshot,
    runtime: &mut EguiUiRuntime,
    commands: &mut Vec<UiToBevy>,
) {
    let Some(state) = &snapshot.paint else { return };
    let on_object = state.on_object();
    let target = &state.target;
    let layers = target.uv_layers.as_ref().filter(|_| on_object);
    if let Some(layers) = layers {
        receivers(ui, layers, target.active, commands);
    }
    let held = layers.is_some_and(|l| l.active || l.conflicted || l.projection_preview);
    ui.add_enabled_ui(!target.active && !held, |ui| {
        if on_object && !layers.is_some_and(|l| l.enabled) {
            ui.small("The object gets layers with its first stroke.");
            let chosen = layers.is_some_and(|l| l.receiver.is_some());
            if button(ui, chosen, "Add layers to this object") {
                object(commands, UvLayerCommand::Enable);
            }
            return;
        }
        let rows = layer_rows(snapshot);
        let mut edit = |id: u32, edit: LayerEdit| {
            if let Some(command) = layer_command(on_object, id, edit) {
                paint(commands, command);
            }
        };
        egui::ScrollArea::vertical()
            .id_salt("layer stack")
            .max_height(170.0)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                for row in &rows {
                    ui.push_id(row.id, |ui| line(ui, row, &mut edit));
                }
            });
        match rows.iter().position(|row| row.active) {
            Some(index) => ui.push_id(("active layer", rows[index].id), |ui| {
                properties(ui, &rows, index, on_object, runtime, &mut edit);
            }),
            None => ui.push_id("no layer", |ui| {
                ui.small("Select a layer to edit it.");
            }),
        };
        if ui.button("New layer").clicked() {
            paint(commands, add_layer(on_object));
        }
        if on_object && !snapshot.live.materials.is_empty() {
            egui::ComboBox::from_id_salt("new material layer")
                .selected_text("New material layer")
                .show_ui(ui, |ui| {
                    for material in &snapshot.live.materials {
                        let entry = ui.selectable_label(false, &material.label);
                        if entry.on_hover_text(&material.hint).clicked() {
                            paint(commands, add_material(&material.key));
                        }
                    }
                });
        }
    });
    if layers.is_some_and(|l| l.projection_preview) {
        ui.label("Project or discard the preview before editing layers.");
    }
    if layers.is_some_and(|l| l.conflicted) {
        ui.label("This object changed elsewhere. Open the project again to edit its layers.");
    }
}

fn receivers(
    ui: &mut egui::Ui,
    layers: &UvLayerState,
    painting: bool,
    commands: &mut Vec<UiToBevy>,
) {
    let shown = layers
        .receivers
        .iter()
        .find(|r| Some(r.mesh_id) == layers.receiver)
        .map_or("Choose an object", |r| r.name.as_str());
    ui.add_enabled_ui(
        !painting && !layers.active && !layers.projection_preview,
        |ui| {
            ui.horizontal(|ui| {
                ui.label("Object");
                egui::ComboBox::from_id_salt("painted object")
                    .selected_text(shown)
                    .show_ui(ui, |ui| {
                        for receiver in &layers.receivers {
                            let current = Some(receiver.mesh_id) == layers.receiver;
                            if ui.selectable_label(current, &receiver.name).clicked() {
                                let mesh_id = receiver.mesh_id;
                                object(commands, UvLayerCommand::SelectReceiver { mesh_id });
                            }
                        }
                    });
                if layers.size[0] > 0 {
                    ui.small(format!("{} × {}", layers.size[0], layers.size[1]));
                }
            });
        },
    );
}

fn line(ui: &mut egui::Ui, row: &LayerRow, edit: &mut impl FnMut(u32, LayerEdit)) {
    ui.horizontal(|ui| {
        let mut visible = row.visible;
        if ui
            .checkbox(&mut visible, "")
            .on_hover_text(format!("Show {}", row.name))
            .changed()
        {
            edit(row.id, LayerEdit::Visible(visible));
        }
        if let Some(mask) = row.mask {
            let label = egui::Button::selectable(mask.painting, "Mask");
            if ui.add_enabled(mask.enabled, label).clicked() {
                edit(row.id, LayerEdit::PaintMask(!mask.painting));
            }
        }
        let mut notes = String::new();
        if row.locked {
            notes += " · locked";
        }
        if row.alpha_locked {
            notes += " · transparency locked";
        }
        let label = egui::Button::selectable(row.active, &row.name).truncate();
        if ui
            .add_sized([ui.available_width(), 24.0], label)
            .on_hover_text(format!(
                "{} · {} · {:.0}%{notes}",
                row.name,
                row.blend.label(),
                row.opacity * 100.0
            ))
            .clicked()
        {
            edit(row.id, LayerEdit::Select);
        }
    });
}

fn properties(
    ui: &mut egui::Ui,
    rows: &[LayerRow],
    index: usize,
    on_object: bool,
    runtime: &mut EguiUiRuntime,
    edit: &mut impl FnMut(u32, LayerEdit),
) {
    let row = &rows[index];
    let id = row.id;
    let blends = UvLayerBlendMode::ALL.map(|mode| (mode, mode.label()));
    if let Some(mode) = choose(ui, "Blending", row.blend, blends) {
        edit(id, LayerEdit::Blend(mode));
    }
    if let Some(opacity) = percent(ui, row.opacity, 0.0..=100.0, "Layer opacity") {
        edit(id, LayerEdit::Opacity(opacity));
    }
    ui.horizontal_wrapped(|ui| {
        if let Some(on) = check(ui, row.locked, "Lock layer") {
            edit(id, LayerEdit::Lock(on));
        }
        if let Some(on) = check(ui, row.alpha_locked, "Lock transparency") {
            edit(id, LayerEdit::AlphaLock(on));
        }
    });
    let draft = runtime.layer_name_draft((on_object, id), &row.name);
    ui.horizontal(|ui| {
        ui.add(
            egui::TextEdit::singleline(draft)
                .desired_width((ui.available_width() - 70.0).max(40.0))
                .hint_text("Layer name"),
        );
        if button(ui, !draft.trim().is_empty(), "Rename") {
            edit(id, LayerEdit::Rename(draft.trim().into()));
            // The accepted name shows until the renderer takes the new one.
            draft.clone_from(&row.name);
        }
    });
    ui.horizontal_wrapped(|ui| {
        // Rows run from the top, places in the stack from the bottom.
        if button(ui, index > 0, "Up") {
            edit(id, LayerEdit::MoveTo(rows.len() - index));
        }
        if button(ui, index + 1 < rows.len(), "Down") {
            edit(id, LayerEdit::MoveTo(rows.len() - index - 2));
        }
        if ui.button("Duplicate").clicked() {
            edit(id, LayerEdit::Duplicate);
        }
        if button(ui, index + 1 < rows.len(), "Merge down") {
            edit(id, LayerEdit::MergeDown);
        }
        if button(ui, rows.len() > 1, "Delete") {
            edit(id, LayerEdit::Delete);
        }
    });
    if let Some(live) = row.live {
        ui.horizontal_wrapped(|ui| {
            ui.small(match live.filled {
                true => "Filled by a material",
                false => "Masked by the shape",
            });
            if ui
                .button("Bake to paint")
                .on_hover_text("Turn this layer into ordinary paint and an ordinary mask.")
                .clicked()
            {
                edit(id, LayerEdit::Bake);
            }
        });
    }
    match row.mask {
        Some(mask) => {
            ui.horizontal_wrapped(|ui| {
                if let Some(on) = check(ui, mask.enabled, "Use mask") {
                    edit(id, LayerEdit::MaskEnabled(on));
                }
                if ui.button("Remove mask").clicked() {
                    edit(id, LayerEdit::RemoveMask);
                }
            });
        }
        None if on_object => {
            if ui.button("Add mask").clicked() {
                edit(id, LayerEdit::AddMask);
            }
        }
        None => {}
    }
}
