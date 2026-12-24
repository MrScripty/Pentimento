//! Moving, turning and scaling.

use crate::poly_mesh::PolyMesh;
use glam::{Quat, Vec3};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Motion {
    Move(Vec3),
    Rotate {
        center: Vec3,
        axis: Vec3,
        angle: f32,
    },
    /// Scale along the axes of `basis`.
    Scale {
        center: Vec3,
        basis: Quat,
        factors: Vec3,
    },
}

impl Motion {
    /// Where a point goes if a share of the movement reaches it.
    pub fn apply(&self, point: Vec3, share: f32) -> Vec3 {
        match *self {
            Self::Move(offset) => point + offset * share,
            Self::Rotate {
                center,
                axis,
                angle,
            } => center + Quat::from_axis_angle(axis, angle * share) * (point - center),
            Self::Scale {
                center,
                basis,
                factors,
            } => {
                let factors = Vec3::ONE.lerp(factors, share);
                center + basis * (basis.inverse() * (point - center) * factors)
            }
        }
    }
}

/// New places of vertices, given the share of the movement that reaches each. One
/// that nothing reaches keeps its exact place.
pub fn transform(mesh: &PolyMesh, weights: &[(u32, f32)], motion: Motion) -> Vec<(u32, Vec3)> {
    weights
        .iter()
        .map(|&(vertex, share)| (vertex, motion.apply(mesh.position(vertex), share)))
        .collect()
}
