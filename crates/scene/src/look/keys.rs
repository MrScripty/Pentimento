//! Keys for objects and lights, which only object mode has.

use super::commands::object_command;
use super::tell;
use bevy::prelude::*;
use pentimento_ipc::SceneObjectCommand;

pub(super) struct KeysPlugin;

impl Plugin for KeysPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(PreUpdate, object_keys.after(bevy::input::InputSystems));
    }
}

fn object_keys(world: &mut World) {
    let Some(keys) = world.get_resource::<ButtonInput<KeyCode>>() else {
        return;
    };
    if keys.get_just_pressed().next().is_none() {
        return;
    }
    // A quick press may end in the frame that it began in.
    let held = |pair: [KeyCode; 2]| keys.any_pressed(pair) || keys.any_just_released(pair);
    let ctrl = held([KeyCode::ControlLeft, KeyCode::ControlRight]);
    let shift = held([KeyCode::ShiftLeft, KeyCode::ShiftRight]);
    let command = if ctrl && keys.just_pressed(KeyCode::KeyZ) {
        match shift {
            true => SceneObjectCommand::Redo,
            false => SceneObjectCommand::Undo,
        }
    } else if ctrl && keys.just_pressed(KeyCode::KeyY) {
        SceneObjectCommand::Redo
    } else if !ctrl && keys.just_pressed(KeyCode::Delete) {
        SceneObjectCommand::Delete
    } else if !ctrl && shift && keys.just_pressed(KeyCode::KeyD) {
        SceneObjectCommand::Duplicate
    } else {
        return;
    };
    let blocked = world
        .get_resource::<crate::FrontendInputBlockState>()
        .is_some_and(|blocks| blocks.blocks_keyboard());
    // Brushes have an undo of their own, and a move ends before anything else.
    let free = world
        .get_resource::<crate::GizmoState>()
        .is_some_and(|gizmo| gizmo.always_visible && !gizmo.is_active);
    let object = crate::edit_mode::current(world) == pentimento_ipc::EditMode::None;
    if blocked || !free || !object {
        return;
    }
    if let Err(message) = object_command(world, command) {
        tell(world, message);
    }
}
