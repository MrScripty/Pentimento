//! Filling parts of an object, and coverage that follows its shape.
//!
//! Everything is decided on the object itself. The UV layout only says where the
//! answer is stored, so fills cross seams and masks show none.

use glam::{Mat3, Vec2, Vec3};

use crate::pixel_filter::likeness;
use crate::surface_bends::{Bends, face_normal};
use crate::surface_brush::{SurfaceAtlas, is_chart_border};
use crate::surface_mesh::{NO_FACE, SurfaceMesh, SurfacePoint};
use crate::threads;
use crate::tip::noise3;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FillArea {
    Object,
    /// Triangles connected through shared edges.
    Part,
    /// One island of the UV layout.
    Island,
    /// Connected triangles facing the same way.
    FlatSide,
    /// Connected texels that look alike, within a tolerance.
    Similar(f32),
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum SurfaceMaskKind {
    Edges,
    Cavities,
    Top,
    Height,
    Noise,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SurfaceMask {
    pub kind: SurfaceMaskKind,
    /// Reach in world units; patch size for noise.
    pub size: f32,
    pub amount: f32,
    pub contrast: f32,
    pub breakup: f32,
    pub invert: bool,
}

impl Default for SurfaceMask {
    fn default() -> Self {
        Self {
            kind: SurfaceMaskKind::Edges,
            size: 0.03,
            amount: 0.5,
            contrast: 0.5,
            breakup: 0.4,
            invert: false,
        }
    }
}

/// Evaluate every charted texel, in parallel. Texels off the object stay `NaN`.
pub fn map_texels(
    atlas: &SurfaceAtlas,
    faces: &[u32],
    value: impl Fn(u32, Vec3) -> f32 + Sync,
) -> Vec<f32> {
    let (width, height) = atlas.dimensions();
    let mut out = vec![f32::NAN; width as usize * height as usize];
    let workers = threads::for_work(faces.len(), 1);
    if workers == 1 {
        for &face in faces {
            atlas.visit_face(face, |t, w| out[t as usize] = value(face, w));
        }
        return out;
    }
    let share = faces.len().div_ceil(workers * 4).max(1);
    // Where charts overlap, the order of the triangles decides.
    let parts = threads::in_order(workers, faces.len().div_ceil(share), |part| {
        let mut texels = Vec::new();
        let start = part * share;
        for &face in &faces[start..(start + share).min(faces.len())] {
            atlas.visit_face(face, |t, w| texels.push((t, value(face, w))));
        }
        texels
    });
    for (texel, v) in parts.into_iter().flatten() {
        out[texel as usize] = v;
    }
    out
}

/// Where the object's own texels lie, without the border repeated around charts.
pub fn chart_coverage(atlas: &SurfaceAtlas) -> Vec<f32> {
    let (width, height) = atlas.dimensions();
    let mut out = vec![0.0; width as usize * height as usize];
    for face in 0..atlas.mesh().face_count() as u32 {
        atlas.visit_face(face, |t, _| out[t as usize] = 1.0);
    }
    for face in 0..atlas.mesh().face_count() as u32 {
        for (t, _) in atlas.gutter_texels(face) {
            out[t as usize] = 0.0;
        }
    }
    out
}

/// Repeat the border colours of every chart just outside it again, after an edit
/// that worked on the texture rather than on the object.
pub fn refresh_gutters(atlas: &SurfaceAtlas, pixels: &mut [[f32; 4]]) {
    let inside = chart_coverage(atlas);
    let (width, height) = atlas.dimensions();
    let mesh = atlas.mesh();
    for face in 0..mesh.face_count() as u32 {
        let Some(uv) = mesh.face_uvs(face) else {
            continue;
        };
        for (texel, w) in atlas.gutter_texels(face) {
            let at = uv[0] * w.x + uv[1] * w.y + uv[2] * w.z;
            let at = at * glam::Vec2::new(width as f32, height as f32) - 0.5;
            let (x, y) = (at.x.round() as i32, at.y.round() as i32);
            let (mut sum, mut weight) = ([0.0; 4], 0.0);
            for ny in y - 1..=y + 1 {
                for nx in x - 1..=x + 1 {
                    if nx < 0 || ny < 0 || nx >= width as i32 || ny >= height as i32 {
                        continue;
                    }
                    let n = ny as usize * width as usize + nx as usize;
                    let near = 1.5 - at.distance(glam::Vec2::new(nx as f32, ny as f32));
                    if inside[n] > 0.0 && near > 0.0 {
                        for c in 0..4 {
                            sum[c] += pixels[n][c] * near;
                        }
                        weight += near;
                    }
                }
            }
            if weight > 0.0 {
                pixels[texel as usize] = sum.map(|v| v / weight);
            }
        }
    }
}

/// Color of a texture between its texels.
fn between<const N: usize>(old: &[[f32; N]], (width, height): (u32, u32), uv: Vec2) -> [f32; N] {
    interpolate((width, height), uv, |i| old[i])
}

fn interpolate<const N: usize>(
    (width, height): (u32, u32),
    uv: Vec2,
    texel: impl Fn(usize) -> [f32; N],
) -> [f32; N] {
    let at = uv.clamp(Vec2::ZERO, Vec2::ONE) * Vec2::new(width as f32, height as f32) - 0.5;
    let (base, part) = (at.floor(), at - at.floor());
    let mut sum = [0.0; N];
    for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
        let x = (base.x as i32 + dx).clamp(0, width as i32 - 1) as usize;
        let y = (base.y as i32 + dy).clamp(0, height as i32 - 1) as usize;
        let k = (if dx == 1 { part.x } else { 1.0 - part.x })
            * (if dy == 1 { part.y } else { 1.0 - part.y });
        for (s, v) in sum.iter_mut().zip(texel(y * width as usize + x)) {
            *s += v * k;
        }
    }
    sum
}

/// The sampling footprint of one new texel. Shrinking a 65536 by 1 strip
/// needs 65536 horizontal taps and just one vertical tap.
#[derive(Clone, Copy)]
pub struct Resampler {
    source: (u32, u32),
    cell: Vec2,
    taps: glam::UVec2,
}

impl Resampler {
    pub fn new(source: (u32, u32), target: (u32, u32)) -> Option<Self> {
        let (w, h) = target;
        if !crate::valid_extent(source.0, source.1) || !crate::valid_extent(w, h) {
            return None;
        }
        Some(Self {
            source,
            cell: Vec2::new(1. / w as f32, 1. / h as f32),
            taps: glam::UVec2::new(source.0.div_ceil(w), source.1.div_ceil(h)),
        })
    }

    /// Read source values by linear index. For colors supply premultiplied
    /// linear components and quantize only after filtering.
    pub fn sample<const N: usize>(&self, at: Vec2, texel: impl Fn(usize) -> [f32; N]) -> [f32; N] {
        if self.taps == glam::UVec2::ONE {
            return interpolate(self.source, at, texel);
        }
        let mut sum = [0f64; N];
        for y in 0..self.taps.y {
            for x in 0..self.taps.x {
                let offset = (Vec2::new(x as f32, y as f32) + 0.5) / self.taps.as_vec2() - 0.5;
                let p = interpolate(self.source, at + offset * self.cell, &texel);
                for (s, v) in sum.iter_mut().zip(p) {
                    *s += f64::from(v);
                }
            }
        }
        let count = f64::from(self.taps.x) * f64::from(self.taps.y);
        sum.map(|v| (v / count) as f32)
    }
}

/// For every texel of `atlas`, the place in the layout of `source` that holds the
/// paint of the nearest point there. Texels off the surface get no finite place.
pub fn carry_map(source: &SurfaceMesh, atlas: &SurfaceAtlas) -> Vec<Vec2> {
    let mesh = atlas.mesh();
    let place = |face: u32| {
        let corners = mesh.face_positions(face);
        let mut found = Vec::new();
        atlas.visit_face(face, |texel, w| {
            let point = corners[0] * w.x + corners[1] * w.y + corners[2] * w.z;
            let nearest = source.closest_point(point, Mat3::IDENTITY, f32::INFINITY);
            if let Some(uv) = nearest.and_then(|p| source.uv(&p)) {
                found.push((texel, uv));
            }
        });
        found
    };
    let (width, height) = atlas.dimensions();
    let mut places = vec![Vec2::NAN; width as usize * height as usize];
    // Every part finds the nearest points of this many triangles.
    const PART: usize = 512;
    let faces = mesh.face_count();
    let threads = threads::for_work(places.len(), 1 << 14);
    let found = threads::in_order(threads, faces.div_ceil(PART), |part| {
        let part = part * PART..faces.min((part + 1) * PART);
        part.flat_map(|face| place(face as u32)).collect::<Vec<_>>()
    });
    for (texel, uv) in found.into_iter().flatten() {
        places[texel as usize] = uv;
    }
    places
}

/// Move a texture to the layout that `places` was made for.
pub fn carry<const N: usize>(places: &[Vec2], old: &[[f32; N]], width: u32) -> Vec<[f32; N]> {
    let height = (old.len() / width.max(1) as usize) as u32;
    let moved = places.iter().map(|uv| match uv.is_finite() {
        true => between(old, (width, height), *uv),
        false => [0.0; N],
    });
    moved.collect()
}

/// The same for a few texels, each with the place that its paint comes from. The others
/// stay as they are. `clean` makes a valid value of a mixed one.
pub fn carry_some<const N: usize>(
    moves: &[(u32, Vec2)],
    plane: &mut [[f32; N]],
    width: u32,
    clean: impl Fn([f32; N]) -> [f32; N],
) {
    let height = (plane.len() / width.max(1) as usize) as u32;
    let found = moves
        .iter()
        .map(|(_, uv)| clean(between(plane, (width, height), *uv)));
    let found: Vec<[f32; N]> = found.collect();
    for ((texel, _), value) in moves.iter().zip(found) {
        plane[*texel as usize] = value;
    }
}

/// Transfer a texture of the same object to an atlas of another size. `width` is
/// that of `old`.
pub fn resample<const N: usize>(
    atlas: &SurfaceAtlas,
    old: &[[f32; N]],
    width: u32,
) -> Vec<[f32; N]> {
    let (to_width, to_height) = atlas.dimensions();
    let mut out = vec![[0.0; N]; to_width as usize * to_height as usize];
    let height = (old.len() / width.max(1) as usize) as u32;
    if height == 0 {
        return out;
    }
    let Some(sampler) = Resampler::new((width, height), (to_width, to_height)) else {
        return out;
    };
    let mesh = atlas.mesh();
    for face in 0..mesh.face_count() as u32 {
        let Some(uv) = mesh.face_uvs(face) else {
            continue;
        };
        atlas.visit_face(face, |t, w| {
            let at = uv[0] * w.x + uv[1] * w.y + uv[2] * w.z;
            out[t as usize] = sampler.sample(at, |i| old[i]);
        });
    }
    out
}

fn all_faces(mesh: &SurfaceMesh) -> Vec<u32> {
    (0..mesh.face_count() as u32).collect()
}

/// Coverage of a fill started at `at`. `look` holds the colours to compare for
/// [`FillArea::Similar`].
pub fn fill_coverage(
    atlas: &SurfaceAtlas,
    linear: Mat3,
    area: FillArea,
    at: &SurfacePoint,
    look: &[[f32; 4]],
) -> Vec<f32> {
    let mesh = atlas.mesh();
    if at.face as usize >= mesh.face_count() {
        let (w, h) = atlas.dimensions();
        return vec![0.0; w as usize * h as usize];
    }
    let faces = match area {
        FillArea::Object => all_faces(mesh),
        FillArea::Part => connected(mesh, at.face, |_, _| true),
        FillArea::Island => connected(mesh, at.face, |face, edge| {
            !is_chart_border(mesh, face, edge)
        }),
        FillArea::FlatSide => {
            let first = face_normal(mesh, linear, at.face);
            connected(mesh, at.face, |face, edge| {
                face_normal(mesh, linear, mesh.neighbors(face)[edge]).dot(first) > 0.999
            })
        }
        FillArea::Similar(tolerance) => return similar(atlas, at, look, tolerance),
    };
    faces_coverage(atlas, &faces)
}

pub(super) fn object_coverage(atlas: &SurfaceAtlas) -> Vec<f32> {
    faces_coverage(atlas, &all_faces(atlas.mesh()))
}

fn faces_coverage(atlas: &SurfaceAtlas, faces: &[u32]) -> Vec<f32> {
    let mut out = map_texels(atlas, faces, |_, _| 1.0);
    for v in &mut out {
        if v.is_nan() {
            *v = 0.0;
        }
    }
    out
}

pub(crate) fn connected(
    mesh: &SurfaceMesh,
    start: u32,
    crosses: impl Fn(u32, usize) -> bool,
) -> Vec<u32> {
    let mut seen = vec![false; mesh.face_count()];
    seen[start as usize] = true;
    let mut found = vec![start];
    let mut i = 0;
    while i < found.len() {
        let face = found[i];
        i += 1;
        for (edge, next) in mesh.neighbors(face).into_iter().enumerate() {
            if next != NO_FACE && !seen[next as usize] && crosses(face, edge) {
                seen[next as usize] = true;
                found.push(next);
            }
        }
    }
    found
}

/// Spread over texels that look like the first one, stepping across UV seams
/// where the object itself is connected.
fn similar(atlas: &SurfaceAtlas, at: &SurfacePoint, look: &[[f32; 4]], tolerance: f32) -> Vec<f32> {
    let mesh = atlas.mesh();
    let (width, height) = atlas.dimensions();
    let count = width as usize * height as usize;
    let mut out = vec![0.0; count];
    let Some(uv) = mesh.uv(at).filter(|_| look.len() == count) else {
        return out;
    };
    // The triangle holding each texel, and the island holding each triangle.
    let mut owner = vec![NO_FACE; count];
    let mut inside = vec![false; count];
    for face in 0..mesh.face_count() as u32 {
        let mut last = 0;
        atlas.visit_face(face, |t, _| {
            owner[t as usize] = face;
            last += 1;
        });
        let gutter = atlas.gutter_texels(face).count();
        let mut i = 0;
        atlas.visit_face(face, |t, _| {
            if i < last - gutter {
                inside[t as usize] = true;
            }
            i += 1;
        });
    }
    let mut island = vec![NO_FACE; mesh.face_count()];
    for face in 0..mesh.face_count() as u32 {
        if island[face as usize] == NO_FACE {
            for f in connected(mesh, face, |f, e| !is_chart_border(mesh, f, e)) {
                island[f as usize] = face;
            }
        }
    }
    let texel_at = |uv: glam::Vec2| {
        let x = (uv.x * width as f32).clamp(0.0, width as f32 - 1.0) as u32;
        let y = (uv.y * height as f32).clamp(0.0, height as f32 - 1.0) as u32;
        (y * width + x) as usize
    };
    let start = texel_at(uv);
    let seed = look[start];
    let mut open = vec![start];
    out[start] = 1.0;
    let visit = |t: usize, out: &mut Vec<f32>, open: &mut Vec<usize>| {
        if out[t] == 0.0 && inside[t] && likeness(look[t], seed, tolerance) > 0.0 {
            out[t] = 1.0;
            open.push(t);
        }
    };
    while let Some(t) = open.pop() {
        let face = owner[t];
        if face == NO_FACE {
            continue;
        }
        let (x, y) = (t as u32 % width, t as u32 / width);
        let mut border = false;
        for (nx, ny) in [
            (x.wrapping_sub(1), y),
            (x + 1, y),
            (x, y.wrapping_sub(1)),
            (x, y + 1),
        ] {
            if nx >= width || ny >= height {
                border = true;
                continue;
            }
            let n = (ny * width + nx) as usize;
            if inside[n]
                && owner[n] != NO_FACE
                && island[owner[n] as usize] == island[face as usize]
            {
                visit(n, &mut out, &mut open);
            } else {
                border = true;
            }
        }
        if !border {
            continue;
        }
        // The seam may belong to this triangle or to one right beside it.
        let center = glam::Vec2::new(
            (x as f32 + 0.5) / width as f32,
            (y as f32 + 0.5) / height as f32,
        );
        let near = 2.0 / width.min(height) as f32;
        for f in std::iter::once(face).chain(mesh.neighbors(face)) {
            if f == NO_FACE {
                continue;
            }
            for edge in 0..3 {
                let next = mesh.neighbors(f)[edge];
                if next == NO_FACE || !is_chart_border(mesh, f, edge) {
                    continue;
                }
                let (Some(here), Some(there)) = (mesh.face_uvs(f), mesh.face_uvs(next)) else {
                    continue;
                };
                let (a, b) = (here[edge], here[(edge + 1) % 3]);
                let along =
                    ((center - a).dot(b - a) / (b - a).length_squared().max(1e-20)).clamp(0.0, 1.0);
                if a.lerp(b, along).distance(center) > near {
                    continue;
                }
                let ids = mesh.triangle(f);
                let other = mesh.triangle(next);
                let find = |v: u32| other.iter().position(|o| *o == v);
                let (Some(i), Some(j)) = (find(ids[edge]), find(ids[(edge + 1) % 3])) else {
                    continue;
                };
                let middle = (there[0] + there[1] + there[2]) / 3.0;
                let at = there[i].lerp(there[j], along);
                // One texel in, so the step lands inside the other chart.
                let inward = (middle - at).clamp_length_max(1.0 / width.min(height) as f32);
                visit(texel_at(at + inward), &mut out, &mut open);
            }
        }
    }
    // Filtering reads the texels just outside a chart, so they follow it.
    let solid = out.clone();
    for face in 0..mesh.face_count() as u32 {
        for (t, _) in atlas.gutter_texels(face) {
            let (x, y) = (t % width, t / width);
            let covered = (y.saturating_sub(2)..=(y + 2).min(height - 1)).any(|ny| {
                (x.saturating_sub(2)..=(x + 2).min(width - 1)).any(|nx| {
                    let n = (ny * width + nx) as usize;
                    solid[n] > 0.0 && island[owner[n] as usize] == island[face as usize]
                })
            });
            if covered {
                out[t as usize] = 1.0;
            }
        }
    }
    out
}

/// Coverage that follows the object's shape, for every texel.
pub fn mask_coverage(atlas: &SurfaceAtlas, linear: Mat3, mask: &SurfaceMask) -> Vec<f32> {
    let mesh = atlas.mesh();
    let size = mask.size.max(1.0e-5);
    let shape = match mask.kind {
        SurfaceMaskKind::Edges => Some(1.0),
        SurfaceMaskKind::Cavities => Some(-1.0),
        _ => None,
    }
    .map(|side| {
        let bends = Bends::new(mesh, linear);
        (bends.within(mesh, size, side), bends)
    });
    let normals = (mask.kind == SurfaceMaskKind::Top).then(|| vertex_normals(mesh, linear));
    let heights: Vec<f32> = (0..mesh.vertex_count() as u32)
        .map(|v| (linear * mesh.position(v)).y)
        .collect();
    let low = heights.iter().copied().fold(f32::INFINITY, f32::min);
    let high = heights.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    // Breakup needs its own scale; for noise it adds finer patches.
    let grain = size
        * if mask.kind == SurfaceMaskKind::Noise {
            0.35
        } else {
            0.8
        };
    let threshold = 1.0 - mask.amount.clamp(0.0, 1.0);
    let width = 1.0 - mask.contrast.clamp(0.0, 1.0) * 0.96;
    let mut out = map_texels(atlas, &all_faces(mesh), |face, w| {
        let p = mesh.face_positions(face).map(|p| linear * p);
        let at = p[0] * w.x + p[1] * w.y + p[2] * w.z;
        let value = match mask.kind {
            SurfaceMaskKind::Edges | SurfaceMaskKind::Cavities => shape
                .as_ref()
                .map_or(0.0, |(near, bends)| near.value(bends, mesh, face, w, at)),
            SurfaceMaskKind::Top => {
                let flat = face_normal(mesh, linear, face);
                let ids = mesh.triangle(face);
                let corner = |c: usize| {
                    let n = normals.as_ref().map_or(flat, |n| n[ids[c] as usize]);
                    // Hard edges keep the side's own direction.
                    if n.dot(flat) > 0.75 { n } else { flat }
                };
                let n = corner(0) * w.x + corner(1) * w.y + corner(2) * w.z;
                n.normalize_or(flat).y.max(0.0)
            }
            SurfaceMaskKind::Height => (at.y - low) / (high - low).max(1.0e-9),
            SurfaceMaskKind::Noise => {
                let n = noise3(at / size + 7.0) * 0.65 + noise3(at / size * 2.7 + 3.0) * 0.35;
                ((n - 0.5) * 1.7 + 0.5).clamp(0.0, 1.0)
            }
        };
        let rough = noise3(at / grain + 19.0) * 0.6 + noise3(at / grain * 3.1) * 0.4 - 0.5;
        // Nothing at all to find stays bare however much is asked for.
        let present = (value * 20.0).min(1.0);
        let v = value + rough * mask.breakup * 1.2 * present;
        // The ends of `amount` mean nothing and everything.
        let t = threshold * (1.0 + width) - width * 0.5;
        let k = ((v - t) / width.max(0.02) + 0.5).clamp(0.0, 1.0);
        let k = k * k * (3.0 - 2.0 * k) * present;
        if mask.invert { 1.0 - k } else { k }
    });
    for v in &mut out {
        if v.is_nan() {
            *v = 0.0;
        }
    }
    out
}

pub(crate) fn vertex_normals(mesh: &SurfaceMesh, linear: Mat3) -> Vec<Vec3> {
    let mut out = vec![Vec3::ZERO; mesh.vertex_count()];
    for face in 0..mesh.face_count() as u32 {
        let p = mesh.face_positions(face).map(|p| linear * p);
        let n = (p[1] - p[0]).cross(p[2] - p[0]);
        for v in mesh.triangle(face) {
            out[v as usize] += n;
        }
    }
    for n in &mut out {
        *n = n.normalize_or_zero();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::surface_mesh::fixtures;
    use std::sync::Arc;

    fn point(mesh: &SurfaceMesh, at: Vec3) -> SurfacePoint {
        mesh.closest_point(at, Mat3::IDENTITY, f32::INFINITY)
            .unwrap()
    }
    fn value(atlas: &SurfaceAtlas, coverage: &[f32], at: Vec3) -> f32 {
        let uv = atlas.mesh().uv(&point(atlas.mesh(), at)).unwrap();
        let (w, h) = atlas.dimensions();
        let x = ((uv.x * w as f32) as u32).min(w - 1);
        let y = ((uv.y * h as f32) as u32).min(h - 1);
        coverage[(y * w + x) as usize]
    }

    #[test]
    fn fill_areas_follow_the_object() {
        let mesh = Arc::new(fixtures::cube());
        let atlas = SurfaceAtlas::new(mesh.clone(), 128, 128).unwrap();
        let clear = vec![[0.0; 4]; 128 * 128];
        let top = point(&mesh, Vec3::new(0.1, 0.5, 0.1));
        let (on_top, on_side) = (Vec3::new(-0.3, 0.5, 0.2), Vec3::new(0.5, 0.1, 0.0));
        let fill = |area| fill_coverage(&atlas, Mat3::IDENTITY, area, &top, &clear);
        for area in [FillArea::FlatSide, FillArea::Island] {
            let c = fill(area);
            assert_eq!(value(&atlas, &c, on_top), 1.0, "{area:?}");
            assert_eq!(value(&atlas, &c, on_side), 0.0, "{area:?}");
        }
        for area in [FillArea::Part, FillArea::Object, FillArea::Similar(0.1)] {
            let c = fill(area);
            for at in [
                on_top,
                on_side,
                Vec3::new(0.0, -0.5, 0.2),
                Vec3::new(0.1, 0.1, -0.5),
            ] {
                assert_eq!(value(&atlas, &c, at), 1.0, "{area:?} {at}");
            }
        }
    }

    #[test]
    fn a_narrow_image_takes_only_the_needed_taps_along_each_axis() {
        for size in [(65_536, 1), (1, 65_536)] {
            let sampler = Resampler::new(size, (1, 1)).unwrap();
            let calls = std::cell::Cell::new(0);
            let [average] = sampler.sample(Vec2::splat(0.5), |i| {
                calls.set(calls.get() + 1);
                [(i & 1) as f32]
            });
            assert_eq!(calls.get(), 4 * 65_536);
            assert!((average - 0.5).abs() < 1e-6);
        }
        assert!(Resampler::new((1, 2), (0, 1)).is_none());
    }

    #[test]
    fn resizing_keeps_the_picture_on_the_object() {
        let mesh = Arc::new(fixtures::cube());
        let small = SurfaceAtlas::new(mesh.clone(), 128, 128).unwrap();
        let picture = |atlas: &SurfaceAtlas| {
            let mut out = vec![
                [0.0f32; 4];
                {
                    let (w, h) = atlas.dimensions();
                    (w * h) as usize
                }
            ];
            for face in 0..mesh.face_count() as u32 {
                let p = mesh.face_positions(face);
                atlas.visit_face(face, |t, w| {
                    let at = p[0] * w.x + p[1] * w.y + p[2] * w.z + 0.5;
                    out[t as usize] = [at.x, at.y, at.z, 1.0];
                });
            }
            out
        };
        let old = picture(&small);
        for size in [64, 256] {
            let atlas = SurfaceAtlas::new(mesh.clone(), size, size).unwrap();
            let expected = picture(&atlas);
            let resized = resample(&atlas, &old, 128);
            for (a, b) in resized.iter().zip(&expected) {
                for c in 0..4 {
                    assert!((a[c] - b[c]).abs() < 0.03, "{size}: {a:?} {b:?}");
                }
            }
        }
        // Filters leave the repeated border behind; refreshing brings it back.
        let mut stale = old.clone();
        let inside = chart_coverage(&small);
        for (p, k) in stale.iter_mut().zip(&inside) {
            if *k == 0.0 {
                *p = [0.0; 4];
            }
        }
        refresh_gutters(&small, &mut stale);
        for (a, b) in stale.iter().zip(&old) {
            for c in 0..4 {
                assert!((a[c] - b[c]).abs() < 0.03, "{a:?} {b:?}");
            }
        }
    }

    #[test]
    fn a_similar_fill_stops_at_painted_lines_across_seams() {
        let mesh = Arc::new(fixtures::cube());
        let atlas = SurfaceAtlas::new(mesh.clone(), 256, 256).unwrap();
        // A painted ring around the cube at y = 0 parts the top from the bottom.
        let ring = map_texels(&atlas, &all_faces(&mesh), |face, w| {
            let p = mesh.face_positions(face);
            let y = p[0].y * w.x + p[1].y * w.y + p[2].y * w.z;
            if y.abs() < 0.06 { 1.0 } else { 0.0 }
        });
        let look: Vec<[f32; 4]> = ring
            .iter()
            .map(|r| {
                if *r > 0.0 {
                    [1.0, 0.0, 0.0, 1.0]
                } else {
                    [0.0; 4]
                }
            })
            .collect();
        let start = point(&mesh, Vec3::new(0.1, 0.5, 0.1));
        let c = fill_coverage(
            &atlas,
            Mat3::IDENTITY,
            FillArea::Similar(0.1),
            &start,
            &look,
        );
        for side in [Vec3::X, Vec3::NEG_X, Vec3::Z, Vec3::NEG_Z] {
            assert_eq!(value(&atlas, &c, side * 0.5 + Vec3::Y * 0.3), 1.0, "{side}");
            assert_eq!(value(&atlas, &c, side * 0.5), 0.0, "{side}");
            assert_eq!(value(&atlas, &c, side * 0.5 - Vec3::Y * 0.3), 0.0, "{side}");
        }
        assert_eq!(value(&atlas, &c, Vec3::new(0.0, -0.5, 0.0)), 0.0);
    }

    #[test]
    fn masks_find_edges_tops_and_heights() {
        let mesh = Arc::new(fixtures::cube());
        let atlas = SurfaceAtlas::new(mesh, 256, 256).unwrap();
        let mask = SurfaceMask {
            kind: SurfaceMaskKind::Edges,
            size: 0.1,
            amount: 0.6,
            contrast: 0.5,
            breakup: 0.0,
            invert: false,
        };
        let at = |mask: &SurfaceMask, p: Vec3| {
            value(&atlas, &mask_coverage(&atlas, Mat3::IDENTITY, mask), p)
        };
        let (edge, middle) = (Vec3::new(0.49, 0.5, 0.0), Vec3::new(0.05, 0.5, 0.05));
        assert!(at(&mask, edge) > 0.9 && at(&mask, middle) == 0.0);
        let inverted = SurfaceMask {
            invert: true,
            ..mask
        };
        assert!(at(&inverted, edge) < 0.1 && at(&inverted, middle) == 1.0);
        // A cube has no creases to collect dirt.
        let creases = SurfaceMask {
            kind: SurfaceMaskKind::Cavities,
            amount: 1.0,
            ..mask
        };
        assert_eq!(at(&creases, edge), 0.0);
        let top = SurfaceMask {
            kind: SurfaceMaskKind::Top,
            ..mask
        };
        assert!(at(&top, middle) > 0.9);
        assert_eq!(at(&top, Vec3::new(0.5, 0.1, 0.0)), 0.0);
        let height = SurfaceMask {
            kind: SurfaceMaskKind::Height,
            amount: 0.5,
            contrast: 0.8,
            ..mask
        };
        assert!(at(&height, Vec3::new(0.5, 0.4, 0.0)) > 0.95);
        assert!(at(&height, Vec3::new(0.5, -0.4, 0.0)) < 0.05);
        let noise = SurfaceMask {
            kind: SurfaceMaskKind::Noise,
            ..mask
        };
        let c = mask_coverage(&atlas, Mat3::IDENTITY, &noise);
        assert!(c.iter().any(|v| *v > 0.9) && c.iter().any(|v| *v == 0.0));
        assert!(c.iter().all(|v| (0.0..=1.0).contains(v)));
    }

    #[test]
    fn a_smooth_ball_has_no_edges_until_the_reach_is_its_own_size() {
        let mesh = Arc::new(fixtures::sphere(0.5, 64, 32));
        let atlas = SurfaceAtlas::new(mesh, 256, 128).unwrap();
        let mask = |size| SurfaceMask {
            kind: SurfaceMaskKind::Edges,
            size,
            amount: 0.6,
            contrast: 0.5,
            breakup: 0.0,
            invert: false,
        };
        let c = mask_coverage(&atlas, Mat3::IDENTITY, &mask(0.02));
        assert!(c.iter().all(|v| *v < 0.05));
        let c = mask_coverage(&atlas, Mat3::IDENTITY, &mask(0.6));
        assert!(value(&atlas, &c, Vec3::new(0.5, 0.0, 0.0)) > 0.5);
    }
}
