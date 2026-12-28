//! Brush that paints directly on a 3D surface.
//!
//! Dabs are laid flat on the object with `surface_patch` and every
//! atlas texel under them is evaluated at its own place on the brush. The UV
//! layout therefore decides only where paint is stored, never the shape of the
//! stroke, and strokes continue across UV seams.

use glam::{DVec2, DVec3, Mat3, Vec2, Vec3};
use std::sync::Arc;

use crate::brush::BrushPreset;
use crate::stroke_paint::BrushTexel;
use crate::surface_mesh::{NO_FACE, SurfaceMesh, SurfacePoint};
use crate::surface_patch::PatchSolver;
use crate::threads;
use crate::tip::{BrushRandom, DabShape, DabVariation, grain};

/// Scene units per unit of brush size. One scene unit is a metre, so brush sizes
/// on 3D surfaces read as centimetres and mean the same on every object.
pub const SURFACE_BRUSH_UNIT: f32 = 0.01;

/// Texels painted beyond a chart border. Bilinear filtering reads one texel past
/// the border; the second keeps that safe at glancing footprints.
const GUTTER: f64 = 2.0;

struct GutterTexel {
    texel: u32,
    weights: Vec3,
}

/// Where a mesh's surface lies in its paint atlas.
pub struct SurfaceAtlas {
    mesh: Arc<SurfaceMesh>,
    width: u32,
    height: u32,
    /// Texels outside every chart that filtering can still read, by triangle.
    gutter_start: Vec<u32>,
    gutter: Vec<GutterTexel>,
}

/// Triangles that a thread looks at in one go.
const PART: usize = 4096;

/// Nearest charted point for each empty texel close to a border: distance in texels,
/// triangle and place on it.
type Nearest = std::collections::HashMap<u32, (f64, u32, Vec3)>;

/// Find the empty texels close to the chart borders of one triangle.
fn border_texels(
    mesh: &SurfaceMesh,
    face: u32,
    (width, height): (u32, u32),
    inside: &[bool],
    nearest: &mut Nearest,
) {
    let borders = [0, 1, 2].map(|edge| is_chart_border(mesh, face, edge));
    if borders == [false; 3] {
        return;
    }
    let Some(map) = TexelMap::new(mesh, face, width, height) else {
        return;
    };
    for edge in (0..3).filter(|edge| borders[*edge]) {
        let (a, b) = (map.corners[edge], map.corners[(edge + 1) % 3]);
        let pad = DVec2::splat(GUTTER);
        for_texels(
            a.min(b) - pad,
            a.max(b) + pad,
            width,
            height,
            |x, y, center| {
                let texel = y * width + x;
                if inside[texel as usize] {
                    return;
                }
                let ab = b - a;
                let length = ab.length_squared();
                let t = if length > 0.0 {
                    ((center - a).dot(ab) / length).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let distance = center.distance(a + ab * t);
                if distance > GUTTER || nearest.get(&texel).is_some_and(|n| n.0 <= distance) {
                    return;
                }
                let mut weights = Vec3::ZERO;
                weights[edge] = 1.0 - t as f32;
                weights[(edge + 1) % 3] = t as f32;
                nearest.insert(texel, (distance, face, weights));
            },
        );
    }
}

impl SurfaceAtlas {
    /// Returns `None` when the mesh has no UVs or the atlas is empty.
    pub fn new(mesh: Arc<SurfaceMesh>, width: u32, height: u32) -> Option<Self> {
        if !mesh.has_uvs() || !crate::valid_extent(width, height) {
            return None;
        }
        let work = width as usize * height as usize + mesh.face_count();
        Some(Self::laid_out(
            mesh,
            (width, height),
            threads::for_work(work, 1 << 16),
            PART,
        ))
    }

    /// The same, with `per_part` triangles in each job of the threads.
    fn laid_out(
        mesh: Arc<SurfaceMesh>,
        (width, height): (u32, u32),
        threads: usize,
        per_part: usize,
    ) -> Self {
        let faces = mesh.face_count();
        let part = |part: usize| (part * per_part) as u32..faces.min((part + 1) * per_part) as u32;
        let covered = threads::in_order(threads, faces.div_ceil(per_part), |i| {
            let mut texels = Vec::new();
            for face in part(i) {
                let Some(map) = TexelMap::new(&mesh, face, width, height) else {
                    continue;
                };
                let (min, max) = map.bounds();
                for_texels(min, max, width, height, |x, y, center| {
                    if map.contains(map.weights(center)) {
                        texels.push(y * width + x);
                    }
                });
            }
            texels
        });
        let mut inside = vec![false; width as usize * height as usize];
        for texel in covered.into_iter().flatten() {
            inside[texel as usize] = true;
        }
        let found = threads::in_order(threads, faces.div_ceil(per_part), |i| {
            let mut nearest = Nearest::new();
            for face in part(i) {
                border_texels(&mesh, face, (width, height), &inside, &mut nearest);
            }
            nearest
        });
        let mut found = found.into_iter();
        let mut nearest = found.next().unwrap_or_default();
        for (texel, point) in found.flatten() {
            // Of two equally near points the one of the first triangle stays.
            let known = nearest.entry(texel).or_insert(point);
            if point.0 < known.0 {
                *known = point;
            }
        }
        let mut gutter: Vec<_> = nearest
            .into_iter()
            .map(|(texel, (_, face, weights))| (face, GutterTexel { texel, weights }))
            .collect();
        gutter.sort_unstable_by_key(|(face, g)| (*face, g.texel));
        let mut gutter_start = vec![0u32; mesh.face_count() + 1];
        for (face, _) in &gutter {
            gutter_start[*face as usize + 1] += 1;
        }
        for i in 1..gutter_start.len() {
            gutter_start[i] += gutter_start[i - 1];
        }
        Self {
            mesh,
            width,
            height,
            gutter_start,
            gutter: gutter.into_iter().map(|(_, g)| g).collect(),
        }
    }

    pub fn mesh(&self) -> &Arc<SurfaceMesh> {
        &self.mesh
    }
    pub fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }
    fn gutter(&self, face: u32) -> &[GutterTexel] {
        let f = face as usize;
        &self.gutter[self.gutter_start[f] as usize..self.gutter_start[f + 1] as usize]
    }

    /// Every texel of one triangle with its corner weights, then the texels just
    /// outside its chart with those of the border point each one repeats.
    pub fn visit_face(&self, face: u32, mut visit: impl FnMut(u32, Vec3)) {
        self.visit_inside(face, &mut visit);
        for g in self.gutter(face) {
            visit(g.texel, g.weights);
        }
    }

    /// Corner weights of a triangle at the centres of texels.
    pub(crate) fn weights(&self, face: u32) -> TexelWeights {
        TexelWeights(TexelMap::new(&self.mesh, face, self.width, self.height))
    }

    /// Every texel whose centre lies in one triangle, with its corner weights.
    pub fn visit_inside(&self, face: u32, mut visit: impl FnMut(u32, Vec3)) {
        let Some(map) = TexelMap::new(&self.mesh, face, self.width, self.height) else {
            return;
        };
        let (min, max) = map.bounds();
        for_texels(min, max, self.width, self.height, |x, y, center| {
            let weights = map.weights(center);
            if map.contains(weights) {
                visit(y * self.width + x, weights.as_vec3());
            }
        });
    }

    /// Texels just outside this triangle's chart, with the corner weights of the
    /// border point each one repeats. For tools that fill whole atlases.
    pub fn gutter_texels(&self, face: u32) -> impl Iterator<Item = (u32, Vec3)> + '_ {
        self.gutter(face).iter().map(|g| (g.texel, g.weights))
    }
}

