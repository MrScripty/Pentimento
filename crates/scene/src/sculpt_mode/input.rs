//! Shortcuts and pointer input of sculpt mode.

use super::brush::configure_brush;
use super::native::{NativeSceneEvent, NativeSculptFrame};
use super::{BrushAdjustMode, SculptEvent, SculptState, SculptingData};
use crate::camera::MainCamera;
use crate::edit_mode::EditModeState;
use crate::frontend_input::{
    FrontendInputBlockState, FrontendSceneKeyboardInput, FrontendScenePointerInput,
};
use crate::paint_mode::StrokeIdGenerator;
use crate::sculpt_picking::{PointerView, Sight, StrokeTrace};
#[cfg(feature = "selection")]
use crate::selection::Selected;
use bevy::input::mouse::MouseButton;
use bevy::input::touch::TouchPhase;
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

/// What the pointer readers of one input route remember between frames.
#[derive(Default)]
pub(super) struct PointerMemory {
    generation: u64,
    cursor: Option<Vec2>,
    /// Pen or finger that draws. Others are ignored until it lifts.
    contact: Option<u64>,
    /// Cursor of a press beside the object, see `SculptState::approach`.
    approach: Option<Vec2>,
}

/// A mouse, pen or finger event that matters to a stroke.
enum Pointer {
    Move(Vec2, f32),
    Press(Option<Vec2>, f32),
    Release,
    Cancel,
    FocusLost,
}

impl PointerMemory {
    fn read(&mut self, event: &WindowEvent, window: Entity) -> Option<Pointer> {
        match event {
            WindowEvent::CursorMoved(event) if event.window == window && self.contact.is_none() => {
                self.cursor = Some(event.position);
                Some(Pointer::Move(event.position, 1.0))
            }
            WindowEvent::MouseButtonInput(event)
                if event.window == window
                    && event.button == MouseButton::Left
                    && self.contact.is_none() =>
            {
                Some(match event.state.is_pressed() {
                    true => Pointer::Press(self.cursor, 1.0),
                    false => Pointer::Release,
                })
            }
            WindowEvent::TouchInput(event) if event.window == window => {
                let started = event.phase == TouchPhase::Started && self.contact.is_none();
                if !started && self.contact != Some(event.id) {
                    return None;
                }
                let pressure = crate::touch_pressure(event.force);
                let valid = event.position.is_finite();
                match event.phase {
                    TouchPhase::Started | TouchPhase::Moved => {
                        self.contact = Some(event.id);
                        let pressure = pressure.filter(|_| valid)?;
                        self.cursor = Some(event.position);
                        Some(match started {
                            true => Pointer::Press(self.cursor, pressure),
                            false => Pointer::Move(event.position, pressure),
                        })
                    }
                    ended => {
                        self.contact = None;
                        self.cursor = None;
                        Some(match ended {
                            TouchPhase::Ended => Pointer::Release,
                            _ => Pointer::Cancel,
                        })
                    }
                }
            }
            WindowEvent::WindowFocused(event) if event.window == window && !event.focused => {
                self.cursor = None;
                self.contact = None;
                Some(Pointer::FocusLost)
            }
            _ => None,
        }
    }
}

