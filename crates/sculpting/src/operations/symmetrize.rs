//! Replacing one side of the surface by the mirror image of the other.

use super::OperationError;
use crate::chunking::{ChunkedMesh, NO_DIAGONAL, SurfaceMesh};
use glam::{Vec2, Vec3};
use rayon::prelude::*;

/// Vertices this close to the plane, as a share of their shortest edge, move onto
/// it. Cutting beside them would leave slivers.
const SNAP: f32 = 0.05;

pub(super) fn symmetrize(
    mesh: &ChunkedMesh,
    axis: usize,
    positive: bool,
) -> Result<SurfaceMesh, OperationError> {
    let mut surface = mesh.surface();
    let side = if positive { 1.0 } else { -1.0 };
    let mut height: Vec<f32> = surface.positions.iter().map(|p| p[axis] * side).collect();
    let mut shortest = vec![f32::MAX; height.len()];
    for corners in &surface.triangles {
        for i in 0..3 {
            let (a, b) = (corners[i] as usize, corners[(i + 1) % 3] as usize);
            let length = surface.positions[a].distance(surface.positions[b]);
            shortest[a] = shortest[a].min(length);
            shortest[b] = shortest[b].min(length);
        }
    }
    for (vertex, height) in height.iter_mut().enumerate() {
        if height.abs() <= shortest[vertex] * SNAP {
            *height = 0.0;
            surface.positions[vertex][axis] = 0.0;
        }
    }
    let below = |v: u32| height[v as usize] < 0.0;
    let above = |v: u32| height[v as usize] > 0.0;

    // One new vertex for each edge that crosses the plane, listed from below.
    let mut cuts: Vec<(u32, u32)> = surface
        .triangles
        .par_iter()
        .flat_map_iter(|c| [(c[0], c[1]), (c[1], c[2]), (c[2], c[0])])
        .filter_map(
            |(a, b)| match (below(a) && above(b), above(a) && below(b)) {
                (true, _) => Some((a, b)),
                (_, true) => Some((b, a)),
                _ => None,
            },
        )
        .collect();
    cuts.par_sort_unstable();
    cuts.dedup();
    let old_count = surface.positions.len();
    let share = |low: u32, high: u32| {
        let (low, high) = (height[low as usize], height[high as usize]);
        low / (low - high)
    };
    for &(low, high) in &cuts {
        let (t, a, b) = (share(low, high), low as usize, high as usize);
        let mut at = surface.positions[a].lerp(surface.positions[b], t);
        at[axis] = 0.0;
        surface.positions.push(at);
        let normal = surface.normals[a].lerp(surface.normals[b], t);
        surface
            .normals
            .push(normal.normalize_or(surface.normals[a]));
        if !surface.hard.is_empty() {
            surface.hard.push(surface.hard[a] && surface.hard[b]);
        }
        if !surface.mask.is_empty() {
            let (a, b) = (surface.mask[a], surface.mask[b]);
            surface.mask.push(a + (b - a) * t);
        }
    }
    let cut = |low: u32, high: u32| {
        let index = cuts.binary_search(&(low, high)).expect("listed above");
        (old_count + index) as u32
    };

    let mut triangles = Vec::new();
    let mut uvs = Vec::new();
    let mut diagonals = Vec::new();
    for (face, corners) in surface.triangles.iter().enumerate() {
        if !corners.iter().any(|&v| above(v)) {
            continue; // Below the plane or in it.
        }
        let uv = surface.uvs.get(face).copied().unwrap_or_default();
        let mut polygon: Vec<(u32, Vec2)> = Vec::with_capacity(4);
        for i in 0..3 {
            let (a, b) = (corners[i], corners[(i + 1) % 3]);
            let (uv_a, uv_b) = (uv[i], uv[(i + 1) % 3]);
            if !below(a) {
                polygon.push((a, uv_a));
            }
            if below(a) && above(b) {
                polygon.push((cut(a, b), uv_a.lerp(uv_b, share(a, b))));
            } else if above(a) && below(b) {
                polygon.push((cut(b, a), uv_b.lerp(uv_a, share(b, a))));
            }
        }
        if !surface.diagonals.is_empty() {
            // Cut faces become triangles, and with them their other halves.
            let whole = polygon.len() == 3 && polygon.iter().zip(corners).all(|(a, b)| a.0 == *b);
            let edge = if whole {
                surface.diagonals[face]
            } else {
                NO_DIAGONAL
            };
            diagonals.extend(std::iter::repeat_n(edge, polygon.len() - 2));
        }
        for i in 1..polygon.len() - 1 {
            let part = [polygon[0], polygon[i], polygon[i + 1]];
            triangles.push(part.map(|(vertex, _)| vertex));
            if !surface.uvs.is_empty() {
                uvs.push(part.map(|(_, uv)| uv));
            }
        }
    }

    // The halves are joined where the kept one ends at the plane. A kept part that
    // only touches the plane stays apart from its image.
    let in_plane = |v: u32| v as usize >= old_count || height[v as usize] == 0.0;
    let mut edges: Vec<(u32, u32)> = triangles
        .par_iter()
        .flat_map_iter(|c: &[u32; 3]| [(c[0], c[1]), (c[1], c[2]), (c[2], c[0])])
        .filter(|&(a, b)| in_plane(a) && in_plane(b))
        .map(|(a, b)| (a.min(b), a.max(b)))
        .collect();
    edges.par_sort_unstable();
    let mut shared = vec![false; surface.positions.len()];
    for edge in edges.chunk_by(|a, b| a == b).filter(|same| same.len() == 1) {
        shared[edge[0].0 as usize] = true;
        shared[edge[0].1 as usize] = true;
    }

    let mut used = vec![false; surface.positions.len()];
    for &vertex in triangles.as_flattened() {
        used[vertex as usize] = true;
    }
    let mut result = SurfaceMesh::default();
    let mut places = vec![[0u32; 2]; surface.positions.len()];
    for vertex in (0..used.len()).filter(|&vertex| used[vertex]) {
        let images = if shared[vertex] { 1 } else { 2 };
        for (image, place) in places[vertex].iter_mut().enumerate().take(images) {
            let mut signs = Vec3::ONE;
            if image == 1 {
                signs[axis] = -1.0;
            }
            *place = result.positions.len() as u32;
            result.positions.push(surface.positions[vertex] * signs);
            result.normals.push(surface.normals[vertex] * signs);
            if !surface.hard.is_empty() {
                result.hard.push(surface.hard[vertex]);
            }
            if !surface.mask.is_empty() {
                result.mask.push(surface.mask[vertex]);
            }
        }
        if images == 1 {
            places[vertex][1] = places[vertex][0];
        }
    }
    result.triangles = triangles
        .iter()
        .map(|corners| corners.map(|v| places[v as usize][0]))
        .chain(triangles.iter().map(|&[a, b, c]| {
            // A mirror turns triangles over.
            [a, c, b].map(|v| places[v as usize][1])
        }))
        .collect();
    let mirrored: Vec<_> = uvs.iter().map(|&[a, b, c]| [a, c, b]).collect();
    result.uvs = uvs;
    result.uvs.extend(mirrored);
    let mirrored: Vec<_> = diagonals
        .iter()
        .map(|&edge| if edge == NO_DIAGONAL { edge } else { 2 - edge })
        .collect();
    result.diagonals = diagonals;
    result.diagonals.extend(mirrored);
    if result.triangles.is_empty() {
        return Err(OperationError::Empty);
    }
    let mut result = result.separate_fans()?;
    result.refresh_normals();
    Ok(result)
}
