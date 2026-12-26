//! Fewer faces from the ones that are there, with little change of the shape.
//!
//! Two changes take out faces: a whole row of them ([`super::chords`]), or a single one by
//! joining two of its opposite corners. What each of them would cost is measured by the
//! quadrics of Garland and Heckbert (1997), and the cheapest go first. So flat areas lose
//! most, and rows go before single faces, which leave irregular vertices behind.
//! Joining corners and mending what it leaves follows "Practical quad mesh
//! simplification" by Tarini, Pietroni, Cignoni, Panozzo and Puppo (2010).

use super::chords::{self, Chord, Seed};
use super::field::Place;
use super::lines::{Kind, Lines};
use super::original::{Original, Source};
use super::polygons::{self, DEAD, Face, Polygons, corners, face};
use super::prepare::{Drawn, Ground, creases};
use super::{Effort, Made, Rebuilt, surface_of};
use crate::chunking::SurfaceMesh;
use crate::operations::decimate::{self, Quadric};
use crate::operations::{Cancel, OperationError, remesh};
use crate::trimesh::{NONE, TriMesh, area_normal, next, prev};
use glam::{DVec3, Vec2, Vec3};
use rayon::prelude::*;
use std::cmp::{Ordering, Reverse};
use std::collections::BinaryHeap;
use std::sync::Arc;

/// Memory for each triangle while faces are taken out.
const WORK_BYTES: u64 = 700;
/// What an irregular vertex or a larger face costs against a change of the shape. It
/// decides on flat areas, where the shape does not change.
const ORDER: f64 = 5e-5;
/// More faces than this around a vertex are looked at only from their other corners, as at
/// the pole of a ball.
const CROWD: usize = 32;
/// Share of the faces that goes before all costs are looked at again.
const ROUND: f64 = 0.08;
/// Tries to come as close to a wanted distance as possible.
const TRIES: usize = 9;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ReduceSettings {
    /// Share of the triangles to keep. A four-sided face counts as two.
    pub keep: f32,
    /// Largest distance from the original, as a share of the longest side of the object.
    /// If given, as many faces go as this allows and `keep` does not count.
    pub deviation: Option<f32>,
    /// Make four-sided faces instead of triangles.
    pub quads: bool,
}

/// Reduce the faces of an original.
pub fn reduce_from(
    original: &Arc<Original>,
    settings: &ReduceSettings,
    cancel: &Cancel,
) -> Result<Rebuilt, OperationError> {
    Reducer::new(Arc::clone(original)).reduced(settings, cancel)
}

/// Reductions of one original. Each begins with the original, or with a state that it
/// would come through as well, so none depends on those before.
pub(super) struct Reducer {
    original: Arc<Original>,
    /// States on the way with the largest goal that leads through them, largest first.
    states: Vec<(usize, Coarsening)>,
}

impl Reducer {
    pub fn new(original: Arc<Original>) -> Self {
        let states = Vec::new();
        Self { original, states }
    }

    pub fn reduced(
        &mut self,
        settings: &ReduceSettings,
        cancel: &Cancel,
    ) -> Result<Rebuilt, OperationError> {
        cancel.check()?;
        match settings.deviation {
            None => {
                let keep = match settings.keep.is_finite() {
                    true => settings.keep.clamp(0.0, 1.0),
                    false => 1.0,
                };
                self.by_share(f64::from(keep), settings.quads, cancel)
            }
            Some(share) => self.by_distance(share, settings.quads, cancel),
        }
    }

    /// Keep about a share of the triangles.
    fn by_share(
        &mut self,
        share: f64,
        quads: bool,
        cancel: &Cancel,
    ) -> Result<Rebuilt, OperationError> {
        if !quads {
            let mut surface = decimate::decimate(&self.original.chunks, share as f32)?;
            // Pairs that are left over by chance are no order to build on.
            surface.diagonals = Vec::new();
            if surface.triangles.is_empty() {
                return Err(OperationError::Empty);
            }
            return Rebuilt::measured(&self.original, surface);
        }
        let goal = (self.original.face_count() as f64 * share) as usize;
        if self.states.is_empty() {
            let first = Coarsening::new(&self.original, cancel)?;
            self.states.push((usize::MAX, first));
        }
        let fits = |(largest, _): &&(usize, Coarsening)| *largest >= goal;
        let state = self.states.iter().rev().find(fits);
        let mut coarsening = state.expect("the first fits all").1.clone();
        coarsening.ground.cancel = cancel.clone();
        let new = coarsening.reduce(goal)?;
        self.states.extend(new);
        self.states.sort_by_key(|(largest, _)| Reverse(*largest));
        coarsening.made()?.finish(&self.original, Effort::Full)
    }

    /// Keep as few faces as a distance allows.
    fn by_distance(
        &mut self,
        share: f32,
        quads: bool,
        cancel: &Cancel,
    ) -> Result<Rebuilt, OperationError> {
        let wanted = share.max(1e-6);
        let total = self.original.face_count() as f64;
        // Halve the range of shares, on a scale of proportions, until it is narrow.
        let (mut low, mut high) = ((8.0 / total).min(0.5).ln(), 0.0f64);
        let mut best: Option<Rebuilt> = None;
        for round in 0..TRIES {
            cancel.check()?;
            let share = match round {
                0 => 0.25f64.ln().max(low),
                _ => (low + high) * 0.5,
            };
            let made = self.by_share(share.exp(), quads, cancel)?;
            let reached = made.deviation <= wanted;
            match reached {
                true => high = share,
                false => low = share,
            }
            let better =
                best.as_ref()
                    .is_none_or(|best| match [best.deviation <= wanted, reached] {
                        [true, true] => made.mesh.total_face_count() < best.mesh.total_face_count(),
                        [false, true] => true,
                        [true, false] => false,
                        [false, false] => made.deviation < best.deviation,
                    });
            if better {
                best = Some(made);
            }
            if high - low < 0.08 {
                break;
            }
        }
        best.ok_or(OperationError::Empty)
    }
}

