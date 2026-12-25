//! Makes ordinary scene objects ready for direct 3D painting.
//!
//! Any selectable object can be painted. Storage is created when it is first
//! touched: its own UVs are kept when they can hold independent paint, otherwise
//! the object receives an automatic layout on its own copy of the mesh.

use bevy::ecs::entity_disabling::Disabled;
use bevy::ecs::query::Allow;
use bevy::prelude::*;
use bevy::render::render_resource::TextureFormat;
use painting::MeshStorageMode;

use crate::{MeshIdGenerator, MeshPaintingResource, PaintableMesh};

/// Atlas edge for objects without their own texture.
const RESOLUTION: u32 = 1024;
const MAX_RESOLUTION: u32 = painting::MAX_CANVAS_SIZE;

/// Whether an object may be painted, now or after preparation.
pub(crate) fn eligible(world: &World, entity: Entity) -> bool {
    let Ok(entity) = world.get_entity(entity) else {
        return false;
    };
    if entity.contains::<crate::CanvasPlane>()
        || !entity.contains::<Mesh3d>()
        || !entity.contains::<MeshMaterial3d<StandardMaterial>>()
    {
        return false;
    }
    #[cfg(feature = "selection")]
    if entity.contains::<crate::Selectable>() {
        return true;
    }
    entity.contains::<PaintableMesh>()
}

pub(crate) fn any_eligible(world: &mut World) -> bool {
    let entities: Vec<_> = world
        .query_filtered::<Entity, With<Mesh3d>>()
        .iter(world)
        .collect();
    entities.into_iter().any(|e| eligible(world, e))
}

/// Ensure an object can receive direct paint, on layers. Existing paint is never
/// replaced.
pub(crate) fn prepare(world: &mut World, entity: Entity) -> Result<(), String> {
    prepare_storage(world, entity)?;
    // Paint from old files that cannot be layered exactly stays as it is.
    if let Err(reason) = crate::uv_layer_scene::enable(world, entity) {
        warn!("Painting without layers: {reason}");
    }
    Ok(())
}

fn prepare_storage(world: &mut World, entity: Entity) -> Result<(), String> {
    if !eligible(world, entity) {
        return Err("This surface is part of the scene setup and cannot be painted.".into());
    }
    if let Some(paintable) = world.get::<PaintableMesh>(entity).copied() {
        let has_ptex_paint = world
            .get_resource::<MeshPaintingResource>()
            .and_then(|r| r.get_ptex_surface(paintable.mesh_id))
            .is_some_and(|s| s.face_count() > 0);
        if has_ptex_paint {
            return Err("This object holds unsupported per-face (PTex) paint.".into());
        }
        if matches!(paintable.storage_mode, MeshStorageMode::UvAtlas { .. }) {
            if crate::direct_uv_tool::admitted(world, entity) {
                return Ok(());
            }
            // Canvas-projected paint owns the material. Shared layers keep it
            // and let direct strokes continue on top.
            let projected = world
                .get_resource::<crate::ProjectionTargets>()
                .is_some_and(|t| !t.document_layers(entity).is_empty());
            if projected {
                crate::uv_layer_scene::enable(world, entity)?;
                if crate::direct_uv_tool::admitted(world, entity) {
                    return Ok(());
                }
            }
            return Err(
                "This object's paint is not ready or was changed outside the painting tools."
                    .into(),
            );
        }
    }
    provision(world, entity)
}

/// An id that no object paints under, also none that was deleted and can come back.
pub(crate) fn free_id(world: &mut World) -> u32 {
    let mut used: std::collections::HashSet<u32> = world
        .query_filtered::<&PaintableMesh, Allow<Disabled>>()
        .iter(world)
        .map(|p| p.mesh_id)
        .collect();
    if let Some(paint) = world.get_resource::<MeshPaintingResource>() {
        used.extend(paint.installed_ids());
    }
    world.init_resource::<MeshIdGenerator>();
    let mut ids = world.resource_mut::<MeshIdGenerator>();
    loop {
        let id = ids.next();
        if !used.contains(&id) {
            return id;
        }
    }
}

