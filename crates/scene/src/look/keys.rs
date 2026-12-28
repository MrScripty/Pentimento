//! Keys for objects and lights, which only object mode has.

use super::commands::object_command;
use super::tell;
use bevy::prelude::*;
use pentimento_ipc::SceneObjectCommand;

pub(super) struct KeysPlugin;

impl Plugin for KeysPlugin {
    fn build(&self, app: &mut App) {
        // Native input is admitted in PreUpdate. The current frame must be
        // available before this system checks which route owns the keys.
        app.add_systems(Update, object_keys);
    }
}

fn command(code: KeyCode, ctrl: bool, shift: bool) -> Option<SceneObjectCommand> {
    match code {
        KeyCode::KeyZ if ctrl && shift => Some(SceneObjectCommand::Redo),
        KeyCode::KeyZ if ctrl => Some(SceneObjectCommand::Undo),
        KeyCode::KeyY if ctrl => Some(SceneObjectCommand::Redo),
        KeyCode::Delete if !ctrl => Some(SceneObjectCommand::Delete),
        KeyCode::KeyD if !ctrl && shift => Some(SceneObjectCommand::Duplicate),
        _ => None,
    }
}

/// The ordered stream calls here for each admitted object command. The
/// shortcut never interrupts a transform or acts on an inactive workspace.
pub(crate) fn object_key(world: &mut World, code: KeyCode, ctrl: bool, shift: bool) {
    let Some(command) = command(code, ctrl, shift) else {
        return;
    };
    let free = world
        .get_resource::<crate::GizmoState>()
        .is_some_and(|gizmo| gizmo.always_visible && !gizmo.is_active);
    if !free || crate::edit_mode::current(world) != pentimento_ipc::EditMode::None {
        return;
    }
    if let Err(message) = object_command(world, command) {
        tell(world, message);
    }
}

fn object_keys(world: &mut World) {
    if crate::frontend_input::native_scene_managed(world)
        || world
            .get_resource::<crate::FrontendInputBlockState>()
            .is_some_and(|b| b.blocks_keyboard())
    {
        return;
    }
    // Standalone hosts can use ordered keys without the sculpt plugin.
    let presses = world
        .get_resource::<crate::FrontendSceneKeyboardInput>()
        .and_then(|native| native.editing_keys(crate::project_generation(world)))
        .map(|events| {
            events
                .filter(|(_, m, _)| !m.alt && (!m.meta || cfg!(target_os = "macos")))
                .map(|(code, m, _)| (code, m.ctrl || m.meta, m.shift))
                .collect::<Vec<_>>()
        });
    if let Some(presses) = presses {
        for (code, ctrl, shift) in presses {
            object_key(world, code, ctrl, shift);
        }
        return;
    }
    let Some(keys) = world.get_resource::<ButtonInput<KeyCode>>() else {
        return;
    };
    let held = |pair: [KeyCode; 2]| keys.any_pressed(pair) || keys.any_just_released(pair);
    if held([KeyCode::AltLeft, KeyCode::AltRight]) {
        return;
    }
    let ctrl = held([KeyCode::ControlLeft, KeyCode::ControlRight]);
    let shift = held([KeyCode::ShiftLeft, KeyCode::ShiftRight]);
    if let Some(code) = [KeyCode::KeyZ, KeyCode::KeyY, KeyCode::Delete, KeyCode::KeyD]
        .into_iter()
        .find(|&key| keys.just_pressed(key) && command(key, ctrl, shift).is_some())
    {
        object_key(world, code, ctrl, shift);
    }
}
