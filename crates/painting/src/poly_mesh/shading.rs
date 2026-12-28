//! The mesh as the renderer needs it: triangles over vertices with one normal and
//! one texture coordinate each.

use super::PolyMesh;
use super::links::Topology;
use super::triangulate::triangulate;
use crate::relief::{TangentSum, texture_axes};
use crate::threads;
use glam::{Vec2, Vec3};
use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};
use std::ops::Range;

/// Triangles for a part of a mesh.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RenderMesh {
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub uvs: Vec<[f32; 2]>,
    /// Where the texture runs, or nothing if nobody asked for it.
    pub tangents: Vec<[f32; 4]>,
    pub indices: Vec<u32>,
}

impl RenderMesh {
    pub fn shown(&self) -> Shown<'_> {
        Shown {
            positions: &self.positions,
            normals: &self.normals,
            uvs: &self.uvs,
            tangents: &self.tangents,
            indices: &self.indices,
        }
    }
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

/// A triangle of a face, as corners of the mesh.
#[derive(Clone, Copy, Default)]
struct Cut {
    corners: [u32; 3],
    points: [Vec3; 3],
    /// Where the texture runs on it, unless it covers nothing there.
    axes: Option<(Vec3, Vec3)>,
}

/// Triangles of faces, for tangents. Faces with three or four corners are kept for the
/// next vertex that asks for them.
#[derive(Default)]
struct Cuts {
    known: Vec<(u32, [Cut; 2])>,
    points: Vec<Vec3>,
    triangles: Vec<[u32; 3]>,
    /// Those of the last face that was asked for.
    last: Vec<Cut>,
}

impl Cuts {
    const BITS: u32 = 11;