/// Two vertices that shall become one.
struct Union {
    keep: u32,
    gone: u32,
    at: Vec3,
    error: f64,
    /// Whether neither lies on a line, so that any place will do.
    free: bool,
}

/// A face that may go, valid while its corners stay as they are.
struct Candidate {
    cost: f64,
    face: u32,
    turn: u8,
    version: u32,
}

impl PartialEq for Candidate {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}
impl Eq for Candidate {}
impl PartialOrd for Candidate {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Candidate {
    /// The cheapest is the greatest.
    fn cmp(&self, other: &Self) -> Ordering {
        let key = |c: &Self| (c.face, c.turn);
        (other.cost.total_cmp(&self.cost)).then_with(|| key(other).cmp(&key(self)))
    }
}

#[derive(Clone)]
struct Coarsening {
    polygons: Polygons,
    ground: Ground,
    quadrics: Vec<Quadric>,
    /// Counts the changes around each vertex.
    versions: Vec<u32>,
    /// Vertices that something changed around, ever and since the last [`Self::tidy`].
    loose: Vec<bool>,
    fresh: Vec<bool>,
    /// Rounds until rows are looked for again, and how many to wait if there are none.
    rows_in: [u8; 2],
    /// Rounds that took out hardly any faces.
    poor: u8,
    /// Triangles left, two for each four-sided face.
    left: usize,
    /// Texture coordinates of the original by corner, or empty.
    uvs: Arc<Vec<[Vec2; 3]>>,
    /// Hard vertices of the original, or empty.
    hard: Vec<bool>,
}

fn triangles_in(face: &Face) -> usize {
    match face {
        [NONE, ..] => 0,
        [.., NONE] => 1,
        _ => 2,
    }
}

impl Coarsening {
    fn new(original: &Arc<Original>, cancel: &Cancel) -> Result<Self, OperationError> {
        let total = original.face_count() as u64;
        painting::memory::room_for(total * WORK_BYTES).map_err(OperationError::Memory)?;
        let unit = (2.0 / total.max(8) as f32).sqrt();
        let source = Source {
            original: Arc::clone(original),
            unit,
            smallest: 0.0,
        };
        let surface = original.chunks.surface();
        let mut mesh = original.mesh.clone();
        mesh.positions.par_iter_mut().for_each(|p| *p /= unit);
        mesh.diagonals = surface.diagonals;
        mesh.uvs = surface.uvs;
        cancel.check()?;

        let mut lines = Lines::default();
        for (a, b) in creases(&mesh) {
            lines.join(a, b, Kind::Sharp);
        }
        lines.drop_roughness(&mesh.positions);
        for (a, b) in remesh::caps(&mesh).into_iter().flatten() {
            lines.join(a, b, Kind::Border);
        }
        if !mesh.uvs.is_empty() {
            for (a, b) in seams(&mesh) {
                lines.join(a, b, Kind::Seam);
            }
        }
        lines.find_corners(&mesh.positions);
        for (v, mask) in original.mask.iter().enumerate() {
            if *mask >= 0.5 {
                lines.fix(v as u32);
            }
        }
        let quadrics = quadrics(&mesh, &lines);
        cancel.check()?;
        let segments = lines.edges().into_iter();
        let at = |v: u32| mesh.positions[v as usize];
        let segments = segments
            .map(|(a, b, kind)| ([at(a), at(b)], kind))
            .collect();
        let ground = Ground::new(source, Drawn::new(segments), cancel);
        let polygons = faces_of(&mesh, lines);
        cancel.check()?;
        let count = mesh.vertex_count();
        let mut coarsening = Self {
            left: polygons.faces.iter().map(triangles_in).sum(),
            polygons,
            ground,
            quadrics,
            versions: vec![0; count],
            loose: vec![false; count],
            fresh: vec![false; count],
            rows_in: [0, 0],
            poor: 0,
            hard: match mesh.has_hard() {
                true => (0..count as u32).map(|v| mesh.is_hard(v)).collect(),
                false => Vec::new(),
            },
            uvs: Arc::new(mesh.uvs),
        };
        coarsening.pair_rest();
        Ok(coarsening)
    }

    /// Join triangles that are left between the four-sided faces, over some distance.
    fn pair_rest(&mut self) {
        for index in 0..self.polygons.faces.len() as u32 {
            if self.polygons.is_triangle(index) && self.polygons.gather(index) {
                let face = self.polygons.faces[index as usize];
                for &v in corners(&face) {
                    self.touch(v);
                }
            }
        }
        self.left = self.polygons.faces.iter().map(triangles_in).sum();
    }

    fn touch(&mut self, vertex: u32) {
        self.loose[vertex as usize] = true;
        self.fresh[vertex as usize] = true;
        // One face more or less changes nothing for the others there.
        if !self.is_crowded(vertex) {
            self.versions[vertex as usize] = self.versions[vertex as usize].wrapping_add(1);
        }
    }

    fn is_crowded(&self, vertex: u32) -> bool {
        self.polygons.around[vertex as usize].len() > CROWD
    }

    fn version(&self, face: u32) -> u32 {
        let face = &self.polygons.faces[face as usize];
        corners(face).iter().fold(0, |sum: u32, &v| {
            sum.wrapping_add(self.versions[v as usize])
        })
    }

