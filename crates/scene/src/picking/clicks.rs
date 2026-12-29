//! Resolve primary clicks where both button edges happened. Bevy dispatches
//! presses to this frame's hovered entities and releases to the previous
//! frame's. Neither set necessarily describes a click between two redraws.

use super::{ObjectPicker, RenderLayers};
use crate::{FrontendInputBlockState, FrontendScenePointerInput, camera::MainCamera};
use bevy::input::touch::TouchPhase;
use bevy::picking::prelude::{PointerButton, PointerClick};
use bevy::prelude::*;
use bevy::window::{PrimaryWindow, WindowEvent};

#[derive(Message, Clone)]
pub(crate) struct SceneClick {
    pub entity: Option<Entity>,
    pub position: Option<Vec3>,
    pub shift: bool,
}

#[derive(Default)]
pub(crate) struct Gesture {
    generation: u64,
    cursor: Option<Vec2>,
    press: Option<(Pointer, Option<Entity>)>,
}

#[derive(PartialEq, Eq, Clone, Copy)]
enum Pointer {
    Mouse,
    Contact(u64),
}

impl Gesture {
    fn edge(&mut self, event: &WindowEvent, window: Entity) -> Option<(Pointer, bool, Vec2)> {
        match event {
            WindowEvent::CursorMoved(e) if e.window == window => self.cursor = Some(e.position),
            WindowEvent::MouseButtonInput(e)
                if e.window == window && e.button == MouseButton::Left =>
            {
                return Some((Pointer::Mouse, e.state.is_pressed(), self.cursor?));
            }
            WindowEvent::TouchInput(e) if e.window == window => {
                let contact = Pointer::Contact(e.id);
                match e.phase {
                    TouchPhase::Started if self.press.is_none() => {
                        return Some((contact, true, e.position));
                    }
                    TouchPhase::Ended => return Some((contact, false, e.position)),
                    TouchPhase::Canceled if self.press.is_some_and(|(p, _)| p == contact) => {
                        self.press = None
                    }
                    _ => {}
                }
            }
            WindowEvent::CursorLeft(e) if e.window == window => self.cancel(),
            WindowEvent::WindowFocused(e) if e.window == window && !e.focused => self.cancel(),
            WindowEvent::KeyboardFocusLost(_) => self.cancel(),
            _ => {}
        }
        None
    }

    fn cancel(&mut self) {
        self.cursor = None;
        self.press = None;
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn resolve(
    mut raw: MessageReader<WindowEvent>,
    mut pointer: MessageReader<PointerClick>,
    admitted: Option<Res<FrontendScenePointerInput>>,
    blocks: Res<FrontendInputBlockState>,
    keys: Res<ButtonInput<KeyCode>>,
    project: Option<Res<crate::project::ProjectState>>,
    windows: Query<(Entity, &Window), With<PrimaryWindow>>,
    cameras: Query<(&Camera, &GlobalTransform, Option<&RenderLayers>), With<MainCamera>>,
    mut picker: ObjectPicker,
    mut gesture: Local<Gesture>,
    mut clicks: MessageWriter<SceneClick>,
) {
    let generation = project.as_ref().map_or(0, |p| p.generation());
    if gesture.generation != generation {
        gesture.cancel();
        gesture.generation = generation;
    }
    let Ok((id, window)) = windows.single() else {
        raw.clear();
        pointer.clear();
        gesture.cancel();
        return;
    };
    // Native hosts split the batch at panel boundaries. Browser canvas
    // events arrive directly, with no native adapter.
    let events: Vec<_> = if let Some(frame) = admitted.as_deref() {
        raw.clear();
        let Some(batch) = frame.events(id) else {
            gesture.cancel();
            pointer.clear();
            return;
        };
        batch.iter().collect()
    } else if blocks.blocks_pointer() {
        raw.clear();
        pointer.clear();
        gesture.cancel();
        return;
    } else {
        raw.read().collect()
    };
    let shifts = [KeyCode::ShiftLeft, KeyCode::ShiftRight];
    // Keep support for embedded hosts that only deliver Bevy pointer events.
    if events.is_empty() {
        if admitted.is_some() {
            pointer.clear();
            return;
        }
        for event in pointer
            .read()
            .filter(|e| e.button == PointerButton::Primary)
        {
            clicks.write(SceneClick {
                entity: Some(event.entity),
                position: event.hit.position,
                shift: keys.any_pressed(shifts),
            });
        }
        return;
    }
    pointer.clear();
    let Ok((camera, view, layers)) = cameras.single() else {
        gesture.cancel();
        return;
    };
    if !events
        .iter()
        .any(|event| matches!(event, WindowEvent::CursorMoved(e) if e.window == id))
    {
        gesture.cursor = window.cursor_position().or(gesture.cursor);
    }
    let mut held = shifts.map(|key| {
        events
            .iter()
            .find_map(|event| match event {
                WindowEvent::KeyboardInput(e)
                    if e.window == id && e.key_code == key && !e.repeat =>
                {
                    Some(!e.state.is_pressed())
                }
                _ => None,
            })
            .unwrap_or_else(|| keys.pressed(key))
    });

    for event in events {
        if let WindowEvent::KeyboardInput(key) = event
            && key.window == id
            && let Some(index) = shifts.iter().position(|&k| k == key.key_code)
        {
            held[index] = key.state.is_pressed();
        }
        let Some((device, pressed, position)) = gesture.edge(event, id) else {
            continue;
        };
        if gesture.press.is_some_and(|(owner, _)| owner != device)
            || (!pressed && gesture.press.is_none())
        {
            continue;
        }
        let Ok(ray) = camera.viewport_to_world(view, position) else {
            gesture.cancel();
            continue;
        };
        let hit = picker
            .hits(ray, layers)
            .into_iter()
            .min_by(|a, b| a.1.total_cmp(&b.1));
        let entity = hit.map(|h| h.0);
        if pressed {
            gesture.press = Some((device, entity));
        } else if gesture.press.take() == Some((device, entity)) {
            clicks.write(SceneClick {
                entity,
                position: hit.map(|h| h.2),
                shift: held[0] || held[1],
            });
        }
    }
}
