//! Points of a light that its shadow is seen from.

use bevy::math::{UVec2, Vec2};

/// Most points of one light.
pub(super) const MOST: u32 = 64;

/// Point of a net of 64, in 64ths of the light's sides. Any split of the light into as
/// many equal boxes as points are used has one point in each box, also for the first 4,
/// 8, 16 or 32 points. So a shadow gets finer while points are added. The shader has the
/// same function.
fn net(index: u32) -> UVec2 {
    let mut other = index;
    other ^= (other >> 1) & 0x55;
    other ^= (other >> 2) & 0x33;
    other ^= (other >> 4) & 0x0f;
    // The change of one bit brings the first four points near the middle of their boxes.
    UVec2::new(index.reverse_bits() >> 26, other.reverse_bits() >> 26) ^ 8
}

/// A point of a light with its sides in metres, from its middle.
pub(super) fn point(index: u32, sides: Vec2) -> Vec2 {
    ((net(index).as_vec2() + 0.5) / MOST as f32 - 0.5) * sides
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn every_split_of_the_light_has_one_point_in_each_box() {
        for bits in 0..=6u32 {
            for across in 0..=bits {
                let shift = UVec2::new(6 - across, 6 - (bits - across));
                let boxes: HashSet<UVec2> = (0..1 << bits).map(|i| net(i) >> shift).collect();
                assert_eq!(boxes.len(), 1 << bits, "{bits} {across}");
            }
        }
    }

    #[test]
    fn points_lie_within_the_light_around_its_middle() {
        let sides = Vec2::new(2.0, 0.5);
        let points: Vec<Vec2> = (0..MOST).map(|i| point(i, sides)).collect();
        assert!(points.iter().all(|p| p.abs().cmple(sides / 2.0).all()));
        let middle = points.iter().sum::<Vec2>() / MOST as f32;
        assert!(middle.length() < 1.0e-6);
    }
}