    /// How two vertices can become one, or `None` if a line or a fixed vertex forbids it.
    fn union(&self, a: u32, b: u32) -> Option<Union> {
        let lines = &self.polygons.lines;
        let rank = |v: u32| match lines.is_corner(v) {
            true => 2,
            false => u8::from(lines.contains(v)),
        };
        let (mut keep, mut gone) = (a, b);
        if rank(b) > rank(a) || rank(a) == rank(b) && b < a {
            (keep, gone) = (b, a);
        }
        if rank(gone) == 2 || !lines.can_merge(keep, gone) {
            return None;
        }
        let at = |v: u32| self.polygons.at(v);
        let mut quadric = self.quadrics[a as usize];
        quadric.add(&self.quadrics[b as usize]);
        let error = |p: Vec3| quadric.error(p.as_dvec3());
        let best = |choices: &[Vec3]| {
            let errors = choices.iter().map(|p| (*p, error(*p)));
            errors.min_by(|a, b| a.1.total_cmp(&b.1)).expect("a choice")
        };
        let middle = (at(a) + at(b)) * 0.5;
        let (at, error) = match [rank(keep), rank(gone)] {
            [2, _] | [_, 0] if rank(keep) > 0 => best(&[at(keep)]),
            [1, 1] => {
                let seam = |v: u32| lines.around(v).iter().any(|(_, kind)| *kind == Kind::Seam);
                match seam(keep) || seam(gone) {
                    // Only at the vertices is it known where the texture goes on.
                    true if !self.seam_is_even(keep, gone) => return None,
                    true => best(&[at(keep)]),
                    false => best(&[middle, at(a), at(b)]),
                }
            }
            _ => {
                let length = f64::from(at(a).distance(at(b)));
                let free = quadric.minimum();
                let free = free.filter(|p| p.distance(middle.as_dvec3()) < length * 0.6);
                match free {
                    Some(p) => best(&[p.as_vec3(), middle, at(a), at(b)]),
                    None => best(&[middle, at(a), at(b)]),
                }
            }
        };
        Some(Union {
            keep,
            gone,
            at,
            error,
            free: rank(keep) == 0,
        })
    }

    /// Whether a vertex can leave a seam without moving the texture on either side.
    fn seam_is_even(&self, keep: u32, gone: u32) -> bool {
        let lines = &self.polygons.lines;
        let around = lines.around(gone);
        let Some(&(next, _)) = around.iter().find(|(v, _)| *v != keep) else {
            return false;
        };
        let at = |v: u32| self.polygons.at(v);
        let share = {
            let way = at(next) - at(keep);
            (at(gone) - at(keep)).dot(way) / way.length_squared()
        };
        if around.len() != 2 || !(0.0..=1.0).contains(&share) {
            return false;
        }
        [false, true].into_iter().all(|other| {
            // The faces on one side of both parts of the seam.
            let turned = |a: u32, b: u32| if other { (b, a) } else { (a, b) };
            let (a, b) = turned(keep, gone);
            let (c, d) = turned(gone, next);
            let (Some(first), Some(second)) =
                (self.polygons.face_at(a, b), self.polygons.face_at(c, d))
            else {
                return true;
            };
            let uv = |face: u32, v: u32| self.uv_in(&self.polygons.faces[face as usize], v);
            let (Some(from), Some(middle), Some(to)) =
                (uv(first, keep), uv(first, gone), uv(second, next))
            else {
                return false;
            };
            // Along the seam the texture may slide as it does anywhere else, but beside it
            // there may be no texture.
            let way = to - from;
            let off = middle - from.lerp(to, share);
            let along = off.dot(way) / way.length_squared();
            along.abs() < 0.2 && (off - way * along).length() < 0.01 * way.length()
        })
    }

    /// Texture coordinate of the original at the corner of a face.
    fn uv_in(&self, face: &Face, vertex: u32) -> Option<Vec2> {
        let own = corners(face);
        let middle = own.iter().map(|&v| self.polygons.at(v)).sum::<Vec3>() / own.len() as f32;
        self.uv(self.polygons.at(vertex), middle)
    }

    /// Texture coordinate of the original at a place, in the chart toward the middle of a
    /// face.
    fn uv(&self, at: Vec3, middle: Vec3) -> Option<Vec2> {
        let reach = at.distance(middle).max(1e-3);
        let inside = at.lerp(middle, 0.03);
        let found = self.ground.source.nearest(inside, reach * 2.0)?;
        let mesh = &self.ground.source.original.mesh;
        let [a, b, c] = mesh
            .corners(found.triangle)
            .map(|p| p / self.ground.source.unit);
        // Go on in the plane of the triangle to the place itself.
        let normal = area_normal([a, b, c]);
        let scale = 1.0 / normal.length_squared();
        let part = |x: Vec3, y: Vec3| (y - x).cross(at - x).dot(normal) * scale;
        let weights = Vec3::new(part(b, c), part(c, a), part(a, b));
        let weights = match weights.is_finite() && weights.abs().max_element() < 20.0 {
            true => weights / weights.element_sum(),
            false => found.weights,
        };
        let uvs = self.uvs[found.triangle as usize];
        Some(uvs[0] * weights.x + uvs[1] * weights.y + uvs[2] * weights.z)
    }

    /// Whether the two faces that a vertex has besides one that goes make one good face.
    fn can_leave(&self, vertex: u32, index: u32, union: &Union) -> bool {
        let polygons = &self.polygons;
        let mut others = polygons.around[vertex as usize]
            .iter()
            .filter(|f| **f != index);
        let (Some(&first), Some(&second)) = (others.next(), others.next()) else {
            return false;
        };
        let renamed = |v: u32| if v == union.gone { union.keep } else { v };
        let outline = polygons.outline_without(vertex, [first, second]);
        let outline: Vec<u32> = outline.into_iter().map(renamed).collect();
        let [a, b, c, d] = outline[..] else {
            return false;
        };
        let at = [a, b, c, d].map(|v| match v == union.keep {
            true => union.at,
            false => polygons.at(v),
        });
        a != c && b != d && polygons.cost_at(&outline, &at) < 6.0
    }

