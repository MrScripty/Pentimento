//! A patch of quads with any number of sides, made of one square at each corner.

use glam::{Vec2, Vec3};
use std::ops::{Add, Mul, Sub};

/// What can be blended: places and texture coordinates.
pub trait Blend: Copy + Add<Output = Self> + Sub<Output = Self> + Mul<f32, Output = Self> {}
impl Blend for Vec3 {}
impl Blend for Vec2 {}

/// A vertex of the patch: the corner whose square it is in, the steps along the side
/// that starts there and along the side that ends there. Squares next to each other
/// share vertices, and [`owner`] tells which of them names one.
pub type Place = (usize, usize, usize);

/// One name for each vertex of the patch.
pub fn owner(sides: usize, steps: usize, (side, a, b): Place) -> Place {
    let half = steps / 2;
    if steps.is_multiple_of(2) {
        if a == half && b == half {
            return (0, half, half);
        }
        // The line from the middle of a side belongs to the corner before it.
        if b == half {
            return ((side + sides - 1) % sides, half, a);
        }
    }
    (side, a, b)
}

/// Faces of a patch with `steps` edges on every side, counter-clockwise if the
/// corners are.
pub fn faces(sides: usize, steps: usize) -> Vec<Vec<Place>> {
    if steps == 1 {
        return vec![(0..sides).map(|side| (side, 0, 0)).collect()];
    }
    let half = steps / 2;
    let mut out = Vec::new();
    for side in 0..sides {
        let after = (side + 1) % sides;
        for a in 0..half {
            for b in 0..half {
                out.push(vec![
                    (side, a, b),
                    (side, a + 1, b),
                    (side, a + 1, b + 1),
                    (side, a, b + 1),
                ]);
            }
        }
        if !steps.is_multiple_of(2) {
            for b in 0..half {
                out.push(vec![
                    (side, half, b),
                    (after, b, half),
                    (after, b + 1, half),
                    (side, half, b + 1),
                ]);
            }
        }
    }
    if !steps.is_multiple_of(2) {
        out.push((0..sides).map(|side| (side, half, half)).collect());
    }
    for face in &mut out {
        for place in face {
            *place = owner(sides, steps, *place);
        }
    }
    out
}

/// Places of the vertices from the outline. `sides[i]` runs from corner `i` to the
/// next one. `inner` guesses the surface of a square from its share along both sides
/// (0 at the corner, 1 at the middle); the result meets the outline and the squares
/// beside it exactly.
pub fn fill<T: Blend>(
    sides: &[Vec<T>],
    along: impl Fn(usize, f32) -> T,
    inner: impl Fn(usize, f32, f32) -> T,
) -> Vec<Vec<Vec<T>>> {
    let count = sides.len();
    let steps = sides[0].len() - 1;
    let half = steps / 2;
    // The side that ends at a corner, seen from there.
    let back = |side: usize, t: f32| along((side + count - 1) % count, 2.0 - t);
    let square = |side: usize, s: f32, t: f32| {
        inner(side, s, t)
            + (along(side, s) - inner(side, s, 0.0)) * (1.0 - t)
            + (back(side, t) - inner(side, 0.0, t)) * (1.0 - s)
            - (along(side, 0.0) - inner(side, 0.0, 0.0)) * ((1.0 - s) * (1.0 - t))
    };
    let mut center = square(0, 1.0, 1.0);
    for side in 1..count {
        center = center + square(side, 1.0, 1.0);
    }
    let center = center * (1.0 / count as f32);
    // From the middle of a side to the centre, as both squares there agree on it.
    let spoke = |side: usize, t: f32| {
        let after = (side + 1) % count;
        let mean = (square(side, 1.0, t) + square(after, t, 1.0)) * 0.5;
        let end = (square(side, 1.0, 1.0) + square(after, 1.0, 1.0)) * 0.5;
        mean + (center - end) * t
    };
    (0..count)
        .map(|side| {
            let before = (side + count - 1) % count;
            (0..=half)
                .map(|a| {
                    (0..=half)
                        .map(|b| {
                            if b == 0 {
                                return sides[side][a];
                            }
                            if a == 0 {
                                return sides[before][steps - b];
                            }
                            let step = 2.0 / steps as f32;
                            let (s, t) = (a as f32 * step, b as f32 * step);
                            square(side, s, t)
                                + (spoke(side, t) - square(side, 1.0, t)) * s
                                + (spoke(before, s) - square(side, s, 1.0)) * t
                                - (center - square(side, 1.0, 1.0)) * (s * t)
                        })
                        .collect()
                })
                .collect()
        })
        .collect()
}
