//! What a pattern can know about the surface, for every texel.
//!
//! Lengths are worked out in the object's own axes at its real size, so turning
//! or moving an object keeps everything that took time to compute.

use glam::{Mat3, Vec2, Vec3};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};

use super::bake;
use super::noise::hash;
use crate::surface_bends::{Bends, each};
use crate::surface_brush::{SurfaceAtlas, is_chart_border};
use crate::surface_fill::vertex_normals;
use crate::surface_mesh::{FaceSides, NO_FACE, SurfaceMesh};
use crate::threads;

/// Where an object stands and what lights it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placement {
    /// Turns and scales the object.
    pub linear: Mat3,
    pub origin: Vec3,
    /// Tells objects apart for random values.
    pub object: u32,
    /// Direction towards the scene's sun.
    pub sun: Vec3,
}

impl Default for Placement {
    fn default() -> Self {
        Self {
            linear: Mat3::IDENTITY,
            origin: Vec3::ZERO,
            object: 0,
            sun: Vec3::new(0.4, 0.8, 0.45),
        }
    }
}

impl Placement {
    /// Size of the object along its own axes, never quite nothing.
    fn scale(&self) -> Vec3 {
        let m = self.linear;
        Vec3::new(m.x_axis.length(), m.y_axis.length(), m.z_axis.length()).max(Vec3::splat(1.0e-9))
    }
}

/// Points of a surface that a pattern is wanted for: the texels of an atlas, or
/// the pixels of a picture of the object.
pub struct Texels {
    width: u32,
    height: u32,
    /// Places in the image, from low to high.
    index: Vec<u32>,
    face: Vec<u32>,
    /// Weights of the second and third corner.
    weights: Vec<Vec2>,
    /// Size of each point where the layout does not tell it.
    footprint: Option<Vec<f32>>,
}

impl Texels {
    /// Every texel of an object's layout, with the border repeated around charts.
    pub fn of_atlas(atlas: &SurfaceAtlas) -> Self {
        const PART: usize = 512;
        let (width, height) = atlas.dimensions();
        let count = width as usize * height as usize;
        let faces = atlas.mesh().face_count();
        let threads = threads::for_work(count.max(faces), 1 << 14);
        let found = threads::in_order(threads, faces.div_ceil(PART), |part| {
            let mut texels = Vec::new();
            for face in part * PART..faces.min((part + 1) * PART) {
                atlas.visit_face(face as u32, |t, w| texels.push((t, face as u32, w.y, w.z)));
            }
            texels
        });
        // Where charts overlap, the last triangle decides, as for every fill.
        let mut owner = vec![(NO_FACE, Vec2::ZERO); count];
        for (texel, face, y, z) in found.into_iter().flatten() {
            owner[texel as usize] = (face, Vec2::new(y, z));
        }
        Self::gather(width, height, &owner, None)
    }

    /// Pixels of a picture: the triangle, corner weights and pixel size, or `None`
    /// where the picture shows no surface.
    pub fn of_picture(width: u32, seen: &[Option<(u32, Vec3, f32)>]) -> Self {
        let owner: Vec<_> = seen
            .iter()
            .map(|s| {
                s.map_or((NO_FACE, Vec2::ZERO), |(face, w, _)| {
                    (face, Vec2::new(w.y, w.z))
                })
            })
            .collect();
        let footprint = seen.iter().flatten().map(|s| s.2).collect();
        let height = (seen.len() / width.max(1) as usize) as u32;
        Self::gather(width, height, &owner, Some(footprint))
    }

    fn gather(width: u32, height: u32, owner: &[(u32, Vec2)], footprint: Option<Vec<f32>>) -> Self {
        let covered = || owner.iter().enumerate().filter(|(_, o)| o.0 != NO_FACE);
        let count = covered().count();
        let mut out = Self {
            width,
            height,
            index: Vec::with_capacity(count),
            face: Vec::with_capacity(count),
            weights: Vec::with_capacity(count),
            footprint,
        };
        for (i, (face, w)) in covered() {
            out.index.push(i as u32);
            out.face.push(*face);
            out.weights.push(*w);
        }
        out
    }

