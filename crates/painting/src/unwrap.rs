//! Automatic, non-overlapping UV layout for painting.
//!
//! The surface brush crosses chart borders seamlessly, so this layout does not
//! aim for few or artist-friendly charts. It guarantees what paint storage needs:
//! every triangle owns its texels, at a similar density everywhere.

use glam::{Vec2, Vec3};
use std::collections::BinaryHeap;

use crate::surface_mesh::{NO_FACE, SurfaceMesh};

/// Empty texels around each chart: a filtering gutter on both sides.
pub(crate) const PADDING: f32 = 5.0;
/// Successively narrower limits on how far a chart may bend from its axis.
pub(crate) const CHART_BENDS: [f32; 4] = [0.7, 0.87, 0.96, 2.0];

/// UVs for every triangle corner, plus the chart each triangle belongs to.
#[derive(Clone, Debug)]
pub struct Unwrap {
    pub uvs: Vec<[Vec2; 3]>,
    pub charts: Vec<u32>,
}

/// Whether existing UVs can store independent paint for every triangle.
pub fn uvs_are_paintable(mesh: &SurfaceMesh, width: u32, height: u32) -> bool {
    if !mesh.has_uvs() || width == 0 || height == 0 {
        return false;
    }
    let size = Vec2::new(width as f32, height as f32);
    let mut owner = vec![NO_FACE; width as usize * height as usize];
    let (mut covered, mut shared) = (0usize, 0usize);
    let (mut area, mut unmapped) = (0.0f64, 0.0f64);
    for face in 0..mesh.face_count() as u32 {
        let uv = mesh.face_uvs(face).unwrap_or_default();
        const RANGE: f32 = 1.0e-4;
        if uv
            .iter()
            .any(|p| !p.is_finite() || p.min_element() < -RANGE || p.max_element() > 1.0 + RANGE)
        {
            return false;
        }
        let p = mesh.face_positions(face);
        let world = (p[1] - p[0]).cross(p[2] - p[0]).length() as f64;
        area += world;
        let corners = uv.map(|p| p * size);
        if (corners[1] - corners[0])
            .perp_dot(corners[2] - corners[0])
            .abs()
            < 1.0e-6
        {
            unmapped += world;
            continue;
        }
        rasterize_interior(corners, width, height, |i| {
            if owner[i] == NO_FACE {
                owner[i] = face;
                covered += 1;
            } else {
                shared += 1;
            }
        });
    }
    // Shared borders and pole slivers may graze a texel; real overlap is large.
    shared * 200 <= covered && unmapped <= area * 0.01
}

/// Lay out the mesh in an atlas of this size. `None` if it cannot fit.
pub fn unwrap(mesh: &SurfaceMesh, width: u32, height: u32) -> Option<Unwrap> {
    unwrap_polygons(mesh, &[], width, height)
}

