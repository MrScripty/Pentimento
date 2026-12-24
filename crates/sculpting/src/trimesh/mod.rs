//! Compact triangle surface with adjacency, the geometry of one chunk.
//!
//! Every triangle has three corners. Corner `i` of triangle `f` also names the
//! directed edge from it to the next corner, numbered `3 * f + i`. The three
//! numbers of a triangle are neighbors, so only the opposite edge is stored. That
//! needs about a fifth of the memory of linked half-edges with an edge table, and
//! passes over a chunk read contiguous arrays.

mod edit;

pub use edit::CollapseCheck;

use glam::{DVec3, Vec2, Vec3};
use std::ops::BitOr;

/// Marks an absent edge, vertex or triangle.
pub const NONE: u32 = u32::MAX;
/// Marks a triangle that is not part of a four-sided face.
pub const NO_DIAGONAL: u8 = 3;

/// Properties of a vertex.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct VertexFlags(pub(crate) u8);

impl VertexFlags {
    /// The faces around the vertex are shaded with separate normals, as at the
    /// edges of a cube.
    pub const HARD: Self = Self(1);
    /// Other chunks hold copies of the vertex.
    pub const SEAM: Self = Self(2);

    pub fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    pub(crate) fn set(&mut self, other: Self, on: bool) {
        self.0 = if on {
            self.0 | other.0
        } else {
            self.0 & !other.0
        };
    }
}

impl BitOr for VertexFlags {
    type Output = Self;
    fn bitor(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

/// A triangle surface stored as parallel arrays.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TriMesh {
    pub(crate) positions: Vec<Vec3>,
    pub(crate) normals: Vec<Vec3>,
    pub(crate) flags: Vec<VertexFlags>,
    /// One edge leaving each vertex, or [`NONE`] for a vertex without triangles.
    pub(crate) outgoing: Vec<u32>,
    /// Protection from 0 to 1 by vertex. Empty while nothing is masked.
    pub(crate) mask: Vec<f32>,
    /// Height added by the Layer tool in the active stroke, in mesh units. Empty
    /// outside such a stroke.
    pub(crate) layer: Vec<f32>,
    pub(crate) triangles: Vec<[u32; 3]>,
    /// The opposite edge of each edge, or [`NONE`] where this surface ends.
    pub(crate) twins: Vec<[u32; 3]>,
    /// Texture coordinates by corner. Empty for a mesh without them.
    pub(crate) uvs: Vec<[Vec2; 3]>,
    /// The edge of each triangle, 0 to 2, that is the diagonal of a four-sided face,
    /// or [`NO_DIAGONAL`]. It counts only if the triangle behind it agrees, so an edit
    /// of one half is enough to dissolve the face. Empty if there are none.
    pub(crate) diagonals: Vec<u8>,
}

/// The next edge around a triangle.
#[inline]
pub fn next(edge: u32) -> u32 {
    if edge % 3 == 2 { edge - 2 } else { edge + 1 }
}

/// The previous edge around a triangle.
#[inline]
pub fn prev(edge: u32) -> u32 {
    if edge.is_multiple_of(3) {
        edge + 2
    } else {
        edge - 1
    }
}

/// Twice the area of a triangle along its normal.
#[inline]
pub(crate) fn area_normal([a, b, c]: [Vec3; 3]) -> Vec3 {
    (b - a).cross(c - a)
}

/// Share of a face in the normal of its corner `at`: the face normal weighted by
/// the angle of the corner, so slivers and the choice of diagonals do not tilt it.
#[inline]
pub(crate) fn corner_weighted(normal: Vec3, at: Vec3, next: Vec3, previous: Vec3) -> Vec3 {
    normal * (next - at).angle_between(previous - at).max(0.0)
}

/// Faces around a hard vertex that turn less than this shade as one surface.
const HARD_ANGLE_COS: f32 = 0.766; // 40 degrees

/// Normal shown at a hard vertex by a face, given the [`corner_weighted`] normals
/// of all faces around the vertex. It does not depend on the order of the faces.
pub(crate) fn shading_normal(face: Vec3, around: impl IntoIterator<Item = Vec3>) -> Vec3 {
    around
        .into_iter()
        .filter(|normal| normal.dot(face) >= HARD_ANGLE_COS * normal.length())
        .map(|normal| normal.as_dvec3())
        .sum::<DVec3>()
        .try_normalize()
        .map_or(face, |normal| normal.as_vec3())
}

/// Two triangles use the same edge in the same direction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("three or more faces share an edge, or neighboring faces are oriented differently")]
pub struct NonManifold;

impl TriMesh {
    /// Connect triangles over the given vertices. Vertices start smooth.
    pub fn new(
        positions: Vec<Vec3>,
        normals: Vec<Vec3>,
        triangles: Vec<[u32; 3]>,
        uvs: Vec<[Vec2; 3]>,
    ) -> Result<Self, NonManifold> {
        debug_assert_eq!(positions.len(), normals.len());
        debug_assert!(uvs.is_empty() || uvs.len() == triangles.len());
        let mut mesh = Self {
            flags: vec![VertexFlags::default(); positions.len()],
            outgoing: Vec::new(),
            positions,
            normals,
            mask: Vec::new(),
            layer: Vec::new(),
            triangles,
            twins: Vec::new(),
            uvs,
            diagonals: Vec::new(),
        };
        mesh.connect()?;
        Ok(mesh)
    }

