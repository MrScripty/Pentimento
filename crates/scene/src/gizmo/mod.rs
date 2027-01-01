//! Transform gizmo system with Blender-style controls
//!
//! Hotkeys:
//! - G = Grab/Move
//! - S = Scale
//! - R = Rotate (press again to switch to Orbit, third press cancels)
//! - X/Y/Z = Axis constraint (press once for Global, twice for Local, thrice to clear)
//! - Shift+X/Y/Z = Plane constraint (exclude that axis, e.g. Shift+Z = XY plane)
//! - Esc = Cancel
//! - Enter/LMB = Confirm
//!
//! Axis constraint toggle (like Blender):
//! - First press (e.g., X): Constrain to Global X axis
//! - Second press (X again): Switch to Local X axis (object-relative)
//! - Third press (X again): Remove constraint
//!
//! Rotation mode toggle:
//! - First R: Rotate (single-axis rotation based on constraint)
//! - Second R: Trackball (free rotation - horizontal mouse = Y, vertical mouse = X)
//! - Third R: Cancel operation

#[cfg(feature = "selection")]
mod hover;
#[cfg(feature = "selection")]
mod input;
#[cfg(feature = "selection")]
mod render;
mod state;
#[cfg(feature = "selection")]
mod transform;

use bevy::prelude::*;
#[cfg(feature = "selection")]
use pentimento_ipc::EditMode;

#[cfg(feature = "selection")]
use crate::edit_mode::EditModeState;
#[cfg(feature = "selection")]
use crate::gizmo_raycast::{GizmoGeometry, GizmoHandle};

// Re-export main types
pub use state::GizmoState;
#[cfg(feature = "mesh_editing")]
pub(crate) use {render::draw_handles, state::handle_axis_key};

/// Plugin for transform gizmos
pub struct GizmoPlugin;

impl Plugin for GizmoPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<GizmoState>();

        // Only add gizmo systems if selection feature is enabled
        #[cfg(feature = "selection")]
        {
            use hover::{detect_gizmo_hover, handle_gizmo_mouse_input};
            use input::{handle_gizmo_click, handle_gizmo_hotkeys};
            use render::render_gizmo;
            use transform::apply_gizmo_transform;

            app.init_resource::<GizmoGeometry>();
            app.add_systems(
                Update,
                (
                    sync_gizmo_visibility_with_edit_mode,
                    (
                        detect_gizmo_hover,
                        handle_gizmo_click,
                        handle_gizmo_hotkeys,
                        handle_gizmo_mouse_input,
                        apply_gizmo_transform,
                        render_gizmo,
                    )
                        .chain()
                        .run_if(|gizmo: Res<GizmoState>| gizmo.always_visible),
                )
                    .chain(),
            );
        }
    }
}

/// Keep the gizmo and its keys to the pages where whole objects are moved.
///
/// Elsewhere the handles would cover the surface under the brush, and a stroke on
/// a handle or a press of G, R or S would transform the whole object.
#[cfg(feature = "selection")]
fn sync_gizmo_visibility_with_edit_mode(
    edit_mode: Res<EditModeState>,
    paint_mode: Option<Res<crate::PaintMode>>,
    #[cfg(all(feature = "atmosphere", not(target_arch = "wasm32")))] page: Option<
        Res<crate::render_page::RenderPage>,
    >,
    mut gizmo_state: ResMut<GizmoState>,
) {
    #[cfg(all(feature = "atmosphere", not(target_arch = "wasm32")))]
    let dragging = edit_mode.mode == EditMode::Render && page.is_some_and(|p| p.takes_drags());
    #[cfg(not(all(feature = "atmosphere", not(target_arch = "wasm32"))))]
    let dragging = false;
    let object_mode =
        edit_mode.mode.on_objects() && !dragging && !paint_mode.is_some_and(|paint| paint.active);
    if gizmo_state.always_visible == object_mode {
        return;
    }
    gizmo_state.always_visible = object_mode;
    if !object_mode {
        gizmo_state.confirm();
        gizmo_state.hovered_handle = GizmoHandle::None;
        gizmo_state.hovered_hit_point = None;
    }
}

#[cfg(all(test, feature = "selection"))]
mod tests {
    use super::*;
    use crate::selection::{Selected, SelectionState};

