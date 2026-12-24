//! Nearest points on a set of triangles, by a grid of cells that hold them.

use glam::Vec3;
use rayon::prelude::*;

/// Bits for each coordinate of a cell.
const BITS: u32 = 21;

/// Triangles that can be searched by place. A line is a triangle whose last two
/// corners are the same.
pub(super) struct Nearest {
    positions: Vec<Vec3>,
    triangles: Vec<[u32; 3]>,
    low: Vec3,
    scale: f32,
    /// Cells with triangles in ascending order, and where theirs start.
    cells: Vec<(u64, u32)>,
    entries: Vec<u32>,
}

/// The nearest point of a triangle.
#[derive(Debug, Clone, Copy)]
pub(super) struct Found {
    pub point: Vec3,
    pub triangle: u32,
    /// How much each corner of the triangle counts at the point.
    pub weights: Vec3,
}

fn key(cell: [i64; 3]) -> u64 {
    cell.into_iter()
        .fold(0, |key, i| key << BITS | (i as u64 & ((1 << BITS) - 1)))
}

impl Nearest {
    /// `cell` should be about as long as the longest edges.
    pub fn new(positions: Vec<Vec3>, triangles: Vec<[u32; 3]>, cell: f32) -> Self {
        let low = positions
            .par_iter()
            .copied()
            .reduce(|| Vec3::MAX, Vec3::min);
        let scale = 1.0 / cell;
        let place = |v: u32| (positions[v as usize] - low) * scale;
        let mut entries: Vec<(u64, u32)> = triangles
            .par_iter()
            .enumerate()
            .flat_map_iter(|(index, corners)| {
                let [a, b, c] = corners.map(place);
                let from = a.min(b).min(c).floor().as_i64vec3().to_array();
                let to = a.max(b).max(c).floor().as_i64vec3().to_array();
                let along = move |axis: usize| from[axis]..to[axis] + 1;
                along(0).flat_map(move |x| {
                    along(1)
                        .flat_map(move |y| along(2).map(move |z| (key([x, y, z]), index as u32)))
                })
            })
            .collect();
        entries.par_sort_unstable();
        let mut cells: Vec<(u64, u32)> = Vec::new();
        for (at, (key, _)) in entries.iter().enumerate() {
            if cells.last().is_none_or(|(last, _)| last != key) {
                cells.push((*key, at as u32));
            }
        }
        Self {
            entries: entries.into_iter().map(|(_, index)| index).collect(),
            positions,
            triangles,
            low,
            scale,
            cells,
        }
    }

    pub fn corners(&self, triangle: u32) -> [Vec3; 3] {
        self.triangles[triangle as usize].map(|v| self.positions[v as usize])
    }

    /// The vertices of a triangle, as given to [`Self::new`].
    pub fn triangle(&self, triangle: u32) -> [u32; 3] {
        self.triangles[triangle as usize]
    }

    fn cell(&self, key: u64) -> &[u32] {
        let Ok(at) = self.cells.binary_search_by_key(&key, |(key, _)| *key) else {
            return &[];
        };
        let end = self.cells.get(at + 1).map(|(_, start)| *start as usize);
        &self.entries[self.cells[at].1 as usize..end.unwrap_or(self.entries.len())]
    }

    /// The nearest point within `reach` on a triangle that `accept` admits.
    pub fn find(&self, at: Vec3, reach: f32, accept: impl Fn(u32) -> bool) -> Option<Found> {
        let mut radius = (0.5 / self.scale).min(reach);
        loop {
            let from = ((at - radius - self.low) * self.scale).floor();
            let to = ((at + radius - self.low) * self.scale).floor();
            let (from, to) = (
                from.max(Vec3::ZERO).as_i64vec3(),
                to.max(Vec3::NEG_ONE).as_i64vec3(),
            );
            let mut best: Option<(f32, Found)> = None;
            for x in from.x..=to.x {
                for y in from.y..=to.y {
                    for z in from.z..=to.z {
                        for &triangle in self.cell(key([x, y, z])) {
                            let (point, weights) = nearest_point(at, self.corners(triangle));
                            let distance = point.distance_squared(at);
                            if best.is_none_or(|(nearest, _)| distance < nearest)
                                && accept(triangle)
                            {
                                let found = Found {
                                    point,
                                    triangle,
                                    weights,
                                };
                                best = Some((distance, found));
                            }
                        }
                    }
                }
            }
            if let Some((distance, found)) = best
                && distance <= radius * radius
            {
                return Some(found);
            }
            if radius >= reach {
                return None;
            }
            radius = (radius * 2.0).min(reach);
        }
    }