    /// Rebuild the adjacency from the triangles.
    pub(crate) fn connect(&mut self) -> Result<(), NonManifold> {
        // Edges sorted by origin; a vertex has few, so searching them is cheaper
        // than hashing.
        let mut starts = vec![0u32; self.positions.len() + 1];
        for &v in self.triangles.as_flattened() {
            starts[v as usize + 1] += 1;
        }
        for i in 1..starts.len() {
            starts[i] += starts[i - 1];
        }
        let mut fill = starts.clone();
        let mut leaving = vec![0u32; self.triangles.len() * 3];
        for (edge, &v) in self.triangles.as_flattened().iter().enumerate() {
            leaving[fill[v as usize] as usize] = edge as u32;
            fill[v as usize] += 1;
        }
        self.outgoing = starts
            .windows(2)
            .map(|range| match range[0] < range[1] {
                true => leaving[range[0] as usize],
                false => NONE,
            })
            .collect();
        let from = |v: u32| {
            let v = v as usize;
            &leaving[starts[v] as usize..starts[v + 1] as usize]
        };
        let mut twins = vec![[NONE; 3]; self.triangles.len()];
        for edge in 0..leaving.len() as u32 {
            let (a, b) = (self.origin(edge), self.origin(next(edge)));
            if from(a)
                .iter()
                .any(|&other| other != edge && self.origin(next(other)) == b)
            {
                return Err(NonManifold);
            }
            if let Some(&twin) = from(b).iter().find(|&&other| self.origin(next(other)) == a) {
                twins[edge as usize / 3][edge as usize % 3] = twin;
            }
        }
        self.twins = twins;
        Ok(())
    }

    pub fn vertex_count(&self) -> usize {
        self.positions.len()
    }

    pub fn face_count(&self) -> usize {
        self.triangles.len()
    }

    pub fn positions(&self) -> &[Vec3] {
        &self.positions
    }

    /// Unit vertex normals. At a hard vertex this is the average over all sides.
    pub fn normals(&self) -> &[Vec3] {
        &self.normals
    }

    pub fn triangles(&self) -> &[[u32; 3]] {
        &self.triangles
    }

    pub fn uvs(&self) -> Option<&[[Vec2; 3]]> {
        (!self.uvs.is_empty()).then_some(&self.uvs)
    }

    pub fn flags(&self, vertex: u32) -> VertexFlags {
        self.flags[vertex as usize]
    }

    pub fn is_hard(&self, vertex: u32) -> bool {
        self.flags(vertex).contains(VertexFlags::HARD)
    }

    /// Whether any vertex is hard.
    pub fn has_hard(&self) -> bool {
        self.flags
            .iter()
            .any(|flags| flags.contains(VertexFlags::HARD))
    }

    /// Whether other chunks hold copies of the vertex.
    pub fn is_seam(&self, vertex: u32) -> bool {
        self.flags(vertex).contains(VertexFlags::SEAM)
    }

    /// Protection of a vertex from 0 (free) to 1.
    pub fn mask(&self, vertex: u32) -> f32 {
        self.mask.get(vertex as usize).copied().unwrap_or(0.0)
    }

    /// Protection by vertex, or `None` while nothing is masked.
    pub fn masks(&self) -> Option<&[f32]> {
        (!self.mask.is_empty()).then_some(&self.mask)
    }

    pub(crate) fn set_mask(&mut self, vertex: u32, value: f32) {
        if self.mask.is_empty() {
            if value == 0.0 {
                return;
            }
            self.mask = vec![0.0; self.positions.len()];
        }
        self.mask[vertex as usize] = value;
    }

