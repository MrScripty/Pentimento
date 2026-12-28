//! Frontend-owned input arbitration state.
//!
//! Native frontends can use this resource to prevent viewport systems from
//! reacting while UI widgets own pointer or keyboard focus.

use bevy::prelude::*;

pub(crate) mod brush;

/// A native frontend's per-frame, chronologically arbitrated scene input.
/// UI-owned gestures never enter this stream; a scene gesture entering UI or
/// losing focus receives an explicit closing event. Global blocking flags
/// remain conservative for scene systems that do not consume this stream.
#[derive(Resource, Default)]
pub struct FrontendScenePointerInput {
    batch: Option<(Entity, Vec<bevy::window::WindowEvent>)>,
    canvas_history: Option<Vec<NativeCanvasHistoryInput>>,
}

/// A resolved shortcut bound to its admitted canvas and position in the native
/// event stream. Modifiers must be resolved before later key releases or focus
/// changes alter the frame-final state.
#[derive(Clone, Copy)]
pub struct NativeCanvasHistoryInput {
    pub event_index: usize,
    pub plane_entity: Entity,
    pub redo: bool,
}

impl FrontendScenePointerInput {
    /// Start a newly produced frame; unlike mid-frame invalidation, this also
    /// releases the prior frame's history ownership marker.
    pub fn begin_frame(&mut self) {
        self.batch = None;
        self.canvas_history = None;
    }
    pub fn publish(&mut self, window: Entity, events: Vec<bevy::window::WindowEvent>) {
        self.batch = Some((window, events));
        self.canvas_history = None;
    }
    /// Native Canvas history is consumed alongside pointer lifecycle events,
    /// rather than mutating the pipeline before its queued release can settle.
    pub fn publish_with_canvas_history(
        &mut self,
        window: Entity,
        events: Vec<bevy::window::WindowEvent>,
        history: Vec<NativeCanvasHistoryInput>,
    ) {
        self.publish(window, events);
        self.canvas_history = Some(history);
    }
    pub fn owns_canvas_history(&self) -> bool {
        self.canvas_history.is_some()
    }
    pub(crate) fn canvas_history(&self) -> &[NativeCanvasHistoryInput] {
        self.canvas_history.as_deref().unwrap_or(&[])
    }
    /// A backend switch cannot reinterpret a prefix already admitted by native input.
    pub fn has_scene_press(&self) -> bool {
        self.batch.as_ref().is_some_and(|(_, events)| {
            events.iter().any(|e| match e {
                bevy::window::WindowEvent::MouseButtonInput(e) => e.state.is_pressed(),
                bevy::window::WindowEvent::TouchInput(e) => {
                    e.phase == bevy::input::touch::TouchPhase::Started
                }
                _ => false,
            })
        })
    }
    pub fn clear(&mut self) {
        self.batch = None;
        // Discard the intents without handing their typed keys back to the
        // legacy hotkey reader later in this same frame (e.g. after Open).
        if let Some(history) = &mut self.canvas_history {
            history.clear();
        }
    }
    pub fn events(&self, window: Entity) -> Option<&[bevy::window::WindowEvent]> {
        self.batch
            .as_ref()
            .filter(|(owner, _)| *owner == window)
            .map(|(_, events)| events.as_slice())
    }
}

