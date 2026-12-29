//! Triangles of a model file, checked and made ready for painting and sculpting.

use bevy::prelude::*;
use rayon::prelude::*;

/// Faces meeting at a smaller angle are shaded smoothly if a file has no normals.
const SMOOTH_DEGREES: f32 = 40.0;
/// Coordinates beyond this leave no precision for the shape.
const FARTHEST: f32 = 1.0e12;
/// Vertices handled by one task.
const PART: usize = 4096;

/// Triangles as a file describes them. `normals` and `uvs` are empty or hold one
/// entry per position.
#[derive(Clone, Debug, Default)]
pub(super) struct Surface {
    pub animation: Option<crate::animation::Animation>,
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub uvs: Vec<[f32; 2]>,
    pub uv1: Vec<[f32; 2]>,
    pub colors: Vec<[f32; 4]>,
    pub triangles: Vec<[u32; 3]>,
}

fn corners(positions: &[[f32; 3]], triangle: &[u32; 3]) -> [Vec3; 3] {
    triangle.map(|v| Vec3::from(positions[v as usize]))
}

fn area_normal([a, b, c]: [Vec3; 3]) -> Vec3 {
    (b - a).cross(c - a)
}

impl Surface {
    /// Check a surface from a file, drop triangles without area and vertices without
    /// triangles, and give it normals. The result can have no triangles left.
    pub fn finish(mut self) -> Result<Self, String> {
        let count = self.positions.len();
        super::check_indices(count, self.triangles.len())?;
        if !self.normals.is_empty() && self.normals.len() != count
            || !self.uvs.is_empty() && self.uvs.len() != count
            || !self.uv1.is_empty() && self.uv1.len() != count
            || !self.colors.is_empty() && self.colors.len() != count
        {
            return Err("The model's vertex data has different lengths.".into());
        }
        if self
            .triangles
            .par_iter()
            .any(|t| t.iter().any(|v| *v as usize >= count))
        {
            return Err("The model refers to vertices it does not have.".into());
        }
        if !self
            .positions
            .par_iter()
            .all(|p| p.iter().all(|v| v.abs() <= FARTHEST))
        {
            return Err("The model has vertices at impossible places.".into());
        }
        if self
            .colors
            .iter()
            .flatten()
            .any(|v| !(0.0..=1.0).contains(v))
        {
            return Err("Vertex colors must be finite unit components".into());
        }
        let uvs = self.uvs.par_iter_mut().chain(self.uv1.par_iter_mut());
        uvs.filter(|uv| !uv.iter().all(|v| v.is_finite()))
            .for_each(|uv| *uv = [0.0; 2]);
        // A face collapsed in the initial pose may open up as its joints move.
        if self.animation.is_none() {
            self.drop_flat_triangles();
        }
        self.drop_unused_vertices();
        let usable = self.normals.par_iter_mut().all(|n| {
            let unit = Vec3::from(*n).normalize_or_zero();
            *n = unit.to_array();
            unit != Vec3::ZERO
        });
        if (self.normals.is_empty() || !usable)
            && self.animation.as_ref().is_some_and(|a| a.normals.is_some())
        {
            // The file already defines smoothing boundaries through its indexed
            // normals. A shape without normal deltas can still use those seams.
            let mut normals = vec![Vec3::ZERO; self.positions.len()];
            for triangle in &self.triangles {
                let face = area_normal(corners(&self.positions, triangle));
                for vertex in triangle {
                    normals[*vertex as usize] += face;
                }
            }
            self.normals = normals
                .into_iter()
                .map(|n| n.normalize_or(Vec3::Y).to_array())
                .collect();
        } else if self.normals.is_empty() || !usable {
            self = self.with_smooth_normals();
        }
        Ok(self)
    }

    pub fn drop_flat_triangles(&mut self) {
        let positions = &self.positions;
        let flat = |t: &[u32; 3]| {
            let normal = area_normal(corners(positions, t));
            !normal.is_finite() || normal.normalize_or_zero() == Vec3::ZERO
        };
        if self.triangles.par_iter().any(flat) {
            let kept = self.triangles.par_iter().filter(|t| !flat(t));
            self.triangles = kept.copied().collect();
        }
    }

