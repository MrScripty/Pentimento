//! Commands for selectable scene objects. Resolve the entire request before
//! changing any entity so a stale selection cannot produce a partial edit.
use crate::{OutboundUiMessages, Selectable, selection};
use bevy::prelude::*;
use pentimento_ipc::{BevyToUi, ObjectCommand};

#[cfg(feature = "atmosphere")]
use crate::look::history::{self, Change, Subject};

pub(crate) fn dispatch(world: &mut World, command: ObjectCommand) {
    let result = apply(world, command);
    report(world, result);
}

pub(crate) fn dispatch_current(world: &mut World, generation: &str, command: ObjectCommand) {
    let result = if generation != crate::project_generation(world).to_string() {
        Err("The project changed. Choose the object again.".into())
    } else if crate::edit_mode::current(world) != pentimento_ipc::EditMode::None {
        Err("Return to Object mode to edit the scene list.".into())
    } else if world
        .get_resource::<crate::GizmoState>()
        .is_some_and(|g| g.is_active)
    {
        Err("Finish or cancel the transform first.".into())
    } else {
        apply(world, command)
    };
    report(world, result);
}

fn report(world: &mut World, result: Result<(), String>) {
    if let Err(message) = result
        && let Some(mut outbound) = world.get_resource_mut::<OutboundUiMessages>()
    {
        outbound.send(BevyToUi::Error {
            code: "object_rejected".into(),
            message,
        });
    }
}

fn resolve(world: &mut World, ids: &[String]) -> Result<Vec<Entity>, String> {
    use std::collections::{HashMap, HashSet};
    let mut requested: HashMap<&str, Option<Entity>> =
        ids.iter().map(|id| (id.as_str(), None)).collect();
    for (entity, selectable) in world.query::<(Entity, &Selectable)>().iter(world) {
        if let Some(slot) = requested.get_mut(selectable.id.as_str())
            && slot.replace(entity).is_some()
        {
            return Err(format!(
                "More than one object has identifier {}.",
                selectable.id
            ));
        }
    }
    let mut seen = HashSet::new();
    ids.iter()
        .filter(|id| seen.insert(id.as_str()))
        .map(|id| {
            requested[id.as_str()].ok_or_else(|| {
                format!("Object {id} is no longer available. Refresh the selection.")
            })
        })
        .collect()
}

fn find(world: &mut World, id: String) -> Result<Entity, String> {
    resolve(world, &[id]).map(|found| found[0])
}

fn apply(world: &mut World, command: ObjectCommand) -> Result<(), String> {
    match command {
        ObjectCommand::Select { ids } => {
            let chosen = resolve(world, &ids)?;
            selection::take(world);
            for entity in chosen {
                selection::add(world, entity);
            }
        }
        ObjectCommand::Deselect { ids } => {
            let chosen: std::collections::HashSet<_> = resolve(world, &ids)?.into_iter().collect();
            for entity in selection::take(world) {
                if !chosen.contains(&entity) {
                    selection::add(world, entity);
                }
            }
        }
        ObjectCommand::Delete { ids } => {
            let chosen = resolve(world, &ids)?;
            #[cfg(feature = "atmosphere")]
            crate::remove_objects(world, chosen)?;
            #[cfg(not(feature = "atmosphere"))]
            {
                let selected = selection::take(world);
                for entity in chosen {
                    world.entity_mut(entity).despawn();
                }
                for entity in selected {
                    selection::add(world, entity);
                }
            }
        }
        ObjectCommand::Duplicate { ids } => {
            #[cfg(feature = "atmosphere")]
            {
                let chosen = resolve(world, &ids)?;
                crate::duplicate_objects(world, &chosen)?;
            }
            #[cfg(not(feature = "atmosphere"))]
            {
                let _ = ids;
                return Err("Object duplication is unavailable in this build.".into());
            }
        }
        ObjectCommand::Transform { id, transform } => {
            let entity = find(world, id)?;
            let next = Transform {
                translation: transform.position.into(),
                rotation: Quat::from_array(transform.rotation),
                scale: transform.scale.into(),
            };
            crate::project::validate_transform(&next)?;
            let before = world
                .get::<Transform>(entity)
                .copied()
                .ok_or("This object has no placement.")?;
            if before != next {
                world.entity_mut(entity).insert(next);
                #[cfg(feature = "atmosphere")]
                history::record(world, Subject::Once, Change::Moved(vec![(entity, before)]));
            }
        }
        ObjectCommand::SetVisibility { id, visible } => {
            let entity = find(world, id)?;
            let before = world
                .get::<Visibility>(entity)
                .copied()
                .unwrap_or(Visibility::Inherited);
            if (before == Visibility::Hidden) == visible {
                world.entity_mut(entity).insert(if visible {
                    Visibility::Visible
                } else {
                    Visibility::Hidden
                });
                #[cfg(feature = "atmosphere")]
                history::record(world, Subject::Once, Change::Shown(vec![(entity, before)]));
            }
        }
        ObjectCommand::Rename { id, name } => {
            let entity = find(world, id)?;
            crate::project::validate_rename(&name)?;
            let before = world.get::<Name>(entity);
            if before.is_none_or(|old| old.as_str() != name) {
                #[cfg(feature = "atmosphere")]
                let before = before.cloned();
                world.entity_mut(entity).insert(Name::new(name));
                #[cfg(feature = "atmosphere")]
                history::record(world, Subject::Once, Change::Renamed(entity, before));
            }
        }
    }
    Ok(())
}

mod list;
pub(crate) use list::{publish, watch};
