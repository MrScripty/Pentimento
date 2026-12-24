//! Parts of an object that are too small for faces of the wanted size. They keep their
//! shape as a few triangles instead of being remeshed.

use super::prepare;
use crate::chunking::{NO_DIAGONAL, SurfaceMesh};
use crate::operations::OperationError;
use crate::trimesh::NONE;
use glam::Vec3;

/// Smallest area of a part that is remeshed, in faces of the result. Fewer faces can
/// hardly close around a part.
const SMALLEST: f32 = 12.0;

/// Take the small parts out of a surface that is measured in edge lengths of the
/// result, and simplify them.
pub(super) fn take(surface: &mut SurfaceMesh) -> Result<Option<SurfaceMesh>, OperationError> {
    let part = parts(surface);
    let mut areas = vec![0.0f32; surface.positions.len()];
    for corners in &surface.triangles {
        let [a, b, c] = corners.map(|v| surface.positions[v as usize]);
        areas[part[corners[0] as usize] as usize] += (b - a).cross(c - a).length() * 0.5;
    }
    let is_small = |corners: &[u32; 3]| areas[part[corners[0] as usize] as usize] < SMALLEST;
    if !surface.triangles.iter().any(is_small) {
        return Ok(None);
    }
    let (small, large): (Vec<_>, Vec<_>) = surface.triangles.iter().copied().partition(is_small);
    let specks = only(surface, small);
    *surface = only(surface, large);
    prepare::simplified(specks).map(Some)
}

/// A number for every vertex that is the same for all vertices of a connected part.
fn parts(surface: &SurfaceMesh) -> Vec<u32> {
    let mut parents: Vec<u32> = (0..surface.positions.len() as u32).collect();
    fn first(parents: &mut [u32], mut v: u32) -> u32 {
        while parents[v as usize] != v {
            // Shorten the way for the next search.
            parents[v as usize] = parents[parents[v as usize] as usize];
            v = parents[v as usize];
        }
        v
    }
    for &[a, b, c] in &surface.triangles {
        let root = first(&mut parents, a);
        for v in [b, c] {
            let other = first(&mut parents, v);
            parents[other as usize] = root;
        }
    }
    let count = parents.len() as u32;
    (0..count).map(|v| first(&mut parents, v)).collect()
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
pub(super) fn put_back(surface: &mut SurfaceMesh, specks: SurfaceMesh) {
    fn join<T: Copy>(values: &mut Vec<T>, more: Vec<T>, counts: [usize; 2], none: T) {
        if !values.is_empty() || !more.is_empty() {
            values.resize(counts[0], none);
            values.extend(more);
            values.resize(counts[0] + counts[1], none);
        }
    }
    let first = surface.positions.len() as u32;
    let vertices = [surface.positions.len(), specks.positions.len()];
    let triangles = [surface.triangles.len(), specks.triangles.len()];
    join(&mut surface.normals, specks.normals, vertices, Vec3::Y);
    join(&mut surface.hard, specks.hard, vertices, false);
    join(&mut surface.mask, specks.mask, vertices, 0.0);
    join(&mut surface.diagonals, Vec::new(), triangles, NO_DIAGONAL);
    surface.positions.extend(specks.positions);
    let moved = specks.triangles.into_iter().map(|t| t.map(|v| v + first));
    surface.triangles.extend(moved);
}
