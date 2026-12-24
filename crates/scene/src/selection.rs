//! Object selection system
//!
//! Provides click-to-select functionality for 3D objects.
//! The object under the pointer comes from the `picking` module.
//! Outline rendering is handled by the separate outline module.

#[cfg(feature = "sculpting")]
use bevy::ecs::message::Messages;
use bevy::picking::prelude::*;
use bevy::prelude::*;

use crate::frontend_input::FrontendInputBlockState;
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
            .add_systems(Update, handle_click_selection);
    }
}

/// Select nothing.
pub(crate) fn clear(world: &mut World) {
    let selected: Vec<Entity> = world
        .query_filtered::<Entity, With<Selected>>()
        .iter(world)
        .collect();
    for entity in selected {
        world.entity_mut(entity).remove::<Selected>();
    }
    if let Some(mut state) = world.get_resource_mut::<SelectionState>() {
        state.selected_ids.clear();
    }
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
#[cfg(feature = "atmosphere")]
pub(crate) fn add(world: &mut World, entity: Entity) {
    let Some(id) = world.get::<Selectable>(entity).map(|s| s.id.clone()) else {
        return;
    };
    world.entity_mut(entity).insert(Selected);
    if let Some(mut state) = world.get_resource_mut::<SelectionState>()
        && !state.selected_ids.contains(&id)
    {
        state.selected_ids.push(id);
    }
}

/// Take an object out of the selection.
#[cfg(feature = "atmosphere")]
pub(crate) fn deselect(world: &mut World, entity: Entity) {
    let id = world.get::<Selectable>(entity).map(|s| s.id.clone());
    world.entity_mut(entity).remove::<Selected>();
    if let Some(mut state) = world.get_resource_mut::<SelectionState>() {
        state.selected_ids.retain(|own| Some(own) != id.as_ref());
    }
}

/// Handle click events for selection using Pointer events
pub(crate) fn handle_click_selection(
    mut commands: Commands,
    key_input: Res<ButtonInput<KeyCode>>,
    mut selection: ResMut<SelectionState>,
    mut click_events: MessageReader<PointerClick>,
    selected_query: Query<(Entity, &Selectable), With<Selected>>,
    all_selectable: Query<(Entity, &Selectable)>,
    paint_mode: Res<PaintMode>,
    edit_mode: Res<crate::EditModeState>,
    input_blocks: Res<FrontendInputBlockState>,
    #[cfg(feature = "sculpting")] mut sculpt_events: Option<ResMut<Messages<crate::SculptEvent>>>,
) {
    if input_blocks.blocks_pointer() {
        click_events.clear();
        return;
    }

    // Clicking another object goes on sculpting there.
    #[cfg(feature = "sculpting")]
    if edit_mode.mode == pentimento_ipc::EditMode::Sculpt
        && !paint_mode.active
        && let Some(sculpted) = edit_mode.target_entity
    {
        let clicked = click_events
            .read()
            .filter(|event| event.button == PointerButton::Primary)
            .last()
            .and_then(|event| all_selectable.get(event.entity).ok())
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
    let shift_held =
        key_input.pressed(KeyCode::ShiftLeft) || key_input.pressed(KeyCode::ShiftRight);

    // Process click events from the picking system
    for event in click_events.read() {
        // Only handle left clicks
        if event.button != PointerButton::Primary {
            continue;
        }

        // Check if the clicked entity is selectable
        if let Ok((entity, selectable)) = all_selectable.get(event.entity) {
            let id = selectable.id.clone();
            let already_selected = selected_query.get(entity).is_ok();

            if shift_held {
                // Toggle selection
                if already_selected {
                    commands.entity(entity).remove::<Selected>();
                    selection.selected_ids.retain(|s| s != &id);
                } else {
                    commands.entity(entity).insert(Selected);
                    selection.selected_ids.push(id);
                }
            } else {
                // Single select - clear others first
                for (selected_entity, _) in selected_query.iter() {
                    if selected_entity != entity {
                        commands.entity(selected_entity).remove::<Selected>();
                    }
                }
                selection.selected_ids.clear();

                if !already_selected {
                    commands.entity(entity).insert(Selected);
                }
                selection.selected_ids.push(id);
            }
        } else {
            // Clicked on non-selectable or empty space - deselect all
            if !shift_held {
                for (entity, _) in selected_query.iter() {
                    commands.entity(entity).remove::<Selected>();
                }
                selection.selected_ids.clear();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::camera::NormalizedRenderTarget;
    use bevy::picking::{
        backend::HitData,
        pointer::{Location, PointerId},
    };

    #[test]
    fn sculpt_keeps_selection_and_does_not_replay_blocked_click_after_exit() {
        let mut app = App::new();
        app.init_resource::<ButtonInput<KeyCode>>()
            .init_resource::<SelectionState>()
            .init_resource::<PaintMode>()
            .init_resource::<FrontendInputBlockState>()
            .insert_resource(crate::EditModeState {
                mode: pentimento_ipc::EditMode::Sculpt,
                target_entity: None,
            })
            .add_message::<PointerClick>()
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
        let click = PointerClick {
            entity: empty,
            pointer: Pointer::new(
                PointerId::Mouse,
                Location {
                    target: NormalizedRenderTarget::None {
                        width: 100,
                        height: 100,
                    },
                    position: Vec2::splat(10.0),
                },
            ),
            button: PointerButton::Primary,
            hit: HitData::new(empty, 1.0, None, None),
            duration: std::time::Duration::from_millis(50),
            count: 1,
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
