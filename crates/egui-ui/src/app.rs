use egui::{self, Vec2};
use pentimento_ipc::{
    AddObjectRequest, AmbientOcclusionSettings, CameraCommand, EditMode, LightingSettings,
    PrimitiveType, ProjectCommand, UiToBevy,
};

use crate::state::{EguiUiRuntime, EguiUiSnapshot};

const SIDE_PANEL_WIDTH: f32 = 310.0;
const BRUSH_SHELF_WIDTH: f32 = 220.0;
const WIDE_WORKSPACE: f32 = 1100.0;
const WINDOW_PADDING: f32 = 12.0;
const ADD_MENU_DEFAULT_X: f32 = 24.0;
const ADD_MENU_DEFAULT_Y: f32 = 72.0;

pub fn show_root_ui(
    ctx: &egui::Context,
    snapshot: &mut EguiUiSnapshot,
    runtime: &mut EguiUiRuntime,
) -> Vec<UiToBevy> {
    runtime.sync_from_snapshot(snapshot);

    let mut commands = Vec::new();
    if !runtime.depth_view_state_requested {
        commands.push(UiToBevy::GetDepthViewState);
        runtime.depth_view_state_requested = true;
    }
    runtime.ui_regions.clear();
    if runtime.last_mode != Some(snapshot.edit_mode) {
        commands.push(UiToBevy::RequestBrushState);
        runtime.last_mode = Some(snapshot.edit_mode);
    }
    if !runtime.project_requested {
        commands.push(UiToBevy::ProjectCommand(ProjectCommand::GetState));
        runtime.project_requested = true;
    }

    // bevy_egui owns the frame. Panels share one viewport Ui so the side
    // panel occupies the space remaining below the toolbar.
    let mut viewport_ui = egui::Ui::new(
        ctx.clone(),
        egui::Id::new("pentimento_viewport"),
        egui::UiBuilder::new()
            .layer_id(egui::LayerId::background())
            .max_rect(ctx.viewport_rect()),
    );
    draw_top_panel(&mut viewport_ui, snapshot, runtime, &mut commands);
    if matches!(snapshot.edit_mode, EditMode::Paint | EditMode::Sculpt) {
        draw_context_toolbar(&mut viewport_ui, snapshot, runtime, &mut commands);
        draw_brush_shelf(&mut viewport_ui, snapshot, runtime, &mut commands);
    }
    draw_side_panel(&mut viewport_ui, snapshot, runtime, &mut commands);
    draw_add_object_menu(ctx, snapshot, runtime, &mut commands);

    crate::project_dialog::show(ctx, snapshot, runtime, &mut commands);
    if runtime.modal_open() {
        runtime.ui_regions.push(ctx.viewport_rect());
    }
    // Menus and color-picker popups can extend beyond the fixed panels.
    // Include their actual areas in the same native hit-test contract.
    let floating = ctx.memory(|memory| {
        memory
            .areas()
            .visible_layer_ids()
            .into_iter()
            .filter(|layer| matches!(layer.order, egui::Order::Middle | egui::Order::Foreground))
            .filter_map(|layer| memory.area_rect(layer.id))
            .collect::<Vec<_>>()
    });
    runtime.ui_regions.extend(floating);
    commands
}