    /// How the faces around two vertices come to look when both are at one place, without
    /// those that go. `None` if one becomes too crooked.
    fn look(&self, union: &Union, gone: [u32; 2]) -> Option<(f32, f32)> {
        let polygons = &self.polygons;
        // A new triangle may be as crooked as the one that goes for it.
        let most = polygons.cost(corners(&polygons.faces[gone[0] as usize]));
        let most = (most * 1.2).max(8.0);
        let (mut before, mut after) = (0.0, 0.0);
        for (v, other) in [(union.keep, union.gone), (union.gone, union.keep)] {
            for &f in &polygons.around[v as usize] {
                if gone.contains(&f) {
                    continue;
                }
                let own = corners(&polygons.faces[f as usize]);
                if own.contains(&other) {
                    // It loses the side between both. Only one of them counts it.
                    if v == union.gone {
                        let rest: Vec<u32> = own.iter().copied().filter(|c| *c != v).collect();
                        let place = |c: &u32| match *c == other {
                            true => union.at,
                            false => polygons.at(*c),
                        };
                        let at: Vec<Vec3> = rest.iter().map(place).collect();
                        let new = polygons.cost_at(&rest, &at);
                        if rest.len() != 3 || new > most {
                            return None;
                        }
                        before += polygons.cost(own);
                        after += new;
                    }
                    continue;
                }
                let mut at = [Vec3::ZERO; 4];
                for (at, &corner) in at.iter_mut().zip(own) {
                    *at = match corner == v {
                        true => union.at,
                        false => polygons.at(corner),
                    };
                }
                let new = polygons.cost_at(own, &at[..own.len()]);
                let old = polygons.cost(own);
                if new > 6.0 && new > old {
                    return None;
                }
                before += old;
                after += new;
            }
        }
        Some((before, after))
    }

    /// Like [`Self::look`], at the middle if the place nearest to the shape is a bad one
    /// for the faces.
    fn look_or_move(&self, union: &mut Union, gone: [u32; 2]) -> Option<(f32, f32)> {
        self.look(union, gone).or_else(|| {
            if !union.free {
                return None;
            }
            let (a, b) = (union.keep, union.gone);
            union.at = (self.polygons.at(a) + self.polygons.at(b)) * 0.5;
            let mut quadric = self.quadrics[a as usize];
            quadric.add(&self.quadrics[b as usize]);
            union.error = quadric.error(union.at.as_dvec3());
            self.look(union, gone)
        })
    }

    /// What it costs to take out a face: one of four sides by joining the corners `turn`
    /// and `turn + 2`, a triangle by joining `turn` and the one after it.
    fn cost(&self, index: u32, turn: u8) -> Option<(Union, f64)> {
        let polygons = &self.polygons;
        let quad = polygons.faces[index as usize];
        if quad[0] == NONE {
            return None;
        }
        if quad[3] == NONE {
            return self.triangle_cost(index, turn);
        }
        if turn > 1 {
            return None;
        }
        let [a, b, c, d] = [0, 1, 2, 3].map(|i| quad[(usize::from(turn) + i) % 4]);
        if self.is_crowded(a) || self.is_crowded(c) {
            return None;
        }
        let mut union = self.union(a, c)?;
        if polygons.connected(a, c) {
            return None;
        }
        // The other corners lose a face and need enough to stay part of the surface. One
        // that is left between two faces only goes too.
        let leaves = |v: u32| {
            polygons.around[v as usize].len() == 3
                && !polygons.lines.contains(v)
                && !polygons.lines.is_corner(v)
        };
        for v in [b, d] {
            let least = if polygons.is_border(v) { 2 } else { 4 };
            if polygons.around[v as usize].len() < least && !leaves(v) {
                return None;
            }
        }
        match [leaves(b), leaves(d)] {
            [false, false] => {}
            [true, false] if self.can_leave(b, index, &union) => {}
            [false, true] if self.can_leave(d, index, &union) => {}
            _ => return None,
        }
        let near = polygons.neighbors(a);
        let mut shared = polygons.neighbors(c).into_iter();
        if shared.any(|v| v != b && v != d && near.contains(&v)) {
            return None;
        }
        let (keep, gone) = (union.keep, union.gone);
        let more = polygons.around[gone as usize].len() as i32 - 2;
        let mut worse = polygons.penalty(&[(keep, more)]) - polygons.excess(gone, 0);
        for v in [b, d] {
            worse += match leaves(v) {
                true => -polygons.excess(v, 0),
                false => polygons.penalty(&[(v, -1)]),
            };
        }
        let (before, after) = self.look_or_move(&mut union, [index; 2])?;
        let size = f64::from(area(polygons, &quad));
        let order = 1.0 + f64::from(worse) + 0.5 * f64::from(after - before);
        let cost = union.error + ORDER * size * size * order.max(0.05);
        Some((union, cost))
    }

    /// What it costs to take out a triangle by joining the ends of one side. A face of four
    /// sides beyond that side becomes a triangle, which can find a partner there.
    fn triangle_cost(&self, index: u32, turn: u8) -> Option<(Union, f64)> {
        let polygons = &self.polygons;
        let own = polygons.faces[index as usize];
        let [a, b, c] = [0, 1, 2].map(|i| own[(usize::from(turn) + i) % 3]);
        if self.is_crowded(a) || self.is_crowded(b) {
            return None;
        }
        let mut union = self.union(a, b)?;
        let beyond = polygons.face_at(b, a);
        let other = beyond.map(|f| polygons.faces[f as usize]);
        // A second triangle goes as well.
        let twin = other.filter(|face| face[3] == NONE);
        let apex = twin.map(|face| corners(&face).iter().copied().find(|v| *v != a && *v != b));
        let apex = apex.flatten();
        for v in [Some(c), apex].into_iter().flatten() {
            let least = if polygons.is_border(v) { 2 } else { 4 };
            if polygons.around[v as usize].len() < least {
                return None;
            }
        }
        let near = polygons.neighbors(a);
        let mut shared = polygons.neighbors(b).into_iter();
        if apex == Some(c) || shared.any(|v| v != c && Some(v) != apex && near.contains(&v)) {
            return None;
        }
        let count = |v: u32| polygons.around[v as usize].len() as i32;
        let both = 1 + i32::from(beyond.is_some());
        let left = count(a) + count(b) - both - 1 - i32::from(twin.is_some());
        let mut worse = polygons.penalty(&[(union.keep, left - count(union.keep))])
            - polygons.excess(union.gone, 0);
        for v in [Some(c), apex].into_iter().flatten() {
            worse += polygons.penalty(&[(v, -1)]);
        }
        let gone = [index, beyond.filter(|_| twin.is_some()).unwrap_or(index)];
        let (before, after) = self.look_or_move(&mut union, gone)?;
        let size = f64::from(area(polygons, &own)) * 2.0;
        let order = 1.0 + f64::from(worse) + 0.5 * f64::from(after - before);
        let cost = union.error + ORDER * size * size * order.max(0.05);
        Some((union, cost))
    }

