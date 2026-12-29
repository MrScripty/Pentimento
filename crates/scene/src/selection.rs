//! Object selection system
//!
//! Provides click-to-select functionality for 3D objects.
//! The object under the pointer comes from the `picking` module.
//! Outline rendering is handled by the separate outline module.

use crate::picking::clicks::{self, SceneClick};
#[cfg(feature = "sculpting")]
use bevy::ecs::message::Messages;
use bevy::prelude::*;

use crate::paint_mode::PaintMode;

/// Marker component for selectable objects
#[derive(Component)]
pub struct Selectable {
    /// Unique identifier for this object
    pub id: String,
}

/// Marker component for currently selected objects
#[derive(Component)]
pub struct Selected;

/// Resource tracking current selection
#[derive(Resource, Default)]
pub struct SelectionState {
    /// IDs of currently selected objects
    pub selected_ids: Vec<String>,
}

/// Plugin for object selection
pub struct SelectionPlugin;

impl Plugin for SelectionPlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins(crate::picking::ObjectPickingPlugin)
            .init_resource::<SelectionState>()
            .add_message::<SceneClick>()
            .add_systems(Update, (clicks::resolve, handle_click_selection).chain());
    }
}

/// Clear the selection, retaining its order for an undo step.
pub(crate) fn take(world: &mut World) -> Vec<Entity> {
    let mut selected: Vec<Entity> = world
        .query_filtered::<Entity, With<Selected>>()
        .iter(world)
        .collect();
    if selected.len() > 1
        && let Some(state) = world.get_resource::<SelectionState>()
    {
        let order: std::collections::HashMap<_, _> = state
            .selected_ids
            .iter()
            .enumerate()
            .map(|(i, id)| (id.as_str(), i))
            .collect();
        selected.sort_by_key(|&e| {
            world
                .get::<Selectable>(e)
                .and_then(|s| order.get(s.id.as_str()).copied())
                .unwrap_or(usize::MAX)
        });
    }
    for &entity in &selected {
        world.entity_mut(entity).remove::<Selected>();
    }
    if let Some(mut state) = world.get_resource_mut::<SelectionState>() {
        state.selected_ids.clear();
    }
    selected
}

#[cfg(any(test, feature = "atmosphere"))]
pub(crate) fn clear(world: &mut World) {
    take(world);
}

/// Let the user select an object, or add it to the selection at once.
pub(crate) fn register(world: &mut World, entity: Entity, id: String, select: bool) {
    if select {
        world.entity_mut(entity).insert(Selected);
        if let Some(mut state) = world.get_resource_mut::<SelectionState>() {
            state.selected_ids.push(id.clone());
        }
    }
    world.entity_mut(entity).insert(Selectable { id });
}

/// Add an object to the selection if it can be selected.
#[cfg(any(feature = "atmosphere", feature = "mesh_editing"))]
pub(crate) fn add(world: &mut World, entity: Entity) {
    if world.get::<Selected>(entity).is_some()
        || world
            .get::<bevy::ecs::entity_disabling::Disabled>(entity)
            .is_some()
    {
        return;
    }
    let Some(id) = world.get::<Selectable>(entity).map(|s| s.id.clone()) else {
        return;
    };
    world.entity_mut(entity).insert(Selected);
    if let Some(mut state) = world.get_resource_mut::<SelectionState>() {
        state.selected_ids.push(id);
    }
}

