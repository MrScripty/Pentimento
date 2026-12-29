//! Gives a mesh a UV layout in which every part of the surface has its own texels.

use bevy::mesh::{Indices, VertexAttributeValues};
use bevy::prelude::*;
#[cfg(feature = "mesh_painting")]
use painting::SurfaceAtlas;
use painting::SurfaceMesh;
use painting::unwrap::{Unwrap, unwrap, uvs_are_paintable};
use std::collections::HashMap;
use std::sync::Arc;

use crate::surface_cache::SurfaceCache;
use crate::uv_textures;

fn surface(world: &mut World, entity: Entity) -> Result<Arc<SurfaceMesh>, String> {
    let mesh_id = world.get::<Mesh3d>(entity).ok_or("Missing mesh")?.0.id();
    world.init_resource::<SurfaceCache>();
    let surface = world.resource_scope(|world, mut cache: Mut<SurfaceCache>| {
        cache.surface(&world.resource_ref::<Assets<Mesh>>(), mesh_id)
    });
    let message = "This object's geometry is not a triangle mesh that can be painted.";
    surface.ok_or(message.into())
}

/// Ensure an object's UVs can hold independent paint at an atlas size. Its mesh
/// is replaced by an unwrapped copy only when the current layout overlaps and no
/// texture depends on that layout.
pub(crate) fn separate(
    world: &mut World,
    entity: Entity,
    material: &StandardMaterial,
    (width, height): (u32, u32),
) -> Result<(), String> {
    let surface = surface(world, entity)?;
    if uvs_are_paintable(&surface, width, height) {
        return Ok(());
    }
    if uv_textures::has_textures(material) {
        return Err("This object's textures share overlapping UVs.".into());
    }
    if let Some(done) = lay_out_source(world, entity, (width, height)) {
        return done;
    }
    let (mesh, animation) = unwrapped(world, entity, &surface, (width, height))?;
    let handle = world.resource_mut::<Assets<Mesh>>().add(mesh);
    world.entity_mut(entity).insert(Mesh3d(handle));
    if let Some(animation) = animation {
        world.entity_mut(entity).insert(animation);
    }
    Ok(())
}

/// Lay out what an object's mesh asset was made from, so that detail levels and
/// polygons stay. `None` if there is only the asset.
fn lay_out_source(
    world: &mut World,
    entity: Entity,
    size: (u32, u32),
) -> Option<Result<(), String>> {
    #[cfg(all(feature = "sculpting", feature = "mesh_painting"))]
    if let Some(done) = crate::sculpt_mode::lay_out_levels(world, entity, size) {
        return Some(done);
    }
    #[cfg(all(feature = "mesh_editing", feature = "mesh_painting"))]
    if let Some(done) = crate::mesh_edit::lay_out(world, entity, size) {
        return Some(done);
    }
    let _ = (world, entity, size);
    None
}

/// Like [`separate`], but textures that depend on an overlapping layout are drawn
/// again for the new one. Returns the atlas size to paint at, and the material if it
/// changed.
#[cfg(feature = "mesh_painting")]
pub(crate) fn separate_textured(
    world: &mut World,
    entity: Entity,
    material: &StandardMaterial,
    size: (u32, u32),
    redraw_size: Option<(u32, u32)>,
) -> Result<((u32, u32), Option<StandardMaterial>), String> {
    let old = surface(world, entity)?;
    if !uv_textures::has_textures(material) || uvs_are_paintable(&old, size.0, size.1) {
        return separate(world, entity, material, size).map(|()| (size, None));
    }
    if material.depth_map.is_some() {
        return Err("This object's depth texture shares overlapping UVs.".into());
    }
    let size = redraw_size
        .unwrap_or_else(|| uv_textures::size(material, world.resource::<Assets<Image>>()));
    crate::graphics_limits::texture(size, crate::graphics_limits::texture_edge(world))?;
    painting::memory::room_for(u64::from(size.0) * u64::from(size.1) * 96)
        .map_err(|e| format!("Cannot separate this object's texture coordinates. {e}"))?;
    let shown = world.get::<Mesh3d>(entity).cloned();
    #[cfg(feature = "sculpting")]
    let sculpt = world
        .get::<crate::sculpt_mode::SculptSurface>(entity)
        .cloned();
    #[cfg(feature = "mesh_editing")]
    let polygons = world.get::<crate::ModelPolygons>(entity).cloned();
    if let Some(done) = lay_out_source(world, entity, size) {
        done?;
        let laid_out = world
            .get::<Mesh3d>(entity)
            .and_then(|mesh| world.resource::<Assets<Mesh>>().get(&mesh.0))
            .cloned()
            .ok_or("Missing mesh asset")?;
        let redrawn = redraw(world, entity, material, &old, laid_out, size);
        if redrawn.is_err() {
            let mut object = world.entity_mut(entity);
            if let Some(shown) = shown {
                object.insert(shown);
            }
            #[cfg(feature = "sculpting")]
            if let Some(sculpt) = sculpt {
                object.insert(sculpt);
            }
            #[cfg(feature = "mesh_editing")]
            if let Some(polygons) = polygons {
                object.insert(polygons);
            }
        }
        return redrawn;
    }
    let (mesh, animation) = unwrapped(world, entity, &old, size)?;
    let changed = redraw(world, entity, material, &old, mesh, size)?;
    if let Some(animation) = animation {
        world.entity_mut(entity).insert(animation);
    }
    Ok(changed)
}