pub(crate) fn is_chart_border(mesh: &SurfaceMesh, face: u32, edge: usize) -> bool {
    let neighbor = mesh.neighbors(face)[edge];
    if neighbor == NO_FACE {
        return true;
    }
    let (Some(uv), Some(other)) = (mesh.face_uvs(face), mesh.face_uvs(neighbor)) else {
        return true;
    };
    let (ids, other_ids) = (mesh.triangle(face), mesh.triangle(neighbor));
    [edge, (edge + 1) % 3].into_iter().any(|c| {
        !(0..3).any(|o| other_ids[o] == ids[c] && other[o].distance_squared(uv[c]) < 1e-12)
    })
}

/// Finds the corner weights of one triangle for one texel after the other.
#[derive(Default)]
pub(crate) struct TexelWeights(Option<TexelMap>);
impl TexelWeights {
    /// All zero for a triangle without a place in the texture.
    pub(crate) fn at(&self, x: u32, y: u32) -> Vec3 {
        let center = DVec2::new(x as f64 + 0.5, y as f64 + 0.5);
        let map = self.0.as_ref();
        map.map_or(Vec3::ZERO, |map| map.weights(center).as_vec3())
    }
}

/// Affine relation between one triangle's texels and its corner weights.
struct TexelMap {
    corners: [DVec2; 3],
    /// Reciprocal of twice the signed texel area.
    inverse_area: f64,
}
impl TexelMap {
    fn new(mesh: &SurfaceMesh, face: u32, width: u32, height: u32) -> Option<Self> {
        let size = DVec2::new(width as f64, height as f64);
        // UV (0, 0) is the first texel of the first row, as the renderer samples.
        let corners = mesh.face_uvs(face)?.map(|uv| uv.as_dvec2() * size);
        if corners.iter().any(|c| !c.is_finite()) {
            return None;
        }
        let area = (corners[1] - corners[0]).perp_dot(corners[2] - corners[0]);
        (area.abs() > 1.0e-9).then_some(Self {
            corners,
            inverse_area: area.recip(),
        })
    }
    fn weights(&self, texel: DVec2) -> DVec3 {
        let [a, b, c] = self.corners;
        let v = (texel - a).perp_dot(c - a) * self.inverse_area;
        let w = (b - a).perp_dot(texel - a) * self.inverse_area;
        DVec3::new(1.0 - v - w, v, w)
    }
    fn contains(&self, weights: DVec3) -> bool {
        weights.min_element() >= -1.0e-7
    }
    fn bounds(&self) -> (DVec2, DVec2) {
        let [a, b, c] = self.corners;
        (a.min(b).min(c), a.max(b).max(c))
    }
}

fn for_texels(
    min: DVec2,
    max: DVec2,
    width: u32,
    height: u32,
    mut visit: impl FnMut(u32, u32, DVec2),
) {
    // Texel centres sit at half-integers.
    let x0 = (min.x - 0.5).ceil().max(0.0) as u32;
    let y0 = (min.y - 0.5).ceil().max(0.0) as u32;
    let x1 = (max.x - 0.5).floor().min(width as f64 - 1.0);
    let y1 = (max.y - 0.5).floor().min(height as f64 - 1.0);
    if x1 < 0.0 || y1 < 0.0 {
        return;
    }
    for y in y0..=y1 as u32 {
        for x in x0..=x1 as u32 {
            visit(x, y, DVec2::new(x as f64 + 0.5, y as f64 + 0.5));
        }
    }
}

/// One dab, in world units.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SurfaceDab {
    pub center: SurfacePoint,
    pub radius: f32,
    /// World direction of the brush's x axis; only its part along the surface counts.
    pub axis: Vec3,
    /// A mirrored copy, whose y axis runs the other way.
    pub mirrored: bool,
    pub shape: DabShape,
    pub variation: DabVariation,
    /// Texture fixed to the object: strength, and grain size in world units.
    pub grain: (f32, f32),
}

