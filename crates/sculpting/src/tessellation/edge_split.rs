//! Placement of the vertex created by an edge split.

use glam::Vec3;

/// One end of an edge.
#[derive(Clone, Copy)]
pub(super) struct End {
    pub position: Vec3,
    pub normal: Vec3,
    pub hard: bool,
}

/// Endpoint normals further apart than this belong to a feature edge or a corner,
/// where an averaged normal says nothing about the shape between them.
const SMOOTH_ANGLE: f32 = std::f32::consts::FRAC_PI_4;

/// Midpoint of an edge, raised to the arc its endpoint normals describe.
///
/// A chord subtending an angle on a circle lies `angle * length / 8` below the
/// arc. The result does not depend on the direction of the edge, so both chunks at
/// a seam place the same vertex.
pub(super) fn curved_midpoint(a: End, b: End) -> Vec3 {
    let midpoint = a.position * 0.5 + b.position * 0.5;
    if a.hard || b.hard {
        // An average over a hard edge says nothing about the flat sides of it.
        return midpoint;
    }
    let (n0, n1) = (a.normal.normalize_or_zero(), b.normal.normalize_or_zero());
    let Some(outward) = (n0 + n1).try_normalize() else {
        return midpoint;
    };
    let angle = n0.dot(n1).clamp(-1.0, 1.0).acos();
    if angle > SMOOTH_ANGLE {
        return midpoint;
    }
    // Normals spread apart over a convex edge and lean together over a concave one.
    let edge = a.position - b.position;
    let side = if edge.dot(n0 - n1) < 0.0 { -1.0 } else { 1.0 };
    midpoint + outward * (side * angle * edge.length() / 8.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn end(position: Vec3, normal: Vec3) -> End {
        End {
            position,
            normal,
            hard: false,
        }
    }

    #[test]
    fn follows_convex_and_concave_arcs_in_either_direction() {
        for half_angle in [0.05f32, 0.15, 0.3] {
            let (sin, cos) = half_angle.sin_cos();
            for side in [1.0, -1.0] {
                let ends = [sin, -sin].map(|x| {
                    let p = Vec3::new(x, cos, 0.0);
                    end(p, p * side)
                });
                let forward = curved_midpoint(ends[0], ends[1]);
                assert_eq!(forward, curved_midpoint(ends[1], ends[0]));
                assert!(forward.distance(Vec3::Y) < 0.001, "{forward}");
            }
        }
    }

    #[test]
    fn keeps_feature_edges_straight() {
        let a = end(Vec3::ONE, Vec3::ONE.normalize());
        let b = end(
            Vec3::new(1.0, 1.0, -1.0),
            Vec3::new(1.0, 1.0, -1.0).normalize(),
        );
        assert_eq!(curved_midpoint(a, b), Vec3::new(1.0, 1.0, 0.0));
        let corner = End { hard: true, ..a };
        let edge = end(Vec3::X + Vec3::Y, Vec3::new(1.0, 1.0, 0.0).normalize());
        assert_eq!(curved_midpoint(corner, edge), Vec3::new(1.0, 1.0, 0.5));
    }
}
