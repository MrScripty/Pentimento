//! Which object is under the pointer.
//!
//! The mesh picking of Bevy tests every triangle of an object on every frame. A
//! sculpted object may have millions, so its surface answers through its chunks.
//! Other large objects get a search tree, which is made in the background. An object
//! displaced by painted height is picked where it is seen.

pub(crate) mod clicks;

use bevy::camera::visibility::RenderLayers;
use bevy::picking::PickingSystems;
use bevy::picking::backend::ray::RayMap;
use bevy::picking::backend::{HitData, PointerHits};
use bevy::picking::mesh_picking::ray_cast::{MeshRayCast, MeshRayCastSettings};
use bevy::picking::prelude::Pickable;
use bevy::prelude::*;
use painting::SurfaceMesh;
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::sync::{Arc, Mutex};

#[cfg(feature = "sculpting")]
use crate::sculpt_mode::SculptSurface;
#[cfg(not(feature = "sculpting"))]
#[derive(Component)]
struct SculptSurface;

pub(crate) struct ObjectPickingPlugin;

impl Plugin for ObjectPickingPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(
            PreUpdate,
            (
                index_large_objects.before(PickingSystems::Backend),
                pick_objects.in_set(PickingSystems::Backend),
            ),
        );
    }
}

/// Triangles up to which testing all of them is quick enough.
const TESTED_DIRECTLY: usize = 150_000;

/// Finds the triangle under the pointer in a large object that is not sculpted.
#[derive(Component)]
struct SearchTree {
    mesh: AssetId<Mesh>,
    made: Option<Arc<SurfaceMesh>>,
    making: Option<Mutex<Receiver<Option<Arc<SurfaceMesh>>>>>,
}

type NewMesh = (Without<SculptSurface>, Changed<Mesh3d>);

/// Make search trees for large objects when their meshes appear or change. Until one
/// is ready, every triangle is tested.
fn index_large_objects(
    mut commands: Commands,
    meshes: Option<Res<Assets<Mesh>>>,
    mut changes: Option<MessageReader<AssetEvent<Mesh>>>,
    fresh: Query<Entity, NewMesh>,
    objects: Query<(Entity, &Mesh3d), Without<SculptSurface>>,
    mut trees: Query<(Entity, &mut SearchTree)>,
) {
    for (_, mut tree) in &mut trees {
        let Some(making) = &tree.making else {
            continue;
        };
        let received = making.lock().unwrap().try_recv();
        match received {
            Err(TryRecvError::Empty) => {}
            received => {
                tree.made = received.ok().flatten();
                tree.making = None;
            }
        }
    }
    let changed: Vec<AssetId<Mesh>> = changes
        .iter_mut()
        .flat_map(|events| events.read())
        .filter_map(|event| match event {
            AssetEvent::Added { id } | AssetEvent::Modified { id } => Some(*id),
            _ => None,
        })
        .collect();
    let Some(meshes) = meshes.filter(|_| !changed.is_empty() || !fresh.is_empty()) else {
        return;
    };
    for (entity, handle) in &objects {
        let id = handle.id();
        let known = trees.get(entity).ok().map(|(_, tree)| tree.mesh);
        // An asset can also arrive after its object.
        let current = match known {
            Some(known) => known == id,
            None => !fresh.contains(entity),
        };
        if current && !changed.contains(&id) {
            continue;
        }
        let mesh = meshes.get(id);
        // Pieces of a sculpt live on the graphics card only and are not picked here.
        let triangles = |mesh: &&Mesh| mesh.try_indices().map_or(0, |i| i.len() / 3);
        let Some(mesh) = mesh.filter(|mesh| triangles(mesh) > TESTED_DIRECTLY) else {
            if known.is_some() {
                commands.entity(entity).remove::<SearchTree>();
            }
            continue;
        };
        let mesh = mesh.clone();
        let (sender, receiver) = channel();
        let work = move || {
            // Without a receiver the object is gone or has changed again.
            let _ = sender.send(crate::surface_cache::build(&mesh));
        };
        if crate::background::start("search tree", work).is_ok() {
            commands.entity(entity).insert(SearchTree {
                mesh: id,
                made: None,
                making: Some(Mutex::new(receiver)),
            });
        }
    }
}

