//! Move the chosen actors together. Resolve names when a gesture starts,
//! then touch only those actors on each tick. History holds only cursors.
use super::*;
use pentimento_ipc::ClipPlayback;
use std::collections::{HashMap, HashSet};

type Poses = Vec<(Entity, Option<Cursor>)>;

#[derive(Resource, Default)]
pub(super) struct Playback(pub(super) Option<Playing>);

impl Playback {
    pub(super) fn leads(&self, object: Entity) -> bool {
        self.0.as_ref().is_some_and(|p| p.actors[0].0 == object)
    }
}

pub(super) struct Playing {
    actors: Vec<(Entity, String)>,
    time: f32,
    end: f32,
}

impl Playing {
    fn resolve(
        world: &mut World,
        lead: Entity,
        clip: &str,
        additional: &[ClipPlayback],
    ) -> Result<Self, String> {
        let (time, end) = timing(world, lead, clip)?;
        let mut group = Self {
            actors: vec![(lead, clip.into())],
            time,
            end,
        };
        if additional.is_empty() {
            return Ok(group);
        }
        let mut ids = HashMap::new();
        for choice in additional {
            if ids.insert(choice.id.as_str(), None).is_some() {
                return Err(format!("Choose only one clip for object {}", choice.id));
            }
        }
        for (object, selectable) in world.query::<(Entity, &Selectable)>().iter(world) {
            if let Some(slot) = ids.get_mut(selectable.id.as_str()) {
                if object == lead || slot.is_some() {
                    return Err(format!("Duplicate animation target {}", selectable.id));
                }
                *slot = Some(object);
            }
        }
        for item in additional {
            let object = ids[item.id.as_str()]
                .ok_or_else(|| format!("Object {} is missing. Choose the clips again.", item.id))?;
            let (_, until) = timing(world, object, &item.clip)
                .map_err(|why| format!("{} on {}. {why}", item.clip, item.id))?;
            group.end = group.end.max(until);
            group.actors.push((object, item.clip.clone()));
        }
        Ok(group)
    }

    fn poses(&self) -> Poses {
        self.actors
            .iter()
            .map(|(entity, clip)| {
                (
                    *entity,
                    Some(Cursor {
                        seconds: self.time,
                        clip: clip.clone(),
                    }),
                )
            })
            .collect()
    }
}

/// Evaluate the complete frame before changing any mesh, including on undo.
/// This runs exclusively on the world. Handles and rigs stay valid throughout.
pub(super) fn exchange(
    world: &mut World,
    poses: &mut [(Entity, Option<Cursor>)],
) -> Result<(), String> {
    let mut handles = HashSet::new();
    let mut memory = painting::memory::Workspace::default();
    memory.keep::<Mesh>(poses.len());
    for (object, _) in poses.iter() {
        if let Some(reason) = unavailable(world, *object) {
            return Err(reason.into());
        }
        let asset = mesh(world, *object)?;
        if !handles.insert(world.get::<Mesh3d>(*object).unwrap().0.id()) {
            return Err("The animated objects need independent meshes".into());
        }
        let bytes = size(asset);
        memory.include(painting::memory::Workspace {
            retained: bytes,
            temporary: bytes.saturating_mul(2),
        });
    }
    painting::memory::room_for(memory.bytes()).map_err(|e| e.to_string())?;
    let mut prepared = Vec::new();
    prepared
        .try_reserve_exact(poses.len())
        .map_err(|_| "Not enough memory to pose all actors")?;
    for (object, cursor) in poses.iter() {
        let animation = world
            .get::<Animation>(*object)
            .ok_or("Add a joint or shape key first")?;
        let mut geometry = MeshDocument::capture(mesh(world, *object)?)?;
        geometry.pose_at(animation, cursor.as_ref())?;
        prepared.push(geometry.restore());
    }
    for ((object, cursor), geometry) in poses.iter_mut().zip(prepared) {
        replace(world, *object, geometry)?;
        let mut animation = world
            .get_mut::<Animation>(*object)
            .expect("checked before applying pose");
        std::mem::swap(&mut animation.cursor, cursor);
    }
    Ok(())
}

fn require_visible(world: &World, poses: &[(Entity, Option<Cursor>)]) -> Result<(), String> {
    for (object, _) in poses {
        if world.get::<Visibility>(*object) == Some(&Visibility::Hidden) {
            return Err("Show the chosen actors before previewing their clips".into());
        }
    }
    Ok(())
}

fn record(world: &mut World, mut poses: Poses, subject: Subject) -> Result<(), String> {
    require_visible(world, &poses)?;
    exchange(world, &mut poses)?;
    history::record(
        world,
        subject,
        history::Change::Timeline(Box::new(Change::Time(poses))),
    );
    Ok(())
}

pub(super) fn rest(world: &mut World, object: Entity) -> Result<(), String> {
    record(world, vec![(object, None)], Subject::Once)
}

pub(super) fn seek(
    world: &mut World,
    object: Entity,
    clip: &str,
    seconds: f32,
    additional: &[ClipPlayback],
) -> Result<(), String> {
    if !seconds.is_finite() || seconds < 0. {
        return Err("Use nonnegative, finite seconds".into());
    }
    let mut group = Playing::resolve(world, object, clip, additional)?;
    group.time = seconds;
    let subject = Subject::Seek(group.actors.iter().map(|a| a.0).collect());
    record(world, group.poses(), subject)
}

pub(super) fn play(
    world: &mut World,
    object: Entity,
    clip: &str,
    additional: &[ClipPlayback],
) -> Result<(), String> {
    let mut group = Playing::resolve(world, object, clip, additional)?;
    if group.end <= 0. {
        return Err("Add a key later than zero seconds to play this clip".into());
    }
    if group.time >= group.end {
        group.time = 0.;
    }
    record(world, group.poses(), Subject::Once)?;
    world.get_resource_or_init::<Playback>().0 = Some(group);
    Ok(())
}

pub(super) fn tick(world: &mut World) {
    if world.resource::<Playback>().0.is_none() {
        return;
    }
    let mut group = world.resource_mut::<Playback>().0.take().unwrap();
    if selected(world) != Some(group.actors[0].0) {
        return;
    }
    group.time = (group.time + world.resource::<Time>().delta_secs()).min(group.end);
    let mut poses = group.poses();
    if let Err(reason) = require_visible(world, &poses).and_then(|()| exchange(world, &mut poses)) {
        error(world, reason);
    } else if group.time < group.end {
        world.resource_mut::<Playback>().0 = Some(group);
    }
}