/// Like [`unwrap`], but triangles of the same polygon stay in one chart.
/// `polygon_of` has the number of the polygon of each triangle, counted from 0, or is
/// empty.
pub fn unwrap_polygons(
    mesh: &SurfaceMesh,
    polygon_of: &[u32],
    width: u32,
    height: u32,
) -> Option<Unwrap> {
    let mut normals: Vec<Vec3> = (0..mesh.face_count() as u32)
        .map(|f| {
            let p = mesh.face_positions(f);
            (p[1] - p[0]).cross(p[2] - p[0])
        })
        .collect();
    if let Some(last) = polygon_of.iter().max() {
        // Growing a chart compares directions, so equal ones join the same chart.
        let mut sums = vec![Vec3::ZERO; *last as usize + 1];
        for (normal, &polygon) in normals.iter().zip(polygon_of) {
            sums[polygon as usize] += *normal;
        }
        for (normal, &polygon) in normals.iter_mut().zip(polygon_of) {
            *normal = sums[polygon as usize];
        }
    }
    for normal in &mut normals {
        *normal = normal.normalize_or_zero();
    }
    let mut chart_of = vec![NO_FACE; mesh.face_count()];
    let mut charts: Vec<Chart> = Vec::new();
    let mut queue: Vec<(Vec<u32>, usize)> = vec![((0..mesh.face_count() as u32).collect(), 0)];
    // Ids stay unique while faces are being regrouped.
    let mut marker = 0u32;
    while let Some((faces, bend)) = queue.pop() {
        for &f in &faces {
            chart_of[f as usize] = NO_FACE;
        }
        let mut allowed = vec![false; mesh.face_count()];
        for &f in &faces {
            allowed[f as usize] = true;
        }
        for &seed in &faces {
            if chart_of[seed as usize] != NO_FACE {
                continue;
            }
            let group = grow(
                mesh,
                &normals,
                seed,
                CHART_BENDS[bend],
                marker,
                &allowed,
                &mut chart_of,
            );
            marker += 1;
            let chart = Chart::flatten(mesh, group, normals[seed as usize]);
            if bend + 1 < CHART_BENDS.len() && chart.folds_over_itself() {
                queue.push((chart.faces, bend + 1));
            } else {
                charts.push(chart);
            }
        }
    }
    let scale = pack(&mut charts, width as f32, height as f32)?;
    let size = Vec2::new(width as f32, height as f32);
    let mut result = Unwrap {
        uvs: vec![[Vec2::ZERO; 3]; mesh.face_count()],
        charts: vec![0; mesh.face_count()],
    };
    for (id, chart) in charts.iter().enumerate() {
        for (&face, corners) in chart.faces.iter().zip(&chart.corners) {
            result.charts[face as usize] = id as u32;
            result.uvs[face as usize] = corners.map(|p| (p * scale + chart.offset) / size);
        }
    }
    Some(result)
}

pub(crate) struct Chart {
    faces: Vec<u32>,
    pub corners: Vec<[Vec2; 3]>,
    pub size: Vec2,
    pub offset: Vec2,
}

impl Chart {
    /// Project along the average normal and turn to the tightest rectangle.
    fn flatten(mesh: &SurfaceMesh, faces: Vec<u32>, fallback: Vec3) -> Self {
        let axis = faces
            .iter()
            .map(|&f| {
                let p = mesh.face_positions(f);
                (p[1] - p[0]).cross(p[2] - p[0])
            })
            .sum::<Vec3>()
            .normalize_or(fallback.normalize_or(Vec3::Y));
        let (x, y) = axis.any_orthonormal_pair();
        let corners = faces
            .iter()
            .map(|&f| {
                mesh.face_positions(f)
                    .map(|p| Vec2::new(p.dot(x), p.dot(y)))
            })
            .collect();
        Self::lying(faces, corners)
    }

    /// Turn a flat chart to the tightest rectangle.
    pub fn lying(faces: Vec<u32>, mut corners: Vec<[Vec2; 3]>) -> Self {
        let bounds = |turn: Vec2| {
            let (mut min, mut max) = (Vec2::INFINITY, Vec2::NEG_INFINITY);
            for p in corners.iter().flatten() {
                let p = turn.rotate(*p);
                min = min.min(p);
                max = max.max(p);
            }
            (min, max)
        };
        let (turn, min, max) = (0..12)
            .map(|i| {
                let turn = Vec2::from_angle(i as f32 * std::f32::consts::FRAC_PI_2 / 12.0);
                let (min, max) = bounds(turn);
                (turn, min, max)
            })
            .min_by(|a, b| {
                (a.2 - a.1)
                    .element_product()
                    .total_cmp(&(b.2 - b.1).element_product())
            })
            .unwrap_or((Vec2::X, Vec2::ZERO, Vec2::ZERO));
        // Lying down packs better on shelves.
        let size = max - min;
        let upright = size.y > size.x;
        for p in corners.iter_mut().flatten() {
            let q = turn.rotate(*p) - min;
            *p = if upright {
                Vec2::new(size.y - q.y, q.x)
            } else {
                q
            };
        }
        Self {
            faces,
            corners,
            size: if upright {
                Vec2::new(size.y, size.x)
            } else {
                size
            },
            offset: Vec2::ZERO,
        }
    }

    pub fn folds_over_itself(&self) -> bool {
        const GRID: u32 = 192;
        let extent = self.size.max_element();
        if self.corners.len() < 2 || !(extent > 0.0) {
            return false;
        }
        let scale = GRID as f32 / extent;
        let mut used = vec![false; (GRID * GRID) as usize];
        let mut conflicts = 0;
        for corners in &self.corners {
            rasterize_interior(corners.map(|p| p * scale), GRID, GRID, |i| {
                conflicts += usize::from(std::mem::replace(&mut used[i], true));
            });
        }
        conflicts > 0
    }
}