type Sculpted<'a> = (
    Entity,
    &'a SculptSurface,
    &'a GlobalTransform,
    &'a ViewVisibility,
    Option<&'a RenderLayers>,
    Option<&'a Pickable>,
);

type Indexed<'a> = (
    Entity,
    &'a SearchTree,
    &'a GlobalTransform,
    &'a ViewVisibility,
    Option<&'a RenderLayers>,
    Option<&'a Pickable>,
);

/// The entity under the pointer, its distance, and the place and normal there.
type Pick = (Entity, f32, Vec3, Vec3);

/// The signs of lights, which are lines and not meshes.
#[derive(bevy::ecs::system::SystemParam)]
struct Signs<'w, 's> {
    #[cfg(feature = "atmosphere")]
    lights: Query<'w, 's, (Entity, &'static GlobalTransform), With<crate::look::SceneLight>>,
    gizmo: Option<Res<'w, crate::GizmoState>>,
    marker: std::marker::PhantomData<&'s ()>,
}

impl Signs<'_, '_> {
    /// Lights can be chosen only where their signs are shown.
    fn pick(&self, ray: &Ray3d, picks: &mut Vec<Pick>) {
        if !self
            .gizmo
            .as_ref()
            .is_some_and(|gizmo| gizmo.always_visible)
        {
            return;
        }
        #[cfg(feature = "atmosphere")]
        for (entity, place) in &self.lights {
            // A sign is seen through objects, so it is also chosen through them.
            if crate::look::pick_light(ray, place).is_some() {
                picks.push((entity, 0.0, place.translation(), -*ray.direction));
            }
        }
        #[cfg(not(feature = "atmosphere"))]
        let _ = (ray, picks);
    }
}

#[cfg(feature = "mesh_painting")]
type MovedObject = (
    Entity,
    &'static crate::painted_height::Displaced,
    &'static GlobalTransform,
    Option<&'static InheritedVisibility>,
    Option<&'static Pickable>,
);

/// Objects whose shown surface is moved by their painted height.
#[derive(bevy::ecs::system::SystemParam)]
struct Moved<'w, 's> {
    #[cfg(feature = "mesh_painting")]
    objects: Query<'w, 's, MovedObject>,
    marker: std::marker::PhantomData<(&'w (), &'s ())>,
}

impl Moved<'_, '_> {
    fn has(&self, entity: Entity) -> bool {
        #[cfg(feature = "mesh_painting")]
        return self.objects.get(entity).is_ok_and(|o| o.1.is_shown());
        #[cfg(not(feature = "mesh_painting"))]
        {
            let _ = entity;
            false
        }
    }

