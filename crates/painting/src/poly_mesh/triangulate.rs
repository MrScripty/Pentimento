//! Triangles that cover a polygon, which may be concave or slightly bent.

use super::area_normal;
use glam::{DVec2, Vec3};

/// Append the triangles of a polygon as indices into `points`. There are always two
/// fewer than corners, whatever the shape, so faces keep their place in the list.
pub fn triangulate(points: &[Vec3], out: &mut Vec<[u32; 3]>) {
    match points.len() {
        0..3 => {}
        3 => out.push([0, 1, 2]),
        4 => out.extend(quad(points)),
        _ => clip_ears(points, out),
    }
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
    let normal = area_normal(points.iter().copied());
    let axis = normal.try_normalize().unwrap_or(Vec3::Z);
    let (x, y) = axis.any_orthonormal_pair();
    let (x, y) = if x.cross(y).dot(axis) < 0.0 {
        (y, x)
    } else {
        (x, y)
    };
    let (x, y) = (x.as_dvec3(), y.as_dvec3());
    points
        .iter()
        .map(|p| {
            let p = (*p - points[0]).as_dvec3();
            DVec2::new(p.dot(x), p.dot(y))
        })
        .collect()
}

fn clip_ears(points: &[Vec3], out: &mut Vec<[u32; 3]>) {
    let flat = flatten(points);
    let turn = |a: u32, b: u32, c: u32| {
        let (a, b, c) = (flat[a as usize], flat[b as usize], flat[c as usize]);
        (b - a).perp_dot(c - a)
    };
    let mut open: Vec<u32> = (0..points.len() as u32).collect();
    let mut reflex: Vec<u32> = (0..open.len())
        .filter(|&i| {
            let n = open.len();
            turn(open[(i + n - 1) % n], open[i], open[(i + 1) % n]) <= 0.0
        })
        .map(|i| i as u32)
        .collect();
    let mut at = 1;
    while open.len() > 3 {
        let n = open.len();
        let around = |i: usize| (open[(i + n - 1) % n], open[i % n], open[(i + 1) % n]);
        let is_ear = |i: usize| {
            let (a, b, c) = around(i);
            turn(a, b, c) > 0.0
                && !reflex.iter().any(|&r| {
                    r != a
                        && r != b
                        && r != c
                        && turn(a, b, r) >= 0.0
                        && turn(b, c, r) >= 0.0
                        && turn(c, a, r) >= 0.0
                })
        };
        // Going round, rather than staying at a corner, avoids fans of slivers.
        let ear = (0..n).map(|k| (at + k) % n).find(|&i| is_ear(i));
        // A polygon that crosses itself has no proper triangles; take the best.
        let ear = ear.unwrap_or_else(|| {
            let size = |i: usize| {
                let (a, b, c) = around(i);
                turn(a, b, c)
            };
            (0..n)
                .max_by(|&a, &b| size(a).total_cmp(&size(b)))
                .expect("polygon has corners")
        });
        let (a, b, c) = around(ear);
        out.push([a, b, c]);
        open.remove(ear);
        reflex.retain(|&r| r != b);
        let n = open.len();
        for i in [(ear + n - 1) % n, ear % n] {
            let vertex = open[i];
            if reflex.contains(&vertex)
                && turn(open[(i + n - 1) % n], vertex, open[(i + 1) % n]) > 0.0
            {
                reflex.retain(|&r| r != vertex);
            }
        }
        at = (ear + 1) % n;
    }
    out.push([open[0], open[1], open[2]]);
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
