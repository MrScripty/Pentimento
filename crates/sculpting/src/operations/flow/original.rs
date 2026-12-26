//! What every rebuild needs to know of a surface, whatever is asked for. It is worked out
//! once and can serve any number of rebuilds, which so never start from each other.

use super::OperationError;
use crate::chunking::{ChunkedMesh, SurfaceMesh};
use crate::operations::nearest::{Found, Nearest};
use crate::trimesh::TriMesh;
use glam::Vec3;
use rayon::prelude::*;
use std::sync::Arc;

/// Memory for a triangle of an original with everything that is prepared from it.
const FACE_BYTES: u64 = 500;

/// A surface that others are made from. Its lengths are such that its area is 1.
pub struct Original {
    pub(super) chunks: ChunkedMesh,
    pub(super) mesh: TriMesh,
    pub(super) nearest: Nearest,
    /// Protection by vertex, or empty.
    pub(super) mask: Vec<f32>,
    /// The connected part of each vertex and the area of each part.
    pub(super) part: Vec<u32>,
    pub(super) areas: Vec<f32>,
    center: Vec3,
    /// Length of 1 in the object.
    scale: f32,
    /// Longest side of the object.
    side: f32,
}

impl Original {
    pub fn of(mesh: &ChunkedMesh) -> Result<Arc<Self>, OperationError> {
        let needed = mesh.total_face_count() as u64 * FACE_BYTES;
        painting::memory::room_for(needed).map_err(OperationError::Memory)?;
        let mut surface = mesh.surface();
        surface.uvs = Vec::new();
        surface.diagonals = Vec::new();
        let area = area(&surface);
        let scale = area.sqrt() as f32;
        let (low, high) = (mesh.bounds.min, mesh.bounds.max);
        let center = (low + high) * 0.5;
        if !(scale > 0.0 && center.is_finite() && (1.0 / scale).is_finite()) {
            return Err(OperationError::Empty);
        }
        surface
            .positions
            .par_iter_mut()
            .for_each(|p| *p = (*p - center) / scale);
        let mut mesh_of = surface.connected()?;
        let mask = std::mem::take(&mut mesh_of.mask);
        let (part, areas) = parts(&mesh_of);
        Ok(Arc::new(Self {
            chunks: mesh.clone(),
            nearest: Nearest::new(mesh_of.positions.clone(), mesh_of.triangles.clone()),
            mesh: mesh_of,
            mask,
            part,
            areas,
            center,
            scale,
            side: (high - low).max_element() / scale,
        }))
    }

    pub fn face_count(&self) -> usize {
        self.mesh.face_count()
    }

    /// The longest side of the object, measured so that the area is 1.
    pub(super) fn side(&self) -> f32 {
        self.side
    }

    /// Bring a point back into the object. `unit` is the length it was measured in.
    pub(super) fn outward(&self, p: Vec3, unit: f32) -> Vec3 {
        p * (unit * self.scale) + self.center
    }

    pub(super) fn inward(&self, p: Vec3, unit: f32) -> Vec3 {
        (p - self.center) / (unit * self.scale)
    }
}

pub(super) fn area(surface: &SurfaceMesh) -> f64 {
    let area = |corners: &[u32; 3]| {
        let [a, b, c] = corners.map(|v| surface.positions[v as usize].as_dvec3());
        (b - a).cross(c - a).length() * 0.5
    };
    surface.triangles.par_iter().map(area).sum()
}

/// A number for every vertex that is the same for all vertices of a connected part, and
/// the area of each part.
fn parts(mesh: &TriMesh) -> (Vec<u32>, Vec<f32>) {
    let mut parents: Vec<u32> = (0..mesh.vertex_count() as u32).collect();
    fn first(parents: &mut [u32], mut v: u32) -> u32 {
        while parents[v as usize] != v {
            // Shorten the way for the next search.
            parents[v as usize] = parents[parents[v as usize] as usize];
            v = parents[v as usize];
        }
        v
    }
    for &[a, b, c] in &mesh.triangles {
        for (a, b) in [(a, b), (b, c)] {
            let (a, b) = (first(&mut parents, a), first(&mut parents, b));
            parents[a.max(b) as usize] = a.min(b);
        }
    }
    let mut areas = Vec::new();
    let mut part = vec![0; parents.len()];
    for v in 0..parents.len() {
        let root = first(&mut parents, v as u32) as usize;
        if root == v {
            part[v] = areas.len() as u32;
            areas.push(0.0);
        } else {
            part[v] = part[root];
        }
    }
    for (corners, face) in mesh.triangles.iter().zip(0..) {
        let [a, b, c] = mesh.corners(face);
        areas[part[corners[0] as usize] as usize] += (b - a).cross(c - a).length() * 0.5;
    }
    (part, areas)
}

/// The original surface measured in edge lengths of the result, without the parts that
/// are too small for them.
#[derive(Clone)]
pub(super) struct Source {
    pub original: Arc<Original>,
    /// Length of an edge of the result.
    pub unit: f32,
    /// Smallest area of a part that counts, as the original measures it.
    pub smallest: f32,
}

impl Source {
    pub fn is_small(&self, triangle: u32) -> bool {
        let vertex = self.original.mesh.triangles[triangle as usize][0];
        self.original.areas[self.original.part[vertex as usize] as usize] < self.smallest
    }

    pub fn has_small(&self) -> bool {
        self.original.areas.iter().any(|area| *area < self.smallest)
    }

    fn find(&self, at: Vec3, reach: f32, accept: impl Fn(u32) -> bool) -> Option<Found> {
        let nearest = &self.original.nearest;
        let several = self.original.areas.len() > 1;
        let accept = |t: u32| (!several || !self.is_small(t)) && accept(t);
        let mut found = nearest.find(at * self.unit, reach * self.unit, accept)?;
        found.point /= self.unit;
        Some(found)
    }

    pub fn nearest(&self, at: Vec3, reach: f32) -> Option<Found> {
        self.find(at, reach, |_| true)
    }

    /// The nearest point on a side that faces the same way as `normal`, or on any
    /// side if none does.
    pub fn facing(&self, at: Vec3, normal: Vec3, reach: f32) -> Option<Found> {
        let same = |triangle: u32| self.original.nearest.faces(triangle, normal);
        self.find(at, reach, same)
            .or_else(|| self.nearest(at, reach))
    }

    /// The same for a place near one that is known to lie on the surface. Looking around
    /// that first is faster and finds the same.
    pub fn facing_near(&self, at: Vec3, known: Vec3, normal: Vec3, reach: f32) -> Option<Found> {
        let same = |triangle: u32| self.original.nearest.faces(triangle, normal);
        let least = (at.distance(known) * 1.05).min(reach);
        self.find(at, least, same)
            .or_else(|| self.facing(at, normal, reach))
    }

    pub fn normal(&self, triangle: u32) -> Vec3 {
        self.original.mesh.face_normal(triangle)
    }

    /// Protection of the original surface at a place, from 0 to 1.
    pub fn masked_at(&self, at: Vec3, normal: Vec3, reach: f32) -> f32 {
        let found = self.facing(at, normal, reach);
        found.map_or(0.0, |found| {
            let corners = self.original.mesh.triangles[found.triangle as usize];
            let mask = corners.map(|v| self.original.mask[v as usize]);
            Vec3::from_array(mask).dot(found.weights)
        })
    }

    pub fn is_masked(&self) -> bool {
        !self.original.mask.is_empty()
    }
}