    fn pick(
        &self,
        ray: &Ray3d,
        seen: impl Fn(Option<&RenderLayers>) -> bool,
        picks: &mut Vec<Pick>,
    ) {
        #[cfg(feature = "mesh_painting")]
        for (entity, displaced, transform, visible, pickable) in &self.objects {
            let Some((shown, surface)) = displaced.surface() else {
                continue;
            };
            // The object's own mesh is hidden, so its view visibility says nothing.
            if !visible.is_none_or(|v| v.get())
                || !seen(displaced.layers())
                || !pickable.is_none_or(|p| p.is_hoverable)
            {
                continue;
            }
            let front = painting::FaceSides::Front;
            let hit = crate::painted_height::raycast(shown, surface, transform, ray, front);
            picks.extend(hit.map(|hit| {
                let normal = transform.affine().matrix3.inverse().transpose() * hit.normal;
                let normal = normal.normalize_or(Vec3::Y);
                (entity, hit.t, ray.get_point(hit.t), normal)
            }));
        }
        #[cfg(not(feature = "mesh_painting"))]
        let _ = (ray, seen, picks);
    }
}

/// Hover and event-time picking share the same geometry and visibility rules.
#[derive(bevy::ecs::system::SystemParam)]
pub(crate) struct ObjectPicker<'w, 's> {
    pickables: Query<'w, 's, &'static Pickable>,
    layers: Query<'w, 's, &'static RenderLayers>,
    sculpted: Query<'w, 's, Sculpted<'static>>,
    indexed: Query<'w, 's, Indexed<'static>, Without<SculptSurface>>,
    signs: Signs<'w, 's>,
    moved: Moved<'w, 's>,
    ray_cast: MeshRayCast<'w, 's>,
}

impl ObjectPicker<'_, '_> {
    pub(crate) fn hits(&mut self, ray: Ray3d, camera_layers: Option<&RenderLayers>) -> Vec<Pick> {
        let Self {
            pickables,
            layers,
            sculpted,
            indexed,
            signs,
            moved,
            ray_cast,
        } = self;
        let camera_layers = camera_layers.cloned().unwrap_or_default();
        let seen = |layers: Option<&RenderLayers>| {
            camera_layers.intersects(&layers.cloned().unwrap_or_default())
        };
        let hoverable = |pickable: Option<&Pickable>| pickable.is_none_or(|p| p.is_hoverable);
        let settings = MeshRayCastSettings {
            filter: &|entity| {
                !sculpted.contains(entity)
                    && !moved.has(entity)
                    && indexed.get(entity).map_or(true, |o| o.1.made.is_none())
                    && seen(layers.get(entity).ok())
                    && hoverable(pickables.get(entity).ok())
            },
            early_exit_test: &|entity| pickables.get(entity).is_ok_and(|p| p.should_block_lower),
            ..default()
        };
        let mut picks: Vec<Pick> = ray_cast
            .cast_ray(ray, &settings)
            .iter()
            .map(|(entity, hit)| (*entity, hit.distance, hit.point, hit.normal))
            .collect();
        #[cfg(feature = "sculpting")]
        for (entity, surface, transform, visible, layers, pickable) in sculpted.iter() {
            if visible.get() && seen(layers) && hoverable(pickable) && !moved.has(entity) {
                let hit = crate::sculpt_picking::pick(&ray, surface.mesh(), None, transform);
                picks.extend(hit.map(|hit| {
                    let at = hit.position;
                    (entity, ray.origin.distance(at), at, hit.normal)
                }));
            }
        }
        for (entity, tree, transform, visible, layers, pickable) in indexed.iter() {
            let Some(surface) = tree.made.as_ref().filter(|_| visible.get()) else {
                continue;
            };
            if !seen(layers) || !hoverable(pickable) || moved.has(entity) {
                continue;
            }
            // Like Bevy, hit only sides that face the pointer.
            let sides = painting::FaceSides::Front;
            let hit = crate::surface_cache::raycast_world(surface, transform, &ray, sides);
            let outward = transform.affine().matrix3.determinant().signum();
            picks.extend(hit.map(|hit| {
                let corners = surface.face_positions(hit.point.face);
                let corners = corners.map(|p| transform.transform_point(p));
                let normal = (corners[1] - corners[0]).cross(corners[2] - corners[0]);
                let normal = (normal * outward).normalize_or(Vec3::Y);
                (entity, hit.t, ray.get_point(hit.t), normal)
            }));
        }
        moved.pick(&ray, seen, &mut picks);
        signs.pick(&ray, &mut picks);
        picks
    }
}

fn pick_objects(
    rays: Res<RayMap>,
    cameras: Query<(&Camera, Option<&RenderLayers>)>,
    mut picker: ObjectPicker,
    mut hits: MessageWriter<PointerHits>,
) {
    for (&id, &ray) in rays.iter() {
        let Ok((camera, camera_layers)) = cameras.get(id.camera) else {
            continue;
        };
        let picks = picker.hits(ray, camera_layers);
        if !picks.is_empty() {
            let picks = picks.into_iter().map(|(entity, distance, at, normal)| {
                let hit = HitData::new(id.camera, distance, Some(at), Some(normal));
                (entity, hit)
            });
            let order = camera.order as f32;
            hits.write(PointerHits::new(id.pointer, picks.collect(), order));
        }
    }
}

#[cfg(all(test, feature = "sculpting"))]
mod tests {
    use super::*;
    use bevy::picking::backend::ray::RayId;
    use bevy::picking::pointer::PointerId;

