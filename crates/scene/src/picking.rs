//! Which object is under the pointer.
//!
//! The mesh picking of Bevy tests every triangle of an object on every frame. A
//! sculpted object may have millions, so its surface answers through its chunks.

use bevy::camera::visibility::RenderLayers;
use bevy::picking::PickingSystems;
use bevy::picking::backend::ray::RayMap;
use bevy::picking::backend::{HitData, PointerHits};
use bevy::picking::mesh_picking::ray_cast::{MeshRayCast, MeshRayCastSettings};
use bevy::picking::prelude::Pickable;
use bevy::prelude::*;

#[cfg(feature = "sculpting")]
use crate::sculpt_mode::SculptSurface;
#[cfg(not(feature = "sculpting"))]
#[derive(Component)]
struct SculptSurface;

pub(crate) struct ObjectPickingPlugin;

impl Plugin for ObjectPickingPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(PreUpdate, pick_objects.in_set(PickingSystems::Backend));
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

fn pick_objects(
    rays: Res<RayMap>,
    cameras: Query<(&Camera, Option<&RenderLayers>)>,
    pickables: Query<&Pickable>,
    layers: Query<&RenderLayers>,
    sculpted: Query<Sculpted>,
    mut ray_cast: MeshRayCast,
    mut hits: MessageWriter<PointerHits>,
) {
    for (&id, &ray) in rays.iter() {
        let Ok((camera, camera_layers)) = cameras.get(id.camera) else {
            continue;
        };
        let camera_layers = camera_layers.cloned().unwrap_or_default();
        let seen = |layers: Option<&RenderLayers>| {
            camera_layers.intersects(&layers.cloned().unwrap_or_default())
        };
        let hoverable = |pickable: Option<&Pickable>| pickable.is_none_or(|p| p.is_hoverable);
        let settings = MeshRayCastSettings {
            filter: &|entity| {
                !sculpted.contains(entity)
                    && seen(layers.get(entity).ok())
                    && hoverable(pickables.get(entity).ok())
            },
            early_exit_test: &|entity| pickables.get(entity).is_ok_and(|p| p.should_block_lower),
            ..default()
        };
        let mut picks: Vec<_> = ray_cast
            .cast_ray(ray, &settings)
            .iter()
            .map(|(entity, hit)| (*entity, hit.distance, hit.point, hit.normal))
            .collect();
        #[cfg(feature = "sculpting")]
        for (entity, surface, transform, visible, layers, pickable) in &sculpted {
            if visible.get() && seen(layers) && hoverable(pickable) {
                let hit = crate::sculpt_picking::pick(&ray, surface.mesh(), transform);
                picks.extend(hit.map(|(at, normal)| (entity, ray.origin.distance(at), at, normal)));
            }
        }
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
        let mesh = Mesh::from(Sphere::new(1.0).mesh().uv(16, 8));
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
}