/// Handle ordered pointer samples without dropping press/release-frame motion.
#[allow(clippy::too_many_arguments)]
pub(super) fn handle_sculpt_input(
    mouse_button: Res<ButtonInput<MouseButton>>,
    windows: Query<(Entity, &Window), With<PrimaryWindow>>,
    mut window_events: MessageReader<WindowEvent>,
    mut memory: Local<PointerMemory>,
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
                event => memory.read(event, window_entity).map(|event| match event {
                    Pointer::Move(position, pressure) => {
                        SculptEvent::NativePointerMove { position, pressure }
                    }
                    Pointer::Press(position, pressure) => SculptEvent::NativePointerPress {
                        position: position.or(frame.origin.2),
                        pressure,
                        stroke_id: stroke_id_gen.next(),
                    },
                    Pointer::Cancel => SculptEvent::StrokeCancel,
                    Pointer::Release | Pointer::FocusLost => SculptEvent::NativePointerRelease,
                }),
            };
            frame.events.push(NativeSceneEvent {
                raw: Some(event.clone()),
                sculpt,
            });
        }
        frame.events.push(NativeSceneEvent {
            raw: None,
            sculpt: Some(SculptEvent::NativeFrameEnd {
                left_down: mouse_button.pressed(MouseButton::Left) || memory.contact.is_some(),
            }),
        });
        return;
    }
    // Kept only while this function gets to its end.
    let mut approach = memory.approach.take();
    // If no movement occurred this frame, Window's position is a valid fallback
    // for a press. With later moves, its final position cannot identify origin.
    let moved = batch
        .iter()
        .any(|event| matches!(event, WindowEvent::CursorMoved(e) if e.window == window_entity));
    if memory.cursor.is_none() && !moved {
        memory.cursor = window.cursor_position();
    }
    let events: Vec<_> = batch
        .iter()
        .filter_map(|event| memory.read(event, window_entity))
        .collect();
    let held = mouse_button.pressed(MouseButton::Left) || memory.contact.is_some();

    if sculpt_state.suppress_left_until_release {
        if sculpt_state.current_stroke_id.is_some() {
            sculpt_events.write(SculptEvent::StrokeEnd);
        }
        if !held {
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
        displacement: sculpting_data.displacement.as_deref(),
    };

    // Event handling follows after this system, so a stroke started in this
    // batch is tracked locally until its queued Start/Move/End events execute.
    let mut open_stroke = sculpt_state.current_stroke_id;
    let mut focus_lost = false;
    let mut begin = |state: &mut SculptState, cursor, hit: Sight, pressure| {
        let stroke_id = stroke_id_gen.next();
        let grab = state.deformation_type.moves_freely()
            && !stroke_modifiers(keys.as_deref()).smooth
            && !sculpting_data.guides.is_drawing();
        let steady = state.stabilizer;
        state.trace = Some(StrokeTrace::new(stroke_id, cursor, hit, grab, steady));
        let start = SculptEvent::StrokeStart {
            world_pos: hit.position,
            normal: hit.normal,
            pressure,
            stroke_id,
        };
        (stroke_id, start)
    };
    for event in events {
        match event {
            Pointer::Move(cursor, pressure) => {
                if let Some(from) = approach {
                    approach = Some(cursor);
                    if let Some(entry) = view.reach(from, cursor, mesh)
                        && let Some(hit) = view.hit(entry, mesh)
                    {
                        let (id, start) = begin(&mut sculpt_state, entry, hit, pressure);
                        sculpt_events.write(start);
                        open_stroke = Some(id);
                        approach = None;
                    }
                }
                let radius = sampled_radius(&sculpt_state, &sculpting_data);
                let trace = sculpt_state.trace.as_mut();
                let Some(trace) = trace.filter(|t| Some(t.stroke_id) == open_stroke) else {
                    continue;
                };
                for cursor in trace.path(cursor, &view, radius) {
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
                        pressure,
                    });
                }
            }
            Pointer::Press(cursor, pressure) => {
                if open_stroke.is_none()
                    && !focus_lost
                    && sculpting_data.running.is_none()
                    && let Some(cursor) = cursor
                {
                    if let Some(hit) = view.hit(cursor, mesh) {
                        let (id, start) = begin(&mut sculpt_state, cursor, hit, pressure);
                        sculpt_events.write(start);
                        open_stroke = Some(id);
                    } else {
                        approach = Some(cursor);
                    }
                }
            }
            Pointer::Release | Pointer::Cancel | Pointer::FocusLost => {
                approach = None;
                focus_lost |= matches!(event, Pointer::FocusLost);
                if open_stroke.take().is_some() {
                    sculpt_events.write(match event {
                        Pointer::Cancel => SculptEvent::StrokeCancel,
                        _ => SculptEvent::StrokeEnd,
                    });
                }
            }
        }
    }
    memory.approach = approach.filter(|_| held);
    // A stationary cursor adds nothing: its dab is already on the surface.
    if open_stroke.is_some() && !held {
        // Account for a host reset (e.g. focus loss) without a release message.
        sculpt_events.write(SculptEvent::StrokeEnd);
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