/// Collect neighbouring triangles facing nearly the same way, straightest first.
fn grow(
    mesh: &SurfaceMesh,
    normals: &[Vec3],
    seed: u32,
    bend: f32,
    id: u32,
    allowed: &[bool],
    chart_of: &mut [u32],
) -> Vec<u32> {
    let axis = normals[seed as usize];
    let mut faces = Vec::new();
    // Ordered by alignment, then face id so results are reproducible.
    let mut open = BinaryHeap::from([(i32::MAX, std::cmp::Reverse(seed))]);
    while let Some((_, std::cmp::Reverse(face))) = open.pop() {
        if chart_of[face as usize] != NO_FACE {
            continue;
        }
        chart_of[face as usize] = id;
        faces.push(face);
        for next in mesh.neighbors(face) {
            if next == NO_FACE || !allowed[next as usize] || chart_of[next as usize] != NO_FACE {
                continue;
            }
            let normal = normals[next as usize];
            let alignment = normal.dot(axis);
            // Triangles without area cannot disagree with a chart.
            if alignment >= bend || (normal == Vec3::ZERO && bend <= 1.0) {
                open.push(((alignment * 1.0e6) as i32, std::cmp::Reverse(next)));
            }
        }
    }
    faces
}

/// Shelf-pack at the largest scale that fits. Returns texels per mesh unit.
pub(crate) fn pack(charts: &mut [Chart], width: f32, height: f32) -> Option<f32> {
    let mut order: Vec<usize> = (0..charts.len()).collect();
    order.sort_by(|&a, &b| {
        charts[b]
            .size
            .y
            .total_cmp(&charts[a].size.y)
            .then(charts[b].size.x.total_cmp(&charts[a].size.x))
            .then(a.cmp(&b))
    });
    let place = |charts: &mut [Chart], scale: f32| {
        let (mut x, mut y, mut shelf) = (0.0f32, 0.0f32, 0.0f32);
        for &i in &order {
            let size = charts[i].size * scale + Vec2::splat(PADDING);
            if x + size.x > width {
                x = 0.0;
                y += shelf;
                shelf = 0.0;
            }
            if size.x > width || y + size.y > height {
                return false;
            }
            charts[i].offset = Vec2::new(x, y) + Vec2::splat(PADDING * 0.5);
            x += size.x;
            shelf = shelf.max(size.y);
        }
        true
    };
    let area: f32 = charts.iter().map(|c| c.size.element_product()).sum();
    let longest = charts
        .iter()
        .map(|c| c.size.max_element())
        .fold(0.0, f32::max);
    if !(longest > 0.0) || !longest.is_finite() {
        return None;
    }
    let mut high = width.max(height) / longest;
    if area > 0.0 {
        high = high.min((width * height / area).sqrt());
    }
    let mut low = high * 1.0e-4;
    if !place(charts, low) {
        return None;
    }
    for _ in 0..24 {
        let middle = (low + high) * 0.5;
        if place(charts, middle) {
            low = middle;
        } else {
            high = middle;
        }
    }
    place(charts, low).then_some(low)
}

