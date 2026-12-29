//! Gizmo input handling: click and hotkey systems

use bevy::input::mouse::MouseButton;
use bevy::prelude::*;
use pentimento_ipc::{GizmoAxis, GizmoMode};

use crate::frontend_input::FrontendInputBlockState;
use crate::gizmo_raycast::GizmoHandle;
use crate::selection::{Selected, SelectionState};

use super::state::{GizmoState, handle_axis_key};

/// Handle mouse clicks on gizmo handles
pub(crate) fn handle_gizmo_click(
    mouse_button: Res<ButtonInput<MouseButton>>,
    mut gizmo_state: ResMut<GizmoState>,
    selected_query: Query<(Entity, &Transform), With<Selected>>,
    input_blocks: Res<FrontendInputBlockState>,
) {
    if input_blocks.blocks_pointer() {
        return;
    }

    // Start drag on mouse down when hovering a handle
    if mouse_button.just_pressed(MouseButton::Left)
        && gizmo_state.hovered_handle != GizmoHandle::None
        && !gizmo_state.is_active
    {
        // Store original transforms for cancel
        gizmo_state.original_transforms = selected_query.iter().map(|(e, t)| (e, *t)).collect();

        let handle = gizmo_state.hovered_handle;

        // Store grab point for rotation handles (for tangent-based rotation)
        if handle.is_rotate() {
            gizmo_state.rotation_grab_point = gizmo_state.hovered_hit_point;
        }

        gizmo_state.start_operation_from_handle(handle);
        info!("Gizmo: Started {:?} from handle click", handle);
    }

    // End drag on mouse up (only for handle-initiated drags)
    if mouse_button.just_released(MouseButton::Left)
        && gizmo_state.active_handle != GizmoHandle::None
    {
        gizmo_state.confirm();
        info!("Gizmo: Handle drag confirmed");
    }
}

/// Handle Blender-style hotkeys for gizmo control
pub(crate) fn handle_gizmo_hotkeys(
    keys: crate::frontend_input::ModeKeys,
    mouse_button: Res<ButtonInput<MouseButton>>,
    mut gizmo_state: ResMut<GizmoState>,
    selection: Res<SelectionState>,
    input_blocks: Res<FrontendInputBlockState>,
    selected: Query<Entity, With<Selected>>,
    mut transforms: Query<&mut Transform>,
) {
    if input_blocks.blocks_keyboard() {
        return;
    }

    // Only process hotkeys if something is selected
    if selection.selected_ids.is_empty() {
        if gizmo_state.is_active {
            gizmo_state.cancel();
        }
        return;
    }

    let press = |key: KeyCode, shift: bool| {
        if !gizmo_state.is_active {
            let mode = match key {
                KeyCode::KeyG => GizmoMode::Translate,
                KeyCode::KeyS if !shift => GizmoMode::Scale,
                KeyCode::KeyR => GizmoMode::Rotate,
                _ => return,
            };
            gizmo_state.original_transforms = selected
                .iter()
                .filter_map(|e| transforms.get(e).ok().map(|t| (e, *t)))
                .collect();
            gizmo_state.start_operation(mode);
            info!("Gizmo: {mode:?} mode activated");
            return;
        }

        match key {
            KeyCode::KeyX => handle_axis_key(&mut gizmo_state, GizmoAxis::X, shift),
            KeyCode::KeyY => handle_axis_key(&mut gizmo_state, GizmoAxis::Y, shift),
            KeyCode::KeyZ => handle_axis_key(&mut gizmo_state, GizmoAxis::Z, shift),
            KeyCode::KeyR if gizmo_state.mode == GizmoMode::Rotate => {
                gizmo_state.mode = GizmoMode::Trackball;
                gizmo_state.accumulated_delta = Vec2::ZERO;
            }
            KeyCode::KeyR if gizmo_state.mode != GizmoMode::Trackball => {}
            KeyCode::Escape | KeyCode::KeyR => {
                for &(entity, original) in &gizmo_state.original_transforms {
                    if let Ok(mut transform) = transforms.get_mut(entity) {
                        *transform = original;
                    }
                }
                gizmo_state.cancel();
            }
            KeyCode::Enter | KeyCode::NumpadEnter => gizmo_state.confirm(),
            _ => {}
        }
    };

    keys.shortcuts(
        &[
            KeyCode::KeyG,
            KeyCode::KeyS,
            KeyCode::KeyR,
            KeyCode::KeyX,
            KeyCode::KeyY,
            KeyCode::KeyZ,
            KeyCode::Escape,
            KeyCode::Enter,
            KeyCode::NumpadEnter,
        ],
        press,
    );

    if gizmo_state.is_active
        && gizmo_state.active_handle == GizmoHandle::None
        && !input_blocks.blocks_pointer()
        && mouse_button.just_pressed(MouseButton::Left)
    {
        gizmo_state.confirm();
    }
}
