//! Nearest points on a set of triangles, by a tree of boxes around them.

use glam::Vec3;
use rayon::prelude::*;

/// Triangles in a box that is not divided further.
const LEAF: usize = 4;
/// Bits for each coordinate of a place on the curve that orders the triangles.
const BITS: u32 = 21;

/// Triangles that can be searched by place. A line is a triangle whose last two
/// corners are the same.
pub(super) struct Nearest {
    positions: Vec<Vec3>,
    triangles: Vec<[u32; 3]>,
    /// Triangles in an order that keeps neighbors together.
    order: Vec<u32>,
    /// Lowest and highest corner of every box. The two halves of box `i` are `2 * i` and
    /// `2 * i + 1`, the whole is box 1, and the second half of the list are the leaves.
    boxes: Vec<[Vec3; 2]>,
    /// Corners of the triangles in that order. A search looks at many triangles that lie
    /// next to each other, so they should do so in memory too.
    corners: Vec<[Vec3; 3]>,
}

/// The nearest point of a triangle.
#[derive(Debug, Clone, Copy)]
pub(super) struct Found {
    pub point: Vec3,
    pub triangle: u32,
    /// How much each corner of the triangle counts at the point.
    pub weights: Vec3,
}

/// Places searched one after the other.
const RUN: usize = 256;

const EMPTY: [Vec3; 2] = [Vec3::MAX, Vec3::MIN];

fn joined(a: [Vec3; 2], b: [Vec3; 2]) -> [Vec3; 2] {
    [a[0].min(b[0]), a[1].max(b[1])]
}

/// Squared distance to a box.
fn away(p: Vec3, [low, high]: [Vec3; 2]) -> f32 {
    (low - p).max(p - high).max(Vec3::ZERO).length_squared()
}

/// Place of a point in a cube of side 1 on a curve that fills it.
fn along_curve(p: Vec3) -> u64 {
    let spread = |x: f32| {
        let mut x = (x * ((1 << BITS) - 1) as f32) as u64;
        for (shift, mask) in [
            (32, 0x1f00000000ffff),
            (16, 0x1f0000ff0000ff),
            (8, 0x100f00f00f00f00f),
            (4, 0x10c30c30c30c30c3),
            (2, 0x1249249249249249),
        ] {
            x = (x | x << shift) & mask;
        }
        x
    };
    spread(p.x) | spread(p.y) << 1 | spread(p.z) << 2
}

impl Nearest {
    pub fn new(positions: Vec<Vec3>, triangles: Vec<[u32; 3]>) -> Self {
        let around = |corners: &[u32; 3]| {
            let [a, b, c] = corners.map(|v| positions[v as usize]);
            [a.min(b).min(c), a.max(b).max(c)]
        };
        let [low, high] = triangles.par_iter().map(around).reduce(|| EMPTY, joined);
        let scale = 1.0 / (high - low).max_element().max(f32::MIN_POSITIVE);
        let mut order: Vec<(u64, u32)> = triangles
            .par_iter()
            .enumerate()
            .map(|(index, corners)| {
                let [from, to] = around(corners);
                let middle = ((from + to) * 0.5 - low) * scale;
                (along_curve(middle), index as u32)
            })
            .collect();
        order.par_sort_unstable();
        let order: Vec<u32> = order.into_iter().map(|(_, index)| index).collect();
        let leaves = order.len().div_ceil(LEAF).next_power_of_two();
        let mut boxes = vec![EMPTY; leaves * 2];
        boxes[leaves..]
            .par_iter_mut()
            .zip(order.par_chunks(LEAF))
            .for_each(|(leaf, own)| {
                let own = own.iter().map(|t| around(&triangles[*t as usize]));
                *leaf = own.fold(EMPTY, joined);
            });
        let mut first = leaves / 2;
        while first > 0 {
            let (above, below) = boxes.split_at_mut(first * 2);
            let whole = above[first..].par_iter_mut().with_min_len(4096);
            whole.zip(below.par_chunks(2)).for_each(|(whole, halves)| {
                *whole = joined(halves[0], halves[1]);
            });
            first /= 2;
        }
        let corners = order.par_iter();
        let corners = corners.map(|t| triangles[*t as usize].map(|v| positions[v as usize]));
        Self {
            corners: corners.collect(),
            positions,
            triangles,
            order,
            boxes,
        }
    }

