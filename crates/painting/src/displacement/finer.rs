//! Splitting triangles in four without changing how they look.

use super::Vertices;
use glam::{Mat3, Vec3};

/// Times to split every triangle in four so that a surface of `faces` triangles
/// resolves `texels` painted texels, as far as `most` triangles allow.
pub fn splits_for(faces: usize, texels: usize, per_texel: f32, most: usize) -> u32 {
    let wanted = texels as f64 * f64::from(per_texel);
    let mut splits = 0;
    let mut count = faces.max(1);
    while (count as f64) < wanted && count.saturating_mul(4) <= most {
        count *= 4;
        splits += 1;
    }
    splits
}

/// Corners of the four parts of a triangle, from its corners and the middles of its
/// edges. The part at each corner comes first.
fn quarters<T: Copy>([a, b, c]: [T; 3], [ab, bc, ca]: [T; 3]) -> [[T; 3]; 4] {
    [[a, ab, ca], [ab, b, bc], [ca, bc, c], [ab, bc, ca]]
}

/// The weights of the original triangle's corners at a point of one of its parts.
/// Parts are numbered as [`split`] leaves them.
pub(super) fn in_whole(part: u32, splits: u32, weights: Vec3) -> Vec3 {
    let mut at = weights;
    for step in 0..splits {
        let corners = [Vec3::X, Vec3::Y, Vec3::Z];
        let middles = [0, 1, 2].map(|i| (corners[i] + corners[(i + 1) % 3]) * 0.5);
        let quarter = quarters(corners, middles)[(part >> (2 * step) & 3) as usize];
        at = Mat3::from_cols(quarter[0], quarter[1], quarter[2]) * at;
    }
    at
}

/// The part that holds a point of a triangle, and its weights there.
pub(super) fn in_part(splits: u32, weights: Vec3) -> (u32, Vec3) {
    let (mut part, mut at) = (0, weights);
    for _ in 0..splits {
        let corner = (0..3).find(|&i| at[i] >= 0.5);
        part = part * 4 + corner.unwrap_or(3) as u32;
        at = match corner {
            Some(corner) => {
                let mut at = at * 2.0;
                at[corner] -= 1.0;
                at
            }
            // The middle part has its corners on the edges ab, bc and ca, each of
            // which is where the weight of the opposite corner is zero.
            None => Vec3::new(1.0 - 2.0 * at.z, 1.0 - 2.0 * at.x, 1.0 - 2.0 * at.y),
        };
    }
    (part, at)
}

/// Split every triangle in four. The new vertices lie on the edges, so the surface,
/// its texture and its shading stay as they are. Parts of triangle `f` become the
/// triangles from `4 f`.
pub(super) fn split(vertices: &mut Vertices, triangles: &[[u32; 3]]) -> Vec<[u32; 3]> {
    // Both faces at an edge need the same new vertex, unless a seam divides them.
    let key = |a: u32, b: u32| u64::from(a.min(b)) << 32 | u64::from(a.max(b));
    let mut edges: Vec<(u64, u32)> = (0u32..)
        .zip(triangles)
        .flat_map(|(face, t)| [0, 1, 2].map(|i| (key(t[i], t[(i + 1) % 3]), face * 3 + i as u32)))
        .collect();
    edges.sort_unstable();
    let mut middles = vec![[0u32; 3]; triangles.len()];
    let mut welds: Vec<(u64, u32)> = Vec::new();
    for same in edges.chunk_by(|a, b| a.0 == b.0) {
        let (a, b) = ((same[0].0 >> 32) as u32, same[0].0 as u32);
        let middle = vertices.positions.len() as u32;
        for (_, corner) in same {
            middles[*corner as usize / 3][*corner as usize % 3] = middle;
        }
        welds.push((
            key(vertices.welds[a as usize], vertices.welds[b as usize]),
            middle,
        ));
        vertices.push_between(a as usize, b as usize);
    }
    drop(edges);
    // Copies on both sides of a seam or a hard edge stay one place.
    welds.sort_unstable();
    let mut next = vertices.places;
    for same in welds.chunk_by(|a, b| a.0 == b.0) {
        for (_, vertex) in same {
            vertices.welds[*vertex as usize] = next;
        }
        next += 1;
    }
    vertices.places = next;
    let parts = triangles.iter().zip(&middles);
    parts.flat_map(|(t, m)| quarters(*t, *m)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_surface_is_split_until_its_triangles_fit_the_texels() {
        assert_eq!(splits_for(12, 0, 0.5, 1_000_000), 0);
        assert_eq!(splits_for(12, 1000, 0.5, 1_000_000), 3);
        assert_eq!(splits_for(12, 1 << 24, 0.5, 200_000), 7);
        assert_eq!(splits_for(5_000_000, 1 << 24, 2.0, 2_000_000), 0);
    }

    #[test]
    fn a_point_of_a_triangle_is_found_in_its_part_and_back() {
        for splits in 0..4 {
            for i in 0..=20 {
                for j in 0..=20 - i {
                    let at = Vec3::new(i as f32, j as f32, (20 - i - j) as f32) / 20.0;
                    let (part, within) = in_part(splits, at);
                    assert!(part < 4u32.pow(splits));
                    assert!(within.min_element() > -1e-5, "{at} {within}");
                    let back = in_whole(part, splits, within);
                    assert!((back - at).length() < 1e-5, "{at} {back}");
                }
            }
        }
    }
}