    fn candidates(&self, faces: &[u32]) -> Vec<Candidate> {
        faces
            .par_iter()
            .with_min_len(512)
            .flat_map_iter(|&face| {
                (0..3).filter_map(move |turn| {
                    Some(Candidate {
                        cost: self.cost(face, turn)?.1,
                        face,
                        turn,
                        version: self.version(face),
                    })
                })
            })
            .collect()
    }

    fn alive(&self) -> Vec<u32> {
        let faces = self.polygons.faces.par_iter().enumerate();
        faces
            .filter(|(_, face)| face[0] != NONE)
            .map(|(index, _)| index as u32)
            .collect()
    }

    /// Take out faces until about `goal` triangles are left. Gives the states passed on
    /// the way whenever half of the faces were gone, with the largest goal that leads
    /// there.
    fn reduce(&mut self, goal: usize) -> Result<Vec<(usize, Self)>, OperationError> {
        let goal = goal.max(8);
        let mut states = Vec::new();
        while self.left > goal {
            self.ground.cancel.check()?;
            let before = self.left;
            let candidates = self.candidates(&self.alive());
            // The cheapest are looked at together. Rows that cost as little go first.
            let round = ((self.left as f64 * ROUND) as usize).max(4);
            let count = round.min(self.left - goal).div_ceil(2);
            let mut costs: Vec<f64> = candidates.iter().map(|c| c.cost).collect();
            let limit = match count < costs.len() {
                true => *costs.select_nth_unstable_by(count, f64::total_cmp).1,
                false => f64::INFINITY,
            };
            // No round depends on a goal that is further away than this.
            let least = goal.max(before.saturating_sub(round * 2));
            match self.rows_in[0] {
                0 => {
                    let left = self.left;
                    self.take_rows(limit, least);
                    // Faces without an order have hardly any rows, and looking takes long.
                    let wait = match left - self.left < round / 20 {
                        true => (self.rows_in[1] * 2 + 1).min(7),
                        false => 0,
                    };
                    self.rows_in = [wait; 2];
                }
                _ => self.rows_in[0] -= 1,
            }
            // The rows may have taken all that this round is for. When few faces are left
            // over, taking them out one by one would only make small results irregular.
            let near = goal + goal / if goal < 20_000 { 40 } else { 200 };
            if before - self.left < round && (self.left > near || self.left == before) {
                self.take_faces(candidates, limit, least);
            }
            self.tidy();
            if before - self.left < round / 2 && self.left > goal {
                // Most faces left have become too crooked to lose one beside them.
                // Triangles cannot go at all, so they have to become pairs again.
                self.pair_rest();
                self.even(2);
            }
            if before - self.left <= round / 50 {
                self.poor += 1;
                if self.poor > 3 {
                    break;
                }
            }
            if self.left < self.polygons.faces.len() {
                self.compact();
                if before - goal >= round * 2 {
                    states.push((before - round * 2, self.clone()));
                }
            }
        }
        self.settle();
        Ok(states)
    }

    /// Forget what is gone, or every round would go through it again.
    fn compact(&mut self) {
        let new = self.polygons.compact();
        polygons::retain(&mut self.quadrics, &new);
        polygons::retain(&mut self.versions, &new);
        polygons::retain(&mut self.loose, &new);
        polygons::retain(&mut self.fresh, &new);
        if !self.hard.is_empty() {
            polygons::retain(&mut self.hard, &new);
        }
    }

    /// Take out single faces up to a cost.
    fn take_faces(&mut self, candidates: Vec<Candidate>, limit: f64, goal: usize) {
        let mut heap: BinaryHeap<Candidate> =
            candidates.into_iter().filter(|c| c.cost <= limit).collect();
        while self.left > goal {
            let Some(candidate) = heap.pop() else {
                return;
            };
            let is_gone = self.polygons.faces[candidate.face as usize][0] == NONE;
            if is_gone || self.version(candidate.face) != candidate.version {
                continue;
            }
            let Some((union, _)) = self.cost(candidate.face, candidate.turn) else {
                continue;
            };
            let quad = self.polygons.faces[candidate.face as usize];
            self.left -= triangles_in(&quad);
            self.polygons.set(candidate.face, DEAD);
            self.unite(&union);
            for &v in corners(&quad).iter().filter(|v| **v != union.gone) {
                self.touch(v);
                if self.polygons.around[v as usize].len() == 2 {
                    let near = self.polygons.neighbors(v);
                    if self.polygons.drop_vertex(v) {
                        self.left -= 2;
                        near.into_iter().for_each(|v| self.touch(v));
                    }
                }
            }
            let mut near: Vec<u32> = corners(&quad)
                .iter()
                .filter(|v| !self.is_crowded(**v))
                .flat_map(|v| self.polygons.around[*v as usize].iter().copied())
                .collect();
            near.sort_unstable();
            near.dedup();
            for face in near {
                for turn in 0..3 {
                    if let Some((_, cost)) = self.cost(face, turn).filter(|(_, c)| *c <= limit) {
                        heap.push(Candidate {
                            cost,
                            face,
                            turn,
                            version: self.version(face),
                        });
                    }
                }
            }
        }
    }