    /// The nearest point on a side that faces the same way as `normal`, or on any
    /// side if none does.
    pub fn facing(&self, at: Vec3, normal: Vec3, reach: f32) -> Option<Found> {
        let same = |triangle: u32| {
            let [a, b, c] = self.corners(triangle);
            (b - a).cross(c - a).dot(normal) > 0.0
        };
        self.find(at, reach, same)
            .or_else(|| self.find(at, reach, |_| true))
    }
}

/// The nearest point of a triangle and the weights of its corners there.
fn nearest_point(p: Vec3, [a, b, c]: [Vec3; 3]) -> (Vec3, Vec3) {
    let (ab, ac) = (b - a, c - a);
    let ap = p - a;
    let (d1, d2) = (ab.dot(ap), ac.dot(ap));
    if d1 <= 0.0 && d2 <= 0.0 {
        return (a, Vec3::X);
    }
    let bp = p - b;
    let (d3, d4) = (ab.dot(bp), ac.dot(bp));
    if d3 >= 0.0 && d4 <= d3 {
        return (b, Vec3::Y);
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        let v = d1 / (d1 - d3);
        return (a + ab * v, Vec3::new(1.0 - v, v, 0.0));
    }
    let cp = p - c;
    let (d5, d6) = (ab.dot(cp), ac.dot(cp));
    if d6 >= 0.0 && d5 <= d6 {
        return (c, Vec3::Z);
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        let w = d2 / (d2 - d6);
        return (a + ac * w, Vec3::new(1.0 - w, 0.0, w));
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && d4 - d3 >= 0.0 && d5 - d6 >= 0.0 {
        let w = (d4 - d3) / ((d4 - d3) + (d5 - d6));
        return (b + (c - b) * w, Vec3::new(0.0, 1.0 - w, w));
    }
    let sum = 1.0 / (va + vb + vc);
    let (v, w) = (vb * sum, vc * sum);
    let point = a + ab * v + ac * w;
    match point.is_finite() {
        true => (point, Vec3::new(1.0 - v - w, v, w)),
        // Without an area, rounding decides between the cases above.
        false => (a, Vec3::X),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_same_point_as_a_test_of_every_triangle() {
        // A bent sheet and a line above it.
        let mut positions = Vec::new();
        let mut triangles = Vec::new();
        for y in 0..20u32 {
            for x in 0..20u32 {
                let (u, v) = (x as f32 * 0.3, y as f32 * 0.3);
                positions.push(Vec3::new(u, v, (u + v).sin()));
                if x < 19 && y < 19 {
                    let a = y * 20 + x;
                    triangles.extend([[a, a + 1, a + 20], [a + 1, a + 21, a + 20]]);
                }
            }
        }
        triangles.push([0, 399, 399]);
        let nearest = Nearest::new(positions, triangles.clone(), 0.5);
        for i in 0..200 {
            let t = i as f32;
            let at = Vec3::new(
                t.sin() * 4.0 + 3.0,
                t.cos() * 4.0 + 3.0,
                (t * 0.7).sin() * 3.0,
            );
            let found = nearest.find(at, 20.0, |_| true).unwrap();
            let direct = (0..triangles.len() as u32)
                .map(|i| nearest_point(at, nearest.corners(i)).0.distance(at))
                .fold(f32::MAX, f32::min);
            assert!((found.point.distance(at) - direct).abs() < 1e-4);
            let [a, b, c] = nearest.corners(found.triangle);
            let w = found.weights;
            assert!((a * w.x + b * w.y + c * w.z).distance(found.point) < 1e-4);
            assert!((nearest.find(at, 0.1, |_| true)).is_none() || direct <= 0.1);
        }
    }
}
