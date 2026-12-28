//! Triangles that cover a polygon, which may be concave or slightly bent.

use super::area_normal;
use glam::{DVec2, Vec3};
use std::collections::TryReserveError;

/// Append the triangles of a polygon as indices into `points`. There are always two
/// fewer than corners, whatever the shape, so faces keep their place in the list.
pub fn triangulate(points: &[Vec3], out: &mut Vec<[u32; 3]>) {
    try_triangulate(points, out).expect("cannot allocate polygon triangulation");
}

/// Append an editable face, preserving all previous output on allocation
/// failure. Callers reading a project should use this fallible entry point.
pub fn try_triangulate(points: &[Vec3], out: &mut Vec<[u32; 3]>) -> Result<(), TryReserveError> {
    out.try_reserve(points.len().saturating_sub(2))?;
    match points.len() {
        0..3 => {}
        3 => out.push([0, 1, 2]),
        4 => out.extend(quad(points)),
        _ => {
            let mut flat = Vec::new();
            flat.try_reserve_exact(points.len())?;
            flat.extend(projected(points));
            clip_ears(&flat, Outline::Editable, |triangle| {
                out.push(triangle.map(|i| i as u32));
            })?;
        }
    }
    Ok(())
}

/// Upper bound on temporary storage, excluding the input positions and the
/// caller's output. The spatial tree has at most four nodes per full leaf.
pub fn scratch_bytes(corners: usize) -> u64 {
    if corners <= 4 {
        return 0;
    }
    let mut work = crate::memory::Workspace::default();
    work.keep::<DVec2>(corners);
    work.keep::<Corner>(corners);
    work.keep::<usize>(corners);
    work.keep::<u64>(corners.div_ceil(64));
    if corners > LEAF_SIZE {
        work.keep::<Bounds>(corners.div_ceil(LEAF_SIZE) * 4);
    }
    work.bytes()
}

fn quad(p: &[Vec3]) -> [[u32; 3]; 2] {
    let normal = area_normal(p.iter().copied());
    let faces = |a: usize, b: usize, c: usize| (p[b] - p[a]).cross(p[c] - p[a]).dot(normal);
    let straight = [[0, 1, 2], [0, 2, 3]];
    let crossed = [[1, 2, 3], [1, 3, 0]];
    // How well the worse triangle of a split faces the way of the whole.
    let least = |split: &[[u32; 3]; 2]| {
        let [a, b] = split.map(|t| faces(t[0] as usize, t[1] as usize, t[2] as usize));
        a.min(b)
    };
    let (a, b) = (least(&straight), least(&crossed));
    if (a <= 0.0) != (b <= 0.0) {
        return if a > b { straight } else { crossed };
    }
    let diagonal = (p[0] - p[2]).length_squared();
    let other = (p[1] - p[3]).length_squared();
    // Equal diagonals must not depend on rounding.
    if other < diagonal * (1.0 - 1.0e-4) {
        crossed
    } else {
        straight
    }
}

/// Coordinates of a polygon in its own plane, counter-clockwise.
pub(crate) fn flatten(points: &[Vec3]) -> Vec<DVec2> {
    projected(points).collect()
}

fn projected(points: &[Vec3]) -> impl Iterator<Item = DVec2> {
    let normal = area_normal(points.iter().copied());
    let axis = normal.try_normalize().unwrap_or(Vec3::Z);
    let (x, y) = axis.any_orthonormal_pair();
    let (x, y) = if x.cross(y).dot(axis) < 0.0 {
        (y, x)
    } else {
        (x, y)
    };
    let (x, y) = (x.as_dvec3(), y.as_dvec3());
    points.iter().map(move |p| {
        let p = (*p - points[0]).as_dvec3();
        DVec2::new(p.dot(x), p.dot(y))
    })
}