    #[test]
    fn a_sculpted_object_is_picked_through_its_surface_only() {
        let mut app = App::new();
        app.init_resource::<Assets<Mesh>>()
            .init_resource::<RayMap>()
            .add_message::<PointerHits>()
            .add_systems(Update, pick_objects);
        let mesh = Sphere::new(1.0).mesh().uv(16, 8);
        let surface = sculpting::ChunkedMesh::from_bevy_mesh(&mesh).unwrap();
        let surface = SculptSurface::new(surface, &mesh);
        let handle = app.world_mut().resource_mut::<Assets<Mesh>>().add(mesh);
        let object = app
            .world_mut()
            .spawn((
                Mesh3d(handle),
                surface,
                GlobalTransform::from_xyz(2.0, 0.0, 0.0),
                ViewVisibility::VISIBLE,
            ))
            .id();
        let camera = app.world_mut().spawn(Camera::default()).id();
        let mut picks = |x: f32| {
            let ray = Ray3d::new(Vec3::new(x, 0.1, 5.0), Dir3::NEG_Z);
            let mut rays = app.world_mut().resource_mut::<RayMap>();
            rays.map.insert(RayId::new(camera, PointerId::Mouse), ray);
            app.update();
            let mut hits = app.world_mut().resource_mut::<Messages<PointerHits>>();
            hits.drain().flat_map(|hits| hits.picks).collect::<Vec<_>>()
        };
        let hit = picks(2.0);
        assert_eq!(hit.len(), 1);
        assert_eq!(hit[0].0, object);
        assert!((hit[0].1.depth - 4.0).abs() < 0.05);
        assert!(picks(0.5).is_empty());
    }

    #[test]
    fn meshes_that_left_for_the_graphics_card_need_no_search_tree() {
        let mut app = App::new();
        app.init_resource::<Assets<Mesh>>()
            .add_message::<AssetEvent<Mesh>>()
            .add_systems(Update, index_large_objects);
        let mut mesh = Sphere::new(1.0).mesh().uv(400, 200);
        mesh.take_gpu_data().unwrap();
        let handle = app.world_mut().resource_mut::<Assets<Mesh>>().add(mesh);
        let piece = app.world_mut().spawn(Mesh3d(handle)).id();
        app.update();
        assert!(app.world().get::<SearchTree>(piece).is_none());
    }

    #[test]
    fn a_large_object_is_found_through_its_search_tree() {
        let mut app = App::new();
        app.init_resource::<Assets<Mesh>>()
            .init_resource::<RayMap>()
            .add_message::<PointerHits>()
            .add_message::<AssetEvent<Mesh>>()
            .add_systems(Update, (index_large_objects, pick_objects).chain());
        let mesh = Sphere::new(1.0).mesh().uv(400, 200);
        assert!(mesh.indices().unwrap().len() / 3 > TESTED_DIRECTLY);
        let handle = app.world_mut().resource_mut::<Assets<Mesh>>().add(mesh);
        let place = Transform::from_xyz(0.0, 2.0, 0.0).with_scale(Vec3::new(-1.0, 1.0, 2.0));
        let object = app
            .world_mut()
            .spawn((
                Mesh3d(handle.clone()),
                GlobalTransform::from(place),
                ViewVisibility::VISIBLE,
            ))
            .id();
        let camera = app.world_mut().spawn(Camera::default()).id();
        let ray = Ray3d::new(Vec3::new(0.3, 2.0, 5.0), Dir3::NEG_Z);
        let mut rays = app.world_mut().resource_mut::<RayMap>();
        rays.map.insert(RayId::new(camera, PointerId::Mouse), ray);
        let made = |app: &App| {
            let tree = app.world().get::<SearchTree>(object);
            tree.is_some_and(|t| t.made.is_some())
        };
        while !made(&app) {
            app.update();
        }
        app.world_mut()
            .resource_mut::<Messages<PointerHits>>()
            .clear();
        app.update();
        let mut hits = app.world_mut().resource_mut::<Messages<PointerHits>>();
        let picks: Vec<_> = hits.drain().flat_map(|hits| hits.picks).collect();
        assert_eq!(picks.len(), 1);
        assert_eq!(picks[0].0, object);
        let at = picks[0].1.position.unwrap();
        assert!((at.z - 2.0 * (1.0f32 - 0.09).sqrt()).abs() < 0.01, "{at}");
        assert!((picks[0].1.depth - (5.0 - at.z)).abs() < 1e-3);
        // A smaller mesh needs none.
        let small = app
            .world_mut()
            .resource_mut::<Assets<Mesh>>()
            .add(Cuboid::default());
        app.world_mut().entity_mut(object).insert(Mesh3d(small));
        app.update();
        assert!(app.world().get::<SearchTree>(object).is_none());
    }
}
