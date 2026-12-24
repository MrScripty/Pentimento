//! The mesh as the renderer needs it: triangles over vertices with one normal and
//! one texture coordinate each.

use super::links::Topology;
use super::triangulate::triangulate;
use crate::threads;
use glam::{Vec2, Vec3};
use std::collections::HashMap;
use std::ops::Range;

/// Triangles for a part of a mesh.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RenderMesh {
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub uvs: Vec<[f32; 2]>,
    pub indices: Vec<u32>,
}

/// Share of a face in the normal of a corner: weighted by its angle, so the number
/// of corners of a face does not tilt the normal.
fn weighted(topology: Topology, normals: &[Vec3], corner: u32) -> Vec3 {
    let at = topology.point(corner);
    let to = topology.point(topology.next(corner)) - at;
    let from = topology.point(topology.previous(corner)) - at;
    let angle = to.angle_between(from);
    let face = topology.face_of(corner);
    let weight = if angle.is_finite() { angle } else { 0.0 };
    normals[face as usize].normalize_or_zero() * weight
}

/// Normal shown at a corner. It is shared by the faces around the vertex up to the
/// nearest crease. `normals` holds the area normal of every face.
pub fn corner_normal(topology: Topology, normals: &[Vec3], corner: u32) -> Vec3 {
    let face = topology.face_of(corner);
    let own = normals[face as usize].normalize_or(Vec3::Y);
    if !topology.mesh.smooth(face) {
        return own;
    }
    let limit = topology.vertex_corners(topology.vertex(corner)).len();
    // Every corner of the group must add up in the same order to get the same bits,
    // or the renderer could not share the vertex. Begin at the most clockwise one.
    let mut first = corner;
    let mut around = false;
    for _ in 0..limit {
        if topology.is_crease(topology.edge_of(first)) {
            break;
        }
        let Some(right) = topology.right_of(first) else {
            break;
        };
        first = right;
        if first == corner {
            around = true;
            break;
        }
    }
    if around {
        // No crease at all: the lowest corner begins.
        let mut at = corner;
        for _ in 0..limit {
            let Some(left) = topology.left_of(at) else {
                break;
            };
            at = left;
            first = first.min(at);
        }
    }
    let mut sum = weighted(topology, normals, first);
    let mut at = first;
    for _ in 1..limit {
        if topology.is_crease(topology.edge_of(topology.previous(at))) {
            break;
        }
        let Some(left) = topology.left_of(at).filter(|left| *left != first) else {
            break;
        };
        at = left;
        sum += weighted(topology, normals, at);
    }
    sum.try_normalize().unwrap_or(own)
}

/// Area normals of all faces.
pub fn face_normals(topology: Topology) -> Vec<Vec3> {
    let faces = topology.mesh.face_count();
    const PART: usize = 1 << 14;
    let parts = threads::in_order(
        threads::for_work(faces, PART),
        faces.div_ceil(PART),
        |part| {
            let end = faces.min((part + 1) * PART);
            (part * PART..end)
                .map(|f| topology.mesh.area_normal(f as u32))
                .collect::<Vec<_>>()
        },
    );
    parts.concat()
}

/// Triangles of some faces in their order. Corners that look the same share a vertex.
pub fn render_faces(topology: Topology, normals: &[Vec3], faces: Range<u32>) -> RenderMesh {
    let mesh = topology.mesh;
    let mut out = RenderMesh::default();
    let mut shared: HashMap<(u32, [u32; 2], [u32; 3]), u32> = HashMap::new();
    let (mut points, mut triangles, mut corners) = (Vec::new(), Vec::new(), Vec::new());
    for face in faces {
        points.clear();
        triangles.clear();
        corners.clear();
        points.extend(mesh.points(face));
        triangulate(&points, &mut triangles);
        for corner in mesh.face_range(face) {
            let Vec2 { x, y } = mesh.corner(corner).uv;
            // Zero has two signs that look the same.
            let normal = corner_normal(topology, normals, corner) + Vec3::ZERO;
            let key = (
                topology.vertex(corner),
                [x.to_bits(), y.to_bits()],
                normal.to_array().map(f32::to_bits),
            );
            corners.push(*shared.entry(key).or_insert_with(|| {
                out.positions.push(topology.point(corner).to_array());
                out.normals.push(normal.to_array());
                out.uvs.push([x, y]);
                out.positions.len() as u32 - 1
            }));
        }
        for triangle in &triangles {
            out.indices.extend(triangle.map(|i| corners[i as usize]));
        }
    }
    out
}

/// The whole mesh. Triangles follow the order of the faces.
pub fn render(topology: Topology) -> RenderMesh {
    let normals = face_normals(topology);
    let faces = topology.mesh.face_count();
    const PART: usize = 1 << 13;
    let parts = threads::in_order(
        threads::for_work(faces, PART),
        faces.div_ceil(PART),
        |part| {
            let end = faces.min((part + 1) * PART);
            render_faces(topology, &normals, (part * PART) as u32..end as u32)
        },
    );
    let mut out = RenderMesh::default();
    for part in parts {
        let shift = out.positions.len() as u32;
        out.positions.extend(part.positions);
        out.normals.extend(part.normals);
        out.uvs.extend(part.uvs);
        out.indices.extend(part.indices.iter().map(|i| i + shift));
    }
    out
}

/// Number of the face that each triangle of [`render`] belongs to.
pub fn triangle_faces(topology: Topology) -> Vec<u32> {
    (0..topology.mesh.face_count() as u32)
        .flat_map(|face| {
            let triangles = topology.mesh.face(face).len() - 2;
            std::iter::repeat_n(face, triangles)
        })
        .collect()
}