/// Visit texels whose centre is clearly inside, ignoring shared borders.
pub(crate) fn rasterize_interior(
    corners: [Vec2; 3],
    width: u32,
    height: u32,
    mut visit: impl FnMut(usize),
) {
    let [a, b, c] = corners.map(|p| p.as_dvec2());
    let area = (b - a).perp_dot(c - a);
    if area == 0.0 || !area.is_finite() {
        return;
    }
    let (min, max) = (a.min(b).min(c), a.max(b).max(c));
    let x0 = (min.x - 0.5).ceil().max(0.0) as u32;
    let y0 = (min.y - 0.5).ceil().max(0.0) as u32;
    let x1 = ((max.x - 0.5).floor() + 1.0).clamp(0.0, width as f64) as u32;
    let y1 = ((max.y - 0.5).floor() + 1.0).clamp(0.0, height as f64) as u32;
    // A hundredth of a texel, so neighbours never both claim a border texel.
    let margin = |edge: glam::DVec2| 0.01 * edge.length() / area.abs();
    let (mu, mv, mw) = (margin(c - b), margin(a - c), margin(b - a));
    for y in y0..y1 {
        for x in x0..x1 {
            let p = glam::DVec2::new(x as f64 + 0.5, y as f64 + 0.5);
            let v = (p - a).perp_dot(c - a) / area;
            let w = (b - a).perp_dot(p - a) / area;
            if 1.0 - v - w > mu && v > mv && w > mw {
                visit(y as usize * width as usize + x as usize);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::surface_mesh::fixtures;

    fn check(mesh: &SurfaceMesh, max_charts: u32) {
        let result = unwrap(mesh, 1024, 1024).unwrap();
        assert!(
            result.charts.iter().max().unwrap() < &max_charts,
            "{:?} charts",
            result.charts.iter().max()
        );
        let (mut positions, mut uvs) = (Vec::new(), Vec::new());
        for f in 0..mesh.face_count() as u32 {
            positions.extend(mesh.face_positions(f).map(|p| p.to_array()));
            uvs.extend(result.uvs[f as usize].map(|p| p.to_array()));
        }
        let laid_out = SurfaceMesh::new(&positions, &uvs, 0..positions.len() as u32).unwrap();
        assert!(uvs_are_paintable(&laid_out, 1024, 1024));
        // Every triangle gets its fair share of texels.
        let density: Vec<f32> = (0..mesh.face_count() as u32)
            .filter_map(|f| {
                let p = laid_out.face_positions(f);
                let world = (p[1] - p[0]).cross(p[2] - p[0]).length();
                let uv = laid_out.face_uvs(f).unwrap();
                let texels = (uv[1] - uv[0]).perp_dot(uv[2] - uv[0]).abs();
                (world > 1e-9).then_some((texels / world).sqrt())
            })
            .collect();
        let max = density.iter().copied().fold(0.0, f32::max);
        let min = density.iter().copied().fold(f32::INFINITY, f32::min);
        assert!(min > max * 0.7, "density {min}..{max}");
        let used: f32 = result
            .uvs
            .iter()
            .map(|t| (t[1] - t[0]).perp_dot(t[2] - t[0]).abs() * 0.5)
            .sum();
        assert!(used > 0.3, "only {used} of the atlas is used");
    }

    #[test]
    fn shared_primitive_uvs_are_rejected_and_good_ones_kept() {
        let side = [[0., 0.], [1., 0.], [1., 1.]];
        let stacked = SurfaceMesh::new(
            &[
                [0., 0., 0.],
                [1., 0., 0.],
                [1., 1., 0.],
                [0., 0., 1.],
                [1., 0., 1.],
                [1., 1., 1.],
            ],
            &[side, side].concat(),
            0..6,
        )
        .unwrap();
        assert!(!uvs_are_paintable(&stacked, 256, 256));
        assert!(uvs_are_paintable(&fixtures::cube(), 256, 256));
        assert!(uvs_are_paintable(&fixtures::sphere(0.5, 32, 18), 512, 512));
    }

    #[test]
    fn generated_layouts_are_disjoint_and_evenly_dense() {
        check(&fixtures::cube(), 7);
        check(&fixtures::sphere(0.5, 32, 18), 60);
        check(&fixtures::sphere(0.5, 128, 64), 80);
    }

    #[test]
    fn a_spiral_ramp_is_split_instead_of_stacked() {
        // Every triangle faces almost straight up, yet the turns overlap.
        let (mut positions, mut indices) = (Vec::new(), Vec::new());
        let steps = 96;
        for i in 0..=steps {
            let a = i as f32 * 0.2;
            for r in [0.5, 1.0] {
                positions.push([a.cos() * r, a * 0.02, a.sin() * r]);
            }
        }
        for i in 0..steps {
            let b = i * 2;
            indices.extend([b, b + 2, b + 1, b + 1, b + 2, b + 3]);
        }
        let mesh = SurfaceMesh::new(&positions, &[], indices.into_iter()).unwrap();
        check(&mesh, 200);
    }
}