    /// Give the faces of a vertex to another one. A face that has both loses a side.
    fn unite(&mut self, union: &Union) {
        let (keep, gone) = (union.keep, union.gone);
        for f in self.polygons.around[gone as usize].clone() {
            let old = self.polygons.faces[f as usize];
            let own = corners(&old);
            let new = match own.contains(&keep) {
                false => old.map(|v| if v == gone { keep } else { v }),
                true if own.len() == 3 => DEAD,
                true => {
                    let rest: Vec<u32> = own.iter().copied().filter(|v| *v != gone).collect();
                    face(&rest)
                }
            };
            self.left -= triangles_in(&old) - triangles_in(&new);
            for &v in own.iter().filter(|v| **v != gone) {
                self.touch(v);
            }
            self.polygons.set(f, new);
        }
        self.absorb(union);
    }

    /// What the vertex that stays takes over from the other.
    fn absorb(&mut self, union: &Union) {
        let (i, j) = (union.keep as usize, union.gone as usize);
        self.polygons.positions[i] = union.at;
        self.polygons.lines.merge(union.keep, union.gone);
        let theirs = self.quadrics[j];
        self.quadrics[i].add(&theirs);
        let other = self.polygons.places[j];
        let own = &mut self.polygons.places[i];
        if !own.ridge {
            own.normal = (own.normal + other.normal).normalize_or(own.normal);
        }
        own.size = own.size.max(other.size);
        self.touch(union.keep);
    }

    /// Take out rows of faces, the cheapest first, that cost no more than `limit` for
    /// each face.
    fn take_rows(&mut self, limit: f64, goal: usize) {
        let mut waiting: Vec<(f64, Seed)> = chords::seeds(&self.polygons)
            .into_par_iter()
            .filter_map(|seed| {
                Some((
                    self.row_cost(&chords::through(&self.polygons, seed)?)?,
                    seed,
                ))
            })
            .filter(|(cost, _)| *cost <= limit)
            .collect();
        waiting.sort_by(|a, b| b.0.total_cmp(&a.0).then(b.1.cmp(&a.1)));
        while let Some((cost, seed)) = waiting.pop() {
            // Rows taken out before may have changed this one.
            let Some(chord) = chords::through(&self.polygons, seed) else {
                continue;
            };
            let Some(now) = self.row_cost(&chord).filter(|now| *now <= limit) else {
                continue;
            };
            if now > cost * 1.01 {
                let at = waiting.partition_point(|(other, _)| *other > now);
                waiting.insert(at, (now, seed));
                continue;
            }
            let faces = chord
                .faces
                .iter()
                .map(|f| &self.polygons.faces[*f as usize]);
            let gone: usize = faces.map(triangles_in).sum();
            // A little less than wanted is better than a row half taken out.
            let over = (goal + gone).saturating_sub(self.left);
            if over > goal / 50 && (over > goal / 12 || over + goal > self.left) {
                continue;
            }
            self.take_row(&chord);
        }
    }

    /// What it costs to take out a row, for each of its faces.
    fn row_cost(&self, chord: &Chord) -> Option<f64> {
        let mut seen: Vec<u32> = chord.rungs.as_flattened().to_vec();
        seen.sort_unstable();
        // A row that touches itself cannot shrink to a line.
        if seen.windows(2).any(|pair| pair[0] == pair[1]) {
            return None;
        }
        let polygons = &self.polygons;
        let mut sum = 0.0;
        for (i, &[a, b]) in chord.rungs.iter().enumerate() {
            let union = self.union(a, b)?;
            let faces = |v: u32| polygons.around[v as usize].len() as i32;
            let beside = polygons.around[a as usize]
                .iter()
                .filter(|f| polygons.around[b as usize].contains(f))
                .count() as i32;
            let more = faces(union.gone) - 2 * beside;
            let worse = polygons.penalty(&[(union.keep, more)]) - polygons.excess(union.gone, 0);
            let face = &polygons.faces[chord.faces[i.min(chord.faces.len() - 1)] as usize];
            let length = f64::from(polygons.at(a).distance_squared(polygons.at(b)));
            let order = 0.5 + f64::from(worse);
            sum += union.error + ORDER * f64::from(area(polygons, face)) * length * order;
        }
        Some((sum / chord.faces.len() as f64).max(0.0))
    }

    fn take_row(&mut self, chord: &Chord) -> bool {
        let unions: Option<Vec<Union>> =
            chord.rungs.iter().map(|&[a, b]| self.union(a, b)).collect();
        let Some(unions) = unions else {
            return false;
        };
        let around = &self.polygons.around;
        let rungs = chord.rungs.as_flattened().iter();
        let mut beside: Vec<u32> = rungs.flat_map(|&v| &around[v as usize]).copied().collect();
        beside.sort_unstable();
        beside.dedup();
        let cost = |polygons: &Polygons, f: u32| match &polygons.faces[f as usize] {
            [NONE, ..] => 0.0,
            face => polygons.cost(corners(face)),
        };
        let costs = beside.iter().map(|&f| (f, cost(&self.polygons, f)));
        let old_costs: Vec<(u32, f32)> = costs.collect();
        let mut journal: Vec<(u32, Face)> = Vec::new();
        for &f in &chord.faces {
            journal.push((f, self.polygons.faces[f as usize]));
            self.polygons.set(f, DEAD);
        }
        let old: Vec<Vec3> = unions.iter().map(|u| self.polygons.at(u.keep)).collect();
        for union in &unions {
            self.polygons.positions[union.keep as usize] = union.at;
            for f in self.polygons.around[union.gone as usize].clone() {
                let face = self.polygons.faces[f as usize];
                journal.push((f, face));
                let renamed = face.map(|v| if v == union.gone { union.keep } else { v });
                self.polygons.set(f, renamed);
            }
        }
        beside.retain(|f| self.polygons.faces[*f as usize][0] != NONE);
        let sound = beside.iter().all(|&f| {
            let own = self.polygons.faces[f as usize];
            corners(&own).iter().all(|&v| self.is_whole(v))
        });
        // Faces that were crooked before may stay so.
        let sound = sound
            && old_costs.iter().all(|&(f, old)| {
                let new = cost(&self.polygons, f);
                new < 8.0 || new <= old
            });
        if !sound {
            for (union, old) in unions.iter().zip(old) {
                self.polygons.positions[union.keep as usize] = old;
            }
            for (f, old) in journal.into_iter().rev() {
                self.polygons.set(f, old);
            }
            return false;
        }
        for (_, face) in &journal[..chord.faces.len()] {
            self.left -= triangles_in(face);
        }
        for union in &unions {
            self.absorb(union);
        }
        for f in beside {
            for v in corners(&self.polygons.faces[f as usize]).to_vec() {
                self.touch(v);
            }
        }
        true
    }