/// Triangulate a file outline. A slit may visit the same point twice to
/// connect a hole to the exterior. Both visits retain their own corner data.
/// The callback receives zero-based indices in the original winding.
pub fn triangulate_outline(
    points: &[Vec3],
    mut visit: impl FnMut([usize; 3]),
) -> Result<(), TryReserveError> {
    match points.len() {
        0..3 => {}
        3 => visit([0, 1, 2]),
        4 => {
            for triangle in quad(points) {
                visit(triangle.map(|i| i as usize));
            }
        }
        _ => {
            // Dropping the dominant axis keeps straight edges collinear,
            // including long runs of corners with different texture data.
            let origin = points[0].as_dvec3();
            let normal = points.windows(2).fold(glam::DVec3::ZERO, |sum, edge| {
                sum + (edge[0].as_dvec3() - origin).cross(edge[1].as_dvec3() - origin)
            });
            if normal == glam::DVec3::ZERO {
                // Collapsed faces have no preferred plane.
                for i in 1..points.len() - 1 {
                    visit([0, i, i + 1]);
                }
                return Ok(());
            }
            let axis = normal.abs().max_position();
            let (x, y) = ((axis + 1) % 3, (axis + 2) % 3);
            let (x, y) = if normal[axis] < 0. { (y, x) } else { (x, y) };
            let mut flat = Vec::new();
            flat.try_reserve_exact(points.len())?;
            flat.extend(points.iter().map(|p| DVec2::new(p[x] as f64, p[y] as f64)));
            clip_ears(&flat, Outline::WithSlits, visit)?;
        }
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq)]
enum Outline {
    /// Editable polygons have an established triangle order in project files.
    Editable,
    WithSlits,
}

struct Corner {
    prev: usize,
    next: usize,
    blocks: bool,
}

fn turn(a: DVec2, b: DVec2, c: DVec2) -> f64 {
    (b - a).perp_dot(c - a)
}

/// Bounding boxes of potential blockers in a balanced tree. Smaller
/// groups are cheaper to check directly. A removed vertex cannot block a
/// diagonal, so the boxes never have to grow or move.
const LEAF_SIZE: usize = 16;

#[derive(Clone, Copy, Default)]
struct Bounds {
    min: DVec2,
    max: DVec2,
}

impl Bounds {
    fn index(ids: &mut [usize], points: &[DVec2]) -> Result<Vec<Self>, TryReserveError> {
        if ids.len() <= LEAF_SIZE {
            return Ok(Vec::new());
        }
        let count = ids.len().div_ceil(LEAF_SIZE).next_power_of_two() * 2 - 1;
        let mut boxes = Vec::new();
        boxes.try_reserve_exact(count)?;
        boxes.resize(count, Self::default());
        Self::fill(&mut boxes, 0, ids, points);
        Ok(boxes)
    }

    fn fill(boxes: &mut [Self], node: usize, ids: &mut [usize], points: &[DVec2]) {
        let mut bounds = Self {
            min: points[ids[0]],
            max: points[ids[0]],
        };
        for &i in ids.iter().skip(1) {
            bounds.min = bounds.min.min(points[i]);
            bounds.max = bounds.max.max(points[i]);
        }
        boxes[node] = bounds;
        if ids.len() > LEAF_SIZE {
            let axis = (bounds.max - bounds.min).max_position();
            let middle = ids.len() / 2;
            ids.select_nth_unstable_by(middle, |a, b| {
                points[*a][axis].total_cmp(&points[*b][axis])
            });
            let (left, right) = ids.split_at_mut(middle);
            Self::fill(boxes, 2 * node + 1, left, points);
            Self::fill(boxes, 2 * node + 2, right, points);
        }
    }

    /// If even the farthest corner on the left of this edge is outside,
    /// the whole box lies outside the triangle.
    fn outside(&self, a: DVec2, b: DVec2) -> bool {
        let x = if b.y <= a.y { self.max.x } else { self.min.x };
        let y = if b.x >= a.x { self.max.y } else { self.min.y };
        turn(a, b, DVec2::new(x, y)) < 0.
    }
}

struct Ear {
    ids: [usize; 3],
    vertices: [DVec2; 3],
    min: DVec2,
    max: DVec2,
}

impl Ear {
    fn new(ids: [usize; 3], points: &[DVec2]) -> Self {
        let [a, b, c] = ids.map(|i| points[i]);
        Self {
            ids,
            vertices: [a, b, c],
            min: a.min(b).min(c),
            max: a.max(b).max(c),
        }
    }

