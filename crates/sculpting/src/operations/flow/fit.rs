//! Moving vertices of a finished surface so that its faces come closer to the original.
//!
//! With all vertices on a bent surface its faces lie on one side of it. Vertices a little
//! off it halve the largest distance.

use super::Made;
use super::original::Original;
use crate::chunking::SurfaceMesh;
use crate::operations::deviation::{Deviation, spread};
use crate::operations::nearest::Nearest;
use glam::Vec3;
use rayon::prelude::*;
use std::collections::HashMap;

/// Up to how many times the wanted distance this helps.
pub(super) const REACH: f32 = 3.0;
const ROUNDS: usize = 12;
/// Places tested along each side of a triangle.
const STEPS: u32 = 4;

/// The surface with vertices moved around the faces that are too far off. `None` if there
/// is nothing to move or if a face would turn.
pub(super) fn closer(
    original: &Original,
    made: &Made,
    new: &Nearest,
    found: &Deviation,
    wanted: f32,
) -> Option<Made> {
    let triangles = new.triangles();
    let free = free(&made.surface);
    let mut moves: Vec<Option<Vec3>> = vec![None; free.len()];
    for (corners, away) in triangles.iter().zip(&found.by_triangle) {
        for &v in corners.iter().filter(|_| *away > 0.8 * wanted) {
            if free[v as usize] {
                moves[v as usize] = Some(Vec3::ZERO);
            }
        }
    }
    let moves_any = |corners: &&[u32; 3]| corners.iter().any(|&v| moves[v as usize].is_some());
    let near: Vec<[u32; 3]> = triangles.iter().filter(moves_any).copied().collect();
    if near.is_empty() {
        return None;
    }
    let mut positions = new.positions().to_vec();
    for _ in 0..ROUNDS {
        // Where a triangle is furthest off counts most for its corners.
        let pulls: Vec<[(Vec3, f32); 3]> = near
            .par_iter()
            .map(|corners| pull(original, corners.map(|v| positions[v as usize]), wanted))
            .collect();
        let mut sums: HashMap<u32, (Vec3, f32)> = HashMap::new();
        for (corners, pulls) in near.iter().zip(pulls) {
            for (&v, (way, weight)) in corners.iter().zip(pulls) {
                if moves[v as usize].is_some() {
                    let sum = sums.entry(v).or_default();
                    *sum = (sum.0 + way, sum.1 + weight);
                }
            }
        }
        for (v, (way, weight)) in sums {
            if weight > 0.0 {
                positions[v as usize] += way / weight * 0.7;
            }
        }
    }
    let normal = |at: &[Vec3], corners: &[u32; 3]| {
        let [a, b, c] = corners.map(|v| at[v as usize]);
        (b - a).cross(c - a).normalize_or_zero()
    };
    let kept = |corners| normal(&positions, corners).dot(normal(new.positions(), corners)) > 0.5;
    if !near.iter().all(kept) {
        return None;
    }
    let mut surface = made.surface.clone();
    for (v, at) in surface.positions.iter_mut().enumerate() {
        if moves[v].is_some() {
            *at = positions[v] / made.unit;
        }
    }
    Some(Made::of(surface, made.unit))
}

/// Vertices that are not on a line or border.
fn free(surface: &SurfaceMesh) -> Vec<bool> {
    let mut free: Vec<bool> = match surface.hard.is_empty() {
        true => vec![true; surface.positions.len()],
        false => surface.hard.iter().map(|hard| !hard).collect(),
    };
    let mut sides: Vec<(u32, u32)> = surface
        .triangles
        .iter()
        .flat_map(|&[a, b, c]| [(a, b), (b, c), (c, a)])
        .map(|(a, b)| (a.min(b), a.max(b)))
        .collect();
    sides.par_sort_unstable();
    for side in sides.chunk_by(|a, b| a == b).filter(|side| side.len() == 1) {
        (free[side[0].0 as usize], free[side[0].1 as usize]) = (false, false);
    }
    free
}

/// The ways from a triangle to the original, summed for each corner, and their weights.
fn pull(original: &Original, at: [Vec3; 3], wanted: f32) -> [(Vec3, f32); 3] {
    let mut sums = [(Vec3::ZERO, 0.0f32); 3];
    let mut before = None;
    let shares = spread([Vec3::X, Vec3::Y, Vec3::Z], STEPS);
    for (place, shares) in spread(at, STEPS).zip(shares) {
        let Some(near) = original.nearest.find_after(place, before) else {
            continue;
        };
        before = Some(near.triangle);
        let way = near.point - place;
        let strength = (way.length() / wanted).powi(4);
        for (sum, share) in sums.iter_mut().zip(shares.to_array()) {
            sum.0 += way * (strength * share);
            sum.1 += strength * share;
        }
    }
    sums
}