    pub fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }
    pub fn len(&self) -> usize {
        self.index.len()
    }
    pub fn is_empty(&self) -> bool {
        self.index.is_empty()
    }
    /// Place of a point in the image.
    pub(crate) fn index(&self, i: usize) -> usize {
        self.index[i] as usize
    }
    /// The first point at or after a place in the image.
    pub(crate) fn first_from(&self, place: usize) -> usize {
        self.index.partition_point(|i| (*i as usize) < place)
    }
    pub(super) fn face(&self, i: usize) -> u32 {
        self.face[i]
    }
    #[inline(always)]
    pub(super) fn weights(&self, i: usize) -> Vec3 {
        let w = self.weights[i];
        Vec3::new(1.0 - w.x - w.y, w.x, w.y)
    }
}

/// Something about the surface that takes long to work out and is kept.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Bake {
    Edges {
        size: f32,
    },
    Cavities {
        size: f32,
    },
    Occlusion {
        reach: f32,
    },
    Thickness {
        reach: f32,
    },
    /// Share of a light that reaches each texel, for the sides that face it.
    Shadow {
        light: Lamp,
        softness: f32,
    },
}

/// A light in the object's own axes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Lamp {
    /// Unit vector towards it.
    Far(Vec3),
    Near(Vec3),
}

impl Lamp {
    #[inline(always)]
    pub fn from(self, at: Vec3) -> (Vec3, f32) {
        match self {
            Self::Far(d) => (d, f32::INFINITY),
            Self::Near(p) => {
                let to = p - at;
                (to.normalize_or(Vec3::Y), to.length())
            }
        }
    }
}

/// Finished bakes kept at once. Dragging a slider makes many, and each holds four
/// bytes per texel.
const KEPT_BAKES: usize = 12;

type Baked = Arc<Vec<f32>>;

/// A shape and its texels, with everything learned about them so far. Copies are
/// cheap and share what either of them learns.
#[derive(Clone)]
pub struct SurfaceInputs {
    mesh: Arc<SurfaceMesh>,
    texels: Arc<Texels>,
    placement: Placement,
    scale: Vec3,
    /// From the object's axes at its real size to the scene's, and for normals.
    turn: Mat3,
    turn_normals: Mat3,
    shape: Arc<Shape>,
    /// The most recently used last.
    baked: Arc<Mutex<Vec<(Bake, Baked)>>>,
}

/// Learned from the shape at its size alone.
#[derive(Default)]
pub(super) struct Shape {
    normals: OnceLock<Vec<Vec3>>,
    bends: OnceLock<Bends>,
    directions: OnceLock<Vec<[f32; 6]>>,
    tangents: OnceLock<Vec<[Vec3; 2]>>,
    parts: OnceLock<Vec<u32>>,
    islands: OnceLock<Vec<u32>>,
    probes: OnceLock<bake::Probes>,
}

/// Tells one shape at one size and in one layout from all others.
#[derive(Clone, Debug)]
pub(super) struct Identity(Weak<Shape>);

impl PartialEq for Identity {
    fn eq(&self, other: &Self) -> bool {
        self.0.ptr_eq(&other.0)
    }
}

impl Identity {
    pub fn is_alive(&self) -> bool {
        self.0.strong_count() > 0
    }
}

impl SurfaceInputs {
    pub fn new(mesh: Arc<SurfaceMesh>, texels: Texels, placement: Placement) -> Self {
        let mut out = Self {
            mesh,
            texels: Arc::new(texels),
            placement,
            scale: Vec3::ONE,
            turn: Mat3::IDENTITY,
            turn_normals: Mat3::IDENTITY,
            shape: Arc::default(),
            baked: Arc::default(),
        };
        out.turn_to(placement);
        out
    }

    pub fn of_atlas(atlas: &SurfaceAtlas, placement: Placement) -> Self {
        Self::new(atlas.mesh().clone(), Texels::of_atlas(atlas), placement)
    }

    /// Put the object elsewhere. Only another size makes the shape unknown again.
    pub fn place(&mut self, placement: Placement) {
        let before = self.scale;
        self.turn_to(placement);
        // Turning an object rounds its scale a little differently.
        if (self.scale / before - 1.0).abs().max_element() > 1.0e-4 {
            self.shape = Arc::default();
            self.baked = Arc::default();
        } else {
            self.scale = before;
        }
    }

