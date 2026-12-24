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
struct ObjectCounter(u32);
pub(crate) fn project_counter(world: &World) -> u32 {
    world.get_resource::<ObjectCounter>().map_or(0, |c| c.0)
}
pub(crate) fn restore_project_counter(world: &mut World, counter: u32) {
    world.insert_resource(ObjectCounter(counter));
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

/// The nearest place to the scene's centre, resting on the ground, where a new
/// object is not hidden inside another one.
fn free_position(occupied: &[Vec3]) -> Vec3 {
    const SPACING: f32 = 1.5;
    let free = |p: &Vec3| occupied.iter().all(|o| o.distance(*p) >= SPACING * 0.99);
    // Toward the default camera first.
    (0..=8)
        .flat_map(|ring: i32| {
            (-ring..=ring)
                .rev()
                .flat_map(move |z| (-ring..=ring).map(move |x| (x, z)))
                .filter(move |(x, z)| x.abs().max(z.abs()) == ring)
        })
        .map(|(x, z)| Vec3::new(x as f32 * SPACING, 0.5, z as f32 * SPACING))
        .find(free)
        .unwrap_or(Vec3::new(0.0, 0.5, 0.0))
}

/// Handle add object events by spawning appropriate meshes
fn handle_add_object_event(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut events: MessageReader<AddObjectEvent>,
    mut counter: ResMut<ObjectCounter>,
    objects: Query<&GlobalTransform, With<Mesh3d>>,
    #[cfg(feature = "selection")] selected: Query<Entity, With<Selected>>,
    #[cfg(feature = "selection")] mut selection: Option<ResMut<SelectionState>>,
) {
    let mut occupied: Vec<Vec3> = objects.iter().map(GlobalTransform::translation).collect();
    #[cfg(feature = "selection")]
    let mut previous: Vec<Entity> = selected.iter().collect();
    for event in events.read() {
        let request = &event.0;

        // Generate unique ID
        counter.0 += 1;
        let id = format!("object_{}", counter.0);

        // Determine position
        let position = request
            .position
            .map(Vec3::from_array)
            .unwrap_or_else(|| free_position(&occupied));
        occupied.push(position);

        // Generate name
        let name = request
            .name
            .clone()
            .unwrap_or_else(|| format!("{:?}", request.primitive_type));

        // Create mesh based on primitive type
        let mesh = match request.primitive_type {
            PrimitiveType::Cube => meshes.add(Cuboid::new(1.0, 1.0, 1.0)),
            PrimitiveType::Sphere => meshes.add(Sphere::new(0.5).mesh().uv(32, 18)),
            PrimitiveType::Cylinder => meshes.add(Cylinder::new(0.5, 1.0)),
            PrimitiveType::Plane => meshes.add(Plane3d::default().mesh().size(2.0, 2.0)),
            PrimitiveType::Torus => meshes.add(Torus::new(0.3, 0.5)),
            PrimitiveType::Cone => meshes.add(Cone::new(0.5, 1.0)),
            PrimitiveType::Capsule => meshes.add(Capsule3d::new(0.25, 0.5)),
        };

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
        {
            for entity in previous.drain(..) {
                commands.entity(entity).remove::<Selected>();
            }
            commands
                .entity(entity)
                .insert((Selectable { id: id.clone() }, Selected));
            previous.push(entity);
            if let Some(selection) = &mut selection {
                selection.selected_ids = vec![id.clone()];
            }
        }

        #[cfg(feature = "atmosphere")]
        commands.queue(move |world: &mut World| crate::look::history::added(world, vec![entity]));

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
        for _ in 0..3 {
            app.world_mut()
                .write_message(AddObjectEvent(AddObjectRequest {
                    primitive_type: PrimitiveType::Sphere,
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
        assert_eq!(places.len(), 4);
        for (i, a) in places.iter().enumerate() {
            assert!(places[..i].iter().all(|b| a.distance(*b) > 1.2));
        }
        let selected: Vec<String> = world
            .query_filtered::<&Selectable, With<Selected>>()
            .iter(world)
            .map(|s| s.id.clone())
            .collect();
        assert_eq!(selected, ["object_3"]);
        assert_eq!(world.resource::<SelectionState>().selected_ids, selected);
        assert_eq!(world.query::<&Selected>().iter(world).count(), 1);
    }
}
