//! Rebuilding a surface from even four-sided faces whose edges follow its shape.
//!
//! - `original`: the surface that all is made from, prepared once
//! - `planner`: results for settings that keep changing
//! - `prepare`: a working surface of suitable triangles, with borders, sharp edges and
//!   drawn guides along its edges
//! - `lines`: those borders, sharp edges and guides
//! - `sizes`: how long the edges shall be at every place
//! - `field`: direction and place of the new edges at every vertex
//! - `fit`: moving vertices of a result closer to the original
//! - `coarsen` and `chords`: taking faces out of a surface that has them already
//! - `extract`: merging the working surface to the vertices of the result
//! - `polygons`: pairing triangles and making the faces regular
//! - `specks`: parts that are too small for faces of the wanted size

mod chords;
mod coarsen;
mod extract;
mod field;
mod fit;
mod lines;
mod original;
mod planner;
mod polygons;
mod prepare;
mod sizes;
mod specks;

pub use coarsen::{ReduceSettings, reduce_from};
pub use original::Original;
pub use planner::{Planner, Rebuild};

use super::nearest::{Found, Nearest};
use super::{Cancel, MOST_FACES, OperationError, deviation, rebuild};
use crate::chunking::{ChunkedMesh, NO_DIAGONAL, SurfaceMesh};
use crate::trimesh::NONE;
use field::Field;
use glam::Vec3;
use lines::Kind;
use planner::{BaseSettings, Bases};
use polygons::Polygons;
use prepare::{Base, Ground, Work};
use rayon::prelude::*;
use std::collections::HashSet;
use std::sync::Arc;

/// Fewest and most four-sided faces that can be asked for. Of large numbers the memory
/// decides.
pub const FLOW_FACES: std::ops::RangeInclusive<usize> = 50..=MOST_FACES / 2;
/// Memory for each of them while they are made, besides the surface itself.
const WORK_BYTES: u64 = 2500;
/// Largest difference between the wanted and the made number of faces that is good
/// enough, as a share.
const COUNT_TOLERANCE: f32 = 0.06;
/// Results with fewer faces are counted in their final form.
const SMALL: usize = 3000;
/// Changes of the edge length for them. How regular so few faces get depends on where the
/// grid happens to lie, and trying again takes little time.
const SHIFTS: [f32; 3] = [0.985, 1.03, 0.97];
/// Tries to come as close to the original as asked for.
const TRIES: usize = 8;
/// Why a surface could not be made, and what helps.
const TOO_SMALL: &str = "parts of the object are too thin or too small for faces of this \
                         size. Ask for more faces";

/// A line on the surface that edges should run along.
#[derive(Debug, Clone, PartialEq)]
pub struct GuideCurve {
    /// Points in the space of the mesh.
    pub points: Vec<Vec3>,
    /// How far around the line the edges turn toward its direction, in edge lengths
    /// of the result.
    pub radius: f32,
    /// How much they turn, from 0 to 1. Edges on the line itself always follow it.
    pub strength: f32,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FlowSettings {
    /// Wanted number of four-sided faces.
    pub faces: usize,
    /// Largest distance from the original, as a share of the longest side of the object.
    /// If given, it decides how many faces are made and `faces` does not count.
    pub deviation: Option<f32>,
    /// How much the edges turn into the directions in which the surface bends, from
    /// 0 to 1.
    pub curvature: f32,
    /// How much smaller faces get where the surface bends, from 0 to 1.
    pub adapt: f32,
    /// How many times as long as the smallest edges those on flat areas may be when
    /// `adapt` is 1.
    pub largest: f32,
    /// Smaller faces where the surface is masked.
    pub finer_in_mask: bool,
    /// Keep edges at which the surface turns sharply.
    pub sharp_edges: bool,
    /// Smaller faces along these edges.
    pub finer_at_edges: bool,
}

impl Default for FlowSettings {
    fn default() -> Self {
        Self {
            faces: 10_000,
            deviation: None,
            curvature: 0.5,
            adapt: 0.0,
            largest: 8.0,
            finer_in_mask: false,
            sharp_edges: true,
            finer_at_edges: false,
        }
    }
}

/// A rebuilt surface.
#[derive(Debug, Clone)]
pub struct Rebuilt {
    pub mesh: ChunkedMesh,
    /// Largest distance between it and the original, in both directions, as a share of the
    /// longest side of the object.
    pub deviation: f32,
}

impl Rebuilt {
    /// `deviation` is given as the original measures it.
    fn new(
        original: &Original,
        surface: SurfaceMesh,
        deviation: f32,
    ) -> Result<Self, OperationError> {
        let (mut mesh, _) = rebuild(surface, &original.chunks.config)?;
        mesh.uv_layout = original.chunks.uv_layout;
        Ok(Self {
            mesh,
            deviation: deviation / original.side(),
        })
    }