    fn turn_to(&mut self, placement: Placement) {
        self.placement = placement;
        self.scale = placement.scale();
        self.turn = placement.linear * Mat3::from_diagonal(self.scale.recip());
        // A squashed object with no volume has no inverse.
        self.turn_normals = if self.turn.determinant().abs() > 1.0e-6 {
            self.turn.inverse().transpose()
        } else {
            self.turn
        };
    }

    pub fn texels(&self) -> &Texels {
        &self.texels
    }
    pub fn mesh(&self) -> &Arc<SurfaceMesh> {
        &self.mesh
    }
    pub fn placement(&self) -> &Placement {
        &self.placement
    }
    /// Everything that does not depend on the placement is the same for equal ones.
    pub(super) fn identity(&self) -> Identity {
        Identity(Arc::downgrade(&self.shape))
    }
    pub(super) fn sizes(&self) -> Mat3 {
        Mat3::from_diagonal(self.scale)
    }
    /// From the object's axes to the scene's.
    pub(super) fn turn(&self) -> Mat3 {
        self.turn
    }
    pub(super) fn turn_normals(&self) -> Mat3 {
        self.turn_normals
    }
    /// A direction of the scene in the object's axes, as a unit vector.
    pub(super) fn direction_from_scene(&self, d: Vec3) -> Vec3 {
        // The transpose of the normals' map is the inverse of the other.
        (self.turn_normals.transpose() * d).normalize_or(Vec3::Y)
    }
    /// A place in the scene, in the object's axes at its real size.
    pub(super) fn place_from_scene(&self, p: Vec3) -> Vec3 {
        self.turn_normals.transpose() * (p - self.placement.origin)
    }
    /// The object's box in its own axes, or in the scene's.
    pub(super) fn bounds(&self, scene: bool) -> (Vec3, Vec3) {
        if !scene {
            let (low, high) = self.mesh.bounds();
            return (low * self.scale, high * self.scale);
        }
        let map = self.placement.linear;
        let count = self.mesh.vertex_count();
        const PART: usize = 1 << 16;
        let threads = threads::for_work(count, PART);
        let parts = threads::in_order(threads, count.div_ceil(PART), |part| {
            let vertices = part * PART..count.min((part + 1) * PART);
            grown(vertices.map(|v| {
                let p = map * self.mesh.position(v as u32);
                (p, p)
            }))
        });
        grown(parts.into_iter())
    }

    /// Place of a point, in the object's axes at its real size.
    #[inline(always)]
    pub(super) fn position(&self, i: usize) -> Vec3 {
        let p = self.mesh.face_positions(self.texels.face(i));
        let w = self.texels.weights(i);
        (p[0] * w.x + p[1] * w.y + p[2] * w.z) * self.scale
    }
    pub(super) fn uv(&self, i: usize) -> Vec2 {
        let Some(uv) = self.mesh.face_uvs(self.texels.face(i)) else {
            return Vec2::ZERO;
        };
        let w = self.texels.weights(i);
        uv[0] * w.x + uv[1] * w.y + uv[2] * w.z
    }
    #[inline(always)]
    pub(super) fn flat_normal(&self, i: usize) -> Vec3 {
        let p = self
            .mesh
            .face_positions(self.texels.face(i))
            .map(|p| p * self.scale);
        (p[1] - p[0]).cross(p[2] - p[0]).normalize_or_zero()
    }
    /// Smooth over gentle bends; hard edges keep each side's own direction.
    #[inline(always)]
    pub(super) fn normal(&self, i: usize) -> Vec3 {
        let normals = self.normals();
        let flat = self.flat_normal(i);
        let ids = self.mesh.triangle(self.texels.face(i));
        let w = self.texels.weights(i);
        let corner = |c: usize| {
            let n = normals[ids[c] as usize];
            if n.dot(flat) > 0.75 { n } else { flat }
        };
        (corner(0) * w.x + corner(1) * w.y + corner(2) * w.z).normalize_or(flat)
    }
    /// Size of a texel on the object.
    pub(super) fn footprint(&self, i: usize) -> f32 {
        if let Some(sizes) = &self.texels.footprint {
            return sizes[i];
        }
        let face = self.texels.face(i);
        let Some(uv) = self.mesh.face_uvs(face) else {
            return 0.0;
        };
        let (width, height) = self.texels.dimensions();
        let uv = uv.map(|p| p * Vec2::new(width as f32, height as f32));
        let texels = (uv[1] - uv[0]).perp_dot(uv[2] - uv[0]).abs();
        let p = self.mesh.face_positions(face).map(|p| p * self.scale);
        let area = (p[1] - p[0]).cross(p[2] - p[0]).length();
        (area / texels.max(1.0e-6)).sqrt()
    }

