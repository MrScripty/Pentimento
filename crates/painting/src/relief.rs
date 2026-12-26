//! Painted height and the relief it shows.
//!
//! Height is a length in the object's own units along the surface normal, one
//! value for each texel. Layers add up. Because it is a length, relief looks the
//! same however densely a part of the object is unwrapped, and it can be turned
//! into a normal map, a displacement map or real geometry alike.

use glam::{Mat3, Vec2, Vec3};
use std::sync::{Arc, Mutex};

use crate::plane::Plane;
use crate::slopes::Slopes;
use crate::surface_brush::{SurfaceAtlas, TexelWeights, is_chart_border};
use crate::surface_mesh::{NO_FACE, SurfaceMesh};
use crate::threads;

/// Greatest height above or below the surface, in the object's units.
pub const HEIGHT_LIMIT: f32 = 1.0e4;

/// A height kept within the limit; nonsense becomes no height.
pub(crate) fn valid_height(height: f32) -> f32 {
    if height.is_finite() {
        height.clamp(-HEIGHT_LIMIT, HEIGHT_LIMIT)
    } else {
        0.0
    }
}
pub fn is_valid(heights: &[f32]) -> bool {
    heights
        .iter()
        .all(|h| h.is_finite() && h.abs() <= HEIGHT_LIMIT)
}

/// Height a brush lays.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HeightPaint {
    /// Length in the object's units; negative digs in.
    pub height: f32,
    /// Bring the surface to this height instead of adding it.
    pub level: bool,
}
impl HeightPaint {
    pub fn over(&self, below: f32, coverage: f32) -> f32 {
        let kept = if self.level { 1.0 - coverage } else { 1.0 };
        valid_height(below * kept + self.height * coverage)
    }
}

pub type Rectangle = (u32, u32, u32, u32);

/// Heights of a rectangle of texels.
#[derive(Clone, Debug, PartialEq)]
pub struct Heights {
    pub region: Rectangle,
    pub values: Vec<f32>,
}
impl Heights {
    #[inline]
    pub(crate) fn at(&self, x: u32, y: u32) -> f32 {
        let (left, top, width, height) = self.region;
        match (x.checked_sub(left), y.checked_sub(top)) {
            (Some(x), Some(y)) if x < width && y < height => {
                self.values[y as usize * width as usize + x as usize]
            }
            _ => 0.0,
        }
    }
}

/// Normals and tangents of a mesh's vertices, as its renderer interpolates them.
#[derive(Clone, Copy)]
pub struct Vertices<'a> {
    pub normals: &'a [[f32; 3]],
    /// The last value is the side of the bitangent, which points up the texture.
    pub tangents: &'a [[f32; 4]],
}

/// The surface on which height is shown as relief.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Ground {
    /// The object as it is.
    #[default]
    Flat,
    /// Geometry that was moved by the same height. A texel covers another length
    /// there, as that surface lies farther out or in.
    Displaced,
}

/// Finds the normals that painted height gives to an object.
pub struct Relief {
    atlas: Arc<SurfaceAtlas>,
    /// Triangle at each texel; `NO_FACE` off the object. Whoever reads it takes a copy,
    /// which shares the numbers.
    owner: Mutex<Plane<u32>>,
    texels: usize,
    slopes: Arc<Slopes>,
}

/// The triangle at every texel, and where the charts end.
fn texels(atlas: &SurfaceAtlas) -> (Vec<u32>, Slopes) {
    let mesh = atlas.mesh();
    let (width, height) = atlas.dimensions();
    let faces = mesh.face_count();
    let mut owner = vec![NO_FACE; width as usize * height as usize];
    const PART: usize = 4096;
    let threads = threads::for_work(owner.len() + faces, 1 << 16);
    let found = threads::in_order(threads, faces.div_ceil(PART), |part| {
        let mut texels = Vec::new();
        for face in part * PART..faces.min((part + 1) * PART) {
            atlas.visit_inside(face as u32, |texel, _| texels.push((texel, face as u32)));
        }
        texels
    });
    for (texel, face) in found.into_iter().flatten() {
        owner[texel as usize] = face;
    }
    let mut gutter: Vec<(u32, u32)> = Vec::new();
    for face in 0..faces as u32 {
        let Some(uv) = mesh.face_uvs(face) else {
            continue;
        };
        for (texel, w) in atlas.gutter_texels(face) {
            let at = uv[0] * w.x + uv[1] * w.y + uv[2] * w.z;
            let at = at * Vec2::new(width as f32, height as f32) - 0.5;
            if let Some(inside) = nearest_inside(&owner, (width, height), at) {
                gutter.push((texel, inside));
            }
        }
    }
    gutter.sort_unstable();
    let slopes = Slopes::new((width, height), &owner, &charts(mesh), gutter);
    (owner, slopes)
}