fn provision(world: &mut World, entity: Entity) -> Result<(), String> {
    let material_handle = world
        .get::<MeshMaterial3d<StandardMaterial>>(entity)
        .ok_or("Missing material")?
        .0
        .clone();
    let targets = world.get_resource::<crate::ProjectionTargets>();
    // An object first painted through the canvas keeps that paint as layers, on
    // the same atlas size, over the appearance it had before.
    let projection = targets.and_then(|t| t.painted_over(entity));
    let projected = projection.is_some();
    let original = projection
        .as_ref()
        .map_or(&material_handle, |(original, _)| original);
    let mut material = world
        .resource::<Assets<StandardMaterial>>()
        .get(original)
        .ok_or("This object's material is still loading.")?
        .clone();
    let mut resolution = match &material.base_color_texture {
        _ if projected => projection
            .as_ref()
            .map(|(_, size)| *size)
            .unwrap_or_default(),
        None => (RESOLUTION, RESOLUTION),
        Some(texture) => {
            let image = world
                .resource::<Assets<Image>>()
                .get(texture)
                .ok_or("This object's texture is still loading.")?;
            let size = image.texture_descriptor.size;
            if image.texture_descriptor.format != TextureFormat::Rgba8UnormSrgb
                || image.data.is_none()
                || size.width.max(size.height) > MAX_RESOLUTION
            {
                return Err(format!(
                    "This object's {}x{} texture cannot be painted. Use an RGBA8 sRGB texture up to {MAX_RESOLUTION} pixels.",
                    size.width, size.height
                ));
            }
            (size.width, size.height)
        }
    };
    if resolution.0.max(resolution.1) > MAX_RESOLUTION {
        return Err(format!(
            "This object's {}x{} canvas paint is too large for 3D painting (limit {MAX_RESOLUTION}).",
            resolution.0, resolution.1
        ));
    }
    let mut redrawn = false;
    if !projected {
        let changed;
        (resolution, changed) =
            crate::uv_layout::separate_textured(world, entity, &material, resolution)?;
        if let Some(changed) = changed {
            material = changed;
            redrawn = true;
        }
    }

    // Paint is displayed through the material, so it must belong to one object.
    let shared = world
        .query::<(Entity, &MeshMaterial3d<StandardMaterial>)>()
        .iter(world)
        .any(|(other, m)| other != entity && m.0 == material_handle);
    if (shared || redrawn) && !projected {
        let own = world
            .resource_mut::<Assets<StandardMaterial>>()
            .add(material);
        world.entity_mut(entity).insert(MeshMaterial3d(own));
    }

    let mesh_id = free_id(world);
    world
        .entity_mut(entity)
        .remove::<crate::MeshPaintTexture>()
        .insert(PaintableMesh {
            mesh_id,
            storage_mode: MeshStorageMode::UvAtlas { resolution },
        });
    // Canvas paint added later must fit the same atlas.
    if let Some(mut target) = world.get_mut::<crate::ProjectionTarget>(entity)
        && !projected
        && target.texture_handle.is_none()
    {
        target.storage_mode = MeshStorageMode::UvAtlas { resolution };
    }
    // Paint storage records the appearance below the paint, not the projection.
    if let Some((original, _)) = &projection {
        world
            .entity_mut(entity)
            .insert(MeshMaterial3d(original.clone()));
    }
    let created = world.run_system_cached(crate::mesh_painting_system::setup_mesh_paint_textures);
    if projected {
        world
            .entity_mut(entity)
            .insert(MeshMaterial3d(material_handle));
    }
    created.map_err(|_| "Paint storage could not be created.")?;
    if projected {
        crate::uv_layer_scene::enable(world, entity)?;
    }
    crate::mesh_painting_system::sync_mesh_paint_owners(world);
    if crate::direct_uv_tool::admitted(world, entity) {
        Ok(())
    } else {
        Err("This object's geometry cannot store paint.".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::surface_cache::SurfaceCache;
    use painting::unwrap::uvs_are_paintable;

    fn world() -> World {
        let mut world = World::new();
        world.init_resource::<Assets<Mesh>>();
        world.init_resource::<Assets<Image>>();
        world.init_resource::<Assets<StandardMaterial>>();
        world.init_resource::<MeshPaintingResource>();
        world
    }
    fn object(world: &mut World, mesh: impl Into<Mesh>, m: &Handle<StandardMaterial>) -> Entity {
        let mesh = world.resource_mut::<Assets<Mesh>>().add(mesh.into());
        world
            .spawn((
                Mesh3d(mesh),
                MeshMaterial3d(m.clone()),
                GlobalTransform::default(),
                // Unsupported storage from older scenes becomes paintable too.
                PaintableMesh {
                    mesh_id: 0,
                    storage_mode: MeshStorageMode::Ptex {
                        face_resolution: 32,
                    },
                },
            ))
            .id()
    }

    #[test]
    fn a_deleted_object_keeps_its_paint_id_for_itself() {
        let mut world = world();
        let mut materials = world.resource_mut::<Assets<StandardMaterial>>();
        let material = materials.add(StandardMaterial::default());
        let first = object(&mut world, Sphere::new(0.5), &material);
        prepare(&mut world, first).unwrap();
        // The next number is already taken, as by an object of the first scene.
        let start = object(&mut world, Sphere::new(0.5), &material);
        prepare(&mut world, start).unwrap();
        let taken = world.get::<PaintableMesh>(start).unwrap().mesh_id;
        world.insert_resource(MeshIdGenerator::from_document(taken));
        world.entity_mut(start).insert(Disabled);

        let new = object(&mut world, Cuboid::new(1.0, 1.0, 1.0), &material);
        prepare(&mut world, new).unwrap();
        let id = world.get::<PaintableMesh>(new).unwrap().mesh_id;
        assert_ne!(id, taken);
        let paint = world.resource::<MeshPaintingResource>();
        assert!(paint.uv_layers(id).is_some(), "it is painted on layers");

        // Nothing is mixed up when the deletion is undone.
        world.entity_mut(start).remove::<Disabled>();
        prepare(&mut world, start).unwrap();
        prepare(&mut world, new).unwrap();
        assert!(crate::direct_uv_tool::admitted(&mut world, start));
        assert!(crate::direct_uv_tool::admitted(&mut world, new));
    }

    #[test]
    fn every_primitive_becomes_paintable_with_its_shape_and_normals_intact() {
        let mut world = world();
        let material = world
            .resource_mut::<Assets<StandardMaterial>>()
            .add(StandardMaterial::default());
        let shapes: Vec<Mesh> = vec![
            Cuboid::new(1.0, 1.0, 1.0).into(),
            Sphere::new(0.5).mesh().uv(32, 18),
            Cylinder::new(0.5, 1.0).into(),
            Plane3d::default().mesh().size(2.0, 2.0).into(),
            Torus::new(0.3, 0.5).into(),
            Cone::new(0.5, 1.0).into(),
            Capsule3d::new(0.25, 0.5).into(),
        ];
        let mut ids = std::collections::HashSet::new();
        let mut materials = std::collections::HashSet::new();
        for shape in shapes {
            let before = crate::project_assets::MeshDocument::capture(&shape).unwrap();
            before.validate().unwrap();
            let triangles = shape.indices().unwrap().len();
            let entity = object(&mut world, shape, &material);
            prepare(&mut world, entity).unwrap();
            let paintable = *world.get::<PaintableMesh>(entity).unwrap();
            assert!(ids.insert(paintable.mesh_id), "paint ids are unique");
            assert!(
                materials.insert(
                    world
                        .get::<MeshMaterial3d<StandardMaterial>>(entity)
                        .unwrap()
                        .0
                        .id()
                ),
                "each object displays its own paint"
            );
            let handle = world.get::<Mesh3d>(entity).unwrap().0.clone();
            let mesh = world.resource::<Assets<Mesh>>().get(&handle).unwrap();
            assert_eq!(mesh.indices().unwrap().len(), triangles);
            assert!(mesh.attribute(Mesh::ATTRIBUTE_NORMAL).is_some());
            let surface = world.resource_scope(|world, mut cache: Mut<SurfaceCache>| {
                cache
                    .surface(&world.resource_ref::<Assets<Mesh>>(), handle.id())
                    .unwrap()
            });
            assert!(uvs_are_paintable(&surface, 1024, 1024));
            // Preparing again keeps the same storage.
            prepare(&mut world, entity).unwrap();
            assert_eq!(
                world.get::<PaintableMesh>(entity).unwrap().mesh_id,
                paintable.mesh_id
            );
        }
    }

    #[test]
    fn textured_objects_with_stacked_uvs_get_a_layout_and_textures_of_their_own() {
        let mut world = world();
        let image = world.resource_mut::<Assets<Image>>().add(Image::new_fill(
            bevy::render::render_resource::Extent3d {
                width: 64,
                height: 64,
                depth_or_array_layers: 1,
            },
            bevy::render::render_resource::TextureDimension::D2,
            &[255; 4],
            TextureFormat::Rgba8UnormSrgb,
            default(),
        ));
        let material = world
            .resource_mut::<Assets<StandardMaterial>>()
            .add(StandardMaterial {
                base_color_texture: Some(image),
                ..default()
            });
        let entity = object(&mut world, Cuboid::new(1.0, 1.0, 1.0), &material);
        prepare(&mut world, entity).unwrap();
        let handle = &world.get::<Mesh3d>(entity).unwrap().0;
        let surface =
            crate::surface_cache::build(world.resource::<Assets<Mesh>>().get(handle).unwrap());
        assert!(uvs_are_paintable(&surface.unwrap(), 2048, 2048));
        let own = &world
            .get::<MeshMaterial3d<StandardMaterial>>(entity)
            .unwrap()
            .0;
        assert_ne!(own, &material, "other users of the material keep theirs");
        let own = world.resource::<Assets<StandardMaterial>>().get(own);
        let texture = own.unwrap().base_color_texture.clone().unwrap();
        let texture = world.resource::<Assets<Image>>().get(&texture).unwrap();
        assert_eq!(texture.width(), 2048);
        let covered = texture.data.as_ref().unwrap().chunks(4);
        assert!(covered.filter(|p| p[0] == 255).count() > 2048 * 1024);
        assert!(crate::direct_uv_tool::admitted(&mut world, entity));
        assert!(world.get::<crate::MeshPaintTexture>(entity).is_some());
    }
}