    fn normals(&self) -> &[Vec3] {
        let make = || vertex_normals(&self.mesh, self.sizes());
        self.shape.normals.get_or_init(make)
    }
    fn bends(&self) -> &Bends {
        let make = || Bends::new(&self.mesh, self.sizes());
        self.shape.bends.get_or_init(make)
    }
    pub(super) fn probes(&self) -> &bake::Probes {
        let make = || bake::Probes::new(self);
        self.shape.probes.get_or_init(make)
    }

    /// Direction along a ridge or groove, as a unit vector along the surface with
    /// normal `n`. Its sign means nothing.
    pub(super) fn ridge(&self, i: usize, n: Vec3) -> Vec3 {
        let make = || self.bends().directions(&self.mesh);
        let all = self.shape.directions.get_or_init(make);
        let ids = self.mesh.triangle(self.texels.face(i));
        let w = self.texels.weights(i);
        let mut m = [0.0; 6];
        for c in 0..3 {
            for (s, part) in m.iter_mut().zip(all[ids[c] as usize]) {
                *s += part * w[c];
            }
        }
        let [xx, yy, zz, xy, xz, yz] = m;
        let m = Mat3::from_cols_array(&[xx, xy, xz, xy, yy, yz, xz, yz, zz]);
        let (a, b) = n.any_orthonormal_pair();
        let (aa, ab, bb) = (a.dot(m * a), a.dot(m * b), b.dot(m * b));
        let angle = (2.0 * ab).atan2(aa - bb) * 0.5;
        a * angle.cos() + b * angle.sin()
    }

    /// Unit vectors along U and V of the texture.
    pub(super) fn tangents(&self, i: usize) -> [Vec3; 2] {
        let make = || {
            each(self.mesh.face_count(), |face| {
                let Some(uv) = self.mesh.face_uvs(face as u32) else {
                    return [Vec3::X, Vec3::Y];
                };
                let p = self
                    .mesh
                    .face_positions(face as u32)
                    .map(|p| p * self.scale);
                let (a, b) = (p[1] - p[0], p[2] - p[0]);
                let (s, t) = (uv[1] - uv[0], uv[2] - uv[0]);
                let turned = s.perp_dot(t).signum();
                let n = a.cross(b).normalize_or(Vec3::Y);
                let other = n.any_orthonormal_vector();
                [
                    ((a * t.y - b * s.y) * turned).normalize_or(other),
                    ((b * s.x - a * t.x) * turned).normalize_or(n.cross(other)),
                ]
            })
        };
        self.shape.tangents.get_or_init(make)[self.texels.face(i) as usize]
    }

    /// A random value for each connected part or UV island.
    pub(super) fn piece(&self, i: usize, islands: bool, seed: u32) -> u32 {
        let slot = if islands {
            &self.shape.islands
        } else {
            &self.shape.parts
        };
        let pieces = slot.get_or_init(|| pieces(&self.mesh, islands));
        hash(pieces[self.texels.face(i) as usize] as i32, 1, 2, seed)
    }

    /// How many slow measurements are kept.
    #[cfg(test)]
    pub(super) fn measurements(&self) -> usize {
        self.baked.lock().unwrap().len()
    }

    /// The finished bake. [`SurfaceInputs::prepare`] has to make it first.
    pub(super) fn baked(&self, bake: Bake) -> Option<Baked> {
        let mut all = self.baked.lock().unwrap_or_else(|e| e.into_inner());
        let at = all.iter().position(|(b, _)| *b == bake)?;
        let entry = all.remove(at);
        let found = entry.1.clone();
        all.push(entry);
        Some(found)
    }