/// Finds the atlas texels under a dab and their places on the brush.
#[derive(Default)]
pub struct SurfaceBrush {
    solver: PatchSolver,
    /// One more than each texel's place in `texels`; zero when not covered.
    slots: Vec<u32>,
    texels: Vec<BrushTexel>,
}

/// Rough cost of a dab in texel visits above which threads pay for themselves.
const PARALLEL_WORK: usize = 40_000;

impl SurfaceBrush {
    /// Texels covered by a dab. Each appears once even if charts overlap.
    pub fn cover(&mut self, atlas: &SurfaceAtlas, linear: Mat3, dab: &SurfaceDab) -> &[BrushTexel] {
        for t in self.texels.drain(..) {
            self.slots[t.index as usize] = 0;
        }
        if !(dab.radius > 0.0) {
            return &self.texels;
        }
        let slots = atlas.width as usize * atlas.height as usize;
        if self.slots.len() != slots {
            // Zeroed memory costs nothing before it is used, and a dab uses little of it.
            self.slots = vec![0; slots];
        }
        // The antialiased rim reaches slightly past the radius.
        let reach = dab.radius * dab.shape.reach() * 1.05;
        self.solver
            .solve(&atlas.mesh, linear, &dab.center, reach, dab.axis);
        let Self {
            solver,
            slots,
            texels,
        } = self;
        let mut merge = |t: BrushTexel| {
            let slot = &mut slots[t.index as usize];
            if *slot == 0 {
                texels.push(t);
                *slot = texels.len() as u32;
            } else if texels[*slot as usize - 1].coverage < t.coverage {
                texels[*slot as usize - 1] = t;
            }
        };
        let faces = solver.faces();
        let area = std::f64::consts::PI * (dab.radius as f64).powi(2);
        let texel = texel_size(atlas, linear, dab.center.face).unwrap_or(f64::INFINITY);
        let work = area / (texel * texel) + faces.len() as f64 * 8.0;
        let threads = threads::for_work(work as usize, PARALLEL_WORK);
        if threads == 1 {
            rasterize(atlas, solver, linear, dab, faces, &mut merge);
        } else {
            // Small shares keep one crowded chart from holding up the rest.
            let shares: Vec<_> = faces
                .chunks(faces.len().div_ceil(threads * 4).max(1))
                .collect();
            let found = threads::in_order(threads, shares.len(), |i| {
                let mut out = Vec::new();
                rasterize(atlas, solver, linear, dab, shares[i], &mut |t| out.push(t));
                out
            });
            found.into_iter().flatten().for_each(merge);
        }
        &self.texels
    }
}

/// World size of one texel on a triangle.
fn texel_size(atlas: &SurfaceAtlas, linear: Mat3, face: u32) -> Option<f64> {
    let map = TexelMap::new(&atlas.mesh, face, atlas.width, atlas.height)?;
    let p = atlas.mesh.face_positions(face).map(|p| linear * p);
    let world_area = (p[1] - p[0]).cross(p[2] - p[0]).length() as f64;
    Some((world_area * map.inverse_area.abs()).sqrt())
}

fn rasterize(
    atlas: &SurfaceAtlas,
    solver: &PatchSolver,
    linear: Mat3,
    dab: &SurfaceDab,
    faces: &[u32],
    found: &mut impl FnMut(BrushTexel),
) {
    let mesh = &atlas.mesh;
    let radius = dab.radius as f64;
    let flip = if dab.mirrored { -1.0 } else { 1.0 };
    for &face in faces {
        let Some(map) = TexelMap::new(mesh, face, atlas.width, atlas.height) else {
            continue;
        };
        let p = mesh.face_positions(face).map(|p| linear * p);
        let world_area = (p[1] - p[0]).cross(p[2] - p[0]).length() as f64;
        // World size of one texel here, for an antialiased rim.
        let texel_size = (world_area * map.inverse_area.abs()).sqrt();
        let edge = (texel_size / radius) as f32;
        let mut add = |texel: u32, weights: DVec3| {
            let Some(sample) = solver.sample(face, weights) else {
                return;
            };
            let place = (sample.position / radius).as_vec2() * Vec2::new(1.0, flip);
            let distance = (sample.distance / radius) as f32;
            let mut coverage = dab.shape.coverage(place, distance, edge);
            if coverage <= 0.0 {
                return;
            }
            let (strength, size) = dab.grain;
            if strength > 0.0 && size > 0.0 {
                let w = weights.as_vec3();
                coverage *= grain((p[0] * w.x + p[1] * w.y + p[2] * w.z) / size, strength);
            }
            found(BrushTexel {
                index: texel,
                coverage,
                position: place,
            });
        };
        // Restrict large triangles to the part the brush can reach.
        let reach = radius * dab.shape.reach() as f64 + texel_size;
        let (mut min, mut max) = (DVec2::INFINITY, DVec2::NEG_INFINITY);
        for view in solver.views(face) {
            let (low, high) = view.texel_bounds(&map.corners, reach);
            min = min.min(low);
            max = max.max(high);
        }
        let (face_min, face_max) = map.bounds();
        for_texels(
            min.max(face_min),
            max.min(face_max),
            atlas.width,
            atlas.height,
            |x, y, center| {
                let weights = map.weights(center);
                if map.contains(weights) {
                    add(y * atlas.width + x, weights);
                }
            },
        );
        for g in atlas.gutter(face) {
            add(g.texel, g.weights.as_dvec3());
        }
    }
}

/// Places dabs at even distances along the surface.
#[derive(Clone, Debug, Default)]
pub struct SurfaceStroke {
    last: Option<(SurfacePoint, f32)>,
    /// Distance travelled since the last dab.
    travelled: f32,
    /// Brush axis carried along the path, so the tip never spins by itself.
    axis: Vec3,
    random: BrushRandom,
    /// First dab of a tip that turns with the stroke, held until it has a direction.
    waiting: Option<(SurfacePoint, f32)>,
}