    /// Free the storage of a mask that protects nothing.
    pub(crate) fn drop_empty_mask(&mut self) {
        if self.mask.iter().all(|&m| m == 0.0) {
            self.mask = Vec::new();
        }
    }

    pub fn set_position(&mut self, vertex: u32, position: Vec3) {
        self.positions[vertex as usize] = position;
    }

    /// The vertex an edge starts from.
    #[inline]
    pub fn origin(&self, edge: u32) -> u32 {
        self.triangles[edge as usize / 3][edge as usize % 3]
    }

    /// The vertex an edge ends at.
    #[inline]
    pub fn dest(&self, edge: u32) -> u32 {
        self.origin(next(edge))
    }

    /// The opposite edge, or `None` where this surface ends.
    #[inline]
    pub fn twin(&self, edge: u32) -> Option<u32> {
        let twin = self.twins[edge as usize / 3][edge as usize % 3];
        (twin != NONE).then_some(twin)
    }

    fn set_twin(&mut self, edge: u32, twin: u32) {
        self.twins[edge as usize / 3][edge as usize % 3] = twin;
    }

    /// Texture coordinate of the corner an edge starts from.
    pub fn uv(&self, edge: u32) -> Option<Vec2> {
        self.uvs
            .get(edge as usize / 3)
            .map(|uvs| uvs[edge as usize % 3])
    }

    fn set_uv(&mut self, edge: u32, uv: Option<Vec2>) {
        if let (Some(uvs), Some(uv)) = (self.uvs.get_mut(edge as usize / 3), uv) {
            uvs[edge as usize % 3] = uv;
        }
    }

    /// The other half of the four-sided face that a triangle belongs to.
    pub fn other_half(&self, face: u32) -> Option<u32> {
        let half = |face: u32| {
            let edge = *self.diagonals.get(face as usize)?;
            (edge < NO_DIAGONAL).then_some(face * 3 + u32::from(edge))
        };
        let twin = self.twin(half(face)?)?;
        (half(twin / 3) == Some(twin)).then_some(twin / 3)
    }

    /// Whether any two triangles form a four-sided face.
    pub fn has_quads(&self) -> bool {
        (0..self.diagonals.len() as u32).any(|face| self.other_half(face).is_some())
    }

    /// The triangle changed: it is no half of a four-sided face any more.
    fn dissolve(&mut self, face: u32) {
        if let Some(edge) = self.diagonals.get_mut(face as usize) {
            *edge = NO_DIAGONAL;
        }
    }

    pub fn corners(&self, face: u32) -> [Vec3; 3] {
        self.triangles[face as usize].map(|v| self.positions[v as usize])
    }

    /// Unit normal of a triangle, or zero when it is flat.
    pub fn face_normal(&self, face: u32) -> Vec3 {
        area_normal(self.corners(face)).normalize_or_zero()
    }

    /// The [`corner_weighted`] normal of a triangle at the corner of an edge.
    pub(crate) fn corner_normal(&self, edge: u32) -> Vec3 {
        let at = |edge| self.positions[self.origin(edge) as usize];
        corner_weighted(
            self.face_normal(edge / 3),
            at(edge),
            at(next(edge)),
            at(prev(edge)),
        )
    }

    /// Visit the edges leaving a vertex, as far as they connect across faces.
    ///
    /// A vertex on a chunk seam can hold several separate fans, of which this
    /// reaches one. The walk starts anywhere and covers both sides of an opening.
    #[inline]
    pub fn for_each_outgoing(&self, vertex: u32, mut visit: impl FnMut(u32)) {
        let start = self.outgoing[vertex as usize];
        if start == NONE {
            return;
        }
        let mut edge = start;
        loop {
            visit(edge);
            match self.twin(prev(edge)) {
                Some(next) if next == start => return,
                Some(next) => edge = next,
                None => break,
            }
        }
        edge = start;
        while let Some(twin) = self.twin(edge) {
            edge = next(twin);
            visit(edge);
        }
    }

    /// Whether the fan around a vertex has an opening in this surface.
    pub fn is_open(&self, vertex: u32) -> bool {
        let mut open = self.outgoing[vertex as usize] == NONE;
        self.for_each_outgoing(vertex, |edge| {
            open |= self.twin(edge).is_none() || self.twin(prev(edge)).is_none();
        });
        open
    }

    /// Vertices connected to a vertex by an edge of its fan.
    pub fn neighbors(&self, vertex: u32) -> Vec<u32> {
        let mut result = Vec::with_capacity(8);
        self.for_each_outgoing(vertex, |edge| {
            for other in [self.dest(edge), self.origin(prev(edge))] {
                if !result.contains(&other) {
                    result.push(other);
                }
            }
        });
        result
    }

