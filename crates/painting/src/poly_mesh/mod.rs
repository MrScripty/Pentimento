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
//! - [`pick`]: finding elements under the pointer
//! - [`shading`], [`triangulate`]: the mesh as the renderer needs it
//! - [`layout`]: texture space for faces that have none of their own
//! - [`document`]: the saved form

pub mod document;
pub mod import;
pub mod layout;
pub mod links;
pub mod patch;
pub mod pick;
mod pieces;
pub mod select;
pub mod shading;
#[cfg(test)]
mod tests;
pub mod tools;
pub mod triangulate;

pub use links::{Links, Topology};
pub use patch::{NewFace, Patch, Patched, Picked};
pub use select::{Element, Selection};

use glam::{Vec2, Vec3};
use std::borrow::Cow;
use std::sync::Arc;

/// Why an operation is not possible, as a sentence for the user.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct Refusal(pub Cow<'static, str>);

impl Refusal {
    pub(crate) const fn new(text: &'static str) -> Self {
        Self(Cow::Borrowed(text))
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

#[derive(Clone, Debug, Default, PartialEq)]
struct Shape {
    /// First corner of every face, and the number of corners at the end.
    starts: Vec<u32>,
    corners: Vec<Corner>,
    smooth: Vec<bool>,
    /// The corners have texture coordinates.
    mapped: bool,
}

/// Polygons over shared vertices. Copies share their data until one of them is
/// changed, so keeping earlier states for undoing is cheap.
#[derive(Clone, Debug)]
pub struct PolyMesh {
    positions: Arc<Vec<Vec3>>,
    shape: Arc<Shape>,
}

impl PartialEq for PolyMesh {
    /// Equal to the last bit.
    fn eq(&self, other: &Self) -> bool {
        let bits = |p: &Vec3| p.to_array().map(f32::to_bits);
        let uv = |c: &Corner| (c.vertex, c.uv.to_array().map(f32::to_bits), c.hard);
        (Arc::ptr_eq(&self.positions, &other.positions)
            || self.positions.len() == other.positions.len()
                && self
                    .positions
                    .iter()
                    .map(bits)
                    .eq(other.positions.iter().map(bits)))
            && (Arc::ptr_eq(&self.shape, &other.shape)
                || self.shape.starts == other.shape.starts
                    && self.shape.smooth == other.shape.smooth
                    && self.shape.mapped == other.shape.mapped
                    && self
                        .shape
                        .corners
                        .iter()
                        .map(uv)
                        .eq(other.shape.corners.iter().map(uv)))
    }
}

/// Most corners of a mesh. Indices of corners fit into 32 bits with room to spare.
const MAX_CORNERS: usize = 1 << 30;

impl PolyMesh {
    /// Build from faces over `positions`. Vertices that no face uses are dropped.
    pub fn from_faces(
        positions: Vec<Vec3>,
        faces: impl IntoIterator<Item = NewFace>,
        mapped: bool,
    ) -> Result<Self, Refusal> {
        let mut shape = Shape {
            starts: vec![0],
            mapped,
            ..Shape::default()
        };
        for face in faces {
            shape.corners.extend(face.corners);
            shape.starts.push(shape.corners.len() as u32);
            shape.smooth.push(face.smooth);
            if shape.corners.len() > MAX_CORNERS {
                return Err(Refusal::new("This object has too many polygons."));
            }
        }
        let mut mesh = Self {
            positions: Arc::new(positions),
            shape: Arc::new(shape),
        };
        mesh.check()?;
        mesh.drop_unused_vertices();
        Ok(mesh)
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
        let mut used = vec![false; self.positions.len()];
        for corner in &self.shape.corners {
            used[corner.vertex as usize] = true;
        }
        if used.iter().all(|used| *used) {
            return;
        }
        let mut place = vec![0; used.len()];
        let mut kept = Vec::with_capacity(used.len());
        for (vertex, _) in used.iter().enumerate().filter(|(_, used)| **used) {
            place[vertex] = kept.len() as u32;
            kept.push(self.positions[vertex]);
        }
        self.positions = Arc::new(kept);
        for corner in &mut Arc::make_mut(&mut self.shape).corners {
            corner.vertex = place[corner.vertex as usize];
        }
    }

    /// What every mesh must satisfy, whatever it was made from.
    pub fn check(&self) -> Result<(), Refusal> {
        const BROKEN: Refusal = Refusal::new("The polygons of this object are damaged.");
        let Shape {
            starts,
            corners,
            smooth,
            ..
        } = &*self.shape;
        let count = self.positions.len() as u32;
        let ordered = starts.windows(2).all(|w| w[0] + 3 <= w[1]);
        if starts.first() != Some(&0)
            || starts.last().map(|n| *n as usize) != Some(corners.len())
            || starts.len() != smooth.len() + 1
            || !ordered
        {
            return Err(BROKEN);
        }
        if corners.is_empty() {
            return Err(Refusal::new("Nothing would be left of this object."));
        }
        if self.positions.iter().any(|p| !p.is_finite())
            || corners
                .iter()
                .any(|c| c.vertex >= count || !c.uv.is_finite())
        {
            return Err(BROKEN);
        }
        for face in 0..self.face_count() as u32 {
            let corners = self.face(face);
            // Long polygons are rare; short ones are quick to compare directly.
            let repeated = if corners.len() <= 8 {
                (1..corners.len())
                    .any(|i| corners[..i].iter().any(|c| c.vertex == corners[i].vertex))
            } else {
                let mut vertices: Vec<u32> = corners.iter().map(|c| c.vertex).collect();
                vertices.sort_unstable();
                vertices.windows(2).any(|w| w[0] == w[1])
            };
            if repeated {
                return Err(BROKEN);
            }
        }
        Ok(())
    }

    pub fn vertex_count(&self) -> usize {
        self.positions.len()
    }
    pub fn face_count(&self) -> usize {
        self.shape.smooth.len()
    }
    pub fn corner_count(&self) -> usize {
        self.shape.corners.len()
    }
    /// Triangles needed to draw the mesh.
    pub fn triangle_count(&self) -> usize {
        self.corner_count() - 2 * self.face_count()
    }
    pub fn has_uvs(&self) -> bool {
        self.shape.mapped
    }
    pub fn position(&self, vertex: u32) -> Vec3 {
        self.positions[vertex as usize]
    }
    pub fn positions(&self) -> &[Vec3] {
        &self.positions
    }
    pub(crate) fn positions_mut(&mut self) -> &mut Vec<Vec3> {
        Arc::make_mut(&mut self.positions)
    }
    /// Numbers of the corners of a face.
    pub fn face_range(&self, face: u32) -> std::ops::Range<u32> {
        self.shape.starts[face as usize]..self.shape.starts[face as usize + 1]
    }
    pub fn face(&self, face: u32) -> &[Corner] {
        let range = self.face_range(face);
        &self.shape.corners[range.start as usize..range.end as usize]
    }
    pub fn corner(&self, corner: u32) -> &Corner {
        &self.shape.corners[corner as usize]
    }
    pub(crate) fn corners(&self) -> &[Corner] {
        &self.shape.corners
    }
    pub fn smooth(&self, face: u32) -> bool {
        self.shape.smooth[face as usize]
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
        self.positions
            .iter()
            .fold((Vec3::INFINITY, Vec3::NEG_INFINITY), |(low, high), p| {
                (low.min(*p), high.max(*p))
            })
    }
    /// Both are the same faces over the same vertices, though these may have moved.
    pub fn same_faces(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.shape, &other.shape)
    }
    /// Memory that this copy does not share with `other`.
    pub fn bytes_beside(&self, other: Option<&Self>) -> usize {
        let mut bytes = 0;
        if other.is_none_or(|o| !Arc::ptr_eq(&o.positions, &self.positions)) {
            bytes += self.positions.len() * size_of::<Vec3>();
        }
        if other.is_none_or(|o| !Arc::ptr_eq(&o.shape, &self.shape)) {
            bytes += self.shape.corners.len() * size_of::<Corner>()
                + self.shape.smooth.len() * (size_of::<u32>() + 1);
        }
        bytes
    }
    /// The same polygons with other texture coordinates, in the order of the corners.
    pub fn with_uvs(&self, uvs: impl ExactSizeIterator<Item = Vec2>) -> Self {
        assert_eq!(uvs.len(), self.corner_count());
        let mut shape = (*self.shape).clone();
        shape.mapped = true;
        for (corner, uv) in shape.corners.iter_mut().zip(uvs) {
            corner.uv = uv;
        }
        Self {
            positions: self.positions.clone(),
            shape: Arc::new(shape),
        }
    }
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
