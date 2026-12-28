//! Add object system for creating new primitives in the scene
//!
//! Handles spawning new mesh objects via the AddObjectEvent.

use bevy::ecs::message::Message;
use bevy::prelude::*;
use pentimento_ipc::{AddObjectRequest, PrimitiveType};

#[cfg(feature = "selection")]
use crate::selection::{Selectable, Selected, SelectionState};

/// Event/Message for adding new objects to the scene
#[derive(Message)]
pub struct AddObjectEvent(pub AddObjectRequest);

/// Counter for generating unique object IDs
#[derive(Resource, Default)]
struct ObjectCounter(u64);
pub(crate) fn project_counter(world: &World) -> u64 {
    world.get_resource::<ObjectCounter>().map_or(0, |c| c.0)
}
pub(crate) fn restore_project_counter(world: &mut World, counter: u64) {
    world.insert_resource(ObjectCounter(counter));
}

/// Check the entire batch before any objects are added. The project reader
/// reserves the maximum counter value to detect exhaustion.
fn last_number(current: u64, count: usize) -> Result<u64, String> {
    u64::try_from(count)
        .ok()
        .and_then(|n| current.checked_add(n))
        .filter(|&last| last < u64::MAX)
        .ok_or_else(|| "Object identifiers exhausted.".into())
}

#[cfg(any(feature = "atmosphere", not(target_arch = "wasm32")))]
pub(crate) fn numbers(
    world: &World,
    count: usize,
) -> Result<std::ops::RangeInclusive<u64>, String> {
    let current = project_counter(world);
    let last = last_number(current, count)?;
    Ok(current + 1..=last)
}

/// The light gray of objects that bring no material.
pub(crate) fn plain_material() -> StandardMaterial {
    StandardMaterial {
        base_color: Color::srgb(0.7, 0.7, 0.7),
        metallic: 0.0,
        perceptual_roughness: 0.5,
        ..default()
    }
}

/// Plugin for adding objects to the scene
pub struct AddObjectPlugin;

impl Plugin for AddObjectPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<ObjectCounter>()
            .add_message::<AddObjectEvent>()
            .add_systems(Update, handle_add_object_event);
    }
}

const SPACING: f32 = 1.5;

/// Ground positions from the centre out. A batch only adds objects, so there
/// is no need to revisit occupied positions between additions.
fn positions() -> impl Iterator<Item = Vec3> {
    // Toward the default camera first.
    (0..)
        .flat_map(|ring: i32| {
            (-ring..=ring)
                .rev()
                .flat_map(move |z| (-ring..=ring).map(move |x| (x, z)))
                .filter(move |(x, z)| x.abs().max(z.abs()) == ring)
        })
        .map(|(x, z)| Vec3::new(x as f32 * SPACING, 0.5, z as f32 * SPACING))
}

pub(crate) fn primitive(kind: PrimitiveType) -> Mesh {
    match kind {
        PrimitiveType::Cube => Cuboid::new(1.0, 1.0, 1.0).into(),
        PrimitiveType::Sphere => Sphere::new(0.5).mesh().uv(32, 18).into(),
        PrimitiveType::Cylinder => Cylinder::new(0.5, 1.0).into(),
        PrimitiveType::Plane => Plane3d::default().mesh().size(2.0, 2.0).into(),
        PrimitiveType::Torus => Torus::new(0.3, 0.5).into(),
        PrimitiveType::Cone => Cone::new(0.5, 1.0).into(),
        PrimitiveType::Capsule => Capsule3d::new(0.25, 0.5).into(),
    }
}