    /// Compare a finished surface with its original.
    fn measured(original: &Original, surface: SurfaceMesh) -> Result<Self, OperationError> {
        let positions = surface.positions.par_iter();
        let positions = positions.map(|p| original.inward(*p, 1.0)).collect();
        let new = Nearest::new(positions, surface.triangles.clone());
        let deviation = deviation::measure(&original.nearest, &new).largest;
        Self::new(original, surface, deviation)
    }
}

/// Rebuild a surface from about the wanted number of faces. Four-sided faces are kept
/// as pairs of triangles; see [`SurfaceMesh::polygons`].
pub fn flow(
    mesh: &ChunkedMesh,
    settings: &FlowSettings,
    guides: &[GuideCurve],
) -> Result<ChunkedMesh, OperationError> {
    let original = Original::of(mesh)?;
    let made = flow_from(&original, settings, guides, &Cancel::default())?;
    Ok(made.mesh)
}

/// [`flow`] from an original that was prepared before.
pub fn flow_from(
    original: &Arc<Original>,
    settings: &FlowSettings,
    guides: &[GuideCurve],
    cancel: &Cancel,
) -> Result<Rebuilt, OperationError> {
    let mut bases = Bases::new(Arc::clone(original));
    run(&mut bases, settings, guides, Effort::Full, cancel)
}

/// How much work a result is worth.
#[derive(Clone, Copy, PartialEq)]
enum Effort {
    Full,
    /// Enough to see where faces come to lie. The number of faces and the distance are not
    /// brought to what was asked for, and neither is measured. No more than so many faces
    /// are made.
    Draft(usize),
}

impl Effort {
    /// Most faces to make.
    fn most(self) -> usize {
        match self {
            Self::Full => *FLOW_FACES.end(),
            Self::Draft(most) => most.max(*FLOW_FACES.start()),
        }
    }

    /// Size of the triangles that faces are laid on against the usual one. Faces of
    /// different sizes need smaller ones to tell the sizes.
    fn detail(self, adapts: bool) -> f32 {
        match self {
            Self::Draft(_) => 1.3,
            Self::Full if adapts => 0.75,
            Self::Full => 1.0,
        }
    }

