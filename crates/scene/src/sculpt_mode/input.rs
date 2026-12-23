//! Shortcuts and pointer input of sculpt mode.

use super::native::{NativeSceneEvent, NativeSculptFrame};
use super::{BrushAdjustMode, SculptEvent, SculptState, SculptingData};
use crate::camera::MainCamera;
use crate::edit_mode::EditModeState;
use crate::frontend_input::{
    FrontendInputBlockState, FrontendSceneKeyboardInput, FrontendScenePointerInput,
};
use crate::paint_mode::StrokeIdGenerator;
use crate::sculpt_picking::{PointerView, StrokeTrace};
#[cfg(feature = "selection")]
use crate::selection::Selected;
use bevy::input::mouse::MouseButton;
use bevy::prelude::*;
use bevy::window::{PrimaryWindow, WindowEvent};
use pentimento_ipc::EditMode;
use sculpting::{DeformationType, StrokeModifiers};

/// Handle Ctrl+Tab to toggle sculpt mode
///
/// Ctrl+Tab enters sculpt mode when a mesh is selected.
/// If already in sculpt mode, Ctrl+Tab exits.
#[cfg(feature = "selection")]
pub(super) fn handle_sculpt_mode_hotkey(
    key_input: Res<ButtonInput<KeyCode>>,
    edit_mode: Res<EditModeState>,
    selected_meshes: Query<Entity, (With<Selected>, With<Mesh3d>)>,
    input_blocks: Res<FrontendInputBlockState>,
    mut events: MessageWriter<SculptEvent>,
    native_keys: Option<Res<FrontendSceneKeyboardInput>>,
    project: Option<Res<crate::project::ProjectState>>,
) {
    let generation = project.as_ref().map_or(0, |p| p.generation());
    if native_keys
        .as_ref()
        .and_then(|native| native.events(generation))
        .is_some()
    {
        return;
    }
    if input_blocks.blocks_keyboard() {
        return;
    }

    // Check for Ctrl modifier
    let ctrl = key_input.pressed(KeyCode::ControlLeft) || key_input.pressed(KeyCode::ControlRight);
    let tab = key_input.just_pressed(KeyCode::Tab);
    if edit_mode.mode == EditMode::Sculpt {
        if key_input.just_pressed(KeyCode::Escape) {
            events.write(SculptEvent::StrokeCancel);
        }
        if ctrl && key_input.just_pressed(KeyCode::KeyZ) {
            let shift =
                key_input.pressed(KeyCode::ShiftLeft) || key_input.pressed(KeyCode::ShiftRight);
            events.write(if shift {
                SculptEvent::Redo
            } else {
                SculptEvent::Undo
            });
            return;
        }
        if ctrl && key_input.just_pressed(KeyCode::KeyY) {
            events.write(SculptEvent::Redo);
            return;
        }
    }

    if !ctrl || !tab {
        return;
    }

    // If already in sculpt mode, exit
    if edit_mode.mode == EditMode::Sculpt {
        events.write(SculptEvent::Exit);
        return;
    }

    // If we have a mesh selected, enter sculpt mode
    if let Ok(entity) = selected_meshes.single() {
        events.write(SculptEvent::Enter { entity });
    }
}

/// Stub for non-selection builds
#[cfg(not(feature = "selection"))]
pub(super) fn handle_sculpt_mode_hotkey() {}

