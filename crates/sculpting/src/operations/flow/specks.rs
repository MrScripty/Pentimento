//! Parts of an object that are too small for faces of the wanted size. They keep their
//! shape as a few triangles instead of being remeshed.

use super::original::Source;
use super::prepare;
use crate::chunking::{NO_DIAGONAL, SurfaceMesh};
use crate::operations::OperationError;
use crate::trimesh::{NONE, TriMesh};
use glam::Vec3;
use rayon::prelude::*;

/// Smallest area of a part that is remeshed, in faces of the result. Fewer faces can
/// hardly close around a part.
pub(super) const SMALLEST: f32 = 12.0;

/// The original in edge lengths of the result: the parts to remesh, and the small ones
/// simplified.
pub(super) fn sorted(source: &Source) -> Result<(TriMesh, Option<SurfaceMesh>), OperationError> {
    let original = &source.original;
    if !source.has_small() {
        let mut mesh = original.mesh.clone();
        let positions = mesh.positions.par_iter_mut();
        positions.for_each(|p| *p /= source.unit);
        return Ok((mesh, None));
    }
    let mesh = &original.mesh;
    let surface = SurfaceMesh {
        positions: mesh.positions.iter().map(|p| *p / source.unit).collect(),
        normals: mesh.normals.clone(),
        hard: (0..mesh.vertex_count() as u32)
            .map(|v| mesh.is_hard(v))
            .collect(),
        mask: original.mask.clone(),
        ..Default::default()
    };
    let small = |face: &usize| source.is_small(*face as u32);
    let (small, large): (Vec<usize>, Vec<usize>) = (0..mesh.face_count()).partition(small);
    let of = |faces: Vec<usize>| faces.into_iter().map(|f| mesh.triangles[f]).collect();
    let specks = prepare::simplified(only(&surface, of(small)))?;
    let mut large = only(&surface, of(large)).connected()?;
    large.mask = Vec::new();
    Ok((large, Some(specks)))
}

/// The surface with only some of its triangles.
fn only(surface: &SurfaceMesh, mut triangles: Vec<[u32; 3]>) -> SurfaceMesh {
    let mut place = vec![NONE; surface.positions.len()];
    let mut sources: Vec<usize> = Vec::new();
    for v in triangles.iter_mut().flatten() {
        let old = *v as usize;
        if place[old] == NONE {
            place[old] = sources.len() as u32;
            sources.push(old);
        }
        *v = place[old];
    }
    fn pick<T: Copy>(values: &[T], sources: &[usize]) -> Vec<T> {
        let from = if values.is_empty() { &[] } else { sources };
        from.iter().map(|&v| values[v]).collect()
    }
    SurfaceMesh {
        positions: pick(&surface.positions, &sources),
        normals: pick(&surface.normals, &sources),
        hard: pick(&surface.hard, &sources),
        mask: pick(&surface.mask, &sources),
        triangles,
        ..Default::default()
    }
}

/// Put small parts beside a remeshed surface.
pub(super) fn put_back(surface: &mut SurfaceMesh, specks: &SurfaceMesh) {
    fn join<T: Copy>(values: &mut Vec<T>, more: &[T], counts: [usize; 2], none: T) {
        if !values.is_empty() || !more.is_empty() {
            values.resize(counts[0], none);
            values.extend_from_slice(more);
            values.resize(counts[0] + counts[1], none);
        }
    }
    let first = surface.positions.len() as u32;
    let vertices = [surface.positions.len(), specks.positions.len()];
    let triangles = [surface.triangles.len(), specks.triangles.len()];
    join(&mut surface.normals, &specks.normals, vertices, Vec3::Y);
    join(&mut surface.hard, &specks.hard, vertices, false);
    join(&mut surface.mask, &specks.mask, vertices, 0.0);
    join(&mut surface.diagonals, &[], triangles, NO_DIAGONAL);
    surface.positions.extend_from_slice(&specks.positions);
    let moved = specks.triangles.iter().map(|t| t.map(|v| v + first));
    surface.triangles.extend(moved);
}
