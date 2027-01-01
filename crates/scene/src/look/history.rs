//! Undo in object mode, for objects, lights and everything about the look.
//!
//! Painting and sculpting keep histories of their own. A step here holds what the
//! scene had before; undoing exchanges the two, so the same step then redoes.

use super::{LookSettings, SceneLight};
use crate::object_material::OwnMaterial;
use bevy::ecs::entity_disabling::Disabled;
use bevy::light::RectLight;
use bevy::prelude::*;
use web_time::{Duration, Instant};

const MOST_STEPS: usize = 100;
/// Geometry and paint that steps may hold together. The last one stays in any case.
const MOST_BYTES: usize = 2 << 30;
/// Changes of one slider within this time belong together.
const TOGETHER: Duration = Duration::from_millis(800);

/// What the scene had before a step.
pub(crate) enum Change {
    /// Objects that appeared or went. One that went is kept, but takes no part in
    /// the scene.
    Presence {
        entities: Vec<Entity>,
        /// The former selection for edits that take over the selection.
        /// A ground plane or a background import leaves it alone.
        selection: Option<Vec<Entity>>,
    },
    Moved(Vec<(Entity, Transform)>),
    #[cfg(feature = "mesh_editing")]
    Renamed(Entity, Option<Name>),
    Lights(Vec<(Entity, SceneLight, Name)>),
    #[cfg(not(target_arch = "wasm32"))]
    Arrangement(Box<super::arrangement::Arrangement>),
    Material(Entity, Box<OwnMaterial>),
    Timeline(Box<crate::animation::timeline::Change>),
    Shown(Vec<(Entity, Visibility)>),
    #[cfg(feature = "mesh_painting")]
    PaintedHeight(Entity, Option<crate::painted_height::PaintedHeight>),
    #[cfg(all(feature = "mesh_painting", feature = "sculpting"))]
    BakedHeight(Box<crate::painted_height::Baked>),
    Settings(Box<LookSettings>),
}

/// What a step is about. Quick changes of the same thing are one step.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Subject {
    Light(u32),
    Material(Entity),
    Seek(Vec<Entity>),
    #[cfg(feature = "mesh_painting")]
    PaintedHeight(Entity),
    Surroundings,
    View,
    Render,
    Bounce,
    Medium,
    Sky,
    Shading,
    Once,
}

struct Step {
    change: Change,
    subject: Subject,
    at: Instant,
}

impl Step {
    fn entities(&self) -> &[Entity] {
        match &self.change {
            Change::Presence { entities, .. } => entities,
            _ => &[],
        }
    }
    fn bytes(&self) -> usize {
        match &self.change {
            #[cfg(all(feature = "mesh_painting", feature = "sculpting"))]
            Change::BakedHeight(baked) => baked.bytes(),
            Change::Timeline(change) => change.bytes(),
            _ => 0,
        }
    }
}

#[derive(Resource, Default)]
pub(crate) struct SceneHistory {
    undo: Vec<Step>,
    redo: Vec<Step>,
}

impl SceneHistory {
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }
}

/// Remember what a change replaced. Whatever was undone cannot be redone any more.
pub(crate) fn record(world: &mut World, subject: Subject, change: Change) {
    world.init_resource::<SceneHistory>();
    let mut history = world.resource_mut::<SceneHistory>();
    let mut gone = std::mem::take(&mut history.redo);
    let at = Instant::now();
    match history.undo.last_mut() {
        Some(last)
            if subject != Subject::Once
                && last.subject == subject
                && gone.is_empty()
                && at.duration_since(last.at) < TOGETHER =>
        {
            // The older step already holds what was there before all of it.
            last.at = at;
        }
        _ => {
            history.undo.push(Step {
                change,
                subject,
                at,
            });
            while history.undo.len() > MOST_STEPS
                || history.undo.len() > 1
                    && history.undo.iter().map(Step::bytes).sum::<usize>() > MOST_BYTES
            {
                gone.push(history.undo.remove(0));
            }
        }
    }
    forget(world, gone);
}