fn draw_top_panel(
    viewport_ui: &mut egui::Ui,
    snapshot: &EguiUiSnapshot,
    runtime: &mut EguiUiRuntime,
    commands: &mut Vec<UiToBevy>,
) {
    let panel = egui::Panel::top("egui_toolbar")
        .resizable(false)
        .show(viewport_ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.heading("Pentimento");
                crate::project_dialog::toolbar(ui, snapshot, runtime, commands);
                ui.separator();
                mode_switcher(ui, snapshot, commands);
                ui.separator();
                if ui.button("Add").clicked() {
                    runtime.add_object_menu_open = true;
                }
                if ui.button("Reset Camera").clicked() {
                    commands.push(UiToBevy::CameraCommand(CameraCommand::Reset));
                }
                let depth_label = if !snapshot.depth_view_available {
                    "Depth View"
                } else if snapshot.depth_view_enabled {
                    "Depth View: On"
                } else {
                    "Depth View: Off"
                };
                let depth_response = ui.add_enabled(
                    snapshot.depth_view_available,
                    egui::Button::new(depth_label).selected(snapshot.depth_view_enabled),
                );
                if depth_response.clicked() {
                    commands.push(UiToBevy::SetDepthView {
                        enabled: !snapshot.depth_view_enabled,
                    });
                }
                if let Some(reason) = snapshot.depth_view_reason.as_deref() {
                    depth_response.on_disabled_hover_text(reason);
                    ui.label(reason);
                } else if !snapshot.depth_view_available {
                    ui.label("Depth view is unavailable.");
                }
                if snapshot.mesh_edit_active {
                    ui.label(format!(
                        "{}:{}:{}  {:?}/{:?}",
                        snapshot.selected_vertex_count,
                        snapshot.selected_edge_count,
                        snapshot.selected_face_count,
                        snapshot.mesh_selection_mode,
                        snapshot.mesh_edit_tool
                    ));
                }
            });
        });
    runtime.ui_regions.push(panel.response.rect);
}

fn draw_context_toolbar(
    viewport_ui: &mut egui::Ui,
    snapshot: &EguiUiSnapshot,
    runtime: &mut EguiUiRuntime,
    commands: &mut Vec<UiToBevy>,
) {
    let panel = egui::Panel::top("brush_options_toolbar")
        .resizable(false)
        .show(viewport_ui, |ui| match snapshot.edit_mode {
            EditMode::Paint => crate::paint_panel::toolbar(ui, snapshot, commands),
            EditMode::Sculpt => crate::sculpt_panel::toolbar(ui, snapshot, commands),
            _ => {}
        });
    runtime.ui_regions.push(panel.response.rect);
}

fn draw_brush_shelf(
    viewport_ui: &mut egui::Ui,
    snapshot: &EguiUiSnapshot,
    runtime: &mut EguiUiRuntime,
    commands: &mut Vec<UiToBevy>,
) {
    // On smaller screens the shelf moves below the viewport rather than stealing
    // another side column or disappearing into a disclosure/menu.
    let wide = viewport_ui.ctx().viewport_rect().width() >= WIDE_WORKSPACE;
    let panel = if wide {
        egui::Panel::left("brush_shelf_wide").exact_size(BRUSH_SHELF_WIDTH)
    } else {
        egui::Panel::bottom("brush_shelf_compact").exact_size(190.0)
    };
    let response = panel.resizable(false).show(viewport_ui, |ui| {
        egui::ScrollArea::vertical()
            .id_salt("brush_shelf_scroll")
            .show(ui, |ui| match snapshot.edit_mode {
                EditMode::Paint => crate::paint_panel::shelf(ui, snapshot, runtime, commands),
                EditMode::Sculpt => crate::sculpt_panel::shelf(ui, snapshot, runtime, commands),
                _ => {}
            });
    });
    runtime.ui_regions.push(response.response.rect);
}

fn draw_side_panel(
    viewport_ui: &mut egui::Ui,
    snapshot: &EguiUiSnapshot,
    runtime: &mut EguiUiRuntime,
    commands: &mut Vec<UiToBevy>,
) {
    let panel = egui::Panel::right("egui_side_panel")
        .resizable(false)
        .exact_size(SIDE_PANEL_WIDTH.min(viewport_ui.available_width() * 0.48))
        .show(viewport_ui, |ui| {
            ui.add_space(WINDOW_PADDING);
            egui::ScrollArea::vertical()
                .id_salt("properties_scroll")
                .show(ui, |ui| {
                    match snapshot.edit_mode {
                        EditMode::Paint => {
                            crate::paint_panel::show(ui, snapshot, runtime, commands)
                        }
                        EditMode::Sculpt => {
                            crate::sculpt_panel::show(ui, snapshot, runtime, commands)
                        }
                        _ => draw_scene_panel(ui, runtime, commands),
                    }
                    // Painting shows its own refusals beside the controls.
                    let shown = snapshot
                        .paint
                        .as_ref()
                        .filter(|_| snapshot.edit_mode == EditMode::Paint);
                    let shown = shown.and_then(|p| p.target.notice.as_ref());
                    if let Some(error) = snapshot.error.as_ref().filter(|e| Some(*e) != shown) {
                        ui.colored_label(egui::Color32::LIGHT_RED, error);
                    }
                });
        });
    runtime.ui_regions.push(panel.response.rect);
}