    fn of(&mut self, topology: Topology, face: u32) -> &[Cut] {
        if self.known.is_empty() {
            self.known = vec![(u32::MAX, [Cut::default(); 2]); 1 << Self::BITS];
        }
        let place = (face.wrapping_mul(0x9e37_79b9) >> (32 - Self::BITS)) as usize;
        let corners = topology.mesh.face_range(face);
        if self.known[place].0 == face {
            return &self.known[place].1[..corners.len() - 2];
        }
        self.points.clear();
        self.triangles.clear();
        self.points.extend(topology.mesh.points(face));
        triangulate(&self.points, &mut self.triangles);
        self.last.clear();
        self.last.extend(self.triangles.iter().map(|triangle| {
            let points = triangle.map(|i| self.points[i as usize]);
            let corners = triangle.map(|i| i + corners.start);
            let uvs = corners.map(|corner| topology.corner(corner).uv);
            Cut {
                corners,
                points,
                axes: texture_axes(points, uvs),
            }
        }));
        if self.last.len() <= 2 {
            self.known[place].0 = face;
            self.known[place].1[..self.last.len()].copy_from_slice(&self.last);
        }
        &self.last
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
    cuts: Cuts,
}

impl<'a> Normals<'a> {
    fn new(topology: Topology<'a>) -> Self {
        Self {
            topology,
            faces: Recent::new(),
            corners: Recent::new(),
            fan: Vec::new(),
            cuts: Cuts::default(),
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

/// Normals shown at all corners of a mesh. Numbers without a corner have none.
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

/// How a corner looks: its vertex, texture coordinates and normal, as bits.
type Look = (u32, [u32; 2], [u32; 3]);

fn look(topology: Topology, normals: &mut Normals, corner: u32) -> (Look, Vec2, Vec3) {
    let uv = topology.corner(corner).uv;
    // Zero has two signs that look the same.
    let normal = corner_normal(topology, normals, corner) + Vec3::ZERO;
    let bits = (
        topology.vertex(corner),
        uv.to_array().map(f32::to_bits),
        normal.to_array().map(f32::to_bits),
    );
    (bits, uv, normal)
}

/// Tangent at a corner. Every triangle around its vertex that looks the same there takes
/// part, so it does not depend on which faces are drawn together.
fn tangent(topology: Topology, normals: &mut Normals, corner: u32) -> [f32; 4] {
    let (own, _, normal) = look(topology, normals, corner);
    let mut sum = TangentSum::default();
    for &other in topology.vertex_corners(own.0) {
        if other != corner && look(topology, normals, other).0 != own {
            continue;
        }
        for cut in normals.cuts.of(topology, topology.face_of(other)) {
            let place = cut.corners.iter().position(|corner| *corner == other);
            if let (Some(i), Some(axes)) = (place, cut.axes) {
                let points = [0, 1, 2].map(|step| cut.points[(i + step) % 3]);
                sum.add(points, axes, normal);
            }
        }
    }
    sum.tangent(normal)
}

/// Triangles of some faces in their order. Corners that look the same share a vertex.
pub fn render_faces(topology: Topology, faces: impl Iterator<Item = u32>) -> RenderMesh {
    drawn(topology, faces, false)
}

fn drawn(topology: Topology, faces: impl Iterator<Item = u32>, tangents: bool) -> RenderMesh {
    let mesh = topology.mesh;
    let normals = &mut Normals::new(topology);
    let mut out = RenderMesh::default();
    let mut shared: HashMap<Look, u32, BuildHasherDefault<Mix>> = HashMap::default();
    let (mut points, mut triangles, mut corners) = (Vec::new(), Vec::new(), Vec::new());
    for face in faces {
        points.clear();
        triangles.clear();
        corners.clear();
        points.extend(mesh.points(face));
        triangulate(&points, &mut triangles);
        for corner in mesh.face_range(face) {
            let (look, uv, normal) = look(topology, normals, corner);
            corners.push(*shared.entry(look).or_insert_with(|| {
                out.positions.push(topology.point(corner).to_array());
                out.normals.push(normal.to_array());
                out.uvs.push(uv.to_array());
                if tangents {
                    out.tangents.push(tangent(topology, normals, corner));
                }
                out.positions.len() as u32 - 1
            }));
        }
        for triangle in &triangles {
            out.indices.extend(triangle.map(|i| corners[i as usize]));
        }
    }
    out
}

/// Faces that are drawn together, by their numbers. Only they share vertices.
const PART: usize = 1 << 13;

/// The whole mesh. Triangles follow the order of the faces.
pub fn render(topology: Topology) -> RenderMesh {
    all_drawn(topology, false, PART)
}

/// The same with tangents along u, as MikkTSpace makes them. It needs texture coordinates.
pub fn render_with_tangents(topology: Topology) -> RenderMesh {
    all_drawn(topology, true, PART)
}

fn faces_of(mesh: &PolyMesh, part: usize, size: usize) -> impl Iterator<Item = u32> + '_ {
    let faces = part * size..mesh.face_slots().min((part + 1) * size);
    (faces.start as u32..faces.end as u32).filter(|face| mesh.has_face(*face))
}

pub(super) fn all_drawn(topology: Topology, tangents: bool, size: usize) -> RenderMesh {
    let faces = topology.mesh.face_slots();
    let threads = threads::for_work(faces, size);
    let mut parts = threads::in_order(threads, faces.div_ceil(size), |part| {
        drawn(topology, faces_of(topology.mesh, part, size), tangents)
    });
    // Vertices are numbered on from one part to the next.
    let mut before = 0;
    for part in &mut parts {
        part.indices.iter_mut().for_each(|i| *i += before);
        before += part.positions.len() as u32;
    }
    fn all<T: Copy + Default + Send + Sync>(
        parts: &mut [RenderMesh],
        list: fn(&mut RenderMesh) -> &mut Vec<T>,
    ) -> Vec<T> {
        let lists = parts.iter_mut().map(|part| std::mem::take(list(part)));
        threads::joined(&lists.collect::<Vec<_>>())
    }
    RenderMesh {
        positions: all(&mut parts, |part| &mut part.positions),
        normals: all(&mut parts, |part| &mut part.normals),
        uvs: all(&mut parts, |part| &mut part.uvs),
        tangents: all(&mut parts, |part| &mut part.tangents),
        indices: all(&mut parts, |part| &mut part.indices),
    }
}

/// A [`RenderMesh`] that somebody else keeps. Without texture coordinates, `uvs` may be
/// empty.
#[derive(Clone, Copy)]
pub struct Shown<'a> {
    pub positions: &'a [[f32; 3]],
    pub normals: &'a [[f32; 3]],
    pub uvs: &'a [[f32; 2]],
    pub tangents: &'a [[f32; 4]],
    pub indices: &'a [u32],
}

impl Shown<'_> {
    fn part(&self, vertices: &Range<usize>, indices: &Range<usize>) -> Self {
        fn some<'a, T>(list: &'a [T], range: &Range<usize>) -> &'a [T] {
            if list.is_empty() {
                return list;
            }
            &list[range.clone()]
        }
        Self {
            positions: &self.positions[vertices.clone()],
            normals: &self.normals[vertices.clone()],
            uvs: some(self.uvs, vertices),
            tangents: some(self.tangents, vertices),
            indices: &self.indices[indices.clone()],
        }
    }
}