/// Remember objects that were added to the scene.
pub(crate) fn added(world: &mut World, entities: Vec<Entity>, selection: Option<Vec<Entity>>) {
    record(
        world,
        Subject::Once,
        Change::Presence {
            entities,
            selection,
        },
    );
}

/// Drop objects that no step can bring back any more.
fn forget(world: &mut World, steps: Vec<Step>) {
    for entity in steps.iter().flat_map(Step::entities) {
        let history = world.resource::<SceneHistory>();
        let mut kept = history.undo.iter().chain(&history.redo);
        let needed = kept.any(|step| step.entities().contains(entity));
        if !needed && world.get::<Disabled>(*entity).is_some() {
            world.despawn(*entity);
        }
    }
}

/// Forget everything, for a new document.
pub(crate) fn clear(world: &mut World) {
    if let Some(mut history) = world.get_resource_mut::<SceneHistory>() {
        let mut steps = std::mem::take(&mut history.undo);
        steps.append(&mut history.redo);
        forget(world, steps);
    }
}

/// Take objects out of the scene. They can come back.
pub(crate) fn remove(world: &mut World, entities: Vec<Entity>) {
    let entities: Vec<Entity> = entities
        .into_iter()
        .filter(|e| world.get_entity(*e).is_ok() && world.get::<Disabled>(*e).is_none())
        .collect();
    if entities.is_empty() {
        return;
    }
    let selected = crate::selection::take(world);
    for entity in &entities {
        show(world, *entity, false);
    }
    for &entity in &selected {
        crate::selection::add(world, entity);
    }
    record(
        world,
        Subject::Once,
        Change::Presence {
            entities,
            selection: Some(selected),
        },
    );
}

/// What an object that is not in the scene was drawn with. Without these components
/// the renderer and every tool treat it as gone.
#[derive(Component)]
struct Absent(Option<Mesh3d>);

fn show(world: &mut World, entity: Entity, present: bool) {
    if world.get_entity(entity).is_err() {
        return;
    }
    if !present {
        let mut entity = world.entity_mut(entity);
        let mesh = entity.take::<Mesh3d>();
        entity
            .remove::<(PointLight, SpotLight, DirectionalLight, RectLight)>()
            .insert(Absent(mesh))
            .insert_recursive::<Children>(Disabled);
        return;
    }
    let mut object = world.entity_mut(entity);
    object.remove_recursive::<Children, Disabled>();
    if let Some(Absent(Some(mesh))) = object.take::<Absent>() {
        object.insert(mesh);
        // The renderer forgot the material together with the mesh, and only looks at
        // changed ones.
        if let Some(mut paint) = object.get_mut::<MeshMaterial3d<StandardMaterial>>() {
            paint.set_changed();
        }
    }
    if let Some(mut light) = object.get_mut::<SceneLight>() {
        // Its light source is made anew.
        light.set_changed();
    }
}

pub(crate) fn undo(world: &mut World) -> bool {
    step(world, false)
}

pub(crate) fn redo(world: &mut World) -> bool {
    step(world, true)
}

fn step(world: &mut World, forward: bool) -> bool {
    let Some(mut history) = world.get_resource_mut::<SceneHistory>() else {
        return false;
    };
    let taken = if forward {
        history.redo.pop()
    } else {
        history.undo.pop()
    };
    let Some(mut step) = taken else {
        return false;
    };
    crate::animation::timeline::pause(world);
    if !exchange(world, &mut step.change) {
        // It was refused for good. The steps before it still work.
        return true;
    }
    // A change that follows is a step of its own.
    step.subject = Subject::Once;
    let mut history = world.resource_mut::<SceneHistory>();
    if forward {
        history.undo.push(step);
    } else {
        history.redo.push(step);
    }
    true
}

