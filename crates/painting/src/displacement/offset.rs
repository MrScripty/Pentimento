//! Which way and how far a vertex moves.

use super::HeightMap;
use glam::{DMat3, DVec3, Vec2, Vec3};

/// The surface on one side of a vertex. A smooth vertex inside a chart has one, one at
/// a texture seam or a hard edge has several.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Side {
    /// Normal shown on this side.
    pub normal: Vec3,
    pub uv: Vec2,
}
impl Side {
    fn key(&self) -> [u32; 5] {
        let (n, uv) = (self.normal, self.uv);
        [n.x, n.y, n.z, uv.x, uv.y].map(f32::to_bits)
    }
}

/// Keep each side once, in an order that does not depend on who asks. All copies of a
/// vertex then add up the same numbers in the same order and move alike to the last
/// bit, which is what keeps the surface closed.
pub fn settle(sides: &mut Vec<Side>) {
    sides.sort_unstable_by_key(Side::key);
    sides.dedup_by_key(|side| side.key());
}

/// The way from a vertex to its place on the displaced surface.
///
/// Along the normal by the height, where there is one normal. At a hard edge every
/// side should move by its own height along its own normal: two or three sides meet in
/// one point that does so exactly, more get the closest one. Sides that face almost
/// the same way do not determine such a point well, so those count as one, gradually,
/// and no vertex flies off.
pub fn offset(sides: &[Side], map: &HeightMap, amount: f32) -> Vec3 {
    match sides {
        [] => return Vec3::ZERO,
        [side] => return side.normal.normalize_or_zero() * (map.sample(side.uv) * amount),
        _ => {}
    }
    let (mut spread, mut wanted) = (DMat3::ZERO, DVec3::ZERO);
    let mut first = None;
    let mut several = false;
    let mut mean = 0.0;
    for around in sides.chunk_by(|a, b| a.key()[..3] == b.key()[..3]) {
        let heights = around.iter().map(|side| f64::from(map.sample(side.uv)));
        mean = heights.sum::<f64>() / around.len() as f64;
        let normal = around[0].normal.normalize_or_zero();
        several |= first.is_some();
        first.get_or_insert(normal);
        let normal = normal.as_dvec3();
        spread += DMat3::from_cols(normal * normal.x, normal * normal.y, normal * normal.z);
        wanted += normal * mean;
    }
    if !several {
        return first.unwrap_or_default() * (mean as f32 * amount);
    }
    (solve(spread, wanted) * f64::from(amount)).as_vec3()
}

/// The shortest vector that solves the equations of a symmetric matrix, without the
/// directions that it hardly determines.
fn solve(matrix: DMat3, right: DVec3) -> DVec3 {
    /// Shares of the strongest direction between which a direction fades in. The upper
    /// one is an angle of 35 degrees between two sides.
    const FADE: (f64, f64) = (0.03, 0.1);
    let (values, axes) = eigen(matrix);
    let most = values.max_element();
    if most <= 0.0 {
        return DVec3::ZERO;
    }
    (0..3)
        .map(|i| {
            let share = ((values[i] / most - FADE.0) / (FADE.1 - FADE.0)).clamp(0.0, 1.0);
            if share == 0.0 {
                return DVec3::ZERO;
            }
            let share = share * share * (3.0 - 2.0 * share);
            axes.col(i) * (axes.col(i).dot(right) / values[i] * share)
        })
        .sum()
}

