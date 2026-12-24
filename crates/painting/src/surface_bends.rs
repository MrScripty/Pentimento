//! Where a surface bends: distance to its hard edges for modelled shapes, and
//! curvature for smooth ones.
//!
//! [`Bends`] holds what follows from the shape alone, so that trying another reach
//! only repeats the short part, [`Bends::within`].

use glam::{Mat3, Vec3};
use std::cmp::Ordering;
use std::collections::BinaryHeap;

use crate::surface_mesh::{NO_FACE, SurfaceMesh};
use crate::threads;

/// Sharper than this many radians counts as a hard edge.
const HARD: f32 = 0.35;
/// Vertices or triangles that one thread works through at a time.
const PART: usize = 4096;

pub(crate) fn face_normal(mesh: &SurfaceMesh, linear: Mat3, face: u32) -> Vec3 {
    if face == NO_FACE {
        return Vec3::ZERO;
    }
    let p = mesh.face_positions(face).map(|p| linear * p);
    (p[1] - p[0]).cross(p[2] - p[0]).normalize_or_zero()
}

/// A value for every index below `count`, worked out in parallel.
pub(crate) fn each<T: Send>(count: usize, value: impl Fn(usize) -> T + Sync) -> Vec<T> {
    let threads = threads::for_work(count, PART * 2);
    let parts = threads::in_order(threads, count.div_ceil(PART), |part| {
        (part * PART..count.min((part + 1) * PART))
            .map(&value)
            .collect::<Vec<T>>()
    });
    parts.into_iter().flatten().collect()
}

/// The shape's own bending, under one linear map.
pub(crate) struct Bends {
    linear: Mat3,
    /// Angle over each side of each triangle: positive outward, 0 at a border.
    angles: Vec<[f32; 3]>,
    /// Curvature at each vertex without its hard edges. As curvature they would
    /// spread over the large flat triangles beside them.
    curvature: Vec<f32>,
}

impl Bends {
    pub(crate) fn new(mesh: &SurfaceMesh, linear: Mat3) -> Self {
        let sides = each(mesh.face_count(), |face| {
            let p = mesh.face_positions(face as u32).map(|p| linear * p);
            let across = (p[1] - p[0]).cross(p[2] - p[0]);
            (across.normalize_or_zero(), (p[0] + p[1] + p[2]) / 3.0)
        });
        let angles = each(mesh.face_count(), |face| {
            mesh.neighbors(face as u32).map(|next| {
                if next == NO_FACE {
                    return 0.0;
                }
                let (a, middle) = sides[face];
                let (b, other) = sides[next as usize];
                // The arc cosine would be coarse for the small angles of fine meshes.
                let angle = a.cross(b).length().atan2(a.dot(b));
                if (other - middle).dot(a) < 0.0 {
                    angle
                } else {
                    -angle
                }
            })
        });
        let curvature = each(mesh.vertex_count(), |v| {
            let (mut bend, mut area) = (0.0f32, 0.0f32);
            for &face in mesh.vertex_faces(v as u32) {
                let ids = mesh.triangle(face);
                let p = mesh.face_positions(face).map(|p| linear * p);
                let whole = (p[1] - p[0]).cross(p[2] - p[0]).length() * 0.5;
                for side in 0..3 {
                    let next = (side + 1) % 3;
                    if ids[side] as usize == v {
                        area += whole / 3.0;
                    }
                    let angle = angles[face as usize][side];
                    if angle.abs() <= HARD && (ids[side] as usize == v || ids[next] as usize == v) {
                        // Sides within the surface are seen from both triangles.
                        bend += angle * p[side].distance(p[next]) * 0.25;
                    }
                }
            }
            if area > 0.0 { bend / (2.0 * area) } else { 0.0 }
        });
        Self {
            linear,
            angles,
            curvature,
        }
    }

