//! The Object panel requests this feed while open. No scene scans or retained
//! rows are needed when the panel is closed or the host does not use it.
use crate::{OutboundUiMessages, Selectable, SelectionState, project::ProjectState};
use bevy::prelude::*;
use pentimento_ipc::{BevyToUi, SceneObject, Transform3D};
use std::collections::HashMap;

#[derive(Resource, Default)]
pub(crate) struct Watching {
    generation: Option<u64>,
    rows: HashMap<Entity, String>,
    selection: Vec<String>,
}

pub(crate) fn watch(world: &mut World, enabled: bool) {
    if enabled {
        // An explicit request always produces a complete snapshot, including
        // after a new embedded workspace replaces an existing one.
        world.insert_resource(Watching::default());
    } else {
        world.remove_resource::<Watching>();
    }
}

type Row<'a> = (
    Entity,
    &'a Selectable,
    Option<&'a Name>,
    &'a Transform,
    Option<&'a Visibility>,
);
type Changes = Or<(
    Added<Mesh3d>,
    Changed<Selectable>,
    Changed<Name>,
    Changed<Transform>,
    Changed<Visibility>,
)>;

#[derive(bevy::ecs::system::SystemParam)]
pub(crate) struct Objects<'w, 's> {
    all: Query<'w, 's, Row<'static>, With<Mesh3d>>,
    changed: Query<'w, 's, Entity, (With<Selectable>, With<Mesh3d>, Changes)>,
    lost_mesh: RemovedComponents<'w, 's, Mesh3d>,
    lost_id: RemovedComponents<'w, 's, Selectable>,
    lost_name: RemovedComponents<'w, 's, Name>,
    lost_visibility: RemovedComponents<'w, 's, Visibility>,
    lost_transform: RemovedComponents<'w, 's, Transform>,
}

fn row((_, selectable, name, transform, visibility): Row<'_>) -> SceneObject {
    SceneObject {
        id: selectable.id.clone(),
        name: name.map_or_else(|| selectable.id.clone(), |n| n.as_str().to_owned()),
        visible: visibility != Some(&Visibility::Hidden),
        transform: Transform3D {
            position: transform.translation.to_array(),
            rotation: transform.rotation.to_array(),
            scale: transform.scale.to_array(),
        },
        material_id: None,
    }
}

pub(crate) fn publish(
    watch: Option<ResMut<Watching>>,
    project: Option<Res<ProjectState>>,
    selection: Option<Res<SelectionState>>,
    mut objects: Objects,
    outbound: Option<ResMut<OutboundUiMessages>>,
) {
    let (Some(mut watch), Some(mut outbound)) = (watch, outbound) else {
        return;
    };
    let generation = project.as_ref().map_or(0, |p| p.generation());
    let reset = watch.generation.replace(generation) != Some(generation);
    let mut updated = Vec::new();
    let mut removed = Vec::new();
    if reset {
        watch.rows.clear();
        for item in objects.all.iter() {
            watch.rows.insert(item.0, item.1.id.clone());
            updated.push(row(item));
        }
    } else {
        // A removal followed by an insertion in this frame is one update.
        // This also covers undoing a delete and removing a name override.
        let affected = objects
            .changed
            .iter()
            .chain(objects.lost_mesh.read())
            .chain(objects.lost_id.read())
            .chain(objects.lost_name.read())
            .chain(objects.lost_visibility.read())
            .chain(objects.lost_transform.read());
        let mut seen = std::collections::HashSet::new();
        for entity in affected {
            if !seen.insert(entity) {
                continue;
            }
            if let Ok(item) = objects.all.get(entity) {
                if watch.rows.get(&entity).is_none_or(|id| id != &item.1.id)
                    && let Some(old) = watch.rows.insert(entity, item.1.id.clone())
                {
                    removed.push(old);
                }
                updated.push(row(item));
            } else if let Some(old) = watch.rows.remove(&entity) {
                removed.push(old);
            }
        }
    }
    let selected = selection
        .as_ref()
        .map_or(&[][..], |s| s.selected_ids.as_slice());
    let selected_ids = (reset || watch.selection != selected).then(|| {
        watch.selection.clear();
        watch.selection.extend_from_slice(selected);
        watch.selection.clone()
    });
    if reset || !updated.is_empty() || !removed.is_empty() || selected_ids.is_some() {
        outbound.send(BevyToUi::ObjectsChanged {
            generation: generation.to_string(),
            reset,
            updated,
            removed,
            selected_ids,
        });
    }
}