/// The same as [`render`], or as [`render_with_tangents`] if `old` has tangents. `old` is
/// what this made of the mesh `before`, and only what looks different now is drawn again.
/// `None` if that is much, or if `old` was made in another way.
pub fn render_again(topology: Topology, before: &PolyMesh, old: Shown) -> Option<RenderMesh> {
    drawn_again(topology, before, old, PART)
}

pub(super) fn drawn_again(
    topology: Topology,
    before: &PolyMesh,
    old: Shown,
    size: usize,
) -> Option<RenderMesh> {
    let mesh = topology.mesh;
    if mesh.has_uvs() != before.has_uvs() || mesh.is_far_from(before) {
        return None;
    }
    let is_changed = changed_parts(topology, before, size);
    let changed: Vec<usize> = (0..is_changed.len()).filter(|i| is_changed[*i]).collect();
    if changed.len() * 2 > is_changed.len() {
        return None;
    }
    let known = known_parts(before, old, size)?;
    let tangents = !old.tangents.is_empty();
    let threads = threads::for_work(changed.len() * size, size);
    let fresh = threads::in_order(threads, changed.len(), |i| {
        drawn(topology, faces_of(mesh, changed[i], size), tangents)
    });
    // Each part, and the number that its first vertex had.
    let mut fresh = fresh.iter();
    let mut parts = Vec::with_capacity(is_changed.len());
    for (i, is_changed) in is_changed.into_iter().enumerate() {
        parts.push(match is_changed {
            true => (fresh.next()?.shown(), 0),
            false => {
                let (vertices, indices) = known.get(i)?;
                (old.part(vertices, indices), vertices.start as u32)
            }
        });
    }
    let mut indices = threads::joined(&list(&parts, |part| part.indices));
    // Later parts move on if the ones before have more or fewer vertices now.
    let (mut vertices, mut rest, mut moved) = (0u32, &mut indices[..], Vec::new());
    for (part, first) in &parts {
        let (own, others) = rest.split_at_mut(part.indices.len());
        rest = others;
        if vertices != *first {
            moved.push((own, vertices.wrapping_sub(*first)));
        }
        vertices += part.positions.len() as u32;
    }
    let threads = threads::for_work(moved.len() * size, 1 << 16);
    let share = moved.len().div_ceil(threads).max(1);
    std::thread::scope(|scope| {
        for moved in moved.chunks_mut(share) {
            let shift = move || {
                for (indices, by) in moved {
                    indices.iter_mut().for_each(|i| *i = i.wrapping_add(*by));
                }
            };
            if threads == 1 {
                shift();
            } else {
                scope.spawn(shift);
            }
        }
    });
    Some(RenderMesh {
        positions: threads::joined(&list(&parts, |part| part.positions)),
        normals: threads::joined(&list(&parts, |part| part.normals)),
        uvs: threads::joined(&list(&parts, |part| part.uvs)),
        tangents: threads::joined(&list(&parts, |part| part.tangents)),
        indices,
    })
}

