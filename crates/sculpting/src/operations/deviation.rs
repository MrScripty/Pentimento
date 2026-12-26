//! The distance between a rebuilt surface and the one it was made from.

use super::nearest::Nearest;
use crate::trimesh::NONE;
use glam::Vec3;
use rayon::prelude::*;
use std::sync::atomic::{AtomicU32, Ordering};

/// How far two surfaces are from each other, in both directions.
pub(super) struct Deviation {
    pub largest: f32,
    /// The largest distance found at each triangle of the new surface.
    pub by_triangle: Vec<f32>,
}

/// Above this many triangles each is tested in fewer places.
const MANY: usize = 400_000;
/// Triangles or vertices tested one after the other. Each begins its search where the one
/// before ended.
const RUN: usize = 128;

/// Points spread evenly over a triangle, with its corners: `steps + 1` along each side.
pub(super) fn spread([a, b, c]: [Vec3; 3], steps: u32) -> impl Iterator<Item = Vec3> {
    (0..=steps).flat_map(move |i| {
        (0..=steps - i).map(move |j| {
            let [x, y] = [i, j].map(|i| i as f32 / steps as f32);
            a + (b - a) * x + (c - a) * y
        })
    })
}

/// Measure how far a new surface is from the original. The distances are exact at all
/// vertices of the original and at places spread over the faces of both.
pub(super) fn measure(original: &Nearest, new: &Nearest) -> Deviation {
    // Distances are not negative, so their bits have the same order.
    let found: Vec<AtomicU32> = (0..new.triangles().len())
        .map(|_| AtomicU32::new(0))
        .collect();
    let note = |triangle: u32, distance: f32| {
        found[triangle as usize].fetch_max(distance.to_bits(), Ordering::Relaxed);
    };
    let steps = if found.len() > MANY { 2 } else { 4 };
    let runs = |surface: &Nearest| (0..surface.triangles().len() as u32).into_par_iter();
    runs(new).chunks(RUN).for_each(|triangles| {
        let mut before = None;
        for triangle in triangles {
            for at in spread(new.corners(triangle), steps) {
                if let Some(near) = original.find_after(at, before) {
                    before = Some(near.triangle);
                    note(triangle, near.point.distance(at));
                }
            }
        }
    });
    let longest = |[a, b, c]: [Vec3; 3]| a.distance(b).max(b.distance(c)).max(c.distance(a));
    let sides: f64 = runs(new)
        .map(|t| f64::from(longest(new.corners(t))))
        .collect::<Vec<_>>()
        .iter()
        .sum();
    let apart = (sides / found.len().max(1) as f64 * 0.3) as f32;
    let test = |at: Vec3, before: &mut Option<u32>| {
        if let Some(near) = new.find_after(at, *before) {
            *before = Some(near.triangle);
            note(near.triangle, near.point.distance(at));
        }
    };
    let mut used = vec![false; original.positions().len()];
    for &v in original.triangles().as_flattened() {
        used[v as usize] = true;
    }
    let vertices = original.positions().par_chunks(RUN);
    vertices.zip(used.par_chunks(RUN)).for_each(|(run, used)| {
        let mut before = None;
        for (at, _) in run.iter().zip(used).filter(|(_, used)| **used) {
            test(*at, &mut before);
        }
    });
    runs(original).chunks(RUN).for_each(|triangles| {
        let mut before = None;
        for triangle in triangles {
            let corners = original.corners(triangle);
            let steps = (longest(corners) / apart).ceil().clamp(1.0, 200.0) as u32;
            if steps > 1 {
                spread(corners, steps).for_each(|at| test(at, &mut before));
            }
        }
    });
    let by_triangle: Vec<f32> = found
        .into_iter()
        .map(|bits| f32::from_bits(bits.into_inner()))
        .collect();
    Deviation {
        largest: by_triangle.iter().copied().fold(0.0, f32::max),
        by_triangle,
    }
}

/// For every triangle the largest value of all that share a corner with it.
pub(super) fn widened(triangles: &[[u32; 3]], values: &[f32], vertices: usize) -> Vec<f32> {
    let mut at = vec![0.0f32; vertices];
    for (corners, value) in triangles.iter().zip(values) {
        for &v in corners.iter().filter(|v| **v != NONE) {
            at[v as usize] = at[v as usize].max(*value);
        }
    }
    let most = |corners: &[u32; 3]| corners.iter().map(|&v| at[v as usize]).fold(0.0, f32::max);
    triangles.iter().map(most).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_directions_count() {
        let square = |low: f32, high: f32, y: f32| {
            let at = |x, z| Vec3::new(x, y, z);
            let positions = vec![at(low, low), at(high, low), at(high, high), at(low, high)];
            Nearest::new(positions, vec![[0, 2, 1], [0, 3, 2]])
        };
        let (large, small) = (square(0.0, 4.0, 0.0), square(1.0, 3.0, 0.5));
        // The small one is near everywhere, but the corners of the large one are not.
        let away = 2.25f32.sqrt();
        for (a, b) in [(&large, &small), (&small, &large)] {
            assert!((measure(a, b).largest - away).abs() < 1e-5);
        }
        assert_eq!(measure(&large, &large).largest, 0.0);
        let wide = widened(large.triangles(), &[1.0, 0.0], 4);
        assert_eq!(wide, [1.0, 1.0]);
    }
}