impl SurfaceStroke {
    /// Start a stroke whose tip is upright along `axis`, usually the view's x axis.
    pub fn new(axis: Vec3) -> Self {
        Self {
            axis,
            ..Default::default()
        }
    }

    /// Choose a repeatable random sequence for textured and scattered tips.
    pub fn with_seed(axis: Vec3, seed: u32) -> Self {
        Self {
            random: BrushRandom::seeded(seed),
            ..Self::new(axis)
        }
    }

    /// Lift the brush: the next input starts with a fresh dab.
    pub fn lift(&mut self) {
        self.last = None;
        self.travelled = 0.0;
        self.waiting = None;
    }

    /// The dab of a tap too short to have a direction.
    pub fn settle(
        &mut self,
        mesh: &SurfaceMesh,
        linear: Mat3,
        preset: &BrushPreset,
    ) -> Option<SurfaceDab> {
        let (point, pressure) = self.waiting.take()?;
        Some(self.dab(mesh, linear, preset, point, pressure, Vec3::ZERO))
    }

    fn dab(
        &mut self,
        mesh: &SurfaceMesh,
        linear: Mat3,
        preset: &BrushPreset,
        center: SurfacePoint,
        pressure: f32,
        direction: Vec3,
    ) -> SurfaceDab {
        let normal = world_normal(mesh, linear, center.face);
        let flat = |v: Vec3| (v - normal * v.dot(normal)).try_normalize();
        self.axis = flat(self.axis).unwrap_or_else(|| normal.any_orthonormal_vector());
        let dynamics = &preset.dynamics;
        let along = flat(direction).unwrap_or(self.axis);
        let axis = if dynamics.follow_path {
            along
        } else {
            self.axis
        };
        let variation = dynamics.vary(pressure, &mut self.random);
        let radius = preset.size_for_pressure(pressure) * variation.size * SURFACE_BRUSH_UNIT * 0.5;
        let center = if variation.offset == Vec2::ZERO {
            center
        } else {
            let side = normal.cross(along);
            let offset = (along * variation.offset.x + side * variation.offset.y) * radius * 2.0;
            displaced(mesh, linear, &center, offset)
        };
        SurfaceDab {
            center,
            radius,
            axis,
            mirrored: false,
            shape: DabShape::new(preset, &variation),
            variation,
            grain: (dynamics.grain, dynamics.grain_scale * SURFACE_BRUSH_UNIT),
        }
    }

    /// Continue to `point`, emitting dabs centred on the surface.
    pub fn extend(
        &mut self,
        mesh: &SurfaceMesh,
        linear: Mat3,
        preset: &BrushPreset,
        point: SurfacePoint,
        pressure: f32,
        mut emit: impl FnMut(SurfaceDab),
    ) {
        // An interactive stroke can end at the last representable dab.
        if self
            .try_extend(mesh, linear, preset, point, pressure, |dab| {
                emit(dab);
                Ok(())
            })
            .is_err()
        {
            self.lift();
        }
    }

    /// As `extend`, allowing a caller to interrupt a long segment between dabs.
    /// Discard a partially drawn stroke if this returns an error.
    pub fn try_extend(
        &mut self,
        mesh: &SurfaceMesh,
        linear: Mat3,
        preset: &BrushPreset,
        point: SurfacePoint,
        pressure: f32,
        mut emit: impl FnMut(SurfaceDab) -> Result<(), String>,
    ) -> Result<(), String> {
        let pressure = pressure.clamp(0.0, 1.0);
        let Some((from, from_pressure)) = self.last.replace((point, pressure)) else {
            self.travelled = 0.0;
            if preset.dynamics.follow_path {
                self.waiting = Some((point, pressure));
            } else {
                emit(self.dab(mesh, linear, preset, point, pressure, Vec3::ZERO))?;
            }
            return Ok(());
        };
        let mut path = vec![from];
        follow_surface(mesh, linear, from, point, 0, &mut path);
        let lengths: Vec<f32> = path
            .windows(2)
            .map(|p| (linear * (p[1].position - p[0].position)).length())
            .collect();
        let total: f32 = lengths.iter().sum();
        if !(total > 0.0) || !total.is_finite() {
            return Ok(());
        }
        let mut done = 0.0;
        for (pair, length) in path.windows(2).zip(&lengths) {
            if *length <= 0.0 {
                continue;
            }
            let direction = linear * (pair[1].position - pair[0].position);
            if let Some((point, pressure)) = self.waiting.take() {
                emit(self.dab(mesh, linear, preset, point, pressure, direction))?;
            }
            let mut at = 0.0;
            loop {
                let pressure_at =
                    |d: f32| from_pressure + (pressure - from_pressure) * (d / total).min(1.0);
                let size = preset.size_for_pressure(pressure_at(done + at)) * SURFACE_BRUSH_UNIT;
                // A zero-width tip at zero pressure still has to make progress.
                let spacing = (size * preset.spacing).max(1.0e-5);
                let next = next_dab(at, spacing, self.travelled)?;
                if next > *length {
                    self.travelled += length - at;
                    break;
                }
                at = next;
                self.travelled = 0.0;
                let center = between(mesh, linear, &pair[0], &pair[1], at / length);
                let pressure = pressure_at(done + at);
                emit(self.dab(mesh, linear, preset, center, pressure, direction))?;
            }
            done += length;
        }
        Ok(())
    }
}

// A narrower tip can need a dab at the very start of a segment. Once the
// accumulated travel is consumed, a second dab must advance, even on long paths.
fn next_dab(at: f32, spacing: f32, travelled: f32) -> Result<f32, String> {
    let next = at + (spacing - travelled).max(0.);
    if next == at && travelled == 0. {
        return Err("Brush spacing is below the precision of this segment. Increase radius or split the path.".into());
    }
    Ok(next)
}