    /// The edge from one vertex to another.
    pub fn find_edge(&self, from: u32, to: u32) -> Option<u32> {
        let mut found = None;
        let mut open = false;
        self.for_each_outgoing(from, |edge| {
            if self.dest(edge) == to {
                found = Some(edge);
            }
            open |= self.twin(edge).is_none() || self.twin(prev(edge)).is_none();
        });
        if found.is_none() && open {
            self.for_each_outgoing(to, |edge| {
                if self.origin(prev(edge)) == from {
                    found = Some(prev(edge));
                }
            });
            if found.is_none() && self.is_open(to) {
                // Both ends may belong to further fans that no walk reaches.
                found = (0..self.triangles.len() as u32 * 3)
                    .find(|&edge| self.origin(edge) == from && self.dest(edge) == to);
            }
        }
        found
    }

    /// Whether a paired edge joins different texture charts.
    pub fn is_uv_seam_edge(&self, edge: u32) -> bool {
        let Some(twin) = self.twin(edge) else {
            return false;
        };
        self.uv(edge) != self.uv(next(twin)) || self.uv(next(edge)) != self.uv(twin)
    }

    pub fn is_uv_seam_vertex(&self, vertex: u32) -> bool {
        let mut seam = false;
        if !self.uvs.is_empty() {
            self.for_each_outgoing(vertex, |edge| {
                seam |= self.is_uv_seam_edge(edge) || self.is_uv_seam_edge(prev(edge));
            });
        }
        seam
    }

    /// Memory held by this surface.
    pub(crate) fn retained_bytes(&self) -> usize {
        fn bytes<T>(values: &Vec<T>) -> usize {
            values.capacity() * std::mem::size_of::<T>()
        }
        bytes(&self.positions)
            + bytes(&self.normals)
            + bytes(&self.flags)
            + bytes(&self.outgoing)
            + bytes(&self.mask)
            + bytes(&self.layer)
            + bytes(&self.triangles)
            + bytes(&self.twins)
            + bytes(&self.uvs)
            + bytes(&self.diagonals)
    }

    /// Check that all references are in range, edges pair up and vertices without
    /// a seam have one connected fan.
    pub fn validate(&self) -> Result<(), &'static str> {
        let (vertices, edges) = (self.positions.len(), self.triangles.len() * 3);
        if [self.normals.len(), self.flags.len(), self.outgoing.len()] != [vertices; 3]
            || ![0, vertices].contains(&self.mask.len())
            || ![0, vertices].contains(&self.layer.len())
            || self.twins.len() != self.triangles.len()
            || ![0, self.triangles.len()].contains(&self.uvs.len())
            || ![0, self.triangles.len()].contains(&self.diagonals.len())
        {
            return Err("attribute arrays of different lengths");
        }
        if self
            .triangles
            .iter()
            .any(|&[a, b, c]| a == b || b == c || c == a || a.max(b).max(c) as usize >= vertices)
        {
            return Err("removed face or invalid vertex reference");
        }
        let mut incident = vec![0u32; vertices];
        for edge in 0..edges as u32 {
            incident[self.origin(edge) as usize] += 1;
            if let Some(twin) = self.twin(edge)
                && (twin as usize >= edges
                    || self.twin(twin) != Some(edge)
                    || self.origin(twin) != self.dest(edge)
                    || self.dest(twin) != self.origin(edge))
            {
                return Err("inconsistent opposite edge");
            }
        }
        for vertex in 0..vertices as u32 {
            let start = self.outgoing[vertex as usize];
            if start as usize >= edges || self.origin(start) != vertex {
                return Err("vertex without faces or with a stale edge");
            }
            // A seam vertex may own several fans here; its other faces are joined
            // through other chunks and checked with them.
            if !self.is_seam(vertex) {
                let mut fan = 0;
                self.for_each_outgoing(vertex, |_| fan += 1);
                if fan != incident[vertex as usize] {
                    return Err("disconnected vertex fans");
                }
            }
        }
        Ok(())
    }

    /// Whether every position, normal, mask and texture coordinate is finite.
    pub fn is_finite(&self) -> bool {
        self.positions.iter().all(|p| p.is_finite())
            && self.normals.iter().all(|n| n.is_finite())
            && self.mask.iter().all(|m| m.is_finite())
            && self.uvs.as_flattened().iter().all(|uv| uv.is_finite())
    }
}

#[cfg(test)]
mod tests;
