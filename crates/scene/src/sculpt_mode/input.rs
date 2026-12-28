//! Shortcuts and pointer input of sculpt mode.

use super::brush::configure_brush;
use super::native::{NativeAction, NativeSceneEvent, NativeSculptFrame};
use super::{BrushAdjustMode, SculptEvent, SculptState, SculptingData};
use crate::edit_mode::EditModeState;
use crate::frontend_input::brush::{BrushPointer, Sample as Pointer};
use crate::frontend_input::{
    FrontendInputBlockState, FrontendSceneKeyboardInput, FrontendScenePointerInput,
};
use crate::paint_mode::StrokeIdGenerator;
#[cfg(feature = "selection")]
use crate::selection::Selected;
use bevy::input::mouse::MouseButton;
use bevy::prelude::*;
use bevy::window::{PrimaryWindow, WindowEvent};
use pentimento_ipc::EditMode;
use sculpting::StrokeModifiers;

/// Whether a modifier was down during this frame. A quick shortcut can be pressed
/// and released again before the frame is handled.
pub(super) fn held(keys: &ButtonInput<KeyCode>, either: [KeyCode; 2]) -> bool {
    keys.any_pressed(either) || keys.any_just_released(either)
}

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
    let ctrl = held(&key_input, [KeyCode::ControlLeft, KeyCode::ControlRight]);
    let tab = key_input.just_pressed(KeyCode::Tab);
    if edit_mode.mode == EditMode::Sculpt {
        if key_input.just_pressed(KeyCode::Escape) {
            events.write(SculptEvent::StrokeCancel);
        }
        if ctrl && key_input.just_pressed(KeyCode::KeyZ) {
            let shift = held(&key_input, [KeyCode::ShiftLeft, KeyCode::ShiftRight]);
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
#[allow(clippy::too_many_arguments)]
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
    if native_keys
        .as_ref()
        .and_then(|input| input.events(generation))
        .is_some()
    {
        return;
    }
    if input_blocks.blocks_keyboard() || input_blocks.blocks_pointer() {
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
    let shift = held(&key_input, [KeyCode::ShiftLeft, KeyCode::ShiftRight]);

    if sculpt_state.adjust_mode == BrushAdjustMode::None {
        if key_input.just_pressed(KeyCode::KeyF) {
            let mode = if shift {
                BrushAdjustMode::Strength
            } else {
                BrushAdjustMode::Radius
            };
            sculpt_state.begin_adjust(mode, cursor_pos);
        }
        return;
    }
    if key_input.just_pressed(KeyCode::Escape) {
        sculpt_state.cancel_adjust();
    } else if key_input.just_pressed(KeyCode::Enter) || mouse_button.just_pressed(MouseButton::Left)
    {
        // The next chained system sees this same ButtonInput. Keep the
        // confirmation press consumed until release, even after this mode ends.
        sculpt_state.suppress_left_until_release = mouse_button.just_pressed(MouseButton::Left);
        sculpt_state.end_adjust();
    } else if let Some(cursor) = cursor_pos {
        sculpt_state.adjust_to(cursor);
    }
    if let Some(pipeline) = &mut sculpting_data.pipeline {
        configure_brush(&sculpt_state, pipeline);
    }
}

fn native_shortcut(
    code: KeyCode,
    key: &pentimento_ipc::KeyboardEvent,
    cursor: Option<Vec2>,
    selected: Option<Entity>,
) -> Option<NativeAction> {
    let m = &key.modifiers;
    if !key.pressed {
        return None;
    }
    let command = m.ctrl || (cfg!(target_os = "macos") && m.meta);
    let event = match code {
        KeyCode::Escape => SculptEvent::KeyboardCancel,
        KeyCode::Enter | KeyCode::NumpadEnter => SculptEvent::KeyboardAdjustConfirm,
        _ if m.alt_graph || m.alt => return None,
        KeyCode::KeyZ if command => {
            if m.shift {
                SculptEvent::KeyboardRedo
            } else {
                SculptEvent::KeyboardUndo
            }
        }
        KeyCode::KeyY if command => SculptEvent::KeyboardRedo,
        KeyCode::Tab if m.ctrl => SculptEvent::KeyboardToggle { entity: selected },
        KeyCode::Tab if m.shift && !m.meta => SculptEvent::KeyboardPaintToggle,
        _ if m.ctrl || m.meta => return None,
        KeyCode::ShiftLeft | KeyCode::ShiftRight | KeyCode::Tab => return None,
        _ => {
            return Some(NativeAction::Shortcut {
                code,
                shift: m.shift,
                cursor,
            });
        }
    };
    Some(NativeAction::Command(event))
}

/// What the pointer readers of one input route remember between frames.
#[derive(Default)]
pub(super) struct PointerMemory {
    generation: u64,
    brush: BrushPointer,
    /// Includes an initial press beside the object, which can land later.
    dragging: bool,
}

/// Handle ordered pointer samples without dropping press/release-frame motion.
#[allow(clippy::too_many_arguments)]
pub(super) fn handle_sculpt_input(
    mouse_button: Res<ButtonInput<MouseButton>>,
    windows: Query<(Entity, &Window), With<PrimaryWindow>>,
    mut window_events: MessageReader<WindowEvent>,
    mut memory: Local<PointerMemory>,
    project: Option<Res<crate::project::ProjectState>>,
    mut sculpt_state: ResMut<SculptState>,
    mut stroke_id_gen: ResMut<StrokeIdGenerator>,
    mut sculpt_events: MessageWriter<SculptEvent>,
    input_blocks: Res<FrontendInputBlockState>,
    native_keys: Option<Res<FrontendSceneKeyboardInput>>,
    admitted_pointer: Option<Res<FrontendScenePointerInput>>,
    selected_meshes: Query<Entity, (With<Selected>, With<Mesh3d>)>,
    mut native_frame: Option<ResMut<NativeSculptFrame>>,
) {
    let generation = project.as_ref().map_or(0, |p| p.generation);
    if let Some(frame) = native_frame.as_mut() {
        frame.events.clear();
        frame.generation = generation;
    }
    if memory.generation != generation {
        *memory = PointerMemory {
            generation,
            ..default()
        };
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
            sculpt: Some(NativeAction::Command(SculptEvent::NativeFrameBegin {
                generation,
            })),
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
                        native_shortcut(event.key_code, key, *cursor, selected_meshes.single().ok())
                    })
                }
                event => memory
                    .brush
                    .read(event, window_entity)
                    .map(NativeAction::Pointer),
            };
            frame.events.push(NativeSceneEvent {
                raw: Some(event.clone()),
                sculpt,
            });
        }
        frame.events.push(NativeSceneEvent {
            raw: None,
            sculpt: Some(NativeAction::Command(SculptEvent::NativeFrameEnd {
                left_down: mouse_button.pressed(MouseButton::Left) || memory.brush.contact(),
            })),
        });
        return;
    }
    // Dioxus and CEF arbitrate UI gestures before scene input too.
    // Preserve admitted samples when the cursor later enters a panel.
    let admitted = admitted_pointer
        .as_ref()
        .and_then(|frame| frame.events(window_entity));
    let batch = admitted.unwrap_or(&batch);
    // If no movement occurred this frame, Window's position is a valid fallback
    // for a press. With later moves, its final position cannot identify origin.
    let moved = batch
        .iter()
        .any(|event| matches!(event, WindowEvent::CursorMoved(e) if e.window == window_entity));
    if memory.brush.cursor.is_none() && !moved {
        memory.brush.cursor = window.cursor_position();
    }
    let events: Vec<_> = batch
        .iter()
        .filter_map(|event| memory.brush.read(event, window_entity))
        .collect();
    let held = mouse_button.pressed(MouseButton::Left) || memory.brush.contact();

    if sculpt_state.suppress_left_until_release {
        memory.dragging = false;
        if sculpt_state.current_stroke_id.is_some() {
            sculpt_events.write(SculptEvent::StrokeEnd);
        }
        if !held {
            sculpt_state.suppress_left_until_release = false;
        }
        return;
    }
    if (admitted.is_none() && input_blocks.blocks_pointer()) || !window.focused {
        if memory.dragging {
            sculpt_events.write(SculptEvent::NativePointerRelease);
            memory.dragging = false;
        }
        return;
    }
    if !sculpt_state.active || sculpt_state.adjust_mode != BrushAdjustMode::None {
        memory.dragging = false;
        return;
    }
    // A sample must hit the surface left by the previous sample, even
    // when the browser delivers the whole gesture between redraws.
    for event in events {
        match event {
            Pointer::Press(..) => memory.dragging = true,
            _ if !memory.dragging => continue,
            Pointer::Move(..) => {}
            _ => memory.dragging = false,
        }
        sculpt_events.write(pointer_action(event, None, &mut stroke_id_gen));
    }
    if memory.dragging && !held {
        // A host reset can lift the pointer without a release message.
        memory.dragging = false;
        sculpt_events.write(SculptEvent::NativePointerRelease);
    }
}

pub(super) fn pointer_action(
    sample: Pointer,
    origin: Option<Vec2>,
    ids: &mut StrokeIdGenerator,
) -> SculptEvent {
    match sample {
        Pointer::Move(position, pressure) => SculptEvent::NativePointerMove { position, pressure },
        Pointer::Press(position, pressure) => SculptEvent::NativePointerPress {
            position: position.or(origin),
            pressure,
            stroke_id: ids.next(),
        },
        Pointer::Cancel => SculptEvent::StrokeCancel,
        Pointer::Release | Pointer::FocusLost => SculptEvent::NativePointerRelease,
    }
}

/// Size of what follows the pointer, which decides how close its samples lie. A guide
/// is as fine as the pointer.
pub(super) fn sampled_radius(state: &SculptState, data: &SculptingData) -> f32 {
    match data.guides.is_drawing() {
        true => 0.0,
        false => state.brush_radius,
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