/// Give an object a mesh with a new layout and textures drawn again to match.
#[cfg(feature = "mesh_painting")]
fn redraw(
    world: &mut World,
    entity: Entity,
    material: &StandardMaterial,
    old: &SurfaceMesh,
    mut mesh: Mesh,
    size: (u32, u32),
) -> Result<((u32, u32), Option<StandardMaterial>), String> {
    let new = crate::surface_cache::build(&mesh)
        .and_then(|surface| SurfaceAtlas::new(surface, size.0, size.1))
        .ok_or("This object's geometry cannot store paint.")?;
    let mut images = world.resource_mut::<Assets<Image>>();
    let material = uv_textures::redraw_all(material, &mut images, old, &new)?;
    if material.normal_map_texture.is_some()
        && let Err(problem) = mesh.generate_tangents()
    {
        warn!("The normal map of {entity:?} is not shown: {problem}");
    }
    let handle = world.resource_mut::<Assets<Mesh>>().add(mesh);
    world.entity_mut(entity).insert(Mesh3d(handle));
    Ok((size, Some(material)))
}

/// A copy of an object's mesh in which every triangle has its own texels.
fn unwrapped(
    world: &World,
    entity: Entity,
    surface: &SurfaceMesh,
    (width, height): (u32, u32),
) -> Result<(Mesh, Option<crate::animation::Animation>), String> {
    let mesh_id = world.get::<Mesh3d>(entity).ok_or("Missing mesh")?.0.id();
    let layout = unwrap(surface, width, height)
        .ok_or("This object's geometry is too fragmented to unwrap for painting.")?;
    let source = world
        .resource::<Assets<Mesh>>()
        .get(mesh_id)
        .ok_or("Missing mesh asset")?;
    let mut animation = world.get::<crate::animation::Animation>(entity).cloned();
    let mesh = apply(source, surface, &layout, animation.as_mut());
    Ok((mesh, animation))
}

/// Copy a mesh with new UVs, splitting vertices only along chart borders.
fn apply(
    source: &Mesh,
    surface: &SurfaceMesh,
    layout: &Unwrap,
    animation: Option<&mut crate::animation::Animation>,
) -> Mesh {
    let mut vertices: HashMap<(u32, u32), u32> = HashMap::new();
    let (mut originals, mut uvs, mut indices) = (Vec::new(), Vec::new(), Vec::new());
    for face in 0..surface.face_count() as u32 {
        let chart = layout.charts[face as usize];
        let corners = layout.uvs[face as usize];
        for (vertex, uv) in surface.render_corners(face).into_iter().zip(corners) {
            let id = *vertices.entry((vertex, chart)).or_insert_with(|| {
                originals.push(vertex);
                uvs.push(uv.to_array());
                originals.len() as u32 - 1
            });
            indices.push(id);
        }
    }
    let mut mesh = source.clone();
    // Expanding by the original index of each new vertex carries every other
    // attribute across, including ones added by importers.
    if let Some(animation) = animation {
        animation.remap_vertices(&originals);
    }
    mesh.insert_indices(Indices::U32(originals));
    mesh.duplicate_vertices();
    mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, VertexAttributeValues::Float32x2(uvs));
    mesh.insert_indices(Indices::U32(indices));
    // Tangents describe the previous UV directions.
    mesh.remove_attribute(Mesh::ATTRIBUTE_TANGENT);
    mesh
}