    /// Rounds of smoothing, and of turning edges.
    fn rounds(self) -> usize {
        match self {
            Self::Full => 4,
            Self::Draft(_) => 2,
        }
    }
}

fn run(
    bases: &mut Bases,
    settings: &FlowSettings,
    guides: &[GuideCurve],
    effort: Effort,
    cancel: &Cancel,
) -> Result<Rebuilt, OperationError> {
    let valid = guides
        .iter()
        .filter(|guide| guide.points.iter().all(|p| p.is_finite()));
    let guides: Vec<GuideCurve> = valid.cloned().collect();
    match settings.deviation {
        None => by_count(bases, settings, &guides, effort, cancel),
        Some(share) => by_deviation(bases, share, settings, &guides, effort, cancel),
    }
}

fn room_for(faces: usize) -> Result<(), OperationError> {
    painting::memory::room_for(faces as u64 * WORK_BYTES).map_err(OperationError::Memory)
}

fn inward(original: &Original, guides: &[GuideCurve], unit: f32) -> Vec<GuideCurve> {
    let measured = guides.iter().map(|guide| GuideCurve {
        points: guide
            .points
            .iter()
            .map(|p| original.inward(*p, unit))
            .collect(),
        ..guide.clone()
    });
    measured.collect()
}

/// Area of the smallest part to remesh. Parts may consist of small faces only.
fn smallest(settings: &FlowSettings) -> f32 {
    let adapt = settings.adapt.clamp(0.0, 1.0);
    specks::SMALLEST / (1.0 + (settings.largest.clamp(1.0, 20.0) - 1.0) * adapt)
}

fn by_count(
    bases: &mut Bases,
    settings: &FlowSettings,
    guides: &[GuideCurve],
    effort: Effort,
    cancel: &Cancel,
) -> Result<Rebuilt, OperationError> {
    let faces = settings.faces.clamp(*FLOW_FACES.start(), effort.most());
    room_for(faces)?;
    // Everything below is measured in edge lengths of the result.
    let unit = (1.0 / faces as f32).sqrt();
    let original = Arc::clone(&bases.original);
    let guides = inward(&original, guides, unit);
    let adapts = settings.adapt > 0.0 || settings.finer_in_mask;
    let detail = effort.detail(adapts);
    let wanted = BaseSettings {
        unit,
        smallest: smallest(settings),
        sharp_edges: settings.sharp_edges,
        detail,
    };
    let base = bases.get(wanted, cancel)?;
    let sizes = sizes::by_bends(&base, settings, &guides);
    let work = base.work(sizes, &guides, effort.detail(false), cancel)?;
    let surface = lay_out(&work, settings, Some(faces), effort)?;
    Made::new(&base, surface).finish(&original, effort)
}

/// Find sizes with which the result stays within a distance of the original.
fn by_deviation(
    bases: &mut Bases,
    share: f32,
    settings: &FlowSettings,
    guides: &[GuideCurve],
    effort: Effort,
    cancel: &Cancel,
) -> Result<Rebuilt, OperationError> {
    let original = &Arc::clone(&bases.original);
    let wanted = share.max(1e-6) * original.side();
    // Bends are measured over about one face, so the size of the faces has to be known
    // roughly before.
    let mut unit = (1.0f32 / 10_000.0).sqrt();
    let mut round = 0;
    let (base, guides, mut sizes, most) = loop {
        let near = inward(original, guides, unit);
        let own = BaseSettings {
            unit,
            smallest: specks::SMALLEST / 20.0,
            sharp_edges: settings.sharp_edges,
            detail: effort.detail(true),
        };
        let base = bases.get(own, cancel)?;
        let (sizes, most) = sizes::by_distance(&base, wanted / unit, settings, &near);
        let count = sizes::count(&base, &sizes) as f64;
        let range = (*FLOW_FACES.start() as f64, effort.most() as f64);
        let faces = count.clamp(range.0, range.1);
        room_for(faces as usize)?;
        let next = (1.0 / faces).sqrt() as f32;
        round += 1;
        if (0.75..1.33).contains(&(next / unit)) || round == 4 {
            let larger = (count / range.1).max(1.0).sqrt() as f32;
            let sizes: Vec<f32> = sizes.into_iter().map(|size| size * larger).collect();
            break (base, near, sizes, most * larger);
        }
        unit = next;
    };
    let mut best: Option<Made> = None;
    let mut problem = OperationError::Empty;
    for round in 0..TRIES {
        room_for(sizes::count(&base, &sizes) as usize)?;
        let work = base.work(Some(sizes.clone()), &guides, effort.detail(false), cancel)?;
        let surface = match lay_out(&work, settings, None, effort) {
            Ok(surface) => surface,
            Err(OperationError::Invalid(reason)) => {
                // Smaller faces fit where these did not.
                problem = OperationError::Invalid(reason);
                sizes.iter_mut().for_each(|size| *size *= 0.8);
                continue;
            }
            Err(error) => return Err(error),
        };
        let mut made = Made::new(&base, surface);
        if effort != Effort::Full {
            return made.finish(original, effort);
        }
        let (mut new, mut found) = made.measure(original);
        cancel.check()?;
        for _ in 0..3 {
            if found.largest <= wanted || found.largest > fit::REACH * wanted {
                break;
            }
            let Some(closer) = fit::closer(original, &made, &new, &found, wanted) else {
                break;
            };
            let (closer_new, closer_found) = closer.measure(original);
            if closer_found.largest >= found.largest {
                break;
            }
            (made, new, found) = (closer, closer_new, closer_found);
        }
        let reached = found.largest <= wanted;
        let enough = found.largest > 0.6 * wanted || round >= 2;
        let errors = around(&base, &new, &found.by_triangle, wanted);
        let better = match &best {
            None => true,
            Some(best) => match [best.deviation <= wanted, reached] {
                [true, true] => made.surface.triangles.len() < best.surface.triangles.len(),
                [true, false] => false,
                [false, true] => true,
                [false, false] => found.largest < best.deviation,
            },
        };
        if better {
            best = Some(Made {
                deviation: found.largest,
                ..made
            });
        }
        if reached && enough {
            break;
        }
        // The faces lie anew in each try. What was tightened once has to stay so, or the
        // places that are too far off only move around.
        let loosen = round == 0 || reached;
        let distance = wanted / base.source.unit;
        sizes = sizes::corrected(&base, &sizes, &errors, distance, loosen, most);
    }
    best.ok_or(problem)?.finish(original, effort)
}

/// The distance found near each vertex of the base, in its own lengths.
fn around(base: &Base, new: &Nearest, found: &[f32], wanted: f32) -> Vec<f32> {
    let unit = base.source.unit;
    let wide = deviation::widened(new.triangles(), found, new.positions().len());
    let places: Vec<Vec3> = base.mesh.positions.iter().map(|p| *p * unit).collect();
    let error = |near: Option<Found>| near.map_or(wanted, |near| wide[near.triangle as usize]);
    new.find_all(&places, |_, near| error(near) / unit)
}

/// A new surface in the lengths of a base, with the parts that were too small.
struct Made {
    surface: SurfaceMesh,
    unit: f32,
    /// As the original measures it.
    deviation: f32,
}

impl Made {
    fn new(base: &Base, mut surface: SurfaceMesh) -> Self {
        if let Some(specks) = &base.specks {
            specks::put_back(&mut surface, specks);
        }
        Self::of(surface, base.source.unit)
    }