/// Native frontend's admitted keys for one frame, with modifiers at each event.
/// Published egui frames are authoritative even when empty. Other frontends
/// retain their existing raw-input route. Document replacement invalidates the
/// frame. Cursor origins travel with keys so later movement cannot rewrite F.
#[derive(Resource, Default)]
pub struct FrontendSceneKeyboardInput {
    generation: u64,
    enabled: bool,
    events: Vec<(pentimento_ipc::KeyboardEvent, Option<Vec2>)>,
    pointer_origin: (bool, bool, Option<Vec2>),
}
impl FrontendSceneKeyboardInput {
    pub fn begin_frame(&mut self, generation: u64, enabled: bool) {
        self.generation = generation;
        self.enabled = enabled;
        self.events.clear();
    }
    /// The native producer supplies only admitted, nonrepeat events.
    pub fn push(&mut self, event: pentimento_ipc::KeyboardEvent, cursor: Option<Vec2>) {
        self.events.push((event, cursor));
    }
    pub fn set_pointer_origin(&mut self, focused: bool, left_down: bool, cursor: Option<Vec2>) {
        self.pointer_origin = (focused, left_down, cursor);
    }
    pub(crate) fn pointer_origin(&self) -> (bool, bool, Option<Vec2>) {
        self.pointer_origin
    }
    /// Physical keys used by object and mesh editing, in event order. An
    /// empty admitted sequence still owns the frame (e.g. typing in a field).
    pub(crate) fn editing_keys(
        &self,
        generation: u64,
    ) -> Option<impl Iterator<Item = (KeyCode, &pentimento_ipc::Modifiers, Option<Vec2>)>> {
        Some(
            self.events(generation)?
                .iter()
                .filter_map(|(event, cursor)| {
                    if !event.pressed || event.modifiers.alt_graph {
                        return None;
                    }
                    // Key names in the IPC contract are the Bevy physical codes.
                    // Ignore unrelated keys, including standalone modifiers.
                    macro_rules! physical {
                        ($($key:ident),+ $(,)?) => {
                            match event.code.as_str() {
                                $(stringify!($key) => KeyCode::$key,)+
                                _ => return None,
                            }
                        };
                    }
                    let key = physical!(
                        KeyA,
                        KeyB,
                        KeyC,
                        KeyD,
                        KeyE,
                        KeyF,
                        KeyG,
                        KeyH,
                        KeyI,
                        KeyJ,
                        KeyK,
                        KeyL,
                        KeyM,
                        KeyN,
                        KeyO,
                        KeyP,
                        KeyQ,
                        KeyR,
                        KeyS,
                        KeyT,
                        KeyU,
                        KeyV,
                        KeyW,
                        KeyX,
                        KeyY,
                        KeyZ,
                        Digit0,
                        Digit1,
                        Digit2,
                        Digit3,
                        Digit4,
                        Digit5,
                        Digit6,
                        Digit7,
                        Digit8,
                        Digit9,
                        Numpad0,
                        Numpad1,
                        Numpad2,
                        Numpad3,
                        Numpad4,
                        Numpad5,
                        Numpad6,
                        Numpad7,
                        Numpad8,
                        Numpad9,
                        Backspace,
                        Comma,
                        Delete,
                        Enter,
                        Equal,
                        Escape,
                        Minus,
                        NumpadAdd,
                        NumpadComma,
                        NumpadDecimal,
                        NumpadEnter,
                        NumpadSubtract,
                        Period,
                        Space,
                        Tab,
                    );
                    Some((key, &event.modifiers, *cursor))
                }),
        )
    }
    pub fn events(
        &self,
        generation: u64,
    ) -> Option<&[(pentimento_ipc::KeyboardEvent, Option<Vec2>)]> {
        self.enabled.then_some({
            if self.generation == generation {
                self.events.as_slice()
            } else {
                &[]
            }
        })
    }
}

/// Keyboard input shared by mode switches, cameras and the transform gizmo.
#[derive(bevy::ecs::system::SystemParam)]
pub(crate) struct ModeKeys<'w> {
    raw: Res<'w, ButtonInput<KeyCode>>,
    native: Option<Res<'w, FrontendSceneKeyboardInput>>,
    project: Option<Res<'w, crate::project::ProjectState>>,
}
impl ModeKeys<'_> {
    /// Visit plain and Shift shortcuts in admission order. Hosts that have
    /// only frame state cannot tell which key a released modifier belonged to.
    pub(crate) fn shortcuts(&self, keys: &[KeyCode], mut visit: impl FnMut(KeyCode, bool)) {
        let generation = self.project.as_ref().map_or(0, |p| p.generation());
        if let Some(events) = self
            .native
            .as_ref()
            .and_then(|n| n.editing_keys(generation))
        {
            for (key, m, _) in events {
                if !m.ctrl && !m.meta && !m.alt && keys.contains(&key) {
                    visit(key, m.shift);
                }
            }
            return;
        }
        let held =
            |pair: [KeyCode; 2]| self.raw.any_pressed(pair) || self.raw.any_just_released(pair);
        if held([KeyCode::ControlLeft, KeyCode::ControlRight])
            || held([KeyCode::SuperLeft, KeyCode::SuperRight])
            || held([KeyCode::AltLeft, KeyCode::AltRight])
        {
            return;
        }
        let shift = held([KeyCode::ShiftLeft, KeyCode::ShiftRight]);
        for &key in keys {
            if self.raw.just_pressed(key) {
                visit(key, shift);
            }
        }
    }

    pub(crate) fn plain_tab(&self) -> bool {
        let mut pressed = false;
        self.shortcuts(&[KeyCode::Tab], |_, shift| pressed |= !shift);
        pressed
    }
}

/// Scene's native event dispatcher owns history when Sculpt is compiled in.
/// Prevents a key spanning a mode transition from reaching two brush owners.
#[derive(Resource, Default)]
pub struct NativeSceneHistoryOwner;

/// Private override used only while dispatching one admitted native segment.
/// Never rewrites the public input frame, Window or global ButtonInput state.
#[derive(Resource)]
pub(crate) struct NativePointerSegment {
    pub events: Vec<bevy::window::WindowEvent>,
    pub focused: bool,
    pub left_down: bool,
    pub cursor: Option<Vec2>,
    pub finish: bool,
    pub sampled: bool,
    pub reset_direct_contact: bool,
}

pub(crate) fn native_scene_managed(world: &World) -> bool {
    world.contains_resource::<NativeSceneHistoryOwner>()
        && world
            .get_resource::<FrontendSceneKeyboardInput>()
            .is_some_and(|input| input.events(crate::project_generation(world)).is_some())
}