fn draw_scene_panel(ui: &mut egui::Ui, runtime: &mut EguiUiRuntime, commands: &mut Vec<UiToBevy>) {
    ui.heading("Create & edit");
    if ui.button("Paint Canvas").clicked() {
        commands.push(UiToBevy::AddPaintCanvas(
            pentimento_ipc::AddPaintCanvasRequest {
                width: None,
                height: None,
            },
        ));
    }
    ui.small("Creates a flat canvas to paint on and project onto objects.");
    ui.separator();
    ui.strong("Paint in 3D");
    ui.label("Choose Paint above, then brush directly on any object.");
    ui.small("Shortcut: Shift+Tab");
    ui.separator();
    ui.strong("Sculpt a mesh");
    ui.label("Click an object to select it, then choose Sculpt above.");
    ui.small("Shortcut: Ctrl+Tab. Tab toggles mesh editing for the selected object.");
    ui.separator();
    ui.strong("Add Object");
    ui.horizontal_wrapped(|ui| {
        let _ = primitive_buttons(ui, commands);
    });

    ui.add_space(WINDOW_PADDING);

    ui.collapsing("Lighting", |ui| {
        let mut changed = false;
        changed |= ui
            .add(egui::Slider::new(&mut runtime.time_of_day, 0.0..=24.0).text("Time"))
            .changed();
        changed |= ui
            .add(egui::Slider::new(&mut runtime.cloudiness, 0.0..=100.0).text("Clouds"))
            .changed();
        changed |= ui
            .add(egui::Slider::new(&mut runtime.moon_phase_percent, 0.0..=100.0).text("Moon"))
            .changed();
        changed |= ui
            .add(egui::Slider::new(&mut runtime.azimuth_angle, 0.0..=360.0).text("Azimuth"))
            .changed();
        changed |= ui
            .add(egui::Slider::new(&mut runtime.pollution_percent, 0.0..=100.0).text("Pollution"))
            .changed();

        if changed {
            commands.push(UiToBevy::UpdateLighting(LightingSettings {
                time_of_day: runtime.time_of_day,
                cloudiness: runtime.cloudiness / 100.0,
                moon_phase: runtime.moon_phase_percent / 100.0,
                azimuth_angle: runtime.azimuth_angle,
                pollution: runtime.pollution_percent / 100.0,
                ..LightingSettings::default()
            }));
        }
    });

    ui.add_space(WINDOW_PADDING);

    ui.collapsing("Ambient Occlusion", |ui| {
        let mut changed = ui.checkbox(&mut runtime.ao_enabled, "Enabled").changed();
        changed |= ui
            .add(egui::Slider::new(&mut runtime.ao_quality_level, 0..=3).text("Quality"))
            .changed();
        changed |= ui
            .add(egui::Slider::new(&mut runtime.ao_thickness, 0.0625..=4.0).text("Thickness"))
            .changed();

        if changed {
            commands.push(UiToBevy::UpdateAmbientOcclusion(AmbientOcclusionSettings {
                enabled: runtime.ao_enabled,
                quality_level: runtime.ao_quality_level,
                constant_object_thickness: runtime.ao_thickness,
            }));
        }
    });
}