    fn of(surface: SurfaceMesh, unit: f32) -> Self {
        Self {
            surface,
            unit,
            deviation: f32::NAN,
        }
    }

    fn measure(&self, original: &Original) -> (Nearest, deviation::Deviation) {
        let positions = self.surface.positions.iter().map(|p| *p * self.unit);
        let new = Nearest::new(positions.collect(), self.surface.triangles.clone());
        let found = deviation::measure(&original.nearest, &new);
        (new, found)
    }

    fn finish(mut self, original: &Original, effort: Effort) -> Result<Rebuilt, OperationError> {
        if self.deviation.is_nan() && effort == Effort::Full {
            self.deviation = self.measure(original).1.largest;
        }
        let mut surface = self.surface;
        let unit = self.unit;
        let positions = surface.positions.par_iter_mut();
        positions.for_each(|p| *p = original.outward(*p, unit));
        surface.refresh_normals();
        Rebuilt::new(original, surface, self.deviation)
    }
}

/// Lay faces on a working surface. Without a number of faces the sizes alone count.
fn lay_out(
    work: &Work,
    settings: &FlowSettings,
    faces: Option<usize>,
    effort: Effort,
) -> Result<SurfaceMesh, OperationError> {
    let directions = preferred(work, settings.curvature);
    let mut field = Field::new(work, &directions, effort.rounds())?;
    if effort != Effort::Full {
        field.arrange(1.0)?;
        let mut polygons = Polygons::pair(extract::extract(work, &field, effort.rounds()));
        polygons.sketch(&work.ground);
        // A fold here and there may be seen for a moment, but nothing is not better.
        let made = surface_of(&polygons, &work.ground);
        return made
            .map(|(surface, _)| surface)
            .map_err(|unmade| unmade.reason);
    }
    let mut best: Option<(f32, f32, Polygons)> = None;
    let mut length = 1.0;
    let mut more = SHIFTS.iter();
    for _ in 0..3 + SHIFTS.len() {
        field.arrange(length)?;
        let mut polygons = Polygons::pair(extract::extract(work, &field, effort.rounds()));
        work.ground.cancel.check()?;
        let Some(faces) = faces else {
            best = Some((0.0, length, polygons));
            break;
        };
        // A small surface loses a larger share of its faces below, but takes no time.
        if faces < SMALL {
            polygons.improve(&work.ground);
        }
        let ratio = polygons.expected_count() / faces as f32;
        let off = ratio.max(1e-3).ln().abs();
        let fits = off < COUNT_TOLERANCE;
        // Among those with the right number the most regular one counts.
        let worse = match fits && faces < SMALL {
            true => polygons.irregular() - 1.0,
            false => off,
        };
        if best.as_ref().is_none_or(|(least, ..)| worse < *least) {
            best = Some((worse, length, polygons));
        }
        match fits {
            false => length *= ratio.sqrt().clamp(0.5, 2.0),
            true if faces >= SMALL => break,
            true => match more.next() {
                Some(shift) => length *= shift,
                None => break,
            },
        }
    }
    let (_, length, polygons) = best.ok_or(OperationError::Empty)?;
    let mut made = finish(work, polygons);
    // Whether a face cannot be unfolded depends on where the grid happens to lie, and on
    // sharp edges too close to each other. Those are given up there.
    let mut fewer_lines = None;
    for nudge in [0.97, 1.03, 0.94, 1.06] {
        let Err(unmade) = &made else {
            break;
        };
        work.ground.cancel.check()?;
        let work = fewer_lines.get_or_insert_with(|| work.clone());
        if work.lines.drop_sharp(&unmade.places, &work.mesh.positions) {
            field = Field::new(work, &directions, effort.rounds())?;
        }
        field.arrange(length * nudge)?;
        made = finish(
            work,
            Polygons::pair(extract::extract(work, &field, effort.rounds())),
        );
    }
    work.ground.cancel.check()?;
    made.map_err(|unmade| unmade.reason)
}

/// The direction each vertex prefers, from the guides around it and from the way the
/// surface bends, or where it is flat from the way the sizes change.
fn preferred(work: &Work, curvature: f32) -> Vec<(Vec3, f32)> {
    let curvature = curvature.clamp(0.0, 1.0);
    (0..work.mesh.vertex_count())
        .into_par_iter()
        .map(|v| {
            let ((guide, strength), bend, size) = (work.pull[v], work.bends[v], work.sizes[v]);
            // Nothing to follow where it bends the same way all around, or hardly.
            let clear = (bend.difference * size / (bend.most * size + 0.02)).min(1.0);
            let pull = curvature * curvature * 0.8 * clear * clear;
            if strength * 0.9 >= pull && strength > 0.0 {
                return (guide, strength * 0.9);
            }
            let (away, growth) = growth(work, v);
            let growth = 0.5 * growth * growth;
            match growth > pull {
                true => (away, growth),
                false => (bend.direction, pull),
            }
        })
        .collect()
}

/// The way in which the wanted sizes grow at a vertex, and how fast against the fastest
/// allowed. Rows end where faces grow. If the edges run that way only one of both sets of
/// rows has to.
fn growth(work: &Work, v: usize) -> (Vec3, f32) {
    let mesh = &work.mesh;
    let (mut sum, mut fastest) = (Vec3::ZERO, 0.0f32);
    if work.closing[v] {
        return (sum, fastest);
    }
    mesh.for_each_outgoing(v as u32, |edge| {
        let other = mesh.dest(edge) as usize;
        let way = mesh.positions[other] - mesh.positions[v];
        let length = way.length();
        if !work.closing[other] && length > 0.0 {
            let slope = (work.sizes[other] - work.sizes[v]) / length;
            sum += way / length * slope;
            fastest = fastest.max(slope.abs());
        }
    });
    let normal = mesh.normals[v];
    let flat = sum - normal * sum.dot(normal);
    (flat.normalize_or_zero(), (fastest / sizes::GRADE).min(1.0))
}

/// Why faces did not make a whole surface, and where some of them are turned over.
struct Unmade {
    reason: OperationError,
    places: Vec<Vec3>,
}

impl From<OperationError> for Unmade {
    fn from(reason: OperationError) -> Self {
        let places = Vec::new();
        Self { reason, places }
    }
}

/// Divide faces into triangles. Tells the source of each vertex too. Fails if the surface
/// has gaps.
fn surface_of(polygons: &Polygons, ground: &Ground) -> Result<(SurfaceMesh, Vec<u32>), Unmade> {
    let mut place = vec![NONE; polygons.vertex_count()];
    let mut sources = Vec::new();
    for &vertex in polygons.alive().flat_map(polygons::corners) {
        if place[vertex as usize] == NONE {
            place[vertex as usize] = sources.len() as u32;
            sources.push(vertex);
        }
    }
    let mut surface = SurfaceMesh::default();
    for &vertex in &sources {
        let v = vertex as usize;
        surface.positions.push(polygons.positions[v]);
        surface.normals.push(polygons.places[v].normal);
        let sharp = |(_, kind): &(u32, Kind)| *kind == Kind::Sharp;
        surface
            .hard
            .push(polygons.lines.around(vertex).iter().any(sharp));
    }
    if !surface.hard.contains(&true) {
        surface.hard = Vec::new();
    }
    if ground.source.is_masked() {
        let vertices = sources.par_iter().zip(&surface.positions);
        let masked = |(&vertex, p): (&u32, &Vec3)| {
            let place = &polygons.places[vertex as usize];
            let reach = 2.0 * place.size.max(1.0);
            ground.source.masked_at(*p, place.normal, reach)
        };
        surface.mask = vertices.map(masked).collect();
    }
    let key = |a: u32, b: u32| (a.min(b), a.max(b));
    let mut edges: HashSet<(u32, u32)> = polygons
        .alive()
        .flat_map(|face| {
            let own = polygons::corners(face);
            (0..own.len()).map(|i| key(own[i], own[(i + 1) % own.len()]))
        })
        .collect();
    for face in polygons.alive() {
        let own = polygons::corners(face);
        let at = |i: usize| polygons.positions[own[i] as usize];
        let new = |i: usize| place[own[i] as usize];
        if own.len() == 3 {
            surface.triangles.push([new(0), new(1), new(2)]);
            surface.diagonals.push(NO_DIAGONAL);
            continue;
        }
        let normal = polygons.normal_of(own);
        // The diagonal at which the face is less bent and nothing folds.
        let bend = |[a, b, c, d]: [usize; 4]| {
            let first = (at(b) - at(a)).cross(at(c) - at(a)).normalize_or_zero();
            let second = (at(c) - at(a)).cross(at(d) - at(a)).normalize_or_zero();
            let folded = first.dot(normal) <= 1e-3 || second.dot(normal) <= 1e-3;
            first.dot(second) - if folded { 4.0 } else { 0.0 } - at(a).distance(at(c)) * 0.05
        };
        // Two faces side by side twice must not both be divided between the same
        // corners.
        let free = [key(own[0], own[2]), key(own[1], own[3])].map(|edge| !edges.contains(&edge));
        // Where nothing changed the surface stays exactly as it was.
        let still = |v: &u32| polygons.still.get(*v as usize) == Some(&true);
        let first = match free {
            [true, _] if own.iter().all(still) => true,
            [true, true] => bend([0, 1, 2, 3]) >= bend([1, 2, 3, 0]),
            [first, _] => first,
        };
        edges.insert(if first {
            key(own[0], own[2])
        } else {
            key(own[1], own[3])
        });
        if first {
            surface
                .triangles
                .extend([[0, 1, 2], [0, 2, 3]].map(|t| t.map(new)));
            surface.diagonals.extend([2, 0]);
        } else {
            surface
                .triangles
                .extend([[0, 1, 3], [1, 2, 3]].map(|t| t.map(new)));
            surface.diagonals.extend([1, 2]);
        }
    }
    // Nothing above may have torn or pinched the surface; make sure of it.
    let connected = surface.clone().connected()?;
    let open = connected
        .twins
        .as_flattened()
        .iter()
        .filter(|t| **t == NONE);
    let borders = polygons.lines.edges().into_iter();
    let borders = borders.filter(|(.., kind)| *kind == Kind::Border).count();
    if open.count() != borders {
        let reason = OperationError::Invalid("the new surface has gaps".into());
        return Err(reason.into());
    }
    Ok((surface, sources))
}

/// Improve the faces and divide them into triangles. Fails rather than return a surface
/// that is torn or folded.
fn finish(work: &Work, mut polygons: Polygons) -> Result<SurfaceMesh, Unmade> {
    polygons.improve(&work.ground);
    checked(work, &polygons)
}

/// Divide faces into triangles, if they make a whole surface without folds.
fn checked(work: &Work, polygons: &Polygons) -> Result<SurfaceMesh, Unmade> {
    let (surface, _) = surface_of(polygons, &work.ground)?;
    let turned = |corners: &[u32; 3]| {
        let [a, b, c] = corners.map(|v| surface.positions[v as usize]);
        let normal = (b - a).cross(c - a);
        let side = a.distance(b).max(b.distance(c)).max(c.distance(a));
        let found = work
            .ground
            .source
            .facing((a + b + c) / 3.0, normal, 2.0 * side.max(1.0));
        let facing =
            found.is_some_and(|found| work.ground.source.normal(found.triangle).dot(normal) > 0.0);
        !(normal.length() > 1e-4 * side * side && facing)
    };
    let places: Vec<Vec3> = surface
        .triangles
        .par_iter()
        .filter(|corners| turned(corners))
        .map(|corners| corners.map(|v| surface.positions[v as usize]))
        .map(|[a, b, c]| (a + b + c) / 3.0)
        .collect();
    if !places.is_empty() {
        let reason = OperationError::Invalid(TOO_SMALL.into());
        return Err(Unmade { reason, places });
    }
    Ok(surface)
}

#[cfg(all(test, feature = "bevy"))]
mod coarsen_tests;
#[cfg(all(test, feature = "bevy"))]
mod tests;