/// Handle add object events by spawning appropriate meshes
fn handle_add_object_event(
    mut commands: Commands,
    (mut meshes, mut materials): (ResMut<Assets<Mesh>>, ResMut<Assets<StandardMaterial>>),
    mut events: MessageReader<AddObjectEvent>,
    mut counter: ResMut<ObjectCounter>,
    objects: Query<&GlobalTransform, With<Mesh3d>>,
    mut replies: Option<ResMut<crate::OutboundUiMessages>>,
    #[cfg(feature = "selection")] (selected, mut selection): (
        Query<Entity, With<Selected>>,
        Option<ResMut<SelectionState>>,
    ),
) {
    if events.is_empty() {
        return;
    }
    let mut occupied: Vec<Vec3> = objects.iter().map(GlobalTransform::translation).collect();
    let mut candidates = positions();
    #[cfg(feature = "selection")]
    let mut previous: Vec<Entity> = selected.iter().collect();
    for event in events.read() {
        let request = &event.0;

        // Generate unique ID
        match last_number(counter.0, 1) {
            Ok(number) => counter.0 = number,
            Err(message) => {
                if let Some(out) = replies.as_deref_mut() {
                    out.send(pentimento_ipc::BevyToUi::Error {
                        code: "add_object_failed".into(),
                        message,
                    });
                }
                continue;
            }
        }
        let id = format!("object_{}", counter.0);

        // Determine position
        let position = request.position.map(Vec3::from_array).unwrap_or_else(|| {
            candidates
                .find(|p| !occupied.iter().any(|o| o.distance(*p) < SPACING * 0.99))
                .expect("a finite scene leaves a free grid position")
        });
        occupied.push(position);

        // Generate name
        let name = request
            .name
            .clone()
            .unwrap_or_else(|| format!("{:?}", request.primitive_type));

        // Create mesh based on primitive type
        let mesh = meshes.add(primitive(request.primitive_type));

        let material = materials.add(plain_material());

        // Spawn the entity
        #[allow(unused_variables)]
        let entity = commands
            .spawn((
                Mesh3d(mesh),
                MeshMaterial3d(material),
                Transform::from_translation(position),
                Name::new(name.clone()),
            ))
            .id();

        // The new object becomes the selection, so the next tool acts on it.
        #[cfg(feature = "selection")]
        let former = std::mem::replace(&mut previous, vec![entity]);
        #[cfg(feature = "selection")]
        {
            for &entity in &former {
                commands.entity(entity).remove::<Selected>();
            }
            commands
                .entity(entity)
                .insert((Selectable { id: id.clone() }, Selected));
            if let Some(selection) = &mut selection {
                selection.selected_ids = vec![id.clone()];
            }
        }

        #[cfg(feature = "atmosphere")]
        commands.queue(move |world: &mut World| {
            crate::look::history::added(world, vec![entity], Some(former))
        });

        info!("Added object '{}' (id: {}) at {:?}", name, id, position);
    }
}

#[cfg(all(test, feature = "selection"))]
mod tests {
    use super::*;

    #[test]
    fn added_objects_are_selected_and_never_hidden_inside_another() {
        let mut app = App::new();
        app.init_resource::<Assets<Mesh>>()
            .init_resource::<Assets<StandardMaterial>>()
            .init_resource::<SelectionState>()
            .add_plugins(AddObjectPlugin);
        let place = Transform::from_xyz(0.0, 0.5, 0.0);
        app.world_mut().spawn((
            Mesh3d(Handle::default()),
            place,
            GlobalTransform::from(place),
            Selected,
        ));
        for _ in 0..300 {
            app.world_mut()
                .write_message(AddObjectEvent(AddObjectRequest {
                    primitive_type: PrimitiveType::Cube,
                    position: None,
                    name: None,
                }));
        }
        app.update();
        let world = app.world_mut();
        let places: Vec<Vec3> = world
            .query_filtered::<&Transform, With<Mesh3d>>()
            .iter(world)
            .map(|t| t.translation)
            .collect();
        assert_eq!(places.len(), 301);
        for (i, a) in places.iter().enumerate() {
            assert!(places[..i].iter().all(|b| a.distance(*b) > 1.2));
        }
        let selected: Vec<String> = world
            .query_filtered::<&Selectable, With<Selected>>()
            .iter(world)
            .map(|s| s.id.clone())
            .collect();
        assert_eq!(selected, ["object_300"]);
        assert_eq!(world.resource::<SelectionState>().selected_ids, selected);
        assert_eq!(world.query::<&Selected>().iter(world).count(), 1);
    }
}