    fn obstructed(&self, ring: &Ring, ids: &[usize], boxes: &[Bounds], node: usize) -> bool {
        let [a, b, c] = self.vertices;
        if let Some(bounds) = boxes.get(node)
            && (bounds.max.cmplt(self.min).any()
                || bounds.min.cmpgt(self.max).any()
                || bounds.outside(a, b)
                || bounds.outside(b, c)
                || bounds.outside(c, a))
        {
            return false;
        }
        let blocks = |&i: &usize| {
            if !ring.corners[i].blocks || self.ids.contains(&i) {
                return false;
            }
            let p = ring.points[i];
            p.cmpge(self.min).all()
                && p.cmple(self.max).all()
                && (ring.outline != Outline::WithSlits || !self.vertices.contains(&p))
                && turn(a, b, p) >= 0.
                && turn(b, c, p) >= 0.
                && turn(c, a, p) >= 0.
        };
        if ids.len() <= LEAF_SIZE {
            return ids.iter().any(blocks);
        }
        let (left, right) = ids.split_at(ids.len() / 2);
        self.obstructed(ring, left, boxes, 2 * node + 1)
            || self.obstructed(ring, right, boxes, 2 * node + 2)
    }
}

/// A long boundary may contain thousands of flat or concave corners between
/// two possible cuts. Only the two neighbors of a cut can change their turn.
struct Convex(Vec<u64>);

impl Convex {
    fn for_ring(ring: &Ring) -> Result<Self, TryReserveError> {
        let words = ring.points.len().div_ceil(64);
        let mut bits = Vec::new();
        bits.try_reserve_exact(words)?;
        bits.resize(words, 0);
        let mut corners = Self(bits);
        for i in 0..ring.points.len() {
            corners.set(i, ring.area(i) > 0.);
        }
        Ok(corners)
    }

    fn set(&mut self, i: usize, active: bool) {
        let bit = 1 << (i % 64);
        if active {
            self.0[i / 64] |= bit;
        } else {
            self.0[i / 64] &= !bit;
        }
    }

    fn from(&self, start: usize) -> impl Iterator<Item = usize> {
        let first = start / 64;
        (first..self.0.len())
            .chain(0..=first)
            .enumerate()
            .flat_map(move |(step, word)| {
                let mut bits = self.0[word];
                let mask = u64::MAX << (start % 64);
                if step == 0 {
                    bits &= mask;
                } else if word == first {
                    bits &= !mask;
                }
                std::iter::from_fn(move || {
                    if bits == 0 {
                        return None;
                    }
                    let i = word * 64 + bits.trailing_zeros() as usize;
                    bits &= bits - 1;
                    Some(i)
                })
            })
    }
}

struct Ring<'a> {
    points: &'a [DVec2],
    corners: Vec<Corner>,
    outline: Outline,
}

impl Ring<'_> {
    fn around(&self, i: usize) -> [usize; 3] {
        [self.corners[i].prev, i, self.corners[i].next]
    }

    fn area(&self, i: usize) -> f64 {
        let [a, b, c] = self.around(i).map(|index| self.points[index]);
        turn(a, b, c)
    }

    fn cut(&mut self, [a, i, c]: [usize; 3]) {
        self.corners[a].next = c;
        self.corners[c].prev = a;
        self.corners[i].blocks = false;
        if self.outline == Outline::Editable {
            for neighbor in [a, c] {
                if self.area(neighbor) > 0. {
                    self.corners[neighbor].blocks = false;
                }
            }
        }
    }
}

