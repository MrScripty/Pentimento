//! Painted height that becomes real geometry.

use super::{MAX_FACES, OperationError, rebuild};
use crate::chunking::{ChunkId, ChunkedMesh};
use crate::displaced::{Displacement, Sides};
use crate::levels::{Step, Topology, add_flat, refine_diagonals, refine_uvs, spread_normals};
use crate::normals::{Moved, refresh_normals};
use crate::render::Shown;
use glam::Vec3;
use rayon::prelude::*;
use std::collections::BTreeSet;

/// Move the surface to where painted height shows it, after splitting every triangle in
/// four `splits` times so that it can hold finer details.
///
/// The surface that is shown takes part, whatever its level. A surface with detail
/// levels gets a new one for each split, so its lower levels stay what they are.
/// Splitting does not round: the result lies exactly where the displaced surface was
/// shown. Masks protect from brushes, not from this.
pub fn bake_height(
    mesh: &ChunkedMesh,
    displacement: &Displacement,
    splits: u32,
) -> Result<ChunkedMesh, OperationError> {
    let faces = 1usize.checked_shl(2 * splits);
    let faces = faces.and_then(|times| mesh.total_face_count().checked_mul(times));
    if splits > 0 && faces.is_none_or(|faces| faces > MAX_FACES) {
        return Err(OperationError::TooLarge);
    }
    let mut fine = mesh.clone();
    if mesh.level_count() > 1 {
        if splits > 0 && mesh.level() + 1 < mesh.level_count() {
            return Err(OperationError::NotHighest);
        }
        for _ in 0..splits {
            fine = add_flat(&fine)?;
        }
    } else if splits > 0 {
        fine = split(mesh, splits)?;
    }
    displace(&mut fine, displacement);
    Ok(fine)
}

/// The same shape and shading from smaller triangles.
fn split(mesh: &ChunkedMesh, splits: u32) -> Result<ChunkedMesh, OperationError> {
    let mut surface = mesh.surface();
    for _ in 0..splits {
        let count = surface.positions.len();
        let topology = Topology::of(count, std::mem::take(&mut surface.triangles))
            .map_err(|e| OperationError::Invalid(e.to_string()))?;
        let step = Step::new(topology);
        let at = &surface.positions;
        surface.positions = step.spread(at, |a, b, _| (at[a as usize] + at[b as usize]) * 0.5);
        surface.normals = spread_normals(&step, &surface.normals);
        if !surface.hard.is_empty() {
            let hard = &surface.hard;
            surface.hard = step.spread(hard, |a, b, _| hard[a as usize] && hard[b as usize]);
        }
        surface.mask = step.spread_mask(&surface.mask);
        surface.uvs = refine_uvs(&surface.uvs);
        surface.diagonals = refine_diagonals(&surface.diagonals);
        surface.triangles = step.refine().triangles;
    }
    let (mut fine, _) = rebuild(surface, &mesh.config)?;
    fine.uv_layout = mesh.uv_layout;
    Ok(fine)
}

fn displace(mesh: &mut ChunkedMesh, displacement: &Displacement) {
    let all: BTreeSet<ChunkId> = mesh.chunks.keys().copied().collect();
    let shown = Shown::of(mesh, &all);
    let sides = Sides::of(mesh, &shown);
    let shown: Vec<_> = shown.into_iter().collect();
    let places: Vec<Vec<Vec3>> = shown
        .into_par_iter()
        .map(|(id, shown)| sides.places(&mesh.chunks[&id], &shown, displacement))
        .collect();
    let chunks: Vec<_> = mesh.chunks.values_mut().zip(places).collect();
    chunks.into_par_iter().for_each(|(chunk, places)| {
        if *chunk.mesh.positions == *places {
            return;
        }
        chunk.mesh.positions = places;
        chunk.recalculate_bounds();
        chunk.mark_moved();
    });
    refresh_normals(mesh, Moved::all(mesh));
    mesh.recalculate_bounds();
}

#[cfg(test)]
#[path = "height_tests.rs"]
mod tests;