    /// Whether the faces around a vertex form one fan and no two of them share more than
    /// an edge.
    fn is_whole(&self, vertex: u32) -> bool {
        let faces = self.polygons.around[vertex as usize].len();
        let neighbors = self.polygons.neighbors(vertex).len();
        match self.polygons.is_border(vertex) {
            true => faces > 0 && neighbors == faces + 1,
            false => faces > 2 && neighbors == faces,
        }
    }

    /// Mend the connections where faces were taken out.
    fn tidy(&mut self) {
        let polygons = &mut self.polygons;
        for v in 0..polygons.positions.len() as u32 {
            if self.fresh[v as usize] && polygons.around[v as usize].len() == 2 {
                polygons.drop_vertex(v);
            }
        }
        // Few faces need it, so they are looked for together. A change can make others need
        // it that have a corner in common with a face around it.
        let fresh = &self.fresh;
        let near = |face: &Face, seen: &[bool]| {
            face[0] != NONE && corners(face).iter().any(|v| seen[*v as usize])
        };
        let known = &*polygons;
        let bad: Vec<bool> = (0..known.faces.len() as u32)
            .into_par_iter()
            .with_min_len(256)
            .map(|index| near(&known.faces[index as usize], fresh) && known.can_improve(index))
            .collect();
        let mut changed = vec![false; polygons.positions.len()];
        for index in 0..polygons.faces.len() as u32 {
            let own = polygons.faces[index as usize];
            if !near(&own, fresh) || !bad[index as usize] && !near(&own, &changed) {
                continue;
            }
            for (i, &a) in corners(&own).iter().enumerate() {
                let b = corners(&own)[(i + 1) % corners(&own).len()];
                if a > b {
                    continue;
                }
                let other = polygons.face_at(b, a).map(|f| polygons.faces[f as usize]);
                if !polygons.join_triangles(a, b) && polygons.redivide(a, b, None).is_none() {
                    continue;
                }
                for &v in corners(&own) {
                    self.versions[v as usize] = self.versions[v as usize].wrapping_add(1);
                }
                for &v in corners(&own).iter().chain(other.iter().flat_map(corners)) {
                    changed[v as usize] = true;
                    for &f in &polygons.around[v as usize] {
                        for &near in corners(&polygons.faces[f as usize]) {
                            changed[near as usize] = true;
                        }
                    }
                }
                break;
            }
        }
        self.fresh.fill(false);
        self.left = self.polygons.faces.iter().map(triangles_in).sum();
    }

    /// Even out the faces where some were taken out, and bring them onto the original.
    fn settle(&mut self) {
        self.pair_rest();
        self.even(6);
        self.polygons.mend(&self.ground);
        self.polygons.relax(&self.ground, 2);
    }

    /// Bring the faces closer to squares without changing their sizes much.
    fn even(&mut self, rounds: usize) {
        let polygons = &mut self.polygons;
        let count = polygons.positions.len();
        let mut sizes = vec![0.0f32; count];
        for (v, size) in sizes.iter_mut().enumerate() {
            let near = polygons.neighbors(v as u32);
            let at = polygons.positions[v];
            let sum: f32 = near.iter().map(|&n| polygons.at(n).distance(at)).sum();
            *size = sum / near.len().max(1) as f32;
        }
        for _ in 0..3 {
            sizes = (0..count)
                .into_par_iter()
                .map(|v| {
                    let near = polygons.neighbors(v as u32);
                    let sum: f32 = near.iter().map(|&n| sizes[n as usize]).sum();
                    (sizes[v] * 2.0 + sum) / (2 + near.len()) as f32
                })
                .collect();
        }
        for (place, size) in polygons.places.iter_mut().zip(sizes) {
            place.size = size;
        }
        // What nothing happened to stays as it is.
        polygons.still = self.loose.iter().map(|loose| !loose).collect();
        polygons.relax(&self.ground, rounds);
    }

    fn made(&self) -> Result<Made, OperationError> {
        self.ground.cancel.check()?;
        let (mut surface, sources) =
            surface_of(&self.polygons, &self.ground).map_err(|unmade| unmade.reason)?;
        if surface.triangles.is_empty() {
            return Err(OperationError::Empty);
        }
        if !self.hard.is_empty() {
            let known = |v: &u32| self.polygons.lines.is_corner(*v) && self.hard[*v as usize];
            surface.hard.resize(sources.len(), false);
            for (hard, source) in surface.hard.iter_mut().zip(&sources) {
                *hard |= known(source);
            }
        }
        if !self.uvs.is_empty() {
            surface.uvs = self.texture(&surface)?;
        }
        Ok(Made::of(surface, self.ground.source.unit))
    }