fn clip_ears(
    points: &[DVec2],
    outline: Outline,
    mut visit: impl FnMut([usize; 3]),
) -> Result<(), TryReserveError> {
    let n = points.len();
    let mut corners = Vec::new();
    corners.try_reserve_exact(n)?;
    corners.extend((0..n).map(|i| Corner {
        prev: if i == 0 { n - 1 } else { i - 1 },
        next: (i + 1) % n,
        blocks: true,
    }));
    let mut ring = Ring {
        points,
        corners,
        outline,
    };
    let mut ids = Vec::new();
    ids.try_reserve_exact(n)?;
    for i in 0..n {
        // Only reflex corners can obstruct an ear of a simple polygon.
        if outline == Outline::WithSlits || ring.area(i) <= 0. {
            ids.push(i);
        } else {
            ring.corners[i].blocks = false;
        }
    }
    let boxes = Bounds::index(&mut ids, points)?;

    let mut convex = Convex::for_ring(&ring)?;
    let mut first = 0;
    let mut at = usize::from(outline == Outline::Editable);
    for remaining in (4..=n).rev() {
        let ear = convex
            .from(at)
            .find(|&i| !Ear::new(ring.around(i), points).obstructed(&ring, &ids, &boxes, 0));
        let tip = ear.unwrap_or_else(|| {
            // A self-crossing polygon may have no clear ear. Keep the old
            // tie-break on signed area and original order for project files.
            let mut tip = first;
            let mut other = first;
            for _ in 1..remaining {
                other = ring.corners[other].next;
                if !ring.area(other).total_cmp(&ring.area(tip)).is_lt() {
                    tip = other;
                }
            }
            tip
        });
        let triangle = ring.around(tip);
        visit(triangle);
        ring.cut(triangle);
        convex.set(tip, false);
        for i in [triangle[0], triangle[2]] {
            convex.set(i, ring.area(i) > 0.);
        }
        if first == tip {
            first = triangle[2];
        }
        // Move around the outline to avoid long fans of thin triangles.
        at = ring.corners[triangle[2]].next;
    }
    visit(ring.around(ring.corners[first].next));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area(points: &[Vec3], triangles: &[[u32; 3]]) -> (f32, f32) {
        let normal = area_normal(points.iter().copied());
        let axis = normal.normalize();
        let mut least = f32::INFINITY;
        let sum = triangles
            .iter()
            .map(|t| {
                let [a, b, c] = t.map(|i| points[i as usize]);
                let area = (b - a).cross(c - a).dot(axis);
                least = least.min(area);
                area
            })
            .sum::<f32>();
        ((sum - normal.length()).abs(), least)
    }

    #[test]
    fn concave_polygons_are_covered_once() {
        // A comb, a star and an L.
        let comb: Vec<Vec3> = [
            (0., 0.),
            (7., 0.),
            (7., 3.),
            (6., 3.),
            (6., 1.),
            (5., 1.),
            (5., 3.),
            (4., 3.),
            (4., 1.),
            (3., 1.),
            (3., 3.),
            (2., 3.),
            (2., 1.),
            (1., 1.),
            (1., 3.),
            (0., 3.),
        ]
        .iter()
        .map(|&(x, y)| Vec3::new(x, y, 2.0))
        .collect();
        let star: Vec<Vec3> = (0..14)
            .map(|i| {
                let a = i as f32 / 14.0 * std::f32::consts::TAU;
                let r = if i % 2 == 0 { 1.0 } else { 0.3 };
                Vec3::new(5.0, a.cos() * r, a.sin() * r)
            })
            .collect();
        let dart = vec![
            Vec3::ZERO,
            Vec3::new(2., 1., 0.),
            Vec3::new(4., 0., 0.),
            Vec3::new(2., 4., 0.),
        ];
        for points in [comb, star, dart] {
            let mut triangles = Vec::new();
            triangulate(&points, &mut triangles);
            assert_eq!(triangles.len(), points.len() - 2);
            let (error, least) = area(&points, &triangles);
            assert!(error < 1e-4, "{error}");
            assert!(least > 0.0, "{least}");
        }
    }

    #[test]
    fn repeated_points_keep_the_triangle_order_in_saved_projects() {
        // Signed zero distinguishes the last two flat candidates.
        let points = [
            (-0., -1.),
            (-1., -8.),
            (0., -1.),
            (2., -1.),
            (1., -1.),
            (7., -1.),
        ]
        .map(|(x, y)| Vec3::new(x, y, 0.));
        let mut triangles = Vec::new();
        try_triangulate(&points, &mut triangles).unwrap();
        assert_eq!(triangles, [[5, 0, 1], [2, 3, 4], [2, 4, 5], [1, 2, 5]]);
    }

    #[test]
    fn a_crossing_or_flat_outline_still_gives_all_triangles() {
        let bow: Vec<Vec3> = [(0., 0.), (1., 1.), (1., 0.), (0., 1.), (-1., 0.5)]
            .iter()
            .map(|&(x, y)| Vec3::new(x, y, 0.0))
            .collect();
        for points in [bow, vec![Vec3::ONE; 6]] {
            let mut triangles = Vec::new();
            triangulate(&points, &mut triangles);
            assert_eq!(triangles.len(), points.len() - 2);
        }
    }
}