fn list<'a, T>(parts: &[(Shown<'a>, u32)], of: fn(&Shown<'a>) -> &'a [T]) -> Vec<&'a [T]> {
    parts.iter().map(|(part, _)| of(part)).collect()
}

/// Which parts look different than they did in the mesh `before`.
fn changed_parts(topology: Topology, before: &PolyMesh, size: usize) -> Vec<bool> {
    let mesh = topology.mesh;
    let mut parts = vec![false; mesh.face_slots().div_ceil(size)];
    let mut change = |face: u32| {
        // Parts that are no more need no drawing.
        if let Some(part) = parts.get_mut(face as usize / size) {
            *part = true;
        }
    };
    let changes = mesh.changes_since(before);
    let of_corners = changes.corners.iter();
    let of_corners = of_corners.filter_map(|corner| topology.face_with(*corner));
    let moved = changes.vertices.iter();
    let of_moved = moved.flat_map(|vertex| topology.vertex_corners(*vertex));
    let of_moved = of_moved.map(|corner| topology.face_of(*corner));
    let faces = changes.faces.iter().copied();
    // All that touch them share normals and tangents with them.
    let mut seen = vec![false; mesh.vertex_slots()];
    for face in faces.chain(of_corners).chain(of_moved) {
        change(face);
        for mesh in [before, mesh] {
            if face as usize >= mesh.face_slots() || !mesh.has_face(face) {
                continue;
            }
            for corner in mesh.face(face) {
                let seen = seen.get_mut(corner.vertex as usize);
                if seen.is_none_or(|seen| std::mem::replace(seen, true)) {
                    continue;
                }
                for near in topology.vertex_corners(corner.vertex) {
                    change(topology.face_of(*near));
                }
            }
        }
    }
    parts
}

/// Vertices and indices of each part of `old`, or `None` if it does not consist of these.
fn known_parts(
    before: &PolyMesh,
    old: Shown,
    size: usize,
) -> Option<Vec<(Range<usize>, Range<usize>)>> {
    let count = old.positions.len();
    let fits = |len: usize, needed: bool| len == count || len == 0 && !needed;
    if !fits(old.normals.len(), true)
        || !fits(old.uvs.len(), before.has_uvs())
        || !fits(old.tangents.len(), false)
    {
        return None;
    }
    let slots = before.face_slots();
    let parts = slots.div_ceil(size);
    let sizes = threads::in_order(threads::for_work(slots, 1 << 17), parts, |part| {
        let triangles = faces_of(before, part, size).map(|face| before.face(face).len() - 2);
        3 * triangles.sum::<usize>()
    });
    let mut end = 0;
    let indices = sizes.into_iter().map(|size| {
        end += size;
        end - size..end
    });
    let indices: Vec<Range<usize>> = indices.collect();
    if end != old.indices.len() {
        return None;
    }
    let ends = threads::in_order(threads::for_work(end, 1 << 19), parts, |part| {
        let own = &old.indices[indices[part].clone()];
        let ends = (u32::MAX, 0);
        own.iter()
            .fold(ends, |(low, high), i| (low.min(*i), high.max(*i)))
    });
    let mut out = Vec::with_capacity(parts);
    let mut next = 0;
    for (indices, (low, high)) in indices.into_iter().zip(ends) {
        let mut vertices = next..next;
        if !indices.is_empty() {
            if low as usize != next || high as usize >= count {
                return None;
            }
            vertices.end = high as usize + 1;
        }
        next = vertices.end;
        out.push((vertices, indices));
    }
    (next == count).then_some(out)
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