    /// Parts of a model often share one large list of vertices.
    fn drop_unused_vertices(&mut self) {
        const UNUSED: u32 = u32::MAX;
        let mut place = vec![UNUSED; self.positions.len()];
        for v in self.triangles.as_flattened() {
            place[*v as usize] = 0;
        }
        if !place.contains(&UNUSED) {
            return;
        }
        let mut kept = Vec::new();
        for (v, place) in place.iter_mut().enumerate() {
            if *place != UNUSED {
                *place = kept.len() as u32;
                kept.push(v as u32);
            }
        }
        self.take_vertices(&kept);
        let used = self.triangles.as_flattened_mut().par_iter_mut();
        used.for_each(|v| *v = place[*v as usize]);
    }

    /// Replace the vertices by copies of these.
    fn take_vertices(&mut self, from: &[u32]) {
        use crate::animation::take_vertices as take;
        if let Some(animation) = &mut self.animation {
            animation.remap_vertices(from);
        }
        take(&mut self.positions, from);
        take(&mut self.normals, from);
        take(&mut self.uvs, from);
        take(&mut self.uv1, from);
        take(&mut self.colors, from);
    }

    /// Normals averaged over the faces around each vertex that bend only a little.
    /// A vertex is split where the surface has an edge.
    fn with_smooth_normals(mut self) -> Self {
        let cosine = SMOOTH_DEGREES.to_radians().cos();
        let joined = weld(&self.positions);
        let points = joined.par_iter().max().map_or(0, |v| *v as usize + 1);
        let triangles = &self.triangles;
        let face: Vec<Vec3> = triangles
            .par_iter()
            .map(|t| area_normal(corners(&self.positions, t)).normalize_or_zero())
            .collect();
        // The corners around each point, one point after the other.
        let mut start = vec![0u32; points + 1];
        for v in triangles.as_flattened() {
            start[joined[*v as usize] as usize + 1] += 1;
        }
        for i in 0..points {
            start[i + 1] += start[i];
        }
        let mut next = start.clone();
        let mut around = vec![0u32; triangles.len() * 3];
        for (corner, v) in triangles.as_flattened().iter().enumerate() {
            let slot = &mut next[joined[*v as usize] as usize];
            around[*slot as usize] = corner as u32;
            *slot += 1;
        }
        let vertex = |corner: u32| triangles[corner as usize / 3][corner as usize % 3];
        let angle = |corner: u32| {
            let at = corners(&self.positions, &triangles[corner as usize / 3]);
            let k = corner as usize % 3;
            let to = [at[(k + 1) % 3] - at[k], at[(k + 2) % 3] - at[k]];
            to[0].angle_between(to[1]).max(0.0)
        };
        let split = |point: usize, made: &mut Vec<(u32, Vec3)>, place: &mut Vec<(u32, u32)>| {
            let around = &around[start[point] as usize..start[point + 1] as usize];
            let first = made.len();
            for &corner in around {
                let own = face[corner as usize / 3];
                // Comparing every pair at the tip of a fan of thousands takes too long.
                let normal = match around.len() {
                    0..=512 => around
                        .iter()
                        .filter(|c| face[**c as usize / 3].dot(own) >= cosine)
                        .map(|c| face[*c as usize / 3] * angle(*c))
                        .sum::<Vec3>()
                        .normalize_or(own),
                    _ => own,
                };
                let source = vertex(corner);
                let same = |(other, n): &(u32, Vec3)| {
                    (self.animation.is_none() || *other == source)
                        && n.dot(normal) > 0.9999
                        && (self.colors.is_empty()
                            || self.colors[*other as usize] == self.colors[source as usize])
                        && (self.uv1.is_empty()
                            || self.uv1[*other as usize] == self.uv1[source as usize])
                        && (self.uvs.is_empty()
                            || self.uvs[*other as usize] == self.uvs[source as usize])
                };
                let at = made[first..].iter().position(same).unwrap_or_else(|| {
                    made.push((source, normal));
                    made.len() - 1 - first
                });
                place.push((corner, (first + at) as u32));
            }
        };
        let parts: Vec<_> = (0..points.div_ceil(PART))
            .into_par_iter()
            .map(|part| {
                let (mut made, mut place) = (Vec::new(), Vec::new());
                for point in part * PART..points.min((part + 1) * PART) {
                    split(point, &mut made, &mut place);
                }
                (made, place)
            })
            .collect();
        let mut from = Vec::new();
        let mut normals = Vec::new();
        let mut indices = vec![0u32; triangles.len() * 3];
        for (made, place) in parts {
            let first = from.len() as u32;
            for (corner, at) in place {
                indices[corner as usize] = first + at;
            }
            for (source, normal) in made {
                from.push(source);
                normals.push(normal.to_array());
            }
        }
        self.normals.clear();
        self.take_vertices(&from);
        self.normals = normals;
        self.triangles = indices.as_chunks::<3>().0.to_vec();
        self
    }