    /// Work out what is still missing. `None` if `stop` was raised meanwhile.
    pub(super) fn prepare(&self, bakes: &[Bake], stop: &AtomicBool) -> Option<Vec<Baked>> {
        let mut out = Vec::with_capacity(bakes.len());
        for &bake in bakes {
            let known = self.baked(bake);
            let made = match known {
                Some(found) => found,
                None => {
                    let values = Arc::new(self.bake(bake, stop));
                    if stop.load(Ordering::Relaxed) {
                        return None;
                    }
                    let mut all = self.baked.lock().unwrap_or_else(|e| e.into_inner());
                    all.push((bake, values.clone()));
                    let extra = all.len().saturating_sub(KEPT_BAKES);
                    all.drain(..extra);
                    values
                }
            };
            out.push(made);
        }
        Some(out)
    }

    fn bake(&self, bake: Bake, stop: &AtomicBool) -> Vec<f32> {
        match bake {
            Bake::Edges { size } => self.bent(size, 1.0, stop),
            Bake::Cavities { size } => self.bent(size, -1.0, stop),
            Bake::Occlusion { reach } => {
                let found = bake::occlusion(self, self.probes(), reach, stop);
                self.probes().spread(self, &found, stop)
            }
            Bake::Thickness { reach } => {
                let found = bake::thickness(self, self.probes(), reach, stop);
                self.probes().spread(self, &found, stop)
            }
            Bake::Shadow { light, softness } => bake::shadow(self, light, softness, stop),
        }
    }

    fn bent(&self, size: f32, side: f32, stop: &AtomicBool) -> Vec<f32> {
        let bends = self.bends();
        let near = bends.within(&self.mesh, size, side);
        self.each_texel(stop, |i| {
            let (face, w) = (self.texels.face(i), self.texels.weights(i));
            near.value(bends, &self.mesh, face, w, self.position(i))
        })
    }

    /// One value for every texel, in parallel. Unfinished once `stop` is raised.
    pub(super) fn each_texel(
        &self,
        stop: &AtomicBool,
        value: impl Fn(usize) -> f32 + Sync,
    ) -> Vec<f32> {
        each(self.texels.len(), |i| {
            if i.is_multiple_of(256) && stop.load(Ordering::Relaxed) {
                return 0.0;
            }
            value(i)
        })
    }

    /// First surface met from a place, both in the object's axes at its real size.
    pub(super) fn ray(&self, from: Vec3, direction: Vec3, reach: f32) -> Option<f32> {
        let hit = self.mesh.raycast(
            from / self.scale,
            direction / self.scale,
            reach,
            FaceSides::Both,
        );
        hit.map(|h| h.t)
    }

    /// How far a ray has to start from the surface not to meet it at once.
    pub(super) fn clearance(&self) -> f32 {
        let (low, high) = self.bounds(false);
        (high - low).length() * 2.0e-5
    }

    /// Whole area of the surface.
    pub(super) fn area(&self) -> f64 {
        each(self.mesh.face_count(), |face| {
            let p = self
                .mesh
                .face_positions(face as u32)
                .map(|p| p * self.scale);
            f64::from((p[1] - p[0]).cross(p[2] - p[0]).length() * 0.5)
        })
        .into_iter()
        .sum()
    }
}

/// The box around several boxes.
fn grown(boxes: impl Iterator<Item = (Vec3, Vec3)>) -> (Vec3, Vec3) {
    boxes.fold(
        (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY)),
        |(low, high), (a, b)| (low.min(a), high.max(b)),
    )
}

/// Names every triangle's connected part, or its UV island, by the lowest triangle.
fn pieces(mesh: &SurfaceMesh, islands: bool) -> Vec<u32> {
    let mut piece = vec![NO_FACE; mesh.face_count()];
    let mut open = Vec::new();
    for first in 0..mesh.face_count() as u32 {
        if piece[first as usize] != NO_FACE {
            continue;
        }
        piece[first as usize] = first;
        open.push(first);
        while let Some(face) = open.pop() {
            for (edge, next) in mesh.neighbors(face).into_iter().enumerate() {
                if next != NO_FACE
                    && piece[next as usize] == NO_FACE
                    && !(islands && is_chart_border(mesh, face, edge))
                {
                    piece[next as usize] = first;
                    open.push(next);
                }
            }
        }
    }
    piece
}