    /// The triangles in an order in which neighbors follow each other for the most part.
    pub fn in_order(&self) -> &[u32] {
        &self.order
    }

    pub fn positions(&self) -> &[Vec3] {
        &self.positions
    }

    pub fn triangles(&self) -> &[[u32; 3]] {
        &self.triangles
    }

    pub fn corners(&self, triangle: u32) -> [Vec3; 3] {
        self.triangles[triangle as usize].map(|v| self.positions[v as usize])
    }

    /// The nearest point within `reach` on a triangle that `accept` admits.
    pub fn find(&self, at: Vec3, reach: f32, accept: impl Fn(u32) -> bool) -> Option<Found> {
        if !at.is_finite() || self.order.is_empty() {
            return None;
        }
        let leaves = self.boxes.len() / 2;
        let mut least = reach * reach;
        let mut best = None;
        // Boxes still to visit. Two for each level of the tree are enough.
        let mut waiting = [(0.0f32, 0u32); 72];
        waiting[0] = (away(at, self.boxes[1]), 1);
        let mut count = 1;
        while count > 0 {
            count -= 1;
            let (distance, index) = waiting[count];
            if distance > least {
                continue;
            }
            let index = index as usize;
            if index >= leaves {
                let from = (index - leaves) * LEAF;
                let to = (from + LEAF).min(self.order.len());
                for index in from..to {
                    let (point, weights) = nearest_point(at, self.corners[index]);
                    let distance = point.distance_squared(at);
                    let nearer = distance < least || best.is_none() && distance <= least;
                    let triangle = self.order[index];
                    if nearer && accept(triangle) {
                        least = distance;
                        best = Some(Found {
                            point,
                            triangle,
                            weights,
                        });
                    }
                }
                continue;
            }
            let halves = [index * 2, index * 2 + 1].map(|i| (away(at, self.boxes[i]), i as u32));
            let [near, far] = match halves[0].0 <= halves[1].0 {
                true => halves,
                false => [halves[1], halves[0]],
            };
            waiting[count] = far;
            waiting[count + 1] = near;
            count += 2;
        }
        best
    }

    /// The nearest points of the surface for many places. Places that follow each other
    /// should be near each other, which makes finding them much faster.
    pub fn find_all<T: Send>(
        &self,
        places: &[Vec3],
        then: impl Fn(usize, Option<Found>) -> T + Sync,
    ) -> Vec<T> {
        let run = |(run, places): (usize, &[Vec3])| {
            let mut before = None;
            let mut results = Vec::with_capacity(places.len());
            for (index, at) in places.iter().enumerate() {
                let found = self.find_after(*at, before);
                before = found.map(|found| found.triangle);
                results.push(then(run * RUN + index, found));
            }
            results
        };
        // Runs of one length, so that nothing depends on how many threads there are.
        let runs = places.par_chunks(RUN).enumerate();
        runs.flat_map_iter(run).collect()
    }

    /// The nearest point of the whole surface. It is no further away than the triangle that
    /// was found `before`, so most others need no test.
    pub fn find_after(&self, at: Vec3, before: Option<u32>) -> Option<Found> {
        let all = f32::MAX.sqrt();
        let near = before.and_then(|triangle| {
            let (point, _) = nearest_point(at, self.corners(triangle));
            let reach = point.distance(at) * 1.0001 + f32::MIN_POSITIVE.sqrt();
            self.find(at, reach.min(all), |_| true)
        });
        near.or_else(|| self.find(at, all, |_| true))
    }

    /// Whether a triangle faces the same way as a direction.
    pub fn faces(&self, triangle: u32, normal: Vec3) -> bool {
        let [a, b, c] = self.corners(triangle);
        (b - a).cross(c - a).dot(normal) > 0.0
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
        let nearest = Nearest::new(positions, triangles.clone());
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
            assert!((nearest.find(at, 0.1, |_| true)).is_none() || direct <= 0.1001);
        }
    }
}