    /// The other two corners of every triangle around a vertex, and how far they are.
    fn around<'a>(
        &'a self,
        mesh: &'a SurfaceMesh,
        vertex: u32,
    ) -> impl Iterator<Item = (u32, f32)> + 'a {
        let at = self.linear * mesh.position(vertex);
        mesh.vertex_faces(vertex).iter().flat_map(move |&face| {
            let others = mesh
                .triangle(face)
                .into_iter()
                .filter(move |c| *c != vertex);
            others.map(move |c| (c, at.distance(self.linear * mesh.position(c))))
        })
    }

    /// Direction and strength of the bending around every vertex, as a symmetric
    /// matrix [xx, yy, zz, xy, xz, yz]. It is strongest along ridges and grooves.
    pub(crate) fn directions(&self, mesh: &SurfaceMesh) -> Vec<[f32; 6]> {
        let mut out = each(mesh.vertex_count(), |v| {
            let mut sum = [0.0f32; 6];
            for &face in mesh.vertex_faces(v as u32) {
                let p = mesh.face_positions(face).map(|p| self.linear * p);
                for side in 0..3 {
                    let along = p[(side + 1) % 3] - p[side];
                    let d = along.normalize_or_zero();
                    let weight = self.angles[face as usize][side].abs() * along.length();
                    let parts = [
                        d.x * d.x,
                        d.y * d.y,
                        d.z * d.z,
                        d.x * d.y,
                        d.x * d.z,
                        d.y * d.z,
                    ];
                    for (s, part) in sum.iter_mut().zip(parts) {
                        *s += part * weight;
                    }
                }
            }
            sum
        });
        // A few rounds with the neighbours take out the pattern of the triangles.
        for _ in 0..4 {
            out = each(mesh.vertex_count(), |v| {
                let mut sum = out[v];
                for &face in mesh.vertex_faces(v as u32) {
                    for c in mesh.triangle(face) {
                        for (s, part) in sum.iter_mut().zip(out[c as usize]) {
                            *s += part * 0.5;
                        }
                    }
                }
                let size = sum[0] + sum[1] + sum[2];
                if size > 0.0 {
                    sum.map(|s| s / size)
                } else {
                    sum
                }
            });
        }
        out
    }

    /// Bends outward (`side` 1) or inward (-1) that can be felt within `size`.
    pub(crate) fn within(&self, mesh: &SurfaceMesh, size: f32, side: f32) -> BendReach {
        let count = mesh.vertex_count();
        let mut distance = vec![f32::INFINITY; count];
        for (face, angles) in self.angles.iter().enumerate() {
            for (edge, angle) in angles.iter().enumerate() {
                if angle * side > HARD {
                    let ids = mesh.triangle(face as u32);
                    distance[ids[edge] as usize] = 0.0;
                    distance[ids[(edge + 1) % 3] as usize] = 0.0;
                }
            }
        }
        let mut open: BinaryHeap<Step> = distance
            .iter()
            .enumerate()
            .filter(|(_, d)| **d == 0.0)
            .map(|(v, _)| Step(0.0, v as u32))
            .collect();
        while let Some(Step(d, v)) = open.pop() {
            if d > distance[v as usize] || d > size {
                continue;
            }
            for (next, length) in self.around(mesh, v) {
                let further = d + length;
                if further < distance[next as usize] {
                    distance[next as usize] = further;
                    open.push(Step(further, next));
                }
            }
        }
        let mut curvature: Vec<f32> = self.curvature.iter().map(|c| c * side).collect();
        // Even out noise of the triangulation, but only within the reach asked for.
        for _ in 0..2 {
            curvature = each(count, |v| {
                let (mut sum, mut weight) = (curvature[v], 1.0);
                for (next, length) in self.around(mesh, v as u32) {
                    if length < size {
                        sum += curvature[next as usize] * 0.5;
                        weight += 0.5;
                    }
                }
                sum / weight
            });
        }
        BendReach {
            size,
            side,
            distance,
            curvature,
        }
    }
}

/// [`Bends`] as felt within one reach.
pub(crate) struct BendReach {
    size: f32,
    side: f32,
    /// Distance from each vertex to a hard edge, up to `size`.
    distance: Vec<f32>,
    curvature: Vec<f32>,
}

impl BendReach {
    /// Strength from 0 to 1 at a point `at` of a triangle with corner weights `w`.
    pub(crate) fn value(
        &self,
        bends: &Bends,
        mesh: &SurfaceMesh,
        face: u32,
        w: Vec3,
        at: Vec3,
    ) -> f32 {
        let ids = mesh.triangle(face);
        let p = mesh.face_positions(face).map(|p| bends.linear * p);
        let mut nearest = f32::INFINITY;
        let mut curved = 0.0;
        for c in 0..3 {
            nearest = nearest.min(self.distance[ids[c] as usize] + at.distance(p[c]));
            curved += self.curvature[ids[c] as usize] * w[c];
        }
        // Large flat triangles measure to their own hard edges directly.
        for edge in 0..3 {
            if bends.angles[face as usize][edge] * self.side > HARD {
                let (a, b) = (p[edge], p[(edge + 1) % 3]);
                let t = (at - a).dot(b - a) / (b - a).length_squared().max(1.0e-20);
                nearest = nearest.min(at.distance(a.lerp(b, t.clamp(0.0, 1.0))));
            }
        }
        let hard = (1.0 - nearest / self.size).max(0.0);
        hard.max((curved * self.size * 1.5 - 0.1).clamp(0.0, 1.0))
    }
}

struct Step(f32, u32);
impl PartialEq for Step {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}
impl Eq for Step {}
impl PartialOrd for Step {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Step {
    // Reversed: the heap pops the nearest first.
    fn cmp(&self, other: &Self) -> Ordering {
        other.0.total_cmp(&self.0).then(other.1.cmp(&self.1))
    }
}
