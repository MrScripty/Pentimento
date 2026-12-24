//! Cuts polygons into triangles.

use bevy::prelude::*;

/// Corners up to which a polygon is cut along its outline. Searching for the next
/// corner to cut would take too long for larger ones.
const MOST_CORNERS: usize = 4096;

/// Cut a polygon into triangles of corner numbers. It may be concave and slightly
/// bent.
pub(super) fn triangulate(at: &[Vec3], mut add: impl FnMut([usize; 3])) {
    let count = at.len();
    if count < 3 {
        return;
    }
    if count == 3 {
        return add([0, 1, 2]);
    }
    // Newell's sum is the normal of any flat outline, convex or not.
    let origin = at[0];
    let normal: Vec3 = (0..count)
        .map(|i| (at[i] - origin).cross(at[(i + 1) % count] - origin))
        .sum();
    let normal = normal.normalize_or_zero();
    if normal == Vec3::ZERO || count > MOST_CORNERS {
        return (1..count - 1).for_each(|i| add([0, i, i + 1]));
    }
    let (x, y) = normal.any_orthonormal_pair();
    let flat: Vec<Vec2> = at
        .iter()
        .map(|p| Vec2::new((*p - origin).dot(x), (*p - origin).dot(y)))
        .collect();
    let turn = |a: usize, b: usize, c: usize| (flat[b] - flat[a]).perp_dot(flat[c] - flat[a]);
    if count == 4 {
        // Of the two ways to cut a quad, the shorter one follows the surface better.
        let cuts = [[[0, 1, 2], [0, 2, 3]], [[1, 2, 3], [1, 3, 0]]];
        let sound = |cut: &[[usize; 3]; 2]| cut.iter().all(|[a, b, c]| turn(*a, *b, *c) > 0.0);
        let length = |cut: &[[usize; 3]; 2]| at[cut[1][0]].distance_squared(at[cut[1][1]]);
        let cut = match (sound(&cuts[0]), sound(&cuts[1])) {
            (true, true) if length(&cuts[1]) < length(&cuts[0]) => cuts[1],
            (false, true) => cuts[1],
            _ => cuts[0],
        };
        return cut.into_iter().for_each(add);
    }
    let mut ring: Vec<usize> = (0..count).collect();
    let mut from = 0;
    while ring.len() > 3 {
        let size = ring.len();
        let corners = |i: usize| [ring[(i + size - 1) % size], ring[i], ring[(i + 1) % size]];
        let ear = |i: &usize| {
            let [a, b, c] = corners(*i);
            turn(a, b, c) > 0.0
                && ring.iter().all(|&p| {
                    p == a
                        || p == b
                        || p == c
                        // Outlines with a slit pass the same point twice.
                        || [a, b, c].iter().any(|v| flat[*v] == flat[p])
                        || turn(a, b, p) < 0.0
                        || turn(b, c, p) < 0.0
                        || turn(c, a, p) < 0.0
                })
        };
        // An outline that crosses itself may have no clean corner left.
        let i = (0..size)
            .map(|i| (i + from) % size)
            .find(ear)
            .or_else(|| {
                (0..size).max_by(|i, j| {
                    let area = |i: usize| {
                        let [a, b, c] = corners(i);
                        turn(a, b, c)
                    };
                    area(*i).total_cmp(&area(*j))
                })
            })
            .unwrap_or(0);
        add(corners(i));
        ring.remove(i);
        // Moving on cuts around the outline instead of making a fan of slivers.
        from = i + 1;
    }
    add([ring[0], ring[1], ring[2]]);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cut(outline: &[[f32; 2]]) -> Vec<[usize; 3]> {
        let at: Vec<Vec3> = outline
            .iter()
            .map(|p| Vec3::new(p[0], 0.5, -p[1]))
            .collect();
        let mut triangles = Vec::new();
        triangulate(&at, |t| triangles.push(t));
        let area = |t: &[usize; 3]| {
            let [a, b, c] = t.map(|i| Vec2::from(outline[i]));
            (b - a).perp_dot(c - a) / 2.0
        };
        assert_eq!(triangles.len(), outline.len() - 2);
        assert!(
            triangles.iter().all(|t| area(t) >= 0.0),
            "none is turned over"
        );
        let whole: f32 = (0..outline.len())
            .map(|i| Vec2::from(outline[i]).perp_dot(outline[(i + 1) % outline.len()].into()) / 2.0)
            .sum();
        let sum: f32 = triangles.iter().map(area).sum();
        assert!((sum - whole).abs() < 1.0e-4, "{sum} covers {whole}");
        triangles
    }

    #[test]
    fn convex_and_concave_polygons_are_covered_exactly() {
        cut(&[[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]]);
        // An arrow head must be cut through its notch.
        let arrow = cut(&[[0.0, 0.0], [2.0, 1.0], [0.0, 2.0], [0.5, 1.0]]);
        assert!(arrow.iter().all(|t| t.contains(&1) && t.contains(&3)));
        cut(&[
            [0.0, 0.0],
            [3.0, 0.0],
            [3.0, 3.0],
            [2.0, 3.0],
            [2.0, 1.0],
            [1.0, 1.0],
            [1.0, 3.0],
            [0.0, 3.0],
        ]);
        let star: Vec<[f32; 2]> = (0..40)
            .map(|i| {
                let radius = if i % 2 == 0 { 1.0 } else { 0.3 };
                let angle = i as f32 / 40.0 * std::f32::consts::TAU;
                [radius * angle.cos(), radius * angle.sin()]
            })
            .collect();
        cut(&star);
    }

    #[test]
    fn a_ring_with_a_slit_keeps_its_hole() {
        cut(&[
            [0.0, 0.0],
            [4.0, 0.0],
            [4.0, 4.0],
            [0.0, 4.0],
            [0.0, 0.0],
            [1.0, 1.0],
            [1.0, 3.0],
            [3.0, 3.0],
            [3.0, 1.0],
            [1.0, 1.0],
        ]);
    }

    #[test]
    fn outlines_that_cross_or_collapse_still_end() {
        let mut count = 0;
        let bow = [[0.0, 0.0], [1.0, 1.0], [1.0, 0.0], [0.0, 1.0], [0.5, 2.0]];
        triangulate(&bow.map(|p| Vec3::new(p[0], p[1], 0.0)), |_| count += 1);
        assert_eq!(count, 3);
        triangulate(&[Vec3::ZERO; 6], |_| count += 1);
        assert_eq!(count, 7);
        triangulate(&[Vec3::ZERO; 2], |_| count += 1);
        assert_eq!(count, 7);
    }
}