fn draw_add_object_menu(
    ctx: &egui::Context,
    snapshot: &EguiUiSnapshot,
    runtime: &mut EguiUiRuntime,
    commands: &mut Vec<UiToBevy>,
) {
    if !runtime.add_object_menu_open {
        return;
    }

    let position = snapshot.add_menu_position;
    let position = egui::pos2(
        if position.0 == 0.0 {
            ADD_MENU_DEFAULT_X
        } else {
            position.0
        },
        if position.1 == 0.0 {
            ADD_MENU_DEFAULT_Y
        } else {
            position.1
        },
    );

    let mut open = runtime.add_object_menu_open;
    let mut should_close_menu = false;
    let response = egui::Window::new("Add Object")
        .default_pos(position)
        .default_size(Vec2::new(180.0, 220.0))
        .collapsible(false)
        .resizable(false)
        .open(&mut open)
        .show(ctx, |ui| {
            should_close_menu |= primitive_buttons(ui, commands);

            ui.separator();

            if ui.button("Paint Canvas").clicked() {
                commands.push(UiToBevy::AddPaintCanvas(
                    pentimento_ipc::AddPaintCanvasRequest {
                        width: None,
                        height: None,
                    },
                ));
                should_close_menu = true;
            }
        });

    if let Some(response) = response {
        runtime.ui_regions.push(response.response.rect);
    }
    runtime.add_object_menu_open = open && !should_close_menu;
}

fn primitive_buttons(ui: &mut egui::Ui, commands: &mut Vec<UiToBevy>) -> bool {
    let mut activated = false;

    for primitive in [
        PrimitiveType::Cube,
        PrimitiveType::Sphere,
        PrimitiveType::Cylinder,
        PrimitiveType::Plane,
        PrimitiveType::Torus,
        PrimitiveType::Cone,
        PrimitiveType::Capsule,
    ] {
        if ui.button(format!("{primitive:?}")).clicked() {
            commands.push(UiToBevy::AddObject(AddObjectRequest {
                primitive_type: primitive,
                position: None,
                name: None,
            }));
            activated = true;
        }
    }

    activated
}

fn mode_switcher(ui: &mut egui::Ui, snapshot: &EguiUiSnapshot, commands: &mut Vec<UiToBevy>) {
    for (mode, label, hint) in [
        (EditMode::None, "Object", "Select, move and add objects"),
        (
            EditMode::Paint,
            "Paint",
            "Paint on objects or a canvas (Shift+Tab)",
        ),
        (
            EditMode::Sculpt,
            "Sculpt",
            "Shape the selected object (Ctrl+Tab)",
        ),
        (
            EditMode::MeshEdit,
            "Edit mesh",
            "Move vertices, edges and faces of the selected object (Tab)",
        ),
    ] {
        let selected = snapshot.edit_mode == mode;
        if ui
            .selectable_label(selected, label)
            .on_hover_text(hint)
            .clicked()
            && !selected
        {
            commands.push(UiToBevy::SetEditMode { mode });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn depth_view_queries_on_first_frame_without_optimistic_enable() {
        let ctx = egui::Context::default();
        let mut snapshot = EguiUiSnapshot::default();
        let mut runtime = EguiUiRuntime::default();
        let mut first_commands = Vec::new();
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            first_commands.extend(show_root_ui(ui.ctx(), &mut snapshot, &mut runtime));
        });
        // This CPU-only harness consumes UI state without a texture renderer.
        output.textures_delta.clear();
        assert_eq!(
            first_commands
                .iter()
                .filter(|command| matches!(command, UiToBevy::GetDepthViewState))
                .count(),
            1
        );
        assert!(!snapshot.depth_view_available);
        assert!(!snapshot.depth_view_enabled);

        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let commands = show_root_ui(ui.ctx(), &mut snapshot, &mut runtime);
            assert!(!commands.iter().any(|command| matches!(
                command,
                UiToBevy::GetDepthViewState | UiToBevy::SetDepthView { .. }
            )));
        });
        output.textures_delta.clear();
    }
}