/// Eigenvalues and unit eigenvectors of a symmetric matrix, by Jacobi's rotations.
fn eigen(mut m: DMat3) -> (DVec3, DMat3) {
    let mut axes = DMat3::IDENTITY;
    // Three sweeps reach the precision of the numbers; the rest never runs.
    for _ in 0..8 {
        let mut rest = 0.0;
        for (p, q) in [(0, 1), (0, 2), (1, 2)] {
            let off = m.col(q)[p];
            if off.abs() <= 1.0e-15 {
                continue;
            }
            rest += off.abs();
            let theta = (m.col(q)[q] - m.col(p)[p]) / (2.0 * off);
            let t = theta.signum() / (theta.abs() + (theta * theta + 1.0).sqrt());
            let c = 1.0 / (t * t + 1.0).sqrt();
            let mut turn = DMat3::IDENTITY;
            turn.col_mut(p)[p] = c;
            turn.col_mut(q)[q] = c;
            turn.col_mut(p)[q] = -t * c;
            turn.col_mut(q)[p] = t * c;
            m = turn.transpose() * m * turn;
            axes *= turn;
        }
        if rest == 0.0 {
            break;
        }
    }
    (DVec3::new(m.x_axis.x, m.y_axis.y, m.z_axis.z), axes)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two texels: one unit high on the left, half a unit on the right.
    fn map() -> HeightMap {
        HeightMap::new((2, 1), vec![1.0, 0.5])
    }
    const LEFT: Vec2 = Vec2::new(0.25, 0.5);
    const RIGHT: Vec2 = Vec2::new(0.75, 0.5);

    fn moved(sides: &[(Vec3, Vec2)], amount: f32) -> Vec3 {
        let sides = sides.iter().map(|&(normal, uv)| Side { normal, uv });
        let mut sides: Vec<_> = sides.collect();
        settle(&mut sides);
        let forward = offset(&sides, &map(), amount);
        // The order in which the sides are found must not matter.
        sides.reverse();
        settle(&mut sides);
        assert_eq!(offset(&sides, &map(), amount), forward);
        forward
    }

    #[test]
    fn a_smooth_vertex_moves_along_its_normal_by_the_height() {
        let normal = Vec3::new(0.6, 0.8, 0.0);
        assert_eq!(moved(&[(normal, LEFT)], 1.0), normal.normalize());
        assert_eq!(moved(&[(normal, LEFT)], -2.0), normal.normalize() * -2.0);
        // Both sides of a texture seam meet halfway.
        let seam = moved(&[(normal, LEFT), (normal, RIGHT), (normal, LEFT)], 1.0);
        assert!((seam - normal * 0.75).length() < 1e-6);
    }

    #[test]
    fn every_side_of_a_hard_corner_moves_by_its_own_height() {
        let even = moved(&[(Vec3::X, LEFT), (Vec3::Y, LEFT), (Vec3::Z, LEFT)], 1.0);
        assert!((even - Vec3::ONE).length() < 1e-6, "{even}");
        let uneven = moved(&[(Vec3::X, LEFT), (Vec3::Y, RIGHT)], 1.0);
        assert!((uneven - Vec3::new(1.0, 0.5, 0.0)).length() < 1e-6);
        // A bent edge of 60 degrees keeps both distances as well.
        let other = Vec3::new(0.5, 0.75f32.sqrt(), 0.0);
        let bent = moved(&[(Vec3::X, LEFT), (other, RIGHT)], 1.0);
        assert!((bent.dot(Vec3::X) - 1.0).abs() < 1e-5);
        assert!((bent.dot(other) - 0.5).abs() < 1e-5);
    }

    #[test]
    fn nearly_equal_and_opposite_sides_stay_near() {
        let mut last = moved(&[(Vec3::X, LEFT), (Vec3::X, RIGHT)], 1.0);
        for degrees in 0..180 {
            let angle = (degrees as f32).to_radians();
            let other = Vec3::new(angle.cos(), angle.sin(), 0.0);
            let next = moved(&[(Vec3::X, LEFT), (other, RIGHT)], 1.0);
            assert!(next.length() < 4.0, "{degrees}: {next}");
            if degrees < 90 {
                // No jump while an edge is bent bit by bit.
                assert!(next.distance(last) < 0.2, "{degrees}: {last} {next}");
            }
            last = next;
        }
        assert_eq!(moved(&[], 1.0), Vec3::ZERO);
        assert_eq!(
            moved(&[(Vec3::ZERO, LEFT), (Vec3::ZERO, RIGHT)], 1.0),
            Vec3::ZERO
        );
    }
}
