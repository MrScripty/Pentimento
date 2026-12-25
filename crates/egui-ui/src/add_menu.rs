//! What can be added to the scene, at the pointer.
use crate::{
    asks::Asks,
    egui::{self, Key},
    file_dialog::FileDialog,
    state::{EguiUiRuntime, EguiUiSnapshot},
    theme::{MUTED, RAISED, ROW},
};
use pentimento_frontend_core::files::FileOperation;
use pentimento_ipc::{AddObjectRequest, AddPaintCanvasRequest, PrimitiveType, UiToBevy};

const SHAPES: [(PrimitiveType, &str); 7] = [
    (PrimitiveType::Cube, "Cube"),
    (PrimitiveType::Sphere, "Sphere"),
    (PrimitiveType::Cylinder, "Cylinder"),
    (PrimitiveType::Plane, "Plane"),
    (PrimitiveType::Torus, "Torus"),
    (PrimitiveType::Cone, "Cone"),
    (PrimitiveType::Capsule, "Capsule"),
];

/// Where the menu stands while it is open.
#[derive(Debug, Clone, Copy)]
pub(crate) struct AddMenu {
    at: egui::Pos2,
    started: bool,
}
impl AddMenu {
    /// At the pointer, or where the renderer says when there is none.
    pub(crate) fn open(ctx: &egui::Context, (x, y): (f32, f32)) -> Self {
        let at = ctx.pointer_latest_pos().unwrap_or(egui::pos2(x, y));
        let started = false;
        Self { at, started }
    }
}

pub(crate) fn show(
    ctx: &egui::Context,
    state: &EguiUiSnapshot,
    runtime: &mut EguiUiRuntime,
    asks: &mut Asks,
) {
    let Some(menu) = runtime.add_menu.as_mut() else {
        return;
    };
    let start = !std::mem::replace(&mut menu.started, true);
    let mut done = false;
    let mut import = false;
    let id = egui::Id::new("add object");
    let shown = egui::Modal::new(id)
        .backdrop_color(egui::Color32::TRANSPARENT)
        .area(
            egui::Modal::default_area(id)
                .anchor(egui::Align2::LEFT_TOP, menu.at.to_vec2())
                .constrain(true),
        )
        .frame(egui::Frame::popup(&ctx.global_style()).fill(RAISED))
        .show(ctx, |ui| {
            ui.set_width(150.0);
            ui.spacing_mut().item_spacing.y = 0.0;
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.add_space(8.0);
                ui.colored_label(MUTED, "Add Object");
            });
            ui.add_space(4.0);
            let mut first = start;
            let mut item = |ui: &mut egui::Ui, enabled: bool, label: &str| {
                let button = egui::Button::new(label)
                    .frame_when_inactive(false)
                    .min_size(egui::vec2(150.0, ROW));
                let response = ui.add_enabled(enabled, button);
                if std::mem::take(&mut first) {
                    response.request_focus();
                }
                response.clicked()
            };
            for (primitive_type, label) in SHAPES {
                if item(ui, true, label) {
                    asks.send(UiToBevy::AddObject(AddObjectRequest {
                        primitive_type,
                        position: None,
                        name: None,
                    }));
                    done = true;
                }
            }
            ui.separator();
            if item(ui, true, "Paint") {
                new_canvas(asks);
                done = true;
            }
            if state.project.available && item(ui, !state.project.active, "Import model…") {
                import = true;
            }
        });
    let left = shown.backdrop_response.clicked() || ctx.input(|i| i.key_pressed(Key::Escape));
    if done || import || left {
        runtime.add_menu = None;
        // The scene gets the keyboard back.
        ctx.memory_mut(|m| m.focused().map(|id| m.surrender_focus(id)));
    }
    if import {
        FileDialog::ask(FileOperation::Import, state, runtime);
    }
}

/// A flat canvas in front of the camera.
pub(crate) fn new_canvas(asks: &mut Asks) {
    asks.send(UiToBevy::AddPaintCanvas(AddPaintCanvasRequest {
        width: None,
        height: None,
    }));
}