/// Whether the next step back or forward is a bake of painted height into this object.
#[cfg(all(feature = "mesh_painting", feature = "sculpting"))]
pub(crate) fn bake_is_next(world: &World, object: Entity, forward: bool) -> bool {
    let next = world.get_resource::<SceneHistory>().and_then(|history| {
        match forward {
            true => &history.redo,
            false => &history.undo,
        }
        .last()
    });
    next.is_some_and(|step| match &step.change {
        Change::BakedHeight(baked) => baked.object() == object,
        _ => false,
    })
}

/// Swap what the step holds with what the scene has. False if that is not possible any
/// more.
fn exchange(world: &mut World, change: &mut Change) -> bool {
    match change {
        Change::Presence {
            entities,
            selection,
        } => {
            let mut selected = crate::selection::take(world);
            if let Some(previous) = selection {
                std::mem::swap(previous, &mut selected);
            }
            for &entity in entities.iter() {
                let present = world.get::<Disabled>(entity).is_some();
                show(world, entity, present);
            }
            for entity in selected {
                crate::selection::add(world, entity);
            }
        }
        #[cfg(feature = "mesh_editing")]
        Change::Renamed(entity, name) => {
            let Ok(mut object) = world.get_entity_mut(*entity) else {
                return false;
            };
            let current = object.take::<Name>();
            if let Some(former) = name.take() {
                object.insert(former);
            }
            *name = current;
        }
        Change::Moved(places) => {
            for (entity, place) in places {
                if let Some(mut transform) = world.get_mut::<Transform>(*entity) {
                    std::mem::swap(&mut *transform, place);
                }
            }
        }
        Change::Shown(objects) => {
            for (entity, visible) in objects {
                if let Some(mut now) = world.get_mut::<Visibility>(*entity) {
                    std::mem::swap(&mut *now, visible);
                }
            }
        }
        Change::Lights(lights) => {
            for (entity, light, name) in lights {
                if let Some(mut now) = world.get_mut::<SceneLight>(*entity) {
                    std::mem::swap(&mut *now, light);
                }
                if let Some(mut now) = world.get_mut::<Name>(*entity) {
                    std::mem::swap(&mut *now, name);
                }
            }
        }
        #[cfg(not(target_arch = "wasm32"))]
        Change::Arrangement(former) => {
            let now = super::arrangement::Arrangement::of(world);
            std::mem::replace(&mut **former, now).restore(world);
        }
        Change::Timeline(change) => {
            if let Err(message) = change.exchange(world) {
                super::tell(world, message);
                return false;
            }
        }
        Change::Material(entity, material) => {
            if let Some(now) = crate::object_material::read(world, *entity) {
                match crate::object_material::write(world, *entity, material) {
                    Ok(()) => **material = now,
                    Err(reason) => super::tell(world, reason),
                }
            }
        }
        #[cfg(feature = "mesh_painting")]
        Change::PaintedHeight(entity, height) => {
            crate::painted_height::exchange(world, *entity, height);
        }
        #[cfg(all(feature = "mesh_painting", feature = "sculpting"))]
        Change::BakedHeight(baked) => {
            if let Err(reason) = baked.exchange(world) {
                super::tell(world, reason);
                return false;
            }
        }
        Change::Settings(settings) => {
            let now = LookSettings::of(world);
            std::mem::replace(&mut **settings, now).restore(world);
        }
    }
    true
}

/// Remember where objects were once the handles are let go.
pub(super) fn record_moves(
    mut commands: Commands,
    gizmo: Res<crate::GizmoState>,
    places: Query<&Transform>,
    mut before: Local<Vec<(Entity, Transform)>>,
) {
    if gizmo.is_active {
        if before.is_empty() {
            before.clone_from(&gizmo.original_transforms);
        }
        return;
    }
    if before.is_empty() {
        return;
    }
    let mut moved = std::mem::take(&mut *before);
    moved.retain(|(entity, old)| places.get(*entity).is_ok_and(|now| now != old));
    if !moved.is_empty() {
        commands.queue(|world: &mut World| {
            record(world, Subject::Once, Change::Moved(moved));
        });
    }
}
