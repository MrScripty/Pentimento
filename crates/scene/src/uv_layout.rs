//! Gives a mesh a UV layout in which every part of the surface has its own texels.

use bevy::mesh::{Indices, VertexAttributeValues};
use bevy::prelude::*;
use painting::SurfaceMesh;
use painting::unwrap::{Unwrap, unwrap, uvs_are_paintable};
use std::collections::HashMap;

use crate::surface_cache::SurfaceCache;

/// Ensure an object's UVs can hold independent paint at an atlas size. Its mesh
/// is replaced by an unwrapped copy only when the current layout overlaps and no
/// texture depends on that layout.
pub(crate) fn separate(
    world: &mut World,
    entity: Entity,
    material: &StandardMaterial,
    (width, height): (u32, u32),
) -> Result<(), String> {
    let mesh_id = world.get::<Mesh3d>(entity).ok_or("Missing mesh")?.0.id();
    world.init_resource::<SurfaceCache>();
    let surface = world
        .resource_scope(|world, mut cache: Mut<SurfaceCache>| {
            cache.surface(&world.resource_ref::<Assets<Mesh>>(), mesh_id)
        })
        .ok_or("This object's geometry is not a triangle mesh that can be painted.")?;
    if uvs_are_paintable(&surface, width, height) {
        return Ok(());
    }
    let mapped = [
        &material.base_color_texture,
        &material.normal_map_texture,
        &material.metallic_roughness_texture,
        &material.occlusion_texture,
        &material.emissive_texture,
        &material.depth_map,
    ];
    if mapped.into_iter().any(Option::is_some) {
        return Err("This object's textures share overlapping UVs. Give it non-overlapping UVs to paint it.".into());
    }
    #[cfg(feature = "sculpting")]
    if let Some(done) = crate::sculpt_mode::lay_out_levels(world, entity, (width, height)) {
        return done;
    }
    let layout = unwrap(&surface, width, height)
        .ok_or("This object's geometry is too fragmented to unwrap for painting.")?;
    let source = world
        .resource::<Assets<Mesh>>()
        .get(mesh_id)
        .ok_or("Missing mesh asset")?;
    let unwrapped = apply(source, &surface, &layout);
    let handle = world.resource_mut::<Assets<Mesh>>().add(unwrapped);
    world.entity_mut(entity).insert(Mesh3d(handle));
    Ok(())
}

/// Copy a mesh with new UVs, splitting vertices only along chart borders.
fn apply(source: &Mesh, surface: &SurfaceMesh, layout: &Unwrap) -> Mesh {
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
    mesh.insert_indices(Indices::U32(originals));
    mesh.duplicate_vertices();
    mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, VertexAttributeValues::Float32x2(uvs));
    mesh.insert_indices(Indices::U32(indices));
    // Tangents describe the previous UV directions; nothing here samples them.
    mesh.remove_attribute(Mesh::ATTRIBUTE_TANGENT);
    mesh
}