    fn selected_object() -> App {
        let mut app = App::new();
        app.init_resource::<GizmoState>()
            .init_resource::<EditModeState>()
            .init_resource::<crate::PaintMode>()
            .init_resource::<crate::FrontendInputBlockState>()
            .init_resource::<ButtonInput<KeyCode>>()
            .init_resource::<ButtonInput<MouseButton>>()
            .insert_resource(SelectionState {
                selected_ids: vec!["cube".into()],
            })
            .add_systems(
                Update,
                (
                    sync_gizmo_visibility_with_edit_mode,
                    input::handle_gizmo_hotkeys
                        .run_if(|gizmo: Res<GizmoState>| gizmo.always_visible),
                )
                    .chain(),
            );
        app.world_mut().spawn((Transform::default(), Selected));
        app
    }

    use crate::frontend_input::native_press;

    #[test]
    fn completed_save_shortcuts_cannot_start_a_transform() {
        for ctrl in [true, false] {
            for shift in [true, false] {
                let mut app = selected_object();
                native_press(
                    &mut app,
                    &[(
                        KeyCode::KeyS,
                        pentimento_ipc::Modifiers {
                            ctrl,
                            meta: !ctrl,
                            shift,
                            ..default()
                        },
                    )],
                );
                assert!(
                    !app.world().resource::<GizmoState>().is_active,
                    "ctrl={ctrl}, shift={shift}"
                );
            }
        }
    }

    #[test]
    fn blocked_or_stale_native_keys_cannot_fall_back_to_raw_keys() {
        for generation in [0, 1] {
            let mut app = selected_object();
            let mut native = crate::FrontendSceneKeyboardInput::default();
            native.begin_frame(generation, true);
            if generation != 0 {
                native.push(
                    pentimento_ipc::KeyboardEvent {
                        code: "KeyS".into(),
                        key: "s".into(),
                        text: None,
                        pressed: true,
                        modifiers: default(),
                    },
                    None,
                );
            }
            app.world_mut().insert_resource(native);
            app.world_mut()
                .resource_mut::<ButtonInput<KeyCode>>()
                .press(KeyCode::KeyS);
            app.update();
            assert!(!app.world().resource::<GizmoState>().is_active);
        }
    }

    #[test]
    fn native_transforms_use_each_events_modifiers_and_order() {
        let mut app = selected_object();
        native_press(
            &mut app,
            &[
                (
                    KeyCode::KeyS,
                    pentimento_ipc::Modifiers {
                        ctrl: true,
                        ..default()
                    },
                ),
                (KeyCode::KeyG, default()),
                (
                    KeyCode::KeyZ,
                    pentimento_ipc::Modifiers {
                        shift: true,
                        ..default()
                    },
                ),
                (
                    KeyCode::KeyX,
                    pentimento_ipc::Modifiers {
                        ctrl: true,
                        ..default()
                    },
                ),
            ],
        );
        let gizmo = app.world().resource::<GizmoState>();
        assert_eq!(gizmo.mode, pentimento_ipc::GizmoMode::Translate);
        assert_eq!(gizmo.axis_constraint, pentimento_ipc::GizmoAxis::XY);
        native_press(
            &mut app,
            &[
                (KeyCode::Escape, default()),
                (KeyCode::KeyR, default()),
                (KeyCode::KeyR, default()),
            ],
        );
        assert_eq!(
            app.world().resource::<GizmoState>().mode,
            pentimento_ipc::GizmoMode::Trackball
        );
    }

    #[test]
    fn transform_keys_belong_to_object_mode() {
        let mut app = selected_object();
        let press = |app: &mut App| {
            let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
            keys.release_all();
            keys.clear();
            keys.press(KeyCode::KeyS);
            app.update();
            app.world().resource::<GizmoState>().is_active
        };
        assert!(press(&mut app));
        // Ctrl+S saves the project instead.
        app.world_mut().resource_mut::<GizmoState>().confirm();
        let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
        keys.reset_all();
        keys.press(KeyCode::ControlLeft);
        keys.press(KeyCode::KeyS);
        app.update();
        assert!(!app.world().resource::<GizmoState>().is_active);
        assert!(press(&mut app));
        // Entering a brush mode settles a transform in progress.
        app.world_mut().resource_mut::<crate::PaintMode>().active = true;
        assert!(!press(&mut app));
        app.world_mut().resource_mut::<crate::PaintMode>().active = false;
        app.world_mut().resource_mut::<EditModeState>().mode = EditMode::Sculpt;
        assert!(!press(&mut app));
        app.world_mut().resource_mut::<EditModeState>().mode = EditMode::None;
        assert!(press(&mut app));
    }
}
