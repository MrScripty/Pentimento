//! Cut OBJ and PLY outlines using the polygon editor's triangulator.

use bevy::prelude::*;
use painting::poly_mesh::triangulate::{scratch_bytes, triangulate_outline};

pub(super) fn triangulate(points: &[Vec3], add: impl FnMut([usize; 3])) -> Result<(), String> {
    painting::memory::room_for(scratch_bytes(points.len())).map_err(|e| e.to_string())?;
    triangulate_outline(points, add)
        .map_err(|e| format!("Not enough memory to triangulate a face. {e}"))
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
        triangulate(&at, |t| triangles.push(t)).unwrap();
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

    fn comb(teeth: usize) -> Vec<[f32; 2]> {
        let right = (teeth * 3) as f32;
        let mut outline = vec![[0., 0.], [right, 0.], [right, 3.]];
        for tooth in (0..teeth).rev() {
            let x = (tooth * 3) as f32;
            outline.extend([[x + 2., 3.], [x + 2., 1.], [x + 1., 1.], [x + 1., 3.]]);
        }
        outline.push([0., 3.]);
        outline
    }

    #[test]
    fn large_concave_faces_keep_every_notch_and_corner() {
        let outline = comb(2048);
        let faces = cut(&outline);
        let mut used = vec![false; outline.len()];
        for face in faces {
            for index in face {
                used[index] = true;
            }
        }
        assert!(used.into_iter().all(|corner| corner));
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
        triangulate(&bow.map(|p| Vec3::new(p[0], p[1], 0.0)), |_| count += 1).unwrap();
        assert_eq!(count, 3);
        triangulate(&[Vec3::ZERO; 6], |_| count += 1).unwrap();
        assert_eq!(count, 7);
        triangulate(&[Vec3::ZERO; 2], |_| count += 1).unwrap();
        assert_eq!(count, 7);
    }
}
