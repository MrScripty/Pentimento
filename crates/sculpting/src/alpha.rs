//! Built-in relief patterns for brushes.
//!
//! A pattern is a function of a point in the brush frame, in brush radii: `x` along
//! the stroke, `y` across it. Because `x` continues with the length of the stroke,
//! overlapping dabs agree on the pattern and it stays sharp.

use glam::{IVec2, Vec2};
use serde::{Deserialize, Serialize};

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Alpha {
    #[default]
    None,
    /// Irregular soft bumps.
    Noise,
    /// Small round pits.
    Pores,
    /// Overlapping rounded plates.
    Scales,
    /// Plates separated by thin gaps.
    Cracks,
    /// Woven threads.
    Fabric,
    /// Long ridges along the stroke.
    Bark,
}

impl Alpha {
    /// Relief at a point, 0 to 1.
    pub fn height(self, at: Vec2) -> f32 {
        match self {
            Self::None => 1.0,
            Self::Noise => {
                let value = noise(at * 3.0) * 0.6 + noise(at * 6.5) * 0.3 + noise(at * 13.0) * 0.1;
                smoothstep(0.25, 0.75, value)
            }
            Self::Pores => {
                let (nearest, _) = cells(at * 7.0, 0.8);
                smoothstep(0.12, 0.38, nearest)
            }
            Self::Scales => scales(at * 4.0),
            Self::Cracks => {
                let warp = Vec2::new(noise(at * 5.0), noise(at * 5.0 + 31.7)) * 0.35;
                let (nearest, second) = cells(at * 2.5 + warp, 0.9);
                smoothstep(0.02, 0.14, second - nearest)
            }
            Self::Fabric => fabric(at * 5.0),
            Self::Bark => {
                let bend = noise(at * Vec2::new(1.3, 2.0)) * 1.2;
                let ridge = noise(Vec2::new(at.x * 1.1, at.y * 7.0 + bend));
                let fine = noise(at * Vec2::new(4.0, 18.0));
                1.0 - (ridge * 2.0 - 1.0).abs() * 0.8 - fine * 0.2
            }
        }
    }
}

fn smoothstep(from: f32, to: f32, value: f32) -> f32 {
    let t = ((value - from) / (to - from)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Two random numbers from 0 to 1 for a cell of the grid.
fn random(cell: IVec2) -> Vec2 {
    let mix = |mut x: u32| {
        x = (x ^ (x >> 16)).wrapping_mul(0x7feb_352d);
        x = (x ^ (x >> 15)).wrapping_mul(0x846c_a68b);
        x ^ (x >> 16)
    };
    let a = mix((cell.x as u32).wrapping_mul(0x9e37_79b9) ^ mix(cell.y as u32));
    Vec2::new((a >> 16) as f32, (a & 0xffff) as f32) / 65535.0
}

/// Smooth value noise, 0 to 1.
fn noise(at: Vec2) -> f32 {
    let cell = at.floor();
    let t = at - cell;
    let t = t * t * t * (t * (t * 6.0 - 15.0) + 10.0);
    let value = |x, y| random(cell.as_ivec2() + IVec2::new(x, y)).x;
    let low = value(0, 0) + (value(1, 0) - value(0, 0)) * t.x;
    let high = value(0, 1) + (value(1, 1) - value(0, 1)) * t.x;
    low + (high - low) * t.y
}

/// Distances to the nearest and the second nearest of the points scattered with
/// one in each cell of the grid.
fn cells(at: Vec2, scatter: f32) -> (f32, f32) {
    let cell = at.floor().as_ivec2();
    let (mut nearest, mut second) = (f32::MAX, f32::MAX);
    for y in -1..=1 {
        for x in -1..=1 {
            let cell = cell + IVec2::new(x, y);
            let point = cell.as_vec2() + 0.5 + (random(cell) - 0.5) * scatter;
            let distance = point.distance(at);
            if distance < nearest {
                (nearest, second) = (distance, nearest);
            } else {
                second = second.min(distance);
            }
        }
    }
    (nearest, second)
}

/// Rows of plates, each covering the root of the row behind it.
fn scales(at: Vec2) -> f32 {
    let mut height: f32 = 0.0;
    // The row in front lies on top.
    for step in 0..=1 {
        let row = at.x.floor() + step as f32;
        let shift = row.rem_euclid(2.0) * 0.5;
        let side = (at.y + shift).rem_euclid(1.0) - 0.5;
        let along = row + 0.35 - at.x;
        let edge = Vec2::new(along / 1.05, side / 0.56).length();
        if edge < 1.0 {
            // Highest at the free edge.
            let rise = 0.45 + 0.55 * (along / 1.05).clamp(0.0, 1.0);
            height = height.max(rise * smoothstep(1.0, 0.82, edge));
        }
    }
    height
}

fn fabric(at: Vec2) -> f32 {
    use std::f32::consts::PI;
    let thread = |across: f32| (across * PI).sin().abs().sqrt();
    let over = |along: f32, row: f32| 0.5 + 0.5 * (along * PI + row * PI).cos();
    let warp = thread(at.y) * (0.35 + 0.65 * over(at.x - 0.5, at.y.floor()));
    let weft = thread(at.x) * (0.35 + 0.65 * over(at.y - 0.5, at.x.floor() + 1.0));
    warp.max(weft).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_pattern_has_relief_and_continues_without_jumps() {
        for alpha in [
            Alpha::Noise,
            Alpha::Pores,
            Alpha::Scales,
            Alpha::Cracks,
            Alpha::Fabric,
            Alpha::Bark,
        ] {
            let (mut low, mut high, mut jumps) = (f32::MAX, f32::MIN, 0);
            for i in 0..200 {
                for j in 0..200 {
                    let at = Vec2::new(i as f32, j as f32) * 0.02 - 2.0;
                    let height = alpha.height(at);
                    assert!((0.0..=1.0).contains(&height), "{alpha:?}: {height}");
                    low = low.min(height);
                    high = high.max(height);
                    let near = alpha.height(at + Vec2::new(0.0005, 0.0003));
                    jumps += usize::from((near - height).abs() > 0.1);
                }
            }
            assert!(high - low > 0.6, "{alpha:?}: {low}..{high}");
            // Scales end in a step where they overlap.
            assert!(jumps < 400, "{alpha:?}: {jumps}");
        }
        assert_eq!(Alpha::None.height(Vec2::ONE), 1.0);
    }
}
