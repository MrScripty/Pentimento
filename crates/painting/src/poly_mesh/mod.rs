//! Polygon mesh for modeling.
//!
//! The editable truth of an object in Edit mesh mode: faces with any number of
//! corners, texture coordinates by corner, hard edges and flat or smooth faces.
//! Edges and vertices exist only as parts of faces, so nothing can be left over
//! that the renderer does not show.
//!
//! - [`import`]: polygons from the triangles of a render mesh
//! - [`links`]: which faces meet at an edge or a vertex
//! - [`patch`]: a change, described by what it moves, removes and adds
//! - [`tools`]: the modeling operations, each of which returns a patch
//! - [`select`]: selections and what follows from them
//! - [`pick`], [`search`]: finding elements under the pointer
//! - [`shading`], [`triangulate`]: the mesh as the renderer needs it
//! - [`layout`], [`room`]: texture space for faces that have none of their own
//! - [`document`]: the saved form

pub mod document;
pub mod import;
pub mod layout;
pub mod links;
#[cfg(test)]
mod local_tests;
pub mod patch;
pub mod pick;
mod pieces;
pub mod room;
pub mod search;
pub mod select;
pub mod shading;
mod store;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod texture_tests;
pub mod tools;
pub mod triangulate;

pub use links::{Links, Topology};
pub use patch::{NewFace, Patch, Patched, Picked};
pub use select::{Element, Selection};
pub use store::Marks;

use crate::threads;
use glam::{Vec2, Vec3};
use std::borrow::Cow;
use std::ops::Range;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use store::{Blank, PAGE, Paged, Writer};

/// Why an operation is not possible, as a sentence for the user.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct Refusal(pub Cow<'static, str>);

impl Refusal {
    pub(crate) const fn new(text: &'static str) -> Self {
        Self(Cow::Borrowed(text))
    }
}

impl From<crate::memory::Shortage> for Refusal {
    fn from(shortage: crate::memory::Shortage) -> Self {
        Self(shortage.to_string().into())
    }
}

/// A corner of a face, and the edge that leads from it to the next corner.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Corner {
    pub vertex: u32,
    pub uv: Vec2,
    /// The edge to the next corner shades as a crease.
    pub hard: bool,
}

impl Blank for Corner {
    const BLANK: Self = Self {
        vertex: u32::MAX,
        uv: Vec2::ZERO,
        hard: false,
    };
}

/// Where the corners of a face lie. A number without a face has no corners.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Head {
    start: u32,
    size: u32,
    smooth: bool,
}

impl Blank for Head {
    const BLANK: Self = Self {
        start: 0,
        size: 0,
        smooth: false,
    };
}

/// Polygons over shared vertices. Copies share all pages of memory that none of them
/// changed, so keeping earlier states for undoing is cheap.
///
/// Elements have numbers below [`Self::vertex_slots`], [`Self::face_slots`] and
/// [`Self::corner_slots`]. A small change of a large mesh leaves the numbers of what
/// goes without an element, so that everything else keeps its number.
#[derive(Clone)]
pub struct PolyMesh {
    /// Not finite for a number without a vertex.
    positions: Paged<Vec3>,
    heads: Paged<Head>,
    corners: Paged<Corner>,
    vertex_count: usize,
    face_count: usize,
    corner_count: usize,
    /// The corners have texture coordinates.
    mapped: bool,
}

/// Large meshes would fill gigabytes with text.
impl std::fmt::Debug for PolyMesh {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        const MOST: usize = 64;
        let mut out = f.debug_struct("PolyMesh");
        out.field("vertices", &self.vertex_count)
            .field("corners", &self.corner_count)
            .field("faces", &self.face_count);
        if self.face_slots() > MOST {
            return out.finish_non_exhaustive();
        }
        let faces: Vec<_> = self.faces().map(|f| (f, self.face(f))).collect();
        let points: Vec<_> = self.vertices().map(|v| (v, self.position(v))).collect();
        out.field("points", &points)
            .field("polygons", &faces)
            .finish()
    }
}

impl PartialEq for PolyMesh {
    /// Equal to the last bit.
    fn eq(&self, other: &Self) -> bool {
        self.mapped == other.mapped
            && self.positions.same_by(&other.positions, |a, b| {
                a.to_array().map(f32::to_bits) == b.to_array().map(f32::to_bits)
            })
            && self.heads == other.heads
            && self.corners.same_by(&other.corners, same_corner)
    }
}