/// Handle Blender-style brush adjustment (F for radius, Shift+F for strength)
///
/// - Press F: Begin radius adjustment, drag mouse horizontally to resize
/// - Press Shift+F: Begin strength adjustment, drag mouse horizontally to change
/// - Click or press Enter: Confirm adjustment
/// - Press Escape: Cancel adjustment and restore original value
pub(super) fn handle_brush_adjustment(
    key_input: Res<ButtonInput<KeyCode>>,
    mouse_button: Res<ButtonInput<MouseButton>>,
    windows: Query<&Window, With<PrimaryWindow>>,
    mut sculpt_state: ResMut<SculptState>,
    mut sculpting_data: ResMut<SculptingData>,
    input_blocks: Res<FrontendInputBlockState>,
    native_keys: Option<Res<FrontendSceneKeyboardInput>>,
    project: Option<Res<crate::project::ProjectState>>,
) {
    let generation = project.as_ref().map_or(0, |p| p.generation());
    let native = native_keys
        .as_ref()
        .and_then(|input| input.events(generation))
        .is_some();
    if native {
        return;
    }
    if (!native && input_blocks.blocks_keyboard()) || input_blocks.blocks_pointer() {
        return;
    }

    // Only active in sculpt mode
    if !sculpt_state.active {
        return;
    }

    let Ok(window) = windows.single() else {
        return;
    };

    let cursor_pos = window.cursor_position();
    let shift = key_input.pressed(KeyCode::ShiftLeft) || key_input.pressed(KeyCode::ShiftRight);

    // Check for starting adjustment mode
    if !native
        && key_input.just_pressed(KeyCode::KeyF)
        && sculpt_state.adjust_mode == BrushAdjustMode::None
    {
        if shift {
            // Shift+F: Strength adjustment
            sculpt_state.adjust_mode = BrushAdjustMode::Strength;
            sculpt_state.adjust_start_cursor = cursor_pos;
            sculpt_state.adjust_start_value = sculpt_state.brush_strength;
            info!(
                "Brush strength adjustment: drag horizontally (current: {:.2})",
                sculpt_state.brush_strength
            );
        } else {
            // F: Radius adjustment
            sculpt_state.adjust_mode = BrushAdjustMode::Radius;
            sculpt_state.adjust_start_cursor = cursor_pos;
            sculpt_state.adjust_start_value = sculpt_state.brush_radius;
            info!(
                "Brush radius adjustment: drag horizontally (current: {:.2})",
                sculpt_state.brush_radius
            );
        }
        return;
    }

    // Handle active adjustment
    if sculpt_state.adjust_mode != BrushAdjustMode::None {
        // Cancel with Escape
        if !native && key_input.just_pressed(KeyCode::Escape) {
            match sculpt_state.adjust_mode {
                BrushAdjustMode::Radius => {
                    sculpt_state.brush_radius = sculpt_state.adjust_start_value;
                    // Update pipeline
                    if let Some(pipeline) = &mut sculpting_data.pipeline {
                        let mut preset = pipeline.brush_preset().clone();
                        preset.radius = sculpt_state.brush_radius;
                        pipeline.set_brush_preset(preset);
                    }
                    info!(
                        "Radius adjustment cancelled, restored to {:.2}",
                        sculpt_state.brush_radius
                    );
                }
                BrushAdjustMode::Strength => {
                    sculpt_state.brush_strength = sculpt_state.adjust_start_value;
                    // Update pipeline
                    if let Some(pipeline) = &mut sculpting_data.pipeline {
                        let mut preset = pipeline.brush_preset().clone();
                        preset.strength = sculpt_state.brush_strength;
                        pipeline.set_brush_preset(preset);
                    }
                    info!(
                        "Strength adjustment cancelled, restored to {:.2}",
                        sculpt_state.brush_strength
                    );
                }
                BrushAdjustMode::None => {}
            }
            sculpt_state.adjust_mode = BrushAdjustMode::None;
            sculpt_state.adjust_start_cursor = None;
            return;
        }

        // Confirm with Enter or Left Click
        if (!native && key_input.just_pressed(KeyCode::Enter))
            || mouse_button.just_pressed(MouseButton::Left)
        {
            // The next chained system sees this same ButtonInput. Keep the
            // confirmation press consumed until release, even after this mode ends.
            sculpt_state.suppress_left_until_release = mouse_button.just_pressed(MouseButton::Left);
            match sculpt_state.adjust_mode {
                BrushAdjustMode::Radius => {
                    info!("Brush radius set to {:.2}", sculpt_state.brush_radius);
                }
                BrushAdjustMode::Strength => {
                    info!("Brush strength set to {:.2}", sculpt_state.brush_strength);
                }
                BrushAdjustMode::None => {}
            }
            sculpt_state.adjust_mode = BrushAdjustMode::None;
            sculpt_state.adjust_start_cursor = None;
            return;
        }

        // Update value based on mouse movement
        if let (Some(start_pos), Some(current_pos)) = (sculpt_state.adjust_start_cursor, cursor_pos)
        {
            let delta_x = current_pos.x - start_pos.x;
            // Scale: 200 pixels = double/halve for radius, 200 pixels = ±0.5 for strength
            let sensitivity = 200.0;

            match sculpt_state.adjust_mode {
                BrushAdjustMode::Radius => {
                    // Exponential scaling for radius (more intuitive)
                    let factor = (delta_x / sensitivity).exp2();
                    let new_radius = (sculpt_state.adjust_start_value * factor)
                        .max(0.01)
                        .min(10.0);
                    sculpt_state.brush_radius = new_radius;

                    // Update pipeline
                    if let Some(pipeline) = &mut sculpting_data.pipeline {
                        let mut preset = pipeline.brush_preset().clone();
                        preset.radius = new_radius;
                        pipeline.set_brush_preset(preset);
                    }
                }
                BrushAdjustMode::Strength => {
                    // Linear scaling for strength
                    let delta = delta_x / sensitivity;
                    let new_strength = (sculpt_state.adjust_start_value + delta).clamp(0.0, 1.0);
                    sculpt_state.brush_strength = new_strength;

                    // Update pipeline
                    if let Some(pipeline) = &mut sculpting_data.pipeline {
                        let mut preset = pipeline.brush_preset().clone();
                        preset.strength = new_strength;
                        pipeline.set_brush_preset(preset);
                    }
                }
                BrushAdjustMode::None => {}
            }
        }
    }
}