    /// Apply a transform to the vertices themselves.
    pub fn bake(&mut self, matrix: &Mat4) {
        let linear = Mat3::from_mat4(*matrix);
        let mirrored = linear.determinant() < 0.0;
        // Also right for directions that the transform shears or flattens.
        let turn = Mat3::from_cols(
            linear.y_axis.cross(linear.z_axis),
            linear.z_axis.cross(linear.x_axis),
            linear.x_axis.cross(linear.y_axis),
        );
        let sign = if mirrored { -1.0 } else { 1.0 };
        let positions = self.positions.par_iter_mut();
        positions.for_each(|p| *p = matrix.transform_point3((*p).into()).to_array());
        let normals = self.normals.par_iter_mut();
        normals.for_each(|n| {
            let normal = Vec3::from(*n);
            *n = (turn * normal * sign).normalize_or(normal).to_array();
        });
        if mirrored {
            self.triangles.par_iter_mut().for_each(|t| t.swap(1, 2));
        }
        self.drop_flat_triangles();
    }

    /// Bring texture coordinates that lie in one other tile back to the first one.
    /// Returns whether they repeat the texture.
    pub fn settle_uvs(&mut self) -> bool {
        const CLOSE: f32 = 1.0e-4;
        let start = || ([f32::INFINITY; 2], [f32::NEG_INFINITY; 2]);
        let (low, high) = self
            .uvs
            .par_iter()
            .fold(start, |(low, high), uv| {
                (
                    [low[0].min(uv[0]), low[1].min(uv[1])],
                    [high[0].max(uv[0]), high[1].max(uv[1])],
                )
            })
            .reduce(start, |a, b| {
                (
                    [a.0[0].min(b.0[0]), a.0[1].min(b.0[1])],
                    [a.1[0].max(b.1[0]), a.1[1].max(b.1[1])],
                )
            });
        if self.uvs.is_empty() || (0..2).all(|i| low[i] >= -CLOSE && high[i] <= 1.0 + CLOSE) {
            return false;
        }
        let tile = low.map(|v| (v + CLOSE).floor());
        if (0..2).any(|i| high[i] > tile[i] + 1.0 + CLOSE) {
            return true;
        }
        let uvs = self.uvs.par_iter_mut();
        uvs.for_each(|uv| *uv = [uv[0] - tile[0], uv[1] - tile[1]]);
        false
    }
}