/// Generic input blocking flags owned by the active frontend integration.
#[derive(Resource, Debug, Clone, Copy, Default)]
pub struct FrontendInputBlockState {
    /// Prevent viewport and scene systems from consuming pointer input.
    pub block_pointer: bool,
    /// Prevent viewport and scene systems from consuming keyboard input.
    pub block_keyboard: bool,
}

impl FrontendInputBlockState {
    /// Returns true when scene systems should ignore pointer input.
    pub fn blocks_pointer(self) -> bool {
        self.block_pointer
    }

    /// Returns true when scene systems should ignore keyboard input.
    pub fn blocks_keyboard(self) -> bool {
        self.block_keyboard
    }
}

/// Browser-owned rectangles in webview coordinates; native and WASM hosts can
/// block viewport input before forwarding a click into an interactive widget.
#[derive(Resource, Default)]
pub struct FrontendUiLayout {
    pub regions: Vec<pentimento_ipc::LayoutRegion>,
    pub received: bool,
    pub pointer_captured: bool,
}

impl FrontendUiLayout {
    pub fn update_pointer(&mut self, x: f32, y: f32, down: bool, just_pressed: bool) -> bool {
        let over_ui = self
            .regions
            .iter()
            .any(|r| x >= r.x && y >= r.y && x < r.x + r.width && y < r.y + r.height);
        if just_pressed && over_ui {
            self.pointer_captured = true;
        }
        let blocked = over_ui || self.pointer_captured;
        if !down {
            self.pointer_captured = false;
        }
        blocked
    }
}

/// Pressure supplied by Bevy/winit. Missing force is the ordinary full-pressure
/// pointer fallback; malformed supplied force is rejected, never promoted to 1.
pub fn touch_pressure(force: Option<bevy::input::touch::ForceTouch>) -> Option<f32> {
    use bevy::input::touch::ForceTouch;
    let pressure = match force {
        None => 1.,
        Some(ForceTouch::Normalized(value)) => value,
        Some(ForceTouch::Calibrated {
            force,
            max_possible_force,
            ..
        }) => {
            if !force.is_finite() || !max_possible_force.is_finite() || max_possible_force <= 0. {
                return None;
            }
            force / max_possible_force
        }
    };
    (pressure.is_finite() && (0.0..=1.0).contains(&pressure)).then_some(pressure as f32)
}

#[cfg(all(test, feature = "selection"))]
pub(crate) fn native_press(app: &mut App, events: &[(KeyCode, pentimento_ipc::Modifiers)]) {
    let world = app.world_mut();
    let mut native = crate::FrontendSceneKeyboardInput::default();
    native.begin_frame(crate::project_generation(world), true);
    let mut raw = world.resource_mut::<ButtonInput<KeyCode>>();
    raw.reset_all();
    for (key, modifiers) in events {
        // Press and release the entire chord before the next update.
        if modifiers.ctrl {
            raw.press(KeyCode::ControlLeft);
        }
        if modifiers.meta {
            raw.press(KeyCode::SuperLeft);
        }
        if modifiers.shift {
            raw.press(KeyCode::ShiftLeft);
        }
        raw.press(*key);
        raw.release_all();
        native.push(
            pentimento_ipc::KeyboardEvent {
                code: format!("{key:?}"),
                key: String::new(),
                text: None,
                pressed: true,
                modifiers: modifiers.clone(),
            },
            None,
        );
    }
    world.insert_resource(native);
    app.update();
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_canvas_history_is_cleared_without_replaying_legacy_keys() {
        let mut input = FrontendScenePointerInput::default();
        input.publish_with_canvas_history(
            Entity::PLACEHOLDER,
            vec![],
            vec![NativeCanvasHistoryInput {
                event_index: 0,
                plane_entity: Entity::PLACEHOLDER,
                redo: true,
            }],
        );
        assert!(input.owns_canvas_history());
        input.clear();
        assert!(input.events(Entity::PLACEHOLDER).is_none());
        assert!(input.canvas_history().is_empty());
        assert!(input.owns_canvas_history());
        input.begin_frame();
        assert!(!input.owns_canvas_history());
        input.publish(Entity::PLACEHOLDER, vec![]);
        assert!(!input.owns_canvas_history());
    }

    #[test]
    fn widget_drag_stays_captured_until_release() {
        let mut layout = FrontendUiLayout {
            regions: vec![pentimento_ipc::LayoutRegion {
                id: "brush".into(),
                x: 10.0,
                y: 10.0,
                width: 20.0,
                height: 20.0,
                z_index: 1,
                accepts_keyboard: true,
            }],
            received: true,
            ..default()
        };
        assert!(layout.update_pointer(15.0, 15.0, true, true));
        assert!(layout.update_pointer(200.0, 200.0, true, false));
        assert!(layout.update_pointer(200.0, 200.0, false, false));
        assert!(!layout.update_pointer(200.0, 200.0, false, false));
    }
}