fn same_corner(a: &Corner, b: &Corner) -> bool {
    let bits = |c: &Corner| (c.vertex, c.uv.to_array().map(f32::to_bits), c.hard);
    bits(a) == bits(b)
}

/// Most corners of a mesh. Their edges are numbered twice in lists of 32-bit numbers.
const MAX_CORNERS: usize = 1 << 30;
const TOO_MANY_CORNERS: Refusal = Refusal::new(
    "One object can have at most 1.07 billion corners of polygons, because they are numbered with 32 bits. Divide it into several objects.",
);

/// Puts a mesh together face by face.
pub(crate) struct Builder {
    heads: Vec<Head>,
    corners: Writer<Corner>,
    count: usize,
}

impl Builder {
    pub fn new(faces: usize) -> Self {
        Self {
            heads: Vec::with_capacity(faces),
            corners: Writer::new(),
            count: 0,
        }
    }
    /// Parts that follow each other, each made by a thread of its own.
    pub fn joined(parts: Vec<Self>) -> Self {
        let mut out = Self::new(parts.iter().map(|part| part.heads.len()).sum());
        for part in parts {
            let shift = out.corners.join(part.corners) as u32;
            out.heads.extend(part.heads.into_iter().map(|head| Head {
                start: head.start + shift,
                ..head
            }));
            out.count += part.count;
        }
        out
    }
    pub fn face(&mut self, corners: &[Corner], smooth: bool) {
        self.heads.push(Head {
            start: self.corners.run(corners) as u32,
            size: corners.len() as u32,
            smooth,
        });
        self.count += corners.len();
    }
    /// Too large for the numbers of a mesh.
    pub fn is_full(&self) -> bool {
        self.corners.len() > MAX_CORNERS
    }
    /// The mesh as it was put together, without any test.
    fn finish(self, positions: Paged<Vec3>, mapped: bool) -> PolyMesh {
        PolyMesh {
            vertex_count: positions.len(),
            face_count: self.heads.len(),
            corner_count: self.count,
            positions,
            heads: Paged::from_slice(&self.heads),
            corners: self.corners.finish(),
            mapped,
        }
    }
    /// The mesh without vertices that no face uses.
    pub fn checked(self, positions: &[Vec3], mapped: bool) -> Result<PolyMesh, Refusal> {
        if self.is_full() {
            return Err(TOO_MANY_CORNERS);
        }
        let mut mesh = self.finish(Paged::from_slice(positions), mapped);
        mesh.check()?;
        mesh.drop_unused_vertices();
        Ok(mesh)
    }
}

impl PolyMesh {
    /// Build from faces over `positions`. Vertices that no face uses are dropped.
    pub fn from_faces(
        positions: Vec<Vec3>,
        faces: impl IntoIterator<Item = NewFace>,
        mapped: bool,
    ) -> Result<Self, Refusal> {
        let faces = faces.into_iter();
        let mut builder = Builder::new(faces.size_hint().0);
        for face in faces {
            builder.face(&face.corners, face.smooth);
            if builder.is_full() {
                break;
            }
        }
        builder.checked(&positions, mapped)
    }

    /// Build from the faces that `faces` tells for every number below `count`. Several
    /// threads ask for them.
    pub fn from_numbered(
        positions: &[Vec3],
        count: usize,
        faces: impl Fn(u32, &mut dyn FnMut(&[Corner], bool)) + Sync,
        mapped: bool,
    ) -> Result<Self, Refusal> {
        let parts = threads::parts(count, 1 << 16, |range| {
            let mut builder = Builder::new(range.len());
            for number in range {
                faces(number, &mut |corners, smooth| builder.face(corners, smooth));
            }
            builder
        });
        Builder::joined(parts).checked(positions, mapped)
    }