fn native_sculpt_shortcut(
    key: &pentimento_ipc::KeyboardEvent,
    cursor: Option<Vec2>,
    selected: Option<Entity>,
) -> Option<SculptEvent> {
    if !key.pressed {
        return None;
    }
    match key.code.as_str() {
        "Escape" => Some(SculptEvent::KeyboardCancel),
        "Enter" => Some(SculptEvent::KeyboardAdjustConfirm),
        _ if key.modifiers.alt_graph => None,
        "KeyF" => Some(SculptEvent::KeyboardAdjustStart {
            strength: key.modifiers.shift,
            cursor,
        }),
        "KeyZ" if key.modifiers.ctrl => Some(if key.modifiers.shift {
            SculptEvent::KeyboardRedo
        } else {
            SculptEvent::KeyboardUndo
        }),
        "KeyY" if key.modifiers.ctrl => Some(SculptEvent::KeyboardRedo),
        "Tab" if key.modifiers.ctrl => Some(SculptEvent::KeyboardToggle { entity: selected }),
        "Tab" if key.modifiers.shift => Some(SculptEvent::KeyboardPaintToggle),
        _ => None,
    }
}

/// Handle ordered pointer samples without dropping press/release-frame motion.
pub(super) fn handle_sculpt_input(
    mouse_button: Res<ButtonInput<MouseButton>>,
    windows: Query<(Entity, &Window), With<PrimaryWindow>>,
    mut window_events: MessageReader<WindowEvent>,
    mut last_cursor: Local<(Option<Vec2>, u64)>,
    project: Option<Res<crate::project::ProjectState>>,
    camera_query: Query<(&Camera, &GlobalTransform), With<MainCamera>>,
    transforms: Query<&GlobalTransform>,
    sculpting_data: Res<SculptingData>,
    mut sculpt_state: ResMut<SculptState>,
    mut stroke_id_gen: ResMut<StrokeIdGenerator>,
    mut sculpt_events: MessageWriter<SculptEvent>,
    input_blocks: Res<FrontendInputBlockState>,
    native_keys: Option<Res<FrontendSceneKeyboardInput>>,
    admitted_pointer: Option<Res<FrontendScenePointerInput>>,
    selected_meshes: Query<Entity, (With<Selected>, With<Mesh3d>)>,
    (mut native_frame, keys): (
        Option<ResMut<NativeSculptFrame>>,
        Option<Res<ButtonInput<KeyCode>>>,
    ),
) {
    let generation = project.as_ref().map_or(0, |p| p.generation);
    if let Some(frame) = native_frame.as_mut() {
        frame.events.clear();
        frame.generation = generation;
    }
    if last_cursor.1 != generation {
        *last_cursor = (None, generation);
    }
    let Ok((window_entity, window)) = windows.single() else {
        window_events.clear();
        return;
    };
    // Read our own ordered stream. Other frontend/scene readers retain theirs.
    // Track hover even during blocked or inactive frames, but never replay it.
    let batch: Vec<_> = window_events.read().cloned().collect();
    if let Some(keys) = native_keys
        .as_ref()
        .and_then(|input| input.events(generation))
    {
        let Some(mut frame) = native_frame else {
            return;
        };
        frame.origin = native_keys.as_ref().unwrap().pointer_origin();
        frame.events.push(NativeSceneEvent {
            raw: None,
            sculpt: Some(SculptEvent::NativeFrameBegin { generation }),
        });
        let mut keys = keys.iter();
        let admitted = admitted_pointer
            .as_ref()
            .and_then(|input| input.events(window_entity))
            .unwrap_or(&[]);
        for event in admitted {
            let sculpt = match event {
                WindowEvent::KeyboardInput(event) if !event.repeat => {
                    keys.next().and_then(|(key, cursor)| {
                        native_sculpt_shortcut(key, *cursor, selected_meshes.single().ok())
                    })
                }
                WindowEvent::CursorMoved(event) => {
                    last_cursor.0 = Some(event.position);
                    Some(SculptEvent::NativePointerMove {
                        position: event.position,
                    })
                }
                WindowEvent::MouseButtonInput(event) if event.button == MouseButton::Left => {
                    Some(if event.state.is_pressed() {
                        SculptEvent::NativePointerPress {
                            position: last_cursor.0.or(frame.origin.2),
                            stroke_id: stroke_id_gen.next(),
                        }
                    } else {
                        SculptEvent::NativePointerRelease
                    })
                }
                WindowEvent::WindowFocused(event) if !event.focused => {
                    last_cursor.0 = None;
                    Some(SculptEvent::NativePointerRelease)
                }
                _ => None,
            };
            frame.events.push(NativeSceneEvent {
                raw: Some(event.clone()),
                sculpt,
            });
        }
        frame.events.push(NativeSceneEvent {
            raw: None,
            sculpt: Some(SculptEvent::NativeFrameEnd {
                left_down: mouse_button.pressed(MouseButton::Left),
            }),
        });
        return;
    }
    let prior_cursor = last_cursor.0;
    let mut cursor = prior_cursor;
    let mut has_cursor_event = false;
    for event in &batch {
        if let WindowEvent::CursorMoved(event) = event {
            if event.window == window_entity {
                last_cursor.0 = Some(event.position);
                has_cursor_event = true;
            }
        }
    }
    // If no movement occurred this frame, Window's position is a valid fallback
    // for a press. With later moves, its final position cannot identify origin.
    if cursor.is_none() && !has_cursor_event {
        cursor = window.cursor_position();
    }

    if sculpt_state.suppress_left_until_release {
        if sculpt_state.current_stroke_id.is_some() {
            sculpt_events.write(SculptEvent::StrokeEnd);
        }
        if !mouse_button.pressed(MouseButton::Left) {
            sculpt_state.suppress_left_until_release = false;
        }
        return;
    }
    if input_blocks.blocks_pointer() || !window.focused {
        if sculpt_state.current_stroke_id.is_some() {
            sculpt_events.write(SculptEvent::StrokeEnd);
        }
        return;
    }
    if !sculpt_state.active || sculpt_state.adjust_mode != BrushAdjustMode::None {
        return;
    }
    let Some(target_entity) = sculpt_state.target_entity else {
        return;
    };
    let Ok((camera, camera_transform)) = camera_query.single() else {
        return;
    };
    let Ok(transform) = transforms.get(target_entity) else {
        return;
    };
    let Some(mesh) = &sculpting_data.chunked_mesh else {
        return;
    };
    let view = PointerView {
        camera,
        camera_transform,
        transform,
    };

    // Event handling follows after this system, so a stroke started in this
    // batch is tracked locally until its queued Start/Move/End events execute.
    let mut open_stroke = sculpt_state.current_stroke_id;
    let mut focus_lost = false;
    for event in batch {
        match event {
            WindowEvent::CursorMoved(event) if event.window == window_entity => {
                cursor = Some(event.position);
                let radius = sculpt_state.brush_radius;
                let trace = sculpt_state.trace.as_mut();
                if let Some(trace) = trace.filter(|t| Some(t.stroke_id) == open_stroke) {
                    for cursor in trace.path(event.position, &view, radius) {
                        let Some(sample) = trace.sample(cursor, &view, mesh) else {
                            continue;
                        };
                        if sample.landed {
                            sculpt_events.write(SculptEvent::StrokeLand {
                                world_pos: sample.world_pos,
                            });
                        }
                        sculpt_events.write(SculptEvent::StrokeMove {
                            world_pos: sample.world_pos,
                            normal: sample.normal,
                            pressure: 1.,
                        });
                    }
                }
            }
            WindowEvent::MouseButtonInput(event)
                if event.window == window_entity && event.button == MouseButton::Left =>
            {
                if event.state == bevy::input::ButtonState::Pressed {
                    if open_stroke.is_none()
                        && !focus_lost
                        && let Some(cursor) = cursor
                        && let Some((world_pos, normal)) = view.hit(cursor, mesh)
                    {
                        let stroke_id = stroke_id_gen.next();
                        let grab = sculpt_state.deformation_type == DeformationType::Grab
                            && !stroke_modifiers(keys.as_deref()).smooth;
                        sculpt_state.trace =
                            Some(StrokeTrace::new(stroke_id, cursor, world_pos, grab));
                        sculpt_events.write(SculptEvent::StrokeStart {
                            world_pos,
                            normal,
                            stroke_id,
                        });
                        open_stroke = Some(stroke_id);
                    }
                } else if open_stroke.take().is_some() {
                    sculpt_events.write(SculptEvent::StrokeEnd);
                }
            }
            WindowEvent::WindowFocused(event) if event.window == window_entity => {
                focus_lost = !event.focused;
                if focus_lost {
                    if open_stroke.take().is_some() {
                        sculpt_events.write(SculptEvent::StrokeEnd);
                    }
                    cursor = None;
                    last_cursor.0 = None;
                }
            }
            _ => {}
        }
    }
    // A stationary cursor adds nothing: its dab is already on the surface.
    if open_stroke.is_some() && !mouse_button.pressed(MouseButton::Left) {
        // Account for a host reset (e.g. focus loss) without a release message.
        sculpt_events.write(SculptEvent::StrokeEnd);
    }
}

/// Modifier keys held now, as sampled by the press that begins a stroke.
pub(super) fn stroke_modifiers(keys: Option<&ButtonInput<KeyCode>>) -> StrokeModifiers {
    let held = |pair| keys.is_some_and(|keys| keys.any_pressed(pair));
    let smooth = held([KeyCode::ShiftLeft, KeyCode::ShiftRight]);
    StrokeModifiers {
        invert: !smooth && held([KeyCode::ControlLeft, KeyCode::ControlRight]),
        smooth,
    }
}