fn world_normal(mesh: &SurfaceMesh, linear: Mat3, face: u32) -> Vec3 {
    let p = mesh.face_positions(face).map(|p| linear * p);
    (p[1] - p[0]).cross(p[2] - p[0]).normalize_or(Vec3::Y)
}

/// The surface point reached by a short world-space offset.
fn displaced(mesh: &SurfaceMesh, linear: Mat3, from: &SurfacePoint, offset: Vec3) -> SurfacePoint {
    let target = from.position + linear.inverse() * offset;
    if !target.is_finite() {
        return *from;
    }
    mesh.closest_point(target, linear, offset.length() * 1.5)
        .unwrap_or(*from)
}

/// Mirrored copies of a dab across the object's own axes, with the original
/// first. Copies keep their place in the list; `None` marks one with no surface
/// where the mirror falls.
pub fn mirrored_dabs(
    mesh: &SurfaceMesh,
    linear: Mat3,
    dab: &SurfaceDab,
    axes: [bool; 3],
) -> Vec<Option<SurfaceDab>> {
    let mut signs = vec![Vec3::ONE];
    for (axis, enabled) in axes.into_iter().enumerate() {
        if enabled {
            for i in 0..signs.len() {
                let mut s = signs[i];
                s[axis] = -1.0;
                signs.push(s);
            }
        }
    }
    let local_axis = linear.inverse() * dab.axis;
    signs
        .into_iter()
        .map(|sign| {
            if sign == Vec3::ONE {
                return Some(*dab);
            }
            let center = mesh.closest_point(dab.center.position * sign, linear, dab.radius)?;
            Some(SurfaceDab {
                center,
                axis: (linear * (local_axis * sign)).normalize_or(dab.axis),
                mirrored: dab.mirrored != (sign.x * sign.y * sign.z < 0.0),
                ..*dab
            })
        })
        .collect()
}

/// Follows the brush at a distance: where a clone stroke copies from.
#[derive(Clone, Copy, Debug)]
pub struct SurfaceTracker {
    brush: Option<(SurfacePoint, Vec3)>,
    source: SurfacePoint,
    axis: Vec3,
}
impl SurfaceTracker {
    pub fn new(source: SurfacePoint, axis: Vec3) -> Self {
        Self {
            brush: None,
            source,
            axis,
        }
    }
    /// The dab to copy from for `dab`, after the same movement on the surface.
    pub fn follow(&mut self, mesh: &SurfaceMesh, linear: Mat3, dab: &SurfaceDab) -> SurfaceDab {
        let frame = |axis: Vec3, face: u32| {
            let n = world_normal(mesh, linear, face);
            let x = (axis - n * axis.dot(n))
                .try_normalize()
                .unwrap_or_else(|| n.any_orthonormal_vector());
            (x, n.cross(x))
        };
        if let Some((last, axis)) = self.brush {
            let moved = linear * (dab.center.position - last.position);
            let (x, y) = frame(axis, last.face);
            let (sx, sy) = frame(self.axis, self.source.face);
            self.source = displaced(
                mesh,
                linear,
                &self.source,
                sx * moved.dot(x) + sy * moved.dot(y),
            );
            self.axis = frame(sx, self.source.face).0;
        }
        self.brush = Some((dab.center, dab.axis));
        SurfaceDab {
            center: self.source,
            axis: self.axis,
            shape: DabShape::round(1.0),
            grain: (0.0, 0.0),
            ..*dab
        }
    }
}

/// Append points from `from` (exclusive) to `to` that stay on the surface.
fn follow_surface(
    mesh: &SurfaceMesh,
    linear: Mat3,
    from: SurfacePoint,
    to: SurfacePoint,
    depth: u32,
    path: &mut Vec<SurfacePoint>,
) {
    if from.face != to.face && depth < 6 {
        let chord = (linear * (to.position - from.position)).length();
        let middle = between(mesh, linear, &from, &to, 0.5);
        let bent = (linear * (middle.position - from.position)).length()
            + (linear * (to.position - middle.position)).length();
        // Skip refinement once the chord follows the surface closely.
        if bent > chord * 1.002 && bent < chord * 4.0 {
            follow_surface(mesh, linear, from, middle, depth + 1, path);
            follow_surface(mesh, linear, middle, to, depth + 1, path);
            return;
        }
    }
    path.push(to);
}

