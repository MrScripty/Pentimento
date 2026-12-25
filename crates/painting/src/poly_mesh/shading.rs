//! The mesh as the renderer needs it: triangles over vertices with one normal and
//! one texture coordinate each.

use super::links::Topology;
use super::triangulate::triangulate;
use crate::threads;
use glam::{Vec2, Vec3};
use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};

/// Triangles for a part of a mesh.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RenderMesh {
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub uvs: Vec<[f32; 2]>,
    pub indices: Vec<u32>,
}

/// A small table of what was worked out last, by number.
struct Recent(Vec<(u32, Vec3)>);

impl Recent {
    const BITS: u32 = 14;

    fn new() -> Self {
        Self(vec![(u32::MAX, Vec3::ZERO); 1 << Self::BITS])
    }
    fn place(&mut self, number: u32) -> &mut (u32, Vec3) {
        &mut self.0[(number.wrapping_mul(0x9e37_79b9) >> (32 - Self::BITS)) as usize]
    }
}

/// Normals that neighbours ask for again and again.
struct Normals<'a> {
    topology: Topology<'a>,
    /// Unit normals of faces, or zero without an area.
    faces: Recent,
    /// Normals at corners of smooth faces, or zero if they cancel out.
    corners: Recent,
    fan: Vec<u32>,
}

impl<'a> Normals<'a> {
    fn new(topology: Topology<'a>) -> Self {
        Self {
            topology,
            faces: Recent::new(),
            corners: Recent::new(),
            fan: Vec::new(),
        }
    }
    fn of(&mut self, face: u32) -> Vec3 {
        let place = self.faces.place(face);
        if place.0 != face {
            let normal = self.topology.mesh.area_normal(face);
            *place = (face, normal.normalize_or_zero());
        }
        place.1
    }
}

/// Quick hashing of a few numbers. Nobody chooses them to collide.
#[derive(Default)]
struct Mix(u64);

impl Hasher for Mix {
    fn write(&mut self, bytes: &[u8]) {
        for bytes in bytes.chunks(4) {
            let mut word = [0; 4];
            word[..bytes.len()].copy_from_slice(bytes);
            self.write_u32(u32::from_le_bytes(word));
        }
    }
    fn write_u32(&mut self, word: u32) {
        self.0 = (self.0.rotate_left(5) ^ u64::from(word)).wrapping_mul(0x517c_c1b7_2722_0a95);
    }
    fn write_usize(&mut self, _: usize) {
        // Lengths, which are always the same here.
    }
    fn finish(&self) -> u64 {
        self.0.rotate_left(26)
    }
}

/// Share of a face in the normal of a corner: weighted by its angle, so the number
/// of corners of a face does not tilt the normal.
fn weighted(topology: Topology, normals: &mut Normals, corner: u32) -> Vec3 {
    let at = topology.point(corner);
    let to = topology.point(topology.next(corner)) - at;
    let from = topology.point(topology.previous(corner)) - at;
    let angle = to.angle_between(from);
    let weight = if angle.is_finite() { angle } else { 0.0 };
    normals.of(topology.face_of(corner)) * weight
}

/// Normal shown at a corner. It is shared by the faces around the vertex up to the
/// nearest crease.
fn corner_normal(topology: Topology, normals: &mut Normals, corner: u32) -> Vec3 {
    let face = topology.face_of(corner);
    let own = match normals.of(face) {
        Vec3::ZERO => Vec3::Y,
        normal => normal,
    };
    if !topology.mesh.smooth(face) {
        return own;
    }
    let known = *normals.corners.place(corner);
    let shared = match known.0 == corner {
        true => known.1,
        false => shared_normal(topology, normals, corner),
    };
    match shared {
        Vec3::ZERO => own,
        shared => shared,
    }
}

/// The normal that a corner shares with those around it, or zero if there is none.
/// It is noted for all of them.
fn shared_normal(topology: Topology, normals: &mut Normals, corner: u32) -> Vec3 {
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
    let mut fan = std::mem::take(&mut normals.fan);
    fan.clear();
    fan.push(first);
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
        fan.push(at);
        sum += weighted(topology, normals, at);
    }
    let normal = sum.normalize_or_zero();
    for corner in &fan {
        *normals.corners.place(*corner) = (*corner, normal);
    }
    normals.fan = fan;
    normal
}

/// Normals shown at all corners of a mesh whose numbers leave nothing out.
pub fn corner_normals(topology: Topology) -> Vec<Vec3> {
    let corners = topology.mesh.corner_slots();
    const PART: usize = 1 << 15;
    let parts = threads::in_order(
        threads::for_work(corners, PART),
        corners.div_ceil(PART),
        |part| {
            let end = corners.min((part + 1) * PART);
            let normals = &mut Normals::new(topology);
            (part * PART..end)
                .map(|corner| match topology.is_used(corner as u32) {
                    true => corner_normal(topology, normals, corner as u32),
                    false => Vec3::ZERO,
                })
                .collect::<Vec<_>>()
        },
    );
    parts.concat()
}

/// Triangles of some faces in their order. Corners that look the same share a vertex.
pub fn render_faces(topology: Topology, faces: impl Iterator<Item = u32>) -> RenderMesh {
    let mesh = topology.mesh;
    let normals = &mut Normals::new(topology);
    let mut out = RenderMesh::default();
    type Look = (u32, [u32; 2], [u32; 3]);
    let mut shared: HashMap<Look, u32, BuildHasherDefault<Mix>> = HashMap::default();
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
    let faces = topology.mesh.face_slots();
    const PART: usize = 1 << 13;
    let parts = threads::in_order(
        threads::for_work(faces, PART),
        faces.div_ceil(PART),
        |part| {
            let end = faces.min((part + 1) * PART);
            let faces = (part * PART) as u32..end as u32;
            render_faces(topology, faces.filter(|face| topology.mesh.has_face(*face)))
        },
    );
    let mut out = RenderMesh::default();
    let sum = |size: fn(&RenderMesh) -> usize| parts.iter().map(size).sum::<usize>();
    let (vertices, indices) = (sum(|p| p.positions.len()), sum(|p| p.indices.len()));
    out.positions.reserve_exact(vertices);
    out.normals.reserve_exact(vertices);
    out.uvs.reserve_exact(vertices);
    out.indices.reserve_exact(indices);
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
    let faces = topology.mesh.faces();
    faces
        .flat_map(|face| {
            let triangles = topology.mesh.face(face).len() - 2;
            std::iter::repeat_n(face, triangles)
        })
        .collect()
}