    fn texture(&self, surface: &SurfaceMesh) -> Result<Vec<[Vec2; 3]>, OperationError> {
        let polygons = surface.polygons();
        let at = |v: u32| surface.positions[v as usize];
        surface
            .triangles
            .par_iter()
            .zip(&polygons.of_triangle)
            .map(|(triangle, face)| {
                let own = corners(&polygons.faces[*face as usize]);
                let middle = own.iter().map(|&v| at(v)).sum::<Vec3>() / own.len() as f32;
                let uvs = triangle.map(|v| self.uv(at(v), middle));
                let lost = || OperationError::Invalid("the texture was lost".into());
                let [a, b, c] = uvs.map(|uv| uv.ok_or_else(lost));
                Ok([a?, b?, c?])
            })
            .collect()
    }
}

fn area(polygons: &Polygons, face: &Face) -> f32 {
    let own = corners(face);
    let at = |i: usize| polygons.at(own[i]);
    match own.len() {
        3 => (at(1) - at(0)).cross(at(2) - at(0)).length() * 0.5,
        _ => (at(2) - at(0)).cross(at(3) - at(1)).length() * 0.5,
    }
}

/// Edges at which the texture is divided. At the pole of a ball each triangle has its own
/// texture coordinate, but the texture goes on between the other ends of its sides.
fn seams(mesh: &TriMesh) -> Vec<(u32, u32)> {
    /// Sides that end like this at one vertex by chance.
    const FEW: u32 = 3;
    let edges = (0..mesh.face_count() as u32 * 3).into_par_iter();
    let seams: Vec<(u32, u32, u32)> = edges
        .filter_map(|edge| {
            let twin = mesh.twin(edge).filter(|twin| edge < *twin)?;
            let (from, to) = (mesh.origin(edge), mesh.dest(edge));
            let goes_on = [
                mesh.uv(edge) == mesh.uv(next(twin)),
                mesh.uv(next(edge)) == mesh.uv(twin),
            ];
            match goes_on {
                [true, true] => None,
                [true, false] => Some((from, to, to)),
                [false, true] => Some((from, to, from)),
                [false, false] => Some((from, to, NONE)),
            }
        })
        .collect();
    let mut ends = vec![0u32; mesh.vertex_count()];
    for (.., end) in seams.iter().filter(|(.., end)| *end != NONE) {
        ends[*end as usize] += 1;
    }
    let is_pole = |end: u32| end != NONE && ends[end as usize] > FEW;
    let kept = seams.into_iter().filter(|(.., end)| !is_pole(*end));
    kept.map(|(a, b, _)| (a, b)).collect()
}

/// The distance to the faces and lines around each vertex.
fn quadrics(mesh: &TriMesh, lines: &Lines) -> Vec<Quadric> {
    /// Weight of leaving a line against leaving a face.
    const LINE: f64 = 2.0;
    let mut quadrics = vec![Quadric::default(); mesh.vertex_count()];
    let plane = |normal: DVec3, at: Vec3, weight: f64| {
        Quadric::plane(normal, -normal.dot(at.as_dvec3()), weight)
    };
    for (face, triangle) in (0..).zip(&mesh.triangles) {
        let at = mesh.corners(face);
        let normal = area_normal(at).as_dvec3();
        let area = normal.length();
        if area == 0.0 {
            continue;
        }
        let quadric = plane(normal / area, at[0], area / 6.0);
        for &v in triangle {
            quadrics[v as usize].add(&quadric);
        }
    }
    for (a, b, kind) in lines.edges() {
        let Some(edge) = mesh.find_edge(a, b).or_else(|| mesh.find_edge(b, a)) else {
            continue;
        };
        let [from, to] = [a, b].map(|v| mesh.positions[v as usize]);
        let length = f64::from(from.distance(to));
        let faces = [Some(edge / 3), mesh.twin(edge).map(|twin| twin / 3)];
        for face in faces.into_iter().flatten() {
            // A plane through the line that stands on the face.
            let normal = mesh
                .face_normal(face)
                .cross((to - from).normalize_or_zero());
            let Some(normal) = normal.as_dvec3().try_normalize() else {
                continue;
            };
            let weight = LINE * length * length * if kind == Kind::Border { 2.0 } else { 1.0 };
            let quadric = plane(normal, from, weight);
            for v in [a, b] {
                quadrics[v as usize].add(&quadric);
            }
        }
    }
    quadrics
}

/// The faces of a surface: the four-sided ones it has, and pairs of the other triangles.
fn faces_of(mesh: &TriMesh, lines: Lines) -> Polygons {
    let count = mesh.vertex_count();
    let places: Vec<Place> = (0..count as u32)
        .into_par_iter()
        .map(|v| Place {
            position: mesh.positions[v as usize],
            normal: mesh.normals[v as usize],
            size: {
                let near = mesh.neighbors(v);
                let at = mesh.positions[v as usize];
                let sum: f32 = near
                    .iter()
                    .map(|&n| at.distance(mesh.positions[n as usize]))
                    .sum();
                sum / near.len().max(1) as f32
            },
            ridge: lines.around(v).iter().any(|(_, kind)| kind.is_ridge()),
            undirected: true,
        })
        .collect();
    // Quads whose diagonal is a line are two sides, not one.
    let whole = |face: u32| {
        let half = mesh.other_half(face)?;
        let edge = face * 3 + u32::from(mesh.diagonals[face as usize]);
        let line = lines.joined(mesh.origin(edge), mesh.dest(edge));
        line.is_none().then_some((half, edge))
    };
    let mut faces = Vec::with_capacity(mesh.face_count() / 2);
    let mut used = vec![false; mesh.face_count()];
    for index in 0..mesh.face_count() as u32 {
        let Some((half, edge)) = whole(index) else {
            continue;
        };
        used[index as usize] = true;
        if index < half {
            let twin = mesh.twin(edge).expect("the other half");
            let far = mesh.origin(prev(twin));
            faces.push([
                mesh.origin(edge),
                far,
                mesh.dest(edge),
                mesh.origin(prev(edge)),
            ]);
        }
    }
    let free = |quad: &Face| lines.joined(quad[0], quad[2]).is_none();
    let mut pairs = polygons::pairs(mesh, &mesh.normals, free);
    pairs.retain(|(_, edge, twin)| [edge, twin].iter().all(|e| !used[**e as usize / 3]));
    polygons::sort(&mut pairs);
    for (_, edge, twin) in pairs {
        let [a, b] = [edge, twin].map(|edge| edge as usize / 3);
        if !used[a] && !used[b] {
            (used[a], used[b]) = (true, true);
            faces.push(polygons::quad_at(mesh, edge, twin));
        }
    }
    for (corners, used) in mesh.triangles.iter().zip(used) {
        if !used {
            faces.push(face(corners));
        }
    }
    Polygons::new(mesh.positions.clone(), places, lines, faces)
}