/// Where the charts of a texture end, for a surface that needs no [`Relief`].
pub fn slopes_of(atlas: &SurfaceAtlas) -> Slopes {
    texels(atlas).1
}

impl Relief {
    pub fn new(atlas: Arc<SurfaceAtlas>) -> Self {
        let (owner, slopes) = texels(&atlas);
        Self {
            atlas,
            texels: owner.iter().filter(|face| **face != NO_FACE).count(),
            owner: Mutex::new(owner.into()),
            slopes: Arc::new(slopes),
        }
    }

    fn owner(&self) -> Plane<u32> {
        self.owner.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
    /// Keep only a small form of what takes the most memory, until somebody needs it.
    pub fn rest(&self) {
        // Others can go on reading while it is packed.
        self.owner().pack();
        self.owner.lock().unwrap_or_else(|e| e.into_inner()).rest();
    }
    pub fn is_open(&self) -> bool {
        self.owner().is_open()
    }
    /// Get ready for work, so that nobody has to wait later.
    pub fn open(&self) {
        let _: &[u32] = &self.owner();
    }

    /// The part of it that outlives the geometry.
    pub fn slopes(&self) -> &Arc<Slopes> {
        &self.slopes
    }
    /// Texels whose centre lies on the object.
    pub fn texels(&self) -> usize {
        self.texels
    }

    pub fn atlas(&self) -> &Arc<SurfaceAtlas> {
        &self.atlas
    }

    /// The rectangle of heights that the normals of `region` depend on.
    pub fn reach(&self, region: Rectangle) -> Rectangle {
        self.slopes.reach(region)
    }

    /// Whether every triangle's corners have the vertices `normals` needs.
    pub fn fits(&self, vertices: &Vertices) -> bool {
        let mesh = self.atlas.mesh();
        let count = vertices.normals.len().min(vertices.tangents.len()) as u32;
        (0..mesh.face_count() as u32)
            .all(|face| mesh.render_corners(face).into_iter().all(|c| c < count))
    }

    /// The triangle at every texel of a rectangle, with the weights of its corners, or
    /// that of the texel inside which it repeats.
    pub(crate) fn places(&self, region: Rectangle, mut visit: impl FnMut(Option<(u32, Vec3)>)) {
        let across = self.atlas.dimensions().0;
        let mut last = (NO_FACE, TexelWeights::default());
        let owner = self.owner();
        let owner: &[u32] = &owner;
        self.slopes.visit(region, |texel| {
            let face = owner[texel as usize];
            if face == NO_FACE {
                return visit(None);
            }
            if last.0 != face {
                last = (face, self.atlas.weights(face));
            }
            visit(Some((face, last.1.at(texel % across, texel / across))));
        });
    }

    /// Normals in tangent space for a rectangle of texels: straight up is
    /// `(0, 0, 1)` and the second value points up the texture. `heights` covers at
    /// least [`Self::reach`] of the rectangle.
    pub fn normals(
        &self,
        vertices: &Vertices,
        heights: &Heights,
        region: Rectangle,
        ground: Ground,
    ) -> Vec<Vec3> {
        let count = region.2 as usize * region.3 as usize;
        // Rows cross the same triangles again and again, so the last ones are kept.
        let kept = (count / 16).clamp(1, KEPT_FACES).next_power_of_two();
        let mut faces = Vec::new();
        faces.resize_with(kept, || Face {
            ground,
            ..Face::default()
        });
        let mut out = Vec::with_capacity(count);
        let owner = self.owner();
        let owner: &[u32] = &owner;
        self.slopes.visit(region, |texel| {
            let face = owner[texel as usize];
            out.push(self.normal(vertices, heights, (texel, face), &mut faces));
        });
        out
    }

    /// `faces` keeps triangles at hand, a power of two of them.
    fn normal(
        &self,
        vertices: &Vertices,
        heights: &Heights,
        (texel, id): (u32, u32),
        faces: &mut [Face],
    ) -> Vec3 {
        if id == NO_FACE {
            return Vec3::Z;
        }
        let (across, down) = self.atlas.dimensions();
        let (x, y) = (texel % across, texel / across);
        let [du, dv] = self.slopes.at(heights, texel);
        if du == 0.0 && dv == 0.0 {
            return Vec3::Z;
        }
        let face = &mut faces[id as usize & (faces.len() - 1)];
        if face.id != Some(id) {
            *face = Face::new(self.atlas.mesh(), id, (across, down), vertices, face.ground);
            face.weights = self.atlas.weights(id);
        }
        face.normal(face.weights.at(x, y), heights.at(x, y), du, dv)
    }
}

/// Soften heights within each chart, then repeat its border around it.
pub fn smooth(atlas: &SurfaceAtlas, heights: &mut [f32], radius: f32) {
    let (width, height) = atlas.dimensions();
    as_gray(heights, |gray| {
        let within = crate::surface_fill::chart_coverage(atlas);
        let blur = crate::pixel_filter::PixelFilter::Blur { radius };
        crate::pixel_filter::apply(gray, width, height, blur, Some(&within));
        crate::surface_fill::refresh_gutters(atlas, gray);
    });
}

/// Heights of a finer surface as texels of the coarser one that shares its texture
/// layout, one height for each vertex and three coordinates for each triangle.
pub fn bake(
    atlas: &SurfaceAtlas,
    triangles: &[[u32; 3]],
    uvs: &[[Vec2; 3]],
    heights: &[f32],
) -> Vec<f32> {
    const JOB: usize = 1 << 16;
    /// Triangles this small are averaged; picking single ones would show as grain.
    const FINE: f32 = 0.125;
    let (width, height) = atlas.dimensions();
    let last = Vec2::new(width as f32 - 1.0, height as f32 - 1.0);
    let count = triangles.len().min(uvs.len());
    let found = threads::in_order(threads::for_work(count, JOB), count.div_ceil(JOB), |job| {
        let mut found: Vec<(u32, f32, f32)> = Vec::new();
        for i in job * JOB..((job + 1) * JOB).min(count) {
            // Whole numbers are the centres of texels.
            let [a, b, c] = uvs[i].map(|uv| uv * (last + 1.0) - 0.5);
            let tall = triangles[i].map(|v| heights[v as usize]);
            let area = (b - a).perp_dot(c - a);
            if area == 0.0 || !area.is_finite() {
                continue;
            }
            if area.abs() * 0.5 < FINE {
                let at = ((a + b + c) / 3.0).round().clamp(Vec2::ZERO, last);
                let mean = tall.iter().sum::<f32>() / 3.0;
                let texel = at.y as u32 * width + at.x as u32;
                found.push((texel, mean, area.abs()));
            }
            let low = (a.min(b).min(c) - EDGE).ceil().max(Vec2::ZERO);
            let high = (a.max(b).max(c) + EDGE).floor().min(last);
            for y in low.y as i64..=high.y as i64 {
                for x in low.x as i64..=high.x as i64 {
                    let at = Vec2::new(x as f32, y as f32) - a;
                    let v = at.perp_dot(c - a) / area;
                    let w = (b - a).perp_dot(at) / area;
                    let u = 1.0 - v - w;
                    if u.min(v).min(w) >= -EDGE {
                        let value = tall[0] * u + tall[1] * v + tall[2] * w;
                        // Counts only where nothing was averaged.
                        found.push((y as u32 * width + x as u32, value, 1.0e-6));
                    }
                }
            }
        }
        found
    });
    let mut sums = vec![[0.0f32; 2]; width as usize * height as usize];
    for (texel, value, weight) in found.into_iter().flatten() {
        let sum = &mut sums[texel as usize];
        sum[0] += value * weight;
        sum[1] += weight;
    }
    let mut baked: Vec<f32> = sums
        .into_iter()
        .map(|[sum, weight]| match weight > 0.0 {
            true => valid_height(sum / weight),
            false => 0.0,
        })
        .collect();
    as_gray(&mut baked, |gray| {
        crate::surface_fill::refresh_gutters(atlas, gray);
    });
    baked
}

/// Slack at the border of a triangle, for texels that lie exactly on it.
const EDGE: f32 = 1.0e-3;

/// Work on heights with a tool for opaque pixels.
fn as_gray(heights: &mut [f32], change: impl FnOnce(&mut [[f32; 4]])) {
    let most = heights.iter().fold(0.0f32, |most, h| most.max(h.abs()));
    if most == 0.0 {
        return;
    }
    let mut gray: Vec<[f32; 4]> = heights
        .iter()
        .map(|h| {
            let v = h / most * 0.5 + 0.5;
            [v, v, v, 1.0]
        })
        .collect();
    change(&mut gray);
    for (h, v) in heights.iter_mut().zip(gray) {
        *h = (v[0] * 2.0 - 1.0) * most;
    }
}

/// The inside texel closest to a place given in texels.
fn nearest_inside(owner: &[u32], (width, height): (u32, u32), at: Vec2) -> Option<u32> {
    let (x, y) = (at.x.round() as i64, at.y.round() as i64);
    let mut best: Option<(f32, u32)> = None;
    for ny in (y - 1).max(0)..=(y + 1).min(height as i64 - 1) {
        for nx in (x - 1).max(0)..=(x + 1).min(width as i64 - 1) {
            let texel = ny as u32 * width + nx as u32;
            let distance = at.distance_squared(Vec2::new(nx as f32, ny as f32));
            if owner[texel as usize] != NO_FACE && best.is_none_or(|b| distance < b.0) {
                best = Some((distance, texel));
            }
        }
    }
    best.map(|b| b.1)
}

/// Number of the chart that each triangle belongs to.
fn charts(mesh: &SurfaceMesh) -> Vec<u32> {
    let faces = mesh.face_count();
    let mut chart = vec![u32::MAX; faces];
    let mut open = Vec::new();
    for start in 0..faces as u32 {
        if chart[start as usize] != u32::MAX {
            continue;
        }
        chart[start as usize] = start;
        open.push(start);
        while let Some(face) = open.pop() {
            let neighbors = mesh.neighbors(face);
            for (edge, other) in neighbors.into_iter().enumerate() {
                if other != NO_FACE
                    && chart[other as usize] == u32::MAX
                    && !is_chart_border(mesh, face, edge)
                {
                    chart[other as usize] = start;
                    open.push(other);
                }
            }
        }
    }
    chart
}

/// Triangles kept at hand for the rows to come. A few hundred bytes each.
const KEPT_FACES: usize = 1024;

/// What one triangle needs to turn a change of height into a normal.
#[derive(Default)]
struct Face {
    ground: Ground,
    id: Option<u32>,
    weights: TexelWeights,
    /// Corners of the triangle, and their places in texels.
    corners: Option<([Vec3; 3], [Vec2; 3])>,
    /// Gradient on the surface of a value that grows by one each texel.
    along: Vec3,
    down: Vec3,
    normals: [Vec3; 3],
    tangents: [Vec3; 3],
    side: f32,
}
impl Face {
    fn new(
        mesh: &SurfaceMesh,
        id: u32,
        size: (u32, u32),
        vertices: &Vertices,
        ground: Ground,
    ) -> Self {
        let corners = mesh.render_corners(id).map(|c| c as usize);
        let size = Vec2::new(size.0 as f32, size.1 as f32);
        let uvs = mesh.face_uvs(id).map(|uv| uv.map(|uv| uv * size));
        let mut face = Self {
            id: Some(id),
            corners: uvs.map(|uvs| (mesh.face_positions(id), uvs)),
            normals: corners.map(|c| Vec3::from(vertices.normals[c])),
            tangents: corners.map(|c| Vec3::from_slice(&vertices.tangents[c][..3])),
            side: vertices.tangents[corners[0]][3],
            ground,
            ..Self::default()
        };
        face.measure(0.0);
        face
    }
    /// Find the gradients on the triangle, moved out by a height.
    fn measure(&mut self, height: f32) {
        let steps = self.corners.and_then(|(p, uv)| {
            texture_axes([0, 1, 2].map(|i| p[i] + self.normals[i] * height), uv)
        });
        (self.along, self.down) = (Vec3::ZERO, Vec3::ZERO);
        if let Some((u, v)) = steps {
            let up = u.cross(v);
            let (along, down) = (v.cross(up), up.cross(u));
            let (a, d) = (along.dot(u), down.dot(v));
            if a != 0.0 && d != 0.0 {
                (self.along, self.down) = (along / a, down / d);
            }
        }
    }
    fn normal(&mut self, w: Vec3, height: f32, du: f32, dv: f32) -> Vec3 {
        if self.ground == Ground::Displaced {
            self.measure(height);
        }
        let mix = |v: &[Vec3; 3]| v[0] * w.x + v[1] * w.y + v[2] * w.z;
        let (up, tangent) = (mix(&self.normals), mix(&self.tangents));
        let frame = Mat3::from_cols(tangent, up.cross(tangent) * self.side, up);
        let slope = self.along * du + self.down * dv;
        let shown = up.normalize_or_zero() - slope;
        if frame.determinant().abs() < 1.0e-12 || !shown.is_finite() {
            return Vec3::Z;
        }
        let local = (frame.inverse() * shown).normalize_or(Vec3::Z);
        Vec3::new(local.x, local.y, local.z.max(1.0e-3)).normalize()
    }
}

/// How far the surface moves for each step along u and v.
pub(crate) fn texture_axes(p: [Vec3; 3], uv: [Vec2; 3]) -> Option<(Vec3, Vec3)> {
    let (e1, e2) = (p[1] - p[0], p[2] - p[0]);
    let (d1, d2) = (uv[1] - uv[0], uv[2] - uv[0]);
    let area = d1.perp_dot(d2);
    let (u, v) = (
        (e1 * d2.y - e2 * d1.y) / area,
        (e2 * d1.x - e1 * d2.x) / area,
    );
    (area != 0.0 && u.is_finite() && v.is_finite()).then_some((u, v))
}

/// What the triangles around a vertex add up to for its tangent.
#[derive(Clone, Copy, Default)]
pub(crate) struct TangentSum {
    sum: Vec3,
    side: f32,
}

impl TangentSum {
    /// Add a triangle that begins at the vertex, with its [`texture_axes`].
    pub(crate) fn add(&mut self, p: [Vec3; 3], (u, v): (Vec3, Vec3), normal: Vec3) {
        let a = (p[1] - p[0]).normalize_or_zero();
        let b = (p[2] - p[0]).normalize_or_zero();
        let angle = a.dot(b).clamp(-1.0, 1.0).acos();
        self.sum += (u - normal * normal.dot(u)).normalize_or_zero() * angle;
        self.side -= normal.cross(u).dot(v).signum() * angle;
    }
    pub(crate) fn tangent(self, normal: Vec3) -> [f32; 4] {
        let any = || normal.normalize_or(Vec3::Y).any_orthonormal_vector();
        let t = self.sum.try_normalize().unwrap_or_else(any);
        [t.x, t.y, t.z, if self.side < 0.0 { -1.0 } else { 1.0 }]
    }
}

/// Tangents along u for vertices without any, weighted by corner angles as
/// MikkTSpace does. The bitangent's side makes it point up the texture.
pub fn tangents(
    positions: &[[f32; 3]],
    normals: &[[f32; 3]],
    uvs: &[[f32; 2]],
    triangles: impl Iterator<Item = [u32; 3]>,
) -> Vec<[f32; 4]> {
    let count = positions.len().min(normals.len()).min(uvs.len());
    let mut sums = vec![TangentSum::default(); positions.len()];
    for triangle in triangles {
        let corners = triangle.map(|c| c as usize);
        if corners.iter().any(|c| *c >= count) {
            continue;
        }
        let p = corners.map(|c| Vec3::from(positions[c]));
        let Some(axes) = texture_axes(p, corners.map(|c| Vec2::from(uvs[c]))) else {
            continue;
        };
        for (i, corner) in corners.into_iter().enumerate() {
            let p = [p[i], p[(i + 1) % 3], p[(i + 2) % 3]];
            sums[corner].add(p, axes, Vec3::from(normals[corner]));
        }
    }
    sums.into_iter()
        .zip(normals.iter().map(|n| Vec3::from(*n)))
        .map(|(sum, normal)| sum.tangent(normal))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A gently bent sheet, two units wide, unwrapped straight on, with v downward.
    struct Sheet {
        relief: Relief,
        normals: Vec<[f32; 3]>,
        tangents: Vec<[f32; 4]>,
    }
    const SIZE: u32 = 128;
    const CELLS: u32 = 16;

    fn sheet(bend: f32) -> Sheet {
        let (mut positions, mut normals, mut uvs, mut faces) =
            (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        for j in 0..=CELLS {
            for i in 0..=CELLS {
                let (u, v) = (i as f32 / CELLS as f32, j as f32 / CELLS as f32);
                let (x, y) = (u * 2.0 - 1.0, 1.0 - v * 2.0);
                positions.push([x, y, -bend * x * x]);
                normals.push(Vec3::new(2.0 * bend * x, 0.0, 1.0).normalize().to_array());
                uvs.push([u, v]);
                if i < CELLS && j < CELLS {
                    let a = j * (CELLS + 1) + i;
                    let b = a + CELLS + 1;
                    faces.extend([[a, b, a + 1], [a + 1, b, b + 1]]);
                }
            }
        }
        let indices = faces.concat().into_iter();
        let mesh = Arc::new(SurfaceMesh::new(&positions, &uvs, indices).unwrap());
        let tangents = tangents(&positions, &normals, &uvs, faces.iter().copied());
        let atlas = Arc::new(SurfaceAtlas::new(mesh, SIZE, SIZE).unwrap());
        Sheet {
            relief: Relief::new(atlas),
            normals,
            tangents,
        }
    }
    impl Sheet {
        fn normals(&self, height: impl Fn(Vec2) -> f32, region: Rectangle) -> Vec<Vec3> {
            let (x0, y0, w, h) = self.relief.reach(region);
            let place = |x: u32, y: u32| {
                let uv = (Vec2::new(x as f32, y as f32) + 0.5) / SIZE as f32;
                Vec2::new(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0)
            };
            let values = (y0..y0 + h)
                .flat_map(|y| (x0..x0 + w).map(move |x| (x, y)))
                .map(|(x, y)| height(place(x, y)))
                .collect();
            let heights = Heights {
                region: (x0, y0, w, h),
                values,
            };
            let vertices = Vertices {
                normals: &self.normals,
                tangents: &self.tangents,
            };
            assert!(self.relief.fits(&vertices));
            self.relief
                .normals(&vertices, &heights, region, Ground::Flat)
        }
    }

    #[test]
    fn a_painted_slope_tilts_the_normal_as_real_geometry_would() {
        let sheet = sheet(0.0);
        let all = (0, 0, SIZE, SIZE);
        // Rising to the right by 0.5 for each unit, and up the texture by 0.25.
        let tilted = sheet.normals(|p| p.x * 0.5 + p.y * 0.25, all);
        let expected = Vec3::new(-0.5, -0.25, 1.0).normalize();
        for (i, n) in tilted.iter().enumerate() {
            assert!((*n - expected).length() < 1e-3, "texel {i}: {n}");
        }
        assert!(sheet.normals(|_| 3.0, all).iter().all(|n| *n == Vec3::Z));
    }

    #[test]
    fn relief_on_a_bent_surface_adds_to_its_shading_normal() {
        let bend = 0.3;
        let sheet = sheet(bend);
        let region = (40, 30, 20, 10);
        let shown = sheet.normals(|p| 0.02 * (p.x * 9.0).sin(), region);
        for (i, local) in shown.iter().enumerate() {
            let x = region.0 as usize + i % region.2 as usize;
            let x = (x as f32 + 0.5) / SIZE as f32 * 2.0 - 1.0;
            let up = Vec3::new(2.0 * bend * x, 0.0, 1.0).normalize();
            let tangent = Vec3::new(1.0, 0.0, -2.0 * bend * x).normalize();
            let slope = 0.18 * (x * 9.0).cos() * tangent.x;
            let expected = (up - tangent * slope).normalize();
            let world = (tangent * local.x + Vec3::Y * local.y + up * local.z).normalize();
            assert!(world.angle_between(expected) < 0.02, "{world} {expected}");
        }
    }

    #[test]
    fn a_rectangle_shows_the_same_normals_as_the_whole() {
        let sheet = sheet(0.2);
        let height = |p: Vec2| 0.03 * (p.x * 20.0).sin() * (p.y * 13.0).cos();
        let whole = sheet.normals(height, (0, 0, SIZE, SIZE));
        let region = (30, 50, 32, 7);
        for (i, n) in sheet.normals(height, region).into_iter().enumerate() {
            let (x, y) = (
                region.0 + i as u32 % region.2,
                region.1 + i as u32 / region.2,
            );
            assert_eq!(n, whole[(y * SIZE + x) as usize]);
        }
    }

    #[test]
    fn height_is_added_or_brought_to_a_level() {
        let raise = HeightPaint {
            height: 0.5,
            level: false,
        };
        let level = HeightPaint {
            level: true,
            ..raise
        };
        assert_eq!(raise.over(1.0, 0.5), 1.25);
        assert_eq!(level.over(1.0, 0.5), 0.75);
        assert_eq!(raise.over(f32::NAN, 1.0), 0.0);
        assert!(!is_valid(&[0.0, f32::INFINITY]));
    }

    #[test]
    fn a_finer_surface_is_baked_where_it_lies() {
        // One square in the texture, as two triangles and as a fine grid.
        let corners = [Vec2::ZERO, Vec2::X, Vec2::ONE, Vec2::Y];
        let positions = corners.map(|c| c.extend(0.0).to_array());
        let place = |p: Vec2| p * 0.75 + 0.125;
        let uvs = corners.map(|c| place(c).to_array());
        let indices = [0, 1, 2, 0, 2, 3].into_iter();
        let mesh = SurfaceMesh::new(&positions, &uvs, indices).unwrap();
        let atlas = SurfaceAtlas::new(Arc::new(mesh), 32, 32).unwrap();
        let shape = |p: Vec2| p.x * 0.5 - p.y * 0.25;
        for cells in [3u32, 200] {
            let at = |v: u32| Vec2::new((v % (cells + 1)) as f32, (v / (cells + 1)) as f32);
            let at = |v: u32| at(v) / cells as f32;
            let count = (cells + 1) * (cells + 1);
            let heights: Vec<f32> = (0..count).map(|v| shape(at(v))).collect();
            let triangles: Vec<[u32; 3]> = (0..cells * cells)
                .flat_map(|i| {
                    let v = i / cells * (cells + 1) + i % cells;
                    let up = v + cells + 1;
                    [[v, v + 1, up + 1], [v, up + 1, up]]
                })
                .collect();
            let uvs: Vec<_> = triangles.iter().map(|t| t.map(|v| place(at(v)))).collect();
            let baked = bake(&atlas, &triangles, &uvs, &heights);
            for (i, h) in baked.iter().enumerate() {
                let uv = Vec2::new((i % 32) as f32 + 0.5, (i / 32) as f32 + 0.5) / 32.0;
                let p = (uv - 0.125) / 0.75;
                if p.min_element() >= 0.0 && p.max_element() <= 1.0 {
                    assert!((h - shape(p)).abs() < 0.01, "{cells} {p} {h}");
                }
            }
            assert_eq!(baked[0], 0.0);
        }
    }
}