fn between(
    mesh: &SurfaceMesh,
    linear: Mat3,
    a: &SurfacePoint,
    b: &SurfacePoint,
    t: f32,
) -> SurfacePoint {
    if a.face == b.face {
        return SurfacePoint {
            face: a.face,
            barycentric: a.barycentric.lerp(b.barycentric, t),
            position: a.position.lerp(b.position, t),
        };
    }
    let target = a.position.lerp(b.position, t);
    let reach = (linear * (b.position - a.position)).length();
    mesh.closest_point(target, linear, reach)
        .unwrap_or(if t < 0.5 { *a } else { *b })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stroke_paint::{StrokePaint, StrokeStyle};
    use crate::surface_mesh::fixtures;
    use crate::tiles::TiledSurface;
    use crate::tip::{BrushDynamics, BrushTip};
    use std::f32::consts::{PI, TAU};

    #[test]
    fn tiny_spacing_cannot_repeat_the_same_dab_forever() {
        assert_eq!(next_dab(0., 0.1, 0.3).unwrap(), 0.);
        assert_eq!(next_dab(0., 0.1, 0.).unwrap(), 0.1);
        assert!(next_dab(512., 1.0e-5, 0.).is_err());
    }

    const RED: [f32; 4] = [1.0, 0.0, 0.0, 1.0];

    /// Covers a dab and lays red paint, each dab as its own stroke.
    #[derive(Default)]
    struct Painter {
        brush: SurfaceBrush,
        paint: StrokePaint,
        opacity: Option<f32>,
    }
    impl Painter {
        fn apply(&mut self, atlas: &SurfaceAtlas, dab: &SurfaceDab, target: &mut TiledSurface) {
            let (w, h) = atlas.dimensions();
            let opacity = self.opacity.unwrap_or(1.0);
            self.paint.begin(
                StrokeStyle {
                    opacity,
                    ..Default::default()
                },
                w,
                h,
            );
            let texels = self.brush.cover(atlas, Mat3::IDENTITY, dab);
            self.paint.dab(target, texels, RED, 1.0, 0, &[]);
        }
    }

    fn preset(size: f32, spacing: f32) -> BrushPreset {
        BrushPreset {
            base_size: size,
            min_size: size,
            max_size: size,
            hardness: 1.0,
            opacity: 1.0,
            spacing,
            ..Default::default()
        }
    }
    fn at(mesh: &SurfaceMesh, target: Vec3) -> SurfacePoint {
        mesh.closest_point(target, Mat3::IDENTITY, f32::INFINITY)
            .unwrap()
    }
    fn dab(center: SurfacePoint, radius: f32) -> SurfaceDab {
        SurfaceDab {
            center,
            radius,
            axis: Vec3::X,
            mirrored: false,
            shape: DabShape::round(1.0),
            variation: BrushDynamics::default().vary(1.0, &mut BrushRandom::default()),
            grain: (0.0, 0.0),
        }
    }
    /// Paint seen by the renderer: bilinear, clamped at the atlas border.
    fn rendered(target: &TiledSurface, mesh: &SurfaceMesh, p: &SurfacePoint) -> f32 {
        let uv = mesh.uv(p).unwrap();
        let s = target.surface();
        let (x, y) = (uv.x * s.width as f32 - 0.5, uv.y * s.height as f32 - 0.5);
        let (fx, fy) = (x - x.floor(), y - y.floor());
        let get = |x: f32, y: f32| {
            let x = x.clamp(0.0, s.width as f32 - 1.0) as u32;
            let y = y.clamp(0.0, s.height as f32 - 1.0) as u32;
            s.get_pixel(x, y).unwrap()[3]
        };
        let (x, y) = (x.floor(), y.floor());
        (get(x, y) * (1.0 - fx) + get(x + 1.0, y) * fx) * (1.0 - fy)
            + (get(x, y + 1.0) * (1.0 - fx) + get(x + 1.0, y + 1.0) * fx) * fy
    }

    #[test]
    fn dabs_are_round_on_the_object_everywhere_including_poles_and_seams() {
        let mesh = Arc::new(fixtures::sphere(0.5, 64, 32));
        let atlas = SurfaceAtlas::new(mesh.clone(), 1024, 512).unwrap();
        let mut brush = Painter::default();
        let radius = 0.12;
        for direction in [
            Vec3::new(1.0, 0.0, 0.0), // the UV seam
            Vec3::new(0.0, 0.0, 1.0),
            Vec3::new(0.3, 1.0, 0.2), // near the pole
            Vec3::new(0.001, 1.0, 0.0),
            Vec3::new(-0.6, -0.5, 0.4),
        ] {
            let mut target = TiledSurface::new(1024, 512, 128);
            let n = direction.normalize();
            brush.apply(&atlas, &dab(at(&mesh, n * 0.5), radius), &mut target);
            let side = n.any_orthonormal_vector();
            for i in 0..48 {
                let turn = TAU * i as f32 / 48.0;
                let d = side * turn.cos() + n.cross(side) * turn.sin();
                let point = |arc: f32| {
                    let a = arc / 0.5;
                    at(&mesh, (n * a.cos() + d * a.sin()) * 0.5)
                };
                for arc in [0.02, 0.06, radius * 0.88] {
                    let alpha = rendered(&target, &mesh, &point(arc));
                    assert!(alpha > 0.98, "{direction} hole at {turn}, {arc}: {alpha}");
                }
                let outside = rendered(&target, &mesh, &point(radius * 1.12));
                assert!(outside < 0.02, "{direction} streak at {turn}: {outside}");
            }
        }
    }

    #[test]
    fn a_stroke_over_the_silhouette_keeps_an_even_width() {
        // Around the equator, through the sides a front camera sees edge-on.
        let mesh = Arc::new(fixtures::sphere(0.5, 64, 32));
        let atlas = SurfaceAtlas::new(mesh.clone(), 1024, 512).unwrap();
        let mut target = TiledSurface::new(1024, 512, 128);
        let (mut brush, mut stroke) = (Painter::default(), SurfaceStroke::default());
        let preset = preset(10.0, 0.1);
        for i in 0..=60 {
            let a = PI * i as f32 / 60.0;
            let p = at(&mesh, Vec3::new(a.cos(), 0.0, a.sin()) * 0.5);
            stroke.extend(&mesh, Mat3::IDENTITY, &preset, p, 1.0, |d| {
                brush.apply(&atlas, &d, &mut target);
            });
        }
        for i in 2..58 {
            let a = PI * i as f32 / 60.0;
            for (latitude, painted) in [(0.0, true), (0.085, true), (-0.085, true), (0.12, false)] {
                let up: f32 = latitude;
                let p = Vec3::new(a.cos() * up.cos(), up.sin(), a.sin() * up.cos()) * 0.5;
                let alpha = rendered(&target, &mesh, &at(&mesh, p));
                assert_eq!(
                    alpha > 0.5,
                    painted,
                    "angle {a} latitude {latitude}: {alpha}"
                );
            }
        }
    }

    #[test]
    fn paint_is_continuous_across_uv_seams_of_a_cube() {
        let mesh = Arc::new(fixtures::cube());
        let atlas = SurfaceAtlas::new(mesh.clone(), 512, 512).unwrap();
        let mut target = TiledSurface::new(512, 512, 128);
        let start = at(&mesh, Vec3::new(0.45, 0.5, 0.45));
        Painter::default().apply(&atlas, &dab(start, 0.2), &mut target);
        let e = 1.0e-4;
        for i in 0..14 {
            let s = 0.5 - 0.01 * i as f32;
            for (a, b) in [
                // top/right, top/front, right/front
                (Vec3::new(0.5 - e, 0.5, s), Vec3::new(0.5, 0.5 - e, s)),
                (Vec3::new(s, 0.5, 0.5 - e), Vec3::new(s, 0.5 - e, 0.5)),
                (Vec3::new(0.5, s, 0.5 - e), Vec3::new(0.5 - e, s, 0.5)),
            ] {
                let a = rendered(&target, &mesh, &at(&mesh, a));
                let b = rendered(&target, &mesh, &at(&mesh, b));
                assert!((a - b).abs() < 0.35, "{s}: {a} vs {b}");
                if i < 12 {
                    assert!(a > 0.95 && b > 0.95, "{s}: {a} {b}");
                }
            }
        }
    }

    #[test]
    fn paint_lands_where_the_renderer_samples_it() {
        // The top of a quad has V = 0, the first texel row.
        let mesh = Arc::new(
            SurfaceMesh::new(
                &[[-1., 1., 0.], [-1., -1., 0.], [1., -1., 0.], [1., 1., 0.]],
                &[[0., 0.], [0., 1.], [1., 1.], [1., 0.]],
                [0u32, 1, 2, 0, 2, 3].into_iter(),
            )
            .unwrap(),
        );
        let atlas = SurfaceAtlas::new(mesh.clone(), 64, 64).unwrap();
        let mut target = TiledSurface::new(64, 64, 32);
        Painter::default().apply(
            &atlas,
            &dab(at(&mesh, Vec3::new(-0.5, 0.75, 0.0)), 0.1),
            &mut target,
        );
        assert_eq!(target.surface().get_pixel(16, 8).unwrap()[3], 1.0);
        assert_eq!(target.surface().get_pixel(16, 56).unwrap()[3], 0.0);
    }

    #[test]
    fn dabs_are_evenly_spaced_regardless_of_input_rate() {
        let mesh = fixtures::sphere(0.5, 64, 32);
        let preset = preset(10.0, 0.2);
        let mut counts = Vec::new();
        for steps in [6, 24, 200] {
            let mut stroke = SurfaceStroke::default();
            let mut centers = Vec::new();
            for i in 0..=steps {
                let a = PI * 0.8 * i as f32 / steps as f32;
                let p = at(&mesh, Vec3::new(a.cos(), 0.1, a.sin()) * 0.5);
                stroke.extend(&mesh, Mat3::IDENTITY, &preset, p, 1.0, |d| {
                    centers.push(d.center)
                });
            }
            for pair in centers.windows(2) {
                let gap = pair[0].position.distance(pair[1].position);
                assert!((gap - 0.02).abs() < 0.002, "{steps} steps: gap {gap}");
            }
            for c in &centers {
                let on = at(&mesh, c.position).position.distance(c.position);
                assert!(on < 1e-4, "dab left the surface by {on}");
            }
            counts.push(centers.len() as i32);
        }
        assert!((counts[0] - counts[2]).abs() <= 2, "{counts:?}");
        assert!((counts[1] - counts[2]).abs() <= 1, "{counts:?}");
    }

    #[test]
    fn overlapping_charts_receive_one_dab_not_several() {
        let mesh = Arc::new(
            SurfaceMesh::new(
                &[[0., 0., 0.], [1., 0., 0.], [1., 1., 0.], [0., 1., 0.]],
                &[[0., 0.], [1., 0.], [1., 1.], [1., 0.]],
                [0u32, 1, 2, 0, 2, 3].into_iter(),
            )
            .unwrap(),
        );
        let atlas = SurfaceAtlas::new(mesh.clone(), 32, 32).unwrap();
        let mut target = TiledSurface::new(32, 32, 32);
        let whole = dab(at(&mesh, Vec3::new(0.5, 0.5, 0.0)), 5.0);
        let mut half = Painter {
            opacity: Some(0.5),
            ..Default::default()
        };
        half.apply(&atlas, &whole, &mut target);
        let max = target
            .surface()
            .pixels()
            .iter()
            .map(|p| p[3])
            .fold(0.0, f32::max);
        assert!((max - 0.5).abs() < 1e-6);
    }

    #[test]
    fn many_threads_find_exactly_the_texels_one_finds() {
        let mesh = Arc::new(fixtures::sphere(0.5, 128, 80));
        let atlas = SurfaceAtlas::new(mesh.clone(), 1024, 1024).unwrap();
        let big = dab(at(&mesh, Vec3::new(0.2, 0.3, 0.4)), 0.4);
        let mut brush = SurfaceBrush::default();
        let together = brush.cover(&atlas, Mat3::IDENTITY, &big).to_vec();
        assert!(together.len() > PARALLEL_WORK);
        let mut alone = std::collections::HashMap::new();
        rasterize(
            &atlas,
            &brush.solver,
            Mat3::IDENTITY,
            &big,
            brush.solver.faces(),
            &mut |t| {
                let best = alone.entry(t.index).or_insert(t.coverage);
                *best = t.coverage.max(*best);
            },
        );
        assert_eq!(alone.len(), together.len());
        assert!(together.iter().all(|t| alone[&t.index] == t.coverage));
    }

    #[test]
    fn many_threads_lay_out_an_atlas_as_one_does() {
        for mesh in [fixtures::sphere(0.5, 40, 30), fixtures::sphere(0.5, 7, 90)] {
            let mesh = Arc::new(mesh);
            for size in [(64, 64), (300, 50)] {
                let layout = |threads, per_part| {
                    let atlas = SurfaceAtlas::laid_out(mesh.clone(), size, threads, per_part);
                    let gutter: Vec<_> =
                        atlas.gutter.iter().map(|g| (g.texel, g.weights)).collect();
                    (atlas.gutter_start, gutter)
                };
                // One part is the plain way.
                let plain = layout(1, usize::MAX / 2);
                assert!(!plain.1.is_empty());
                assert_eq!(layout(4, 17), plain);
                assert_eq!(layout(1, 100), plain);
            }
        }
    }
    #[test]
    fn mirrored_dabs_land_opposite_and_face_the_other_way() {
        let mesh = fixtures::sphere(0.5, 64, 32);
        let mut first = dab(at(&mesh, Vec3::new(0.3, 0.2, 0.35)), 0.05);
        first.axis = Vec3::new(0.0, 1.0, 0.0);
        let all = mirrored_dabs(&mesh, Mat3::IDENTITY, &first, [true, false, true]);
        assert_eq!(all.len(), 4);
        assert_eq!(all[0], Some(first));
        for (copy, sign) in all.iter().zip([
            Vec3::ONE,
            Vec3::new(-1.0, 1.0, 1.0),
            Vec3::new(1.0, 1.0, -1.0),
            Vec3::new(-1.0, 1.0, -1.0),
        ]) {
            let copy = copy.unwrap();
            assert!(copy.center.position.distance(first.center.position * sign) < 0.005);
            assert_eq!(copy.mirrored, sign.x * sign.z < 0.0);
        }
    }

    #[test]
    fn a_turning_tip_waits_for_its_direction_and_then_follows_the_path() {
        let mesh = fixtures::sphere(0.5, 64, 32);
        let mut preset = preset(6.0, 0.25);
        preset.dynamics.follow_path = true;
        preset.dynamics.tip = BrushTip::Bristle;
        let mut stroke = SurfaceStroke::new(Vec3::X);
        let mut dabs = Vec::new();
        let point = |i: i32| {
            let a = i as f32 * 0.1;
            at(&mesh, Vec3::new(a.sin(), 0.0, a.cos()) * 0.5)
        };
        stroke.extend(&mesh, Mat3::IDENTITY, &preset, point(0), 1.0, |d| {
            dabs.push(d)
        });
        assert!(dabs.is_empty());
        for i in 1..12 {
            stroke.extend(&mesh, Mat3::IDENTITY, &preset, point(i), 1.0, |d| {
                dabs.push(d)
            });
        }
        assert!(dabs.len() > 10);
        assert!(stroke.settle(&mesh, Mat3::IDENTITY, &preset).is_none());
        for pair in dabs.windows(2) {
            let step = (pair[1].center.position - pair[0].center.position).normalize();
            assert!(pair[1].axis.dot(step) > 0.97, "{} {step}", pair[1].axis);
        }
        // A tap still leaves its mark.
        let mut tap = SurfaceStroke::new(Vec3::X);
        tap.extend(&mesh, Mat3::IDENTITY, &preset, point(0), 1.0, |_| panic!());
        assert!(tap.settle(&mesh, Mat3::IDENTITY, &preset).is_some());
    }

    #[test]
    fn a_clone_source_keeps_its_distance_from_the_brush() {
        let mesh = fixtures::sphere(0.5, 64, 32);
        let point = |a: f32, up: f32| at(&mesh, Vec3::new(a.sin(), up, a.cos()) * 0.5);
        let along = |a: f32| Vec3::new(a.cos(), 0.0, -a.sin());
        let mut tracker = SurfaceTracker::new(point(1.2, 0.0), along(1.2));
        for i in 0..8 {
            let a = i as f32 * 0.05;
            let mut d = dab(point(a, 0.0), 0.05);
            d.axis = along(a);
            let source = tracker.follow(&mesh, Mat3::IDENTITY, &d);
            let expected = point(1.2 + a, 0.0);
            assert!(
                source.center.position.distance(expected.position) < 0.01,
                "{i}: {} {}",
                source.center.position,
                expected.position
            );
        }
    }

    #[test]
    #[ignore = "manual benchmark; run with --release --ignored --nocapture"]
    fn benchmark_surface_dabs() {
        use std::time::Instant;
        for (name, sectors, stacks) in [("1k", 32, 18), ("20k", 128, 80), ("250k", 512, 245)] {
            let mesh = Arc::new(fixtures::sphere(0.5, sectors, stacks));
            let start = Instant::now();
            let atlas = SurfaceAtlas::new(mesh.clone(), 1024, 1024).unwrap();
            let built = start.elapsed();
            for radius in [0.02, 0.1, 0.4] {
                let mut target = TiledSurface::new(1024, 1024, 128);
                let mut brush = Painter::default();
                let dabs: Vec<_> = (0..64)
                    .map(|i| {
                        let a = i as f32 * 0.09;
                        let p = Vec3::new(a.cos(), (a * 0.7).sin(), a.sin()).normalize() * 0.5;
                        dab(at(&mesh, p), radius)
                    })
                    .collect();
                brush.apply(&atlas, &dabs[0], &mut target);
                let (mut solve, mut cover) = (0.0, 0.0);
                for d in &dabs {
                    let start = Instant::now();
                    let reach = d.radius * d.shape.reach() * 1.05;
                    let solver = &mut brush.brush.solver;
                    solver.solve(&mesh, Mat3::IDENTITY, &d.center, reach, d.axis);
                    solve += start.elapsed().as_secs_f64() * 1000.0 / dabs.len() as f64;
                    let start = Instant::now();
                    brush.brush.cover(&atlas, Mat3::IDENTITY, d);
                    cover += start.elapsed().as_secs_f64() * 1000.0 / dabs.len() as f64;
                }
                let start = Instant::now();
                for d in &dabs {
                    brush.apply(&atlas, d, &mut target);
                }
                println!(
                    "surface_dab,faces={name},radius={radius},ms_per_dab={:.4},solve={solve:.3},solve_and_cover={cover:.3},atlas_build_ms={:.1}",
                    start.elapsed().as_secs_f64() * 1000.0 / dabs.len() as f64,
                    built.as_secs_f64() * 1000.0
                );
            }
        }
    }
}