/// Number vertices so that those at the same place share a number, in the order in
/// which places first occur.
fn weld(positions: &[[f32; 3]]) -> Vec<u32> {
    // Adding zero makes the two zeros equal.
    let key = |p: &[f32; 3]| p.map(|v| (v + 0.0).to_bits());
    let mut order: Vec<_> = positions
        .par_iter()
        .enumerate()
        .map(|(i, p)| (key(p), i as u32))
        .collect();
    order.par_sort_unstable();
    let mut first = vec![0u32; positions.len()];
    let mut group = 0;
    for i in 0..order.len() {
        if order[i].0 != order[group].0 {
            group = i;
        }
        first[order[i].1 as usize] = order[group].1;
    }
    let mut count = 0;
    for i in 0..first.len() {
        let original = first[i] as usize;
        first[i] = if original == i {
            count += 1;
            count - 1
        } else {
            // Originals come first and are numbered already.
            first[original]
        };
    }
    first
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A cube as separate triangles, like an STL file.
    fn loose_cube() -> Surface {
        let mesh = Mesh::from(Cuboid::new(1.0, 1.0, 1.0));
        let positions = mesh
            .attribute(Mesh::ATTRIBUTE_POSITION)
            .and_then(|p| p.as_float3())
            .unwrap();
        let positions: Vec<_> = mesh
            .indices()
            .unwrap()
            .iter()
            .map(|i| positions[i])
            .collect();
        Surface {
            triangles: (0..positions.len() as u32 / 3)
                .map(|i| [i * 3, i * 3 + 1, i * 3 + 2])
                .collect(),
            positions,
            ..default()
        }
    }

    #[test]
    fn missing_normals_follow_the_surface_and_keep_its_edges() {
        let cube = loose_cube().finish().unwrap();
        assert_eq!(cube.triangles.len(), 12);
        assert_eq!(cube.positions.len(), 24, "one vertex per corner and side");
        for t in &cube.triangles {
            let face = area_normal(corners(&cube.positions, t)).normalize();
            assert!(
                t.iter()
                    .all(|v| Vec3::from(cube.normals[*v as usize]).dot(face) > 0.999)
            );
        }
        let ball = Sphere::new(1.0).mesh().uv(48, 24);
        let positions = ball
            .attribute(Mesh::ATTRIBUTE_POSITION)
            .and_then(|p| p.as_float3())
            .unwrap()
            .to_vec();
        let indices: Vec<u32> = ball.indices().unwrap().iter().map(|i| i as u32).collect();
        let ball = Surface {
            positions,
            triangles: indices.as_chunks::<3>().0.to_vec(),
            ..default()
        };
        let ball = ball.finish().unwrap();
        for (p, n) in ball.positions.iter().zip(&ball.normals) {
            assert!(Vec3::from(*p).normalize().dot(Vec3::from(*n)) > 0.99);
        }
    }

    #[test]
    fn damaged_vertex_data_is_refused_and_flat_triangles_disappear() {
        let mut cube = loose_cube();
        cube.triangles.push([0, 0, 1]);
        cube.positions.push([9.0; 3]);
        let clean = cube.clone().finish().unwrap();
        assert_eq!(clean.triangles.len(), 12);
        assert!(!clean.positions.contains(&[9.0; 3]), "unused vertices go");
        let mut wrong = cube.clone();
        wrong.triangles.push([0, 1, 99]);
        assert!(wrong.finish().is_err());
        for bad in [f32::NAN, f32::INFINITY, 1.0e30] {
            let mut wrong = cube.clone();
            wrong.positions[0][1] = bad;
            assert!(wrong.finish().is_err());
        }
        cube.uvs = vec![[0.0; 2]];
        assert!(cube.finish().is_err());
    }

    #[test]
    fn mirroring_keeps_the_outside_outside() {
        let mut cube = loose_cube().finish().unwrap();
        cube.bake(&Mat4::from_scale(Vec3::new(-2.0, 1.0, 3.0)));
        for t in &cube.triangles {
            let at = corners(&cube.positions, t);
            let face = area_normal(at).normalize();
            assert!(face.dot(at[0] + at[1] + at[2]) > 0.0);
            assert!(face.dot(Vec3::from(cube.normals[t[0] as usize])) > 0.99);
        }
    }

    #[test]
    fn texture_coordinates_of_another_tile_return_to_the_first() {
        let mut cube = loose_cube();
        cube.uvs = cube
            .positions
            .iter()
            .map(|p| [p[0] + 3.5, p[1] - 0.5])
            .collect();
        assert!(!cube.settle_uvs());
        assert!(
            cube.uvs
                .as_flattened()
                .iter()
                .all(|v| (0.0..=1.0).contains(v))
        );
        cube.uvs[0] = [4.0, 0.0];
        assert!(cube.settle_uvs(), "a repeated texture stays repeated");
    }
}