    /// Build from plain polygons, such as the result of a remesh, without texture
    /// coordinates or creases.
    pub fn from_polygons<'a>(
        positions: Vec<Vec3>,
        polygons: impl IntoIterator<Item = &'a [u32]>,
        smooth: bool,
    ) -> Result<Self, Refusal> {
        let corner = |&vertex: &u32| Corner {
            vertex,
            uv: Vec2::ZERO,
            hard: false,
        };
        let faces = polygons.into_iter().map(|polygon| NewFace {
            corners: polygon.iter().map(corner).collect(),
            smooth,
        });
        Self::from_faces(positions, faces, false)
    }

    fn drop_unused_vertices(&mut self) {
        let count = self.positions.len();
        let used: Vec<AtomicBool> = (0..count).map(|_| AtomicBool::new(false)).collect();
        let is_used = |vertex: u32| used[vertex as usize].load(Relaxed);
        threads::parts(self.face_slots(), 1 << 15, |faces| {
            for corner in faces.flat_map(|face| self.face(face)) {
                // Others look at the same memory, so it is only written to if need be.
                if !is_used(corner.vertex) {
                    used[corner.vertex as usize].store(true, Relaxed);
                }
            }
        });
        if threads::all(count, is_used) {
            self.vertex_count = count;
            return;
        }
        let kept: Vec<u32> = (0..count as u32).filter(|v| is_used(*v)).collect();
        self.vertex_count = kept.len();
        let mut place = vec![0; self.positions.len()];
        for (new, old) in kept.iter().enumerate() {
            place[*old as usize] = new as u32;
        }
        let positions = &self.positions;
        self.positions = Paged::build(kept.len(), |range, out| {
            out.extend(kept[range].iter().map(|v| positions[*v]));
        });
        self.renumber(&place);
    }

    /// Give the corners other vertices.
    fn renumber(&mut self, place: &[u32]) {
        self.corners.change(|corner| {
            let new = place.get(corner.vertex as usize).copied();
            let new = new.unwrap_or(corner.vertex);
            std::mem::replace(&mut corner.vertex, new) != new
        });
    }

    /// What every mesh must satisfy, whatever it was made from.
    pub fn check(&self) -> Result<(), Refusal> {
        const BROKEN: Refusal = Refusal::new("The polygons of this object are damaged.");
        if self.face_count == 0 {
            return Err(Refusal::new("Nothing would be left of this object."));
        }
        if self.positions.iter().any(|p| !p.is_finite() && !p.is_nan()) {
            return Err(BROKEN);
        }
        let parts = threads::in_order(
            threads::for_work(self.face_slots(), 4 * PAGE),
            self.face_slots().div_ceil(PAGE),
            |part| {
                let first = part * PAGE;
                let last = self.face_slots().min(first + PAGE);
                self.check_faces(first as u32..last as u32)
            },
        );
        let (mut faces, mut corners) = (0, 0);
        for part in parts {
            let (own_faces, own_corners) = part.ok_or(BROKEN)?;
            faces += own_faces;
            corners += own_corners;
        }
        let sound = faces == self.face_count && corners == self.corner_count;
        sound.then_some(()).ok_or(BROKEN)
    }

    /// Number of faces and of their corners, if they are sound.
    fn check_faces(&self, faces: Range<u32>) -> Option<(usize, usize)> {
        let slots = self.vertex_slots() as u32;
        let (mut count, mut total) = (0, 0);
        let mut vertices: Vec<u32> = Vec::new();
        for face in faces {
            let head = self.heads[face];
            if head.size == 0 {
                continue;
            }
            let end = head.start as usize + head.size as usize;
            if head.size < 3 || end > self.corners.len() {
                return None;
            }
            let corners = self.face(face);
            let sound = |c: &Corner| {
                c.vertex < slots && c.uv.is_finite() && self.position(c.vertex).is_finite()
            };
            if !corners.iter().all(sound) {
                return None;
            }
            // Long polygons are rare; short ones are quick to compare directly.
            let repeated = if corners.len() <= 8 {
                (1..corners.len())
                    .any(|i| corners[..i].iter().any(|c| c.vertex == corners[i].vertex))
            } else {
                vertices.clear();
                vertices.extend(corners.iter().map(|c| c.vertex));
                vertices.sort_unstable();
                vertices.windows(2).any(|w| w[0] == w[1])
            };
            if repeated {
                return None;
            }
            count += 1;
            total += corners.len();
        }
        Some((count, total))
    }

    pub fn vertex_count(&self) -> usize {
        self.vertex_count
    }
    pub fn face_count(&self) -> usize {
        self.face_count
    }
    pub fn corner_count(&self) -> usize {
        self.corner_count
    }
    /// All vertices have lower numbers than this.
    pub fn vertex_slots(&self) -> usize {
        self.positions.len()
    }
    pub fn face_slots(&self) -> usize {
        self.heads.len()
    }
    pub fn corner_slots(&self) -> usize {
        self.corners.len()
    }
    pub fn has_vertex(&self, vertex: u32) -> bool {
        !self.positions[vertex].is_nan()
    }
    pub fn has_face(&self, face: u32) -> bool {
        self.heads[face].size > 0
    }
    /// The numbers of all faces, ascending.
    pub fn faces(&self) -> impl Iterator<Item = u32> + Clone + '_ {
        self.heads.chunks().flat_map(|(first, heads)| {
            let used = heads.iter().enumerate().filter(|(_, head)| head.size > 0);
            used.map(move |(i, _)| (first + i) as u32)
        })
    }
    pub fn vertices(&self) -> impl Iterator<Item = u32> + Clone + '_ {
        self.positions.chunks().flat_map(|(first, places)| {
            let used = places.iter().enumerate().filter(|(_, p)| !p.is_nan());
            used.map(move |(i, _)| (first + i) as u32)
        })
    }
    /// Triangles needed to draw the mesh.
    pub fn triangle_count(&self) -> usize {
        self.corner_count() - 2 * self.face_count()
    }
    pub fn has_uvs(&self) -> bool {
        self.mapped
    }
    #[inline]
    pub fn position(&self, vertex: u32) -> Vec3 {
        self.positions[vertex]
    }
    /// Places of all vertices in the order of their numbers.
    pub fn positions(&self) -> Vec<Vec3> {
        self.vertices().map(|v| self.position(v)).collect()
    }
    pub(crate) fn place_vertex(&mut self, vertex: u32, position: Vec3) {
        self.positions.set(vertex, position);
    }
    /// Numbers of the corners of a face.
    #[inline]
    pub fn face_range(&self, face: u32) -> Range<u32> {
        let head = self.heads[face];
        head.start..head.start + head.size
    }
    #[inline]
    pub fn face(&self, face: u32) -> &[Corner] {
        let head = self.heads[face];
        self.corners.run(head.start, head.size)
    }
    #[inline]
    pub fn corner(&self, corner: u32) -> &Corner {
        &self.corners[corner]
    }
    pub fn smooth(&self, face: u32) -> bool {
        self.heads[face].smooth
    }
    pub fn points(&self, face: u32) -> impl Iterator<Item = Vec3> + Clone + '_ {
        self.face(face).iter().map(|c| self.position(c.vertex))
    }
    /// Direction of a face, as long as twice its area. Bent faces have the average.
    pub fn area_normal(&self, face: u32) -> Vec3 {
        area_normal(self.points(face))
    }
    pub fn face_center(&self, face: u32) -> Vec3 {
        self.points(face).sum::<Vec3>() / self.face(face).len() as f32
    }
    pub fn bounds(&self) -> (Vec3, Vec3) {
        let empty = (Vec3::INFINITY, Vec3::NEG_INFINITY);
        let places = self.positions.iter().filter(|p| !p.is_nan());
        places.fold(empty, |(low, high), p| (low.min(*p), high.max(*p)))
    }
    /// Both are the same faces over the same vertices, though these may have moved.
    pub fn same_faces(&self, other: &Self) -> bool {
        self.heads.apart(&other.heads).next().is_none()
            && self.corners.apart(&other.corners).next().is_none()
    }
    /// Memory that this copy does not share with `other`.
    pub fn bytes_beside(&self, other: Option<&Self>) -> usize {
        self.positions.bytes_beside(other.map(|o| &o.positions))
            + self.heads.bytes_beside(other.map(|o| &o.heads))
            + self.corners.bytes_beside(other.map(|o| &o.corners))
    }
    /// Texture coordinates by the number of the corner.
    pub fn corner_uvs(&self) -> Vec<Vec2> {
        self.corners.iter().map(|c| c.uv).collect()
    }
    /// The same polygons with other texture coordinates, in the order of the corners.
    /// Numbers without a corner have one, too.
    pub fn with_uvs(&self, uvs: impl ExactSizeIterator<Item = Vec2>) -> Self {
        assert_eq!(uvs.len(), self.corner_slots());
        let mut out = self.clone();
        out.mapped = true;
        let mut uvs = uvs;
        out.corners.change(|corner| {
            let uv = uvs.next().expect("one for each corner");
            let old = std::mem::replace(&mut corner.uv, uv);
            old.to_array().map(f32::to_bits) != uv.to_array().map(f32::to_bits)
        });
        out
    }

    /// The same polygons, some corners of which have other texture coordinates.
    pub fn with_some_uvs(&self, uvs: &[(u32, Vec2)]) -> Self {
        let mut out = self.clone();
        for &(corner, uv) in uvs {
            let old = *self.corner(corner);
            out.corners.set(corner, Corner { uv, ..old });
        }
        out
    }

    /// Exactly the same state, known without looking at its elements.
    pub fn is_same_as(&self, other: &Self) -> bool {
        self.pages() == other.pages() && self.pages_apart(other) == 0
    }
    /// So much differs that comparing is slower than starting anew.
    pub fn is_far_from(&self, other: &Self) -> bool {
        self.face_slots() > 4096 && self.pages_apart(other) * 3 > self.pages()
    }
    /// A good part of all vertices has another place than in `other`.
    pub fn is_mostly_moved_from(&self, other: &Self) -> bool {
        self.face_slots() > 4096
            && self.positions.apart(&other.positions).count() * 4 > self.positions.page_count()
    }
    fn pages(&self) -> usize {
        self.positions.page_count() + self.heads.page_count() + self.corners.page_count()
    }
    /// Pages of memory that `other` does not share.
    pub fn pages_apart(&self, other: &Self) -> usize {
        self.positions.apart(&other.positions).count()
            + self.heads.apart(&other.heads).count()
            + self.corners.apart(&other.corners).count()
    }

    /// What differs from an earlier state.
    pub fn changes_since(&self, before: &Self) -> Difference {
        let mut faces = Vec::new();
        for range in self.heads.apart(&before.heads) {
            for face in range.start as u32..range.end as u32 {
                let old = (face as usize) < before.face_slots();
                if !old || self.heads[face] != before.heads[face] {
                    faces.push(face);
                }
            }
        }
        // Faces that are gone at the end of the list.
        faces.extend(self.face_slots() as u32..before.face_slots() as u32);
        let mut corners = Vec::new();
        for range in self.corners.apart(&before.corners) {
            let old = before.corner_slots().min(range.end);
            for corner in range.start as u32..old as u32 {
                if !same_corner(&self.corners[corner], &before.corners[corner]) {
                    corners.push(corner);
                }
            }
        }
        let mut vertices = Vec::new();
        for range in self.positions.apart(&before.positions) {
            let old = before.vertex_slots().min(range.end);
            for vertex in range.start as u32..old as u32 {
                let (a, b) = (self.position(vertex), before.position(vertex));
                if a != b && self.has_vertex(vertex) {
                    vertices.push(vertex);
                }
            }
        }
        Difference {
            faces,
            corners,
            vertices,
        }
    }

    /// The same mesh with numbers that leave nothing out.
    pub fn compact(&self) -> Cow<'_, Self> {
        if self.face_count == self.face_slots() && self.vertex_count == self.vertex_slots() {
            return Cow::Borrowed(self);
        }
        let mut place = vec![u32::MAX; self.vertex_slots()];
        for (new, old) in self.vertices().enumerate() {
            place[old as usize] = new as u32;
        }
        let mut builder = Builder::new(self.face_count);
        for face in self.faces() {
            builder.face(self.face(face), self.smooth(face));
        }
        let mut mesh = builder.finish(Paged::from_slice(&self.positions()), self.mapped);
        mesh.renumber(&place);
        Cow::Owned(mesh)
    }
}

/// Numbers of the elements that differ between two states of a mesh. New vertices
/// belong to new faces and are not listed.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Difference {
    /// Faces that are new, gone or have other corners.
    pub faces: Vec<u32>,
    /// Corners of any face with another vertex, texture coordinate or crease.
    pub corners: Vec<u32>,
    /// Vertices at another place.
    pub vertices: Vec<u32>,
}

/// Newell's normal of a polygon, as long as twice its area.
pub(crate) fn area_normal(points: impl Iterator<Item = Vec3> + Clone) -> Vec3 {
    let Some(origin) = points.clone().next() else {
        return Vec3::ZERO;
    };
    // Relative to a corner, so faces far from the origin keep their precision.
    let mut sum = glam::DVec3::ZERO;
    let mut previous: Option<glam::DVec3> = None;
    for point in points {
        let point = (point - origin).as_dvec3();
        if let Some(previous) = previous {
            sum += previous.cross(point);
        }
        previous = Some(point);
    }
    sum.as_vec3()
}
