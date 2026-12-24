//! Loop subdivision.

use super::{MAX_FACES, OperationError};
use crate::chunking::{ChunkedMesh, SurfaceMesh};
use crate::trimesh::{NO_DIAGONAL, TriMesh, next, prev};
use glam::{Vec2, Vec3};
use rayon::prelude::*;

/// Split every triangle in four and round the result. Masked vertices stay, and the
/// new ones between them lie on the old edges.
pub(super) fn subdivide(mesh: &ChunkedMesh) -> Result<SurfaceMesh, OperationError> {
    if mesh.total_face_count() * 4 > MAX_FACES {
        return Err(OperationError::TooLarge);
    }
    let old = mesh.surface().connected()?;
    let count = old.vertex_count();
    let edges = old.triangles.len() as u32 * 3;
    // Number the edges, each by the smaller of its two directions.
    let mut number = vec![0u32; edges as usize];
    let mut leading = Vec::with_capacity(edges as usize / 2 + 1);
    for edge in 0..edges {
        number[edge as usize] = match old.twin(edge) {
            Some(twin) if twin < edge => number[twin as usize],
            _ => {
                leading.push(edge);
                (count + leading.len() - 1) as u32
            }
        };
    }
    let points: Vec<(Vec3, f32)> = (0..count as u32)
        .into_par_iter()
        .map(|vertex| (round_vertex(&old, vertex), old.mask(vertex)))
        .chain(leading.par_iter().map(|&edge| round_edge(&old, edge)))
        .collect();
    let normals = old.normals.par_iter().copied();
    let between = leading.par_iter().map(|&edge| {
        let [a, b] = [old.origin(edge), old.dest(edge)].map(|v| old.normals[v as usize]);
        (a + b).normalize_or(a)
    });
    let normals = normals.chain(between).collect();
    let quarter = |[a, b, c]: [u32; 3], [ab, bc, ca]: [u32; 3]| {
        [[a, ab, ca], [ab, b, bc], [ca, bc, c], [ab, bc, ca]]
    };
    let triangles = old.triangles.par_iter().enumerate();
    let triangles = triangles.flat_map_iter(|(face, corners)| {
        let first = face * 3;
        quarter(
            *corners,
            [number[first], number[first + 1], number[first + 2]],
        )
    });
    let uvs = old.uvs.par_iter().flat_map_iter(|&[a, b, c]| {
        let middle = |a: Vec2, b: Vec2| (a + b) * 0.5;
        let (ab, bc, ca) = (middle(a, b), middle(b, c), middle(c, a));
        [[a, ab, ca], [ab, b, bc], [ca, bc, c], [ab, bc, ca]]
    });
    // The parts of a four-sided face are four such faces again.
    let diagonals = old.diagonals.par_iter().flat_map_iter(|&edge| match edge {
        0 => [0, 0, 0, 1],
        1 => [1, 1, 1, 2],
        2 => [2, 2, 2, 0],
        _ => [NO_DIAGONAL; 4],
    });
    let mut surface = SurfaceMesh {
        diagonals: diagonals.collect(),
        normals,
        // Rounding removes hard edges.
        hard: Vec::new(),
        mask: match old.masks() {
            Some(_) => points.par_iter().map(|(_, mask)| *mask).collect(),
            None => Vec::new(),
        },
        triangles: triangles.collect(),
        uvs: uvs.collect(),
        positions: points.into_par_iter().map(|(at, _)| at).collect(),
    };
    surface.refresh_normals();
    Ok(surface)
}

fn round_vertex(mesh: &TriMesh, vertex: u32) -> Vec3 {
    let at = |v: u32| mesh.positions[v as usize];
    let here = at(vertex);
    let (mut sum, mut count) = (Vec3::ZERO, 0.0f32);
    let (mut border, mut ends) = (Vec3::ZERO, 0);
    mesh.for_each_outgoing(vertex, |edge| {
        sum += at(mesh.dest(edge));
        count += 1.0;
        if mesh.twin(edge).is_none() {
            border += at(mesh.dest(edge));
            ends += 1;
        }
        if mesh.twin(prev(edge)).is_none() {
            border += at(mesh.origin(prev(edge)));
            ends += 1;
        }
    });
    let rounded = if ends == 2 {
        here * 0.75 + border * 0.125
    } else if ends > 0 || count == 0.0 {
        here
    } else {
        let share = 3.0 / 8.0 + (std::f32::consts::TAU / count).cos() / 4.0;
        let share = (5.0 / 8.0 - share * share) / count;
        here * (1.0 - share * count) + sum * share
    };
    rounded.lerp(here, mesh.mask(vertex))
}

fn round_edge(mesh: &TriMesh, edge: u32) -> (Vec3, f32) {
    let at = |v: u32| mesh.positions[v as usize];
    let (a, b) = (mesh.origin(edge), mesh.dest(edge));
    let middle = (at(a) + at(b)) * 0.5;
    let mask = (mesh.mask(a) + mesh.mask(b)) * 0.5;
    let Some(twin) = mesh.twin(edge) else {
        return (middle, mask);
    };
    let opposite = [next(next(edge)), next(next(twin))].map(|e| at(mesh.origin(e)));
    let rounded = middle * 0.75 + (opposite[0] + opposite[1]) * 0.125;
    (rounded.lerp(middle, mask), mask)
}