/// Handle click events for selection using Pointer events
pub(crate) fn handle_click_selection(
    mut commands: Commands,
    mut selection: ResMut<SelectionState>,
    mut click_events: MessageReader<SceneClick>,
    selected_query: Query<(Entity, &Selectable), With<Selected>>,
    all_selectable: Query<(Entity, &Selectable)>,
    paint_mode: Res<PaintMode>,
    edit_mode: Res<crate::EditModeState>,
    #[cfg(feature = "sculpting")] mut sculpt_events: Option<ResMut<Messages<crate::SculptEvent>>>,
) {
    // Clicking another object goes on sculpting there.
    #[cfg(feature = "sculpting")]
    if edit_mode.mode == pentimento_ipc::EditMode::Sculpt
        && !paint_mode.active
        && let Some(sculpted) = edit_mode.target_entity
    {
        let clicked = click_events
            .read()
            .last()
            .and_then(|event| all_selectable.get(event.entity?).ok())
            .filter(|(entity, _)| *entity != sculpted);
        if let (Some((entity, selectable)), Some(events)) = (clicked, sculpt_events.as_mut()) {
            for (selected, _) in &selected_query {
                commands.entity(selected).remove::<Selected>();
            }
            commands.entity(entity).insert(Selected);
            selection.selected_ids = vec![selectable.id.clone()];
            events.write(crate::SculptEvent::Exit);
            events.write(crate::SculptEvent::Enter { entity });
        }
        return;
    }

    // A brush owns its target until explicit exit. Discard these clicks rather
    // than replaying them as selection changes once the brush mode ends. In mesh edit
    // mode clicks select parts of the object.
    let editing = matches!(
        edit_mode.mode,
        pentimento_ipc::EditMode::Sculpt | pentimento_ipc::EditMode::MeshEdit
    );
    if paint_mode.active || editing {
        click_events.clear();
        return;
    }
    let mut clicks = click_events.read().peekable();
    if clicks.peek().is_none() {
        return;
    }

    // Commands are deferred until this system finishes. Track the changes
    // within the frame too, including repeated Shift-clicks on one object.
    let mut selected: bevy::platform::collections::HashSet<_> =
        selected_query.iter().map(|(entity, _)| entity).collect();
    for click in clicks {
        let hit = click.entity.and_then(|e| all_selectable.get(e).ok());
        if !click.shift {
            for entity in selected.drain() {
                if hit.is_none_or(|(current, _)| current != entity) {
                    commands.entity(entity).remove::<Selected>();
                }
            }
            selection.selected_ids.clear();
        }
        if let Some((entity, selectable)) = hit {
            if selected.insert(entity) {
                commands.entity(entity).insert(Selected);
                selection.selected_ids.push(selectable.id.clone());
            } else {
                selected.remove(&entity);
                commands.entity(entity).remove::<Selected>();
                selection.selected_ids.retain(|id| id != &selectable.id);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sculpt_keeps_selection_and_does_not_replay_blocked_click_after_exit() {
        let mut app = App::new();
        app.init_resource::<SelectionState>()
            .init_resource::<PaintMode>()
            .insert_resource(crate::EditModeState {
                mode: pentimento_ipc::EditMode::Sculpt,
                target_entity: None,
            })
            .add_message::<SceneClick>()
            .add_systems(Update, handle_click_selection);
        let selected = app
            .world_mut()
            .spawn((
                Selected,
                Selectable {
                    id: "sphere".into(),
                },
            ))
            .id();
        let empty = app.world_mut().spawn_empty().id();
        app.world_mut()
            .resource_mut::<SelectionState>()
            .selected_ids
            .push("sphere".into());
        app.world_mut()
            .resource_mut::<crate::EditModeState>()
            .target_entity = Some(selected);
        let click = SceneClick {
            entity: Some(empty),
            position: None,
            shift: false,
        };
        app.world_mut().write_message(click.clone());
        app.update();
        assert!(app.world().get::<Selected>(selected).is_some());
        assert_eq!(
            app.world().resource::<SelectionState>().selected_ids,
            ["sphere"]
        );
        app.world_mut().resource_mut::<crate::EditModeState>().mode =
            pentimento_ipc::EditMode::None;
        app.update();
        assert!(app.world().get::<Selected>(selected).is_some());
        // A fresh ordinary-mode click is still allowed to deselect.
        app.world_mut().write_message(click);
        app.update();
        assert!(app.world().get::<Selected>(selected).is_none());
        assert!(
            app.world()
                .resource::<SelectionState>()
                .selected_ids
                .is_empty()
        );
    }
}

#[cfg(all(test, feature = "sculpting"))]
mod click_tests;
