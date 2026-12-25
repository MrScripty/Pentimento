//! Modeling operations.
//!
//! Each looks at a mesh and a selection and returns a [`Patch`](super::Patch), or
//! says in a sentence for the user why it does not apply. None of them changes the
//! mesh itself, so a preview can run the same operation again with other numbers.
//!
//! Faces for which no sensible place on the texture exists get texture coordinates
//! without area. [`layout`](super::layout) finds room for them later.

mod bevel;
mod bridge;
mod cut;
mod dissolve;
mod knife;
mod lift;
mod merge;
mod radial;
mod shade;
mod transform;

pub use bevel::bevel;
pub use bridge::{bridge, fill};
pub use cut::{connect, loop_cut, loop_lines, subdivide};
pub use dissolve::{delete, dissolve};
pub use knife::{Knife, KnifePoint, Sight, Spot};
pub use lift::{Extrusion, extrude_edges, extrude_faces, inset};
pub use merge::{MergeAt, merge};
pub use shade::{face_outside, flip, mark_hard, shade};
pub use transform::{Motion, transform};

use super::links::Topology;
use super::{Corner, MAX_CORNERS, Refusal, TOO_MANY_CORNERS};
use crate::memory;
use glam::{Vec2, Vec3};

const NOTHING: Refusal = Refusal::new("Select something first.");
const NO_FACES: Refusal = Refusal::new("Select one or more whole faces first.");
const NO_EDGES: Refusal = Refusal::new("Select one or more edges first.");

/// Refuse an operation that adds more corners than fit into the numbers of a mesh or
/// into memory.
fn room_for(topology: Topology, corners: usize) -> Result<(), Refusal> {
    /// Bytes for a corner with its share of everything else: the patch, the mesh, its
    /// links and what is shown.
    const CORNER: u64 = 160;
    if topology.mesh.corner_slots().saturating_add(corners) > MAX_CORNERS {
        return Err(TOO_MANY_CORNERS);
    }
    Ok(memory::room_for(corners as u64 * CORNER)?)
}

/// The faces around these vertices, ascending.
fn faces_at(topology: Topology, vertices: impl IntoIterator<Item = u32>) -> Vec<u32> {
    let corners = vertices
        .into_iter()
        .flat_map(|v| topology.vertex_corners(v).iter());
    let mut faces: Vec<u32> = corners.map(|c| topology.face_of(*c)).collect();
    faces.sort_unstable();
    faces.dedup();
    faces
}

/// Reverse the direction in which an outline runs. The hardness of an edge is kept
/// by its first corner, which becomes the other one.
fn reversed(corners: &[Corner]) -> Vec<Corner> {
    let n = corners.len();
    (0..n)
        .rev()
        .map(|i| Corner {
            hard: corners[(i + n - 1) % n].hard,
            ..corners[i]
        })
        .collect()
}

/// Texture coordinates of a face that has no place of its own yet.
fn without_place(corners: &mut [Corner], uv: Vec2) {
    for corner in corners {
        corner.uv = uv;
    }
}

/// How far the corners of an outline can move in a straight line until an edge
/// shrinks to nothing or a corner reaches another edge. `corners` are places and
/// speeds.
fn travel_limit(corners: &[(Vec3, Vec3)], normal: Vec3) -> f32 {
    let n = corners.len();
    let mut limit = f32::INFINITY;
    for i in 0..n {
        let ((a, u), (b, v)) = (corners[i], corners[(i + 1) % n]);
        let along = (b - a).normalize_or_zero();
        let closing = (u - v).dot(along);
        if closing > 0.0 && a != b {
            limit = limit.min(a.distance(b) / closing);
        }
    }
    let turn = |i: usize| {
        let (a, b, c) = (
            corners[(i + n - 1) % n].0,
            corners[i].0,
            corners[(i + 1) % n].0,
        );
        (b - a).cross(c - b).dot(normal)
    };
    // Only corners that point inwards can run into an edge further away.
    for i in (0..n).filter(|&i| turn(i) < 0.0) {
        let (p, u) = corners[i];
        for j in (0..n).filter(|&j| j != i && (j + 1) % n != i) {
            let ((a, v), (b, w)) = (corners[j], corners[(j + 1) % n]);
            let Some(inwards) = normal.cross(b - a).try_normalize() else {
                continue;
            };
            let gap = (p - a).dot(inwards);
            let closing = (v - u).dot(inwards);
            if gap > 0.0 && closing > 0.0 {
                let time = gap / closing;
                let (a, b, p) = (a + v * time, b + w * time, p + u * time);
                let share = (p - a).dot(b - a) / (b - a).length_squared();
                if (0.0..=1.0).contains(&share) {
                    limit = limit.min(time);
                }
            }
        }
    }
    limit
}

/// Movement of a corner between two edges so that both move by one, given the
/// directions in which they move.
fn mitre(a: Vec3, b: Vec3) -> Vec3 {
    // Nearly opposite directions would throw the corner far away.
    (a + b) / (1.0 + a.dot(b)).max(0.02)
}
