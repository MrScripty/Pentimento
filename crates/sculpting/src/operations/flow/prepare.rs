//! The working surface: the original with triangles of a suitable size, closed, and
//! with the lines that the result has to follow running along its edges.
//!
//! All lengths are in edge lengths of the result.

use super::GuideCurve;
use super::lines::{Kind, Lines, mergeable};
use super::nearest::Nearest;
use crate::chunking::SurfaceMesh;
use crate::normals::face_shares;
use crate::operations::{OperationError, decimate, remesh};
use crate::trimesh::{NONE, TriMesh};
use crate::types::ChunkConfig;
use glam::{DVec3, Vec3};
use rayon::prelude::*;
use std::cmp::{Ordering, Reverse};
use std::collections::{BinaryHeap, HashMap};

/// Edges of the original are divided above this length, so that several triangles share
/// a face of the result; its direction could not be told otherwise.
const LONGEST: f32 = 0.6;
/// Edges below this length are merged, unless another would get longer than the next.
const SHORTEST: f32 = 0.38;
const LONGEST_MERGED: f32 = 0.72;
/// Faces that meet at a greater angle form a sharp edge (cosine of 40 degrees).
const SHARP_COS: f32 = 0.766;
/// The same for the surface at a distance on both sides (35 degrees).
const SIDES_COS: f32 = 0.819;
/// How far a line may move when it is simplified.
const LINE_TOLERANCE: f32 = 0.05;
/// Surfaces below this size are not worth dividing for threads.
const DIVIDE_FACES: usize = 200_000;

pub(super) struct Work {
    pub mesh: TriMesh,
    pub lines: Lines,
    /// Vertices that only close an opening. Their triangles are not surface.
    pub closing: Vec<bool>,
    /// The original surface. Its vertices are those of `mask`.
    pub original: Nearest,
    /// Protection of the original vertices, or empty.
    pub mask: Vec<f32>,
    /// The original lines, and what each of them is.
    pub drawn: Nearest,
    pub kinds: Vec<Kind>,
    /// Direction in which guides pull the edges at each vertex, and how strongly.
    pub pull: Vec<(Vec3, f32)>,
}

impl Work {
    /// The nearest point on a line of a kind.
    pub fn on_line(&self, at: Vec3, kind: Kind) -> Option<Vec3> {
        let same = |index: u32| self.kinds[index as usize] == kind;
        let found = self.drawn.find(at, 2.0, same)?;
        Some(found.point)
    }

    pub fn is_surface(&self, corners: [u32; 3]) -> bool {
        corners.iter().all(|&v| !self.closing[v as usize])
    }
}

/// `surface` is measured in edge lengths of the result.
pub(super) fn prepare(
    surface: SurfaceMesh,
    guides: &[GuideCurve],
    sharp_edges: bool,
    detail: f32,
) -> Result<Work, OperationError> {
    let mut mesh = surface.connected()?;
    let mut lines = Lines::default();
    if sharp_edges {
        for (a, b) in creases(&mesh) {
            lines.join(a, b, Kind::Sharp);
        }
        lines.drop_roughness(&mesh.positions);
    }
    let borders = remesh::caps(&mesh);
    for &(a, b) in borders.iter().flatten() {
        lines.join(a, b, Kind::Border);
    }
    split_long(&mut mesh, &mut lines, LONGEST * detail);

    let mask = std::mem::take(&mut mesh.mask);
    // The result is brought back to the original often, so a dense one needs small cells.
    let side = |t: &[u32; 3]| {
        let [a, b] = [t[0], t[1]].map(|v| mesh.positions[v as usize]);
        a.distance(b)
    };
    let sides: f32 = mesh.triangles.par_iter().map(side).sum();
    let cell = (2.0 * sides / mesh.triangles.len() as f32).clamp(0.125, 0.5);
    let original = Nearest::new(mesh.positions.clone(), mesh.triangles.clone(), cell);
    let mut segments: Vec<([Vec3; 2], Kind)> = lines
        .edges()
        .into_iter()
        .map(|(a, b, kind)| ([a, b].map(|v| mesh.positions[v as usize]), kind))
        .collect();

    let mut surface = SurfaceMesh {
        hard: (0..mesh.vertex_count() as u32)
            .map(|v| lines.contains(v))
            .collect(),
        positions: mesh.positions,
        normals: mesh.normals,
        triangles: mesh.triangles,
        ..Default::default()
    };
    let limit = Lengths {
        shortest: SHORTEST * detail,
        longest: LONGEST_MERGED * detail,
    };
    if surface.triangles.len() > DIVIDE_FACES {
        surface = shorten_in_parts(surface, &mut lines, limit)?;
    }
    let (mut mesh, first_closing) = close(surface)?;
    shorten(&mut mesh, &mut lines, limit, first_closing);
    let mut closing: Vec<bool> = (0..mesh.vertex_count() as u32)
        .map(|v| v >= first_closing)
        .collect();
    let places = mesh.remove_dead();
    let count = mesh.vertex_count();
    let mut kept = vec![false; count];
    for (old, &new) in places.iter().enumerate() {
        if new != NONE {
            kept[new as usize] = closing[old];
        }
    }
    closing = kept;
    lines.renumber(&places);

    let mut pull = vec![(Vec3::ZERO, 0.0); count];
    for (index, guide) in guides.iter().enumerate() {
        let kind = Kind::Guide(index as u32);
        let Some(curve) = follow_surface(&original, &guide.points) else {
            continue;
        };
        let path = embed(&mut mesh, &mut lines, &closing, &curve, kind);
        spread_pull(&mesh, &closing, &path, guide, &mut pull);
        segments.extend(curve.windows(2).map(|ends| ([ends[0], ends[1]], kind)));
    }
    lines.find_corners(&mesh.positions);
    refresh_normals(&mut mesh, &closing);

    let kinds = segments.iter().map(|(_, kind)| *kind).collect();
    let ends: Vec<Vec3> = segments.iter().flat_map(|(ends, _)| *ends).collect();
    let numbers = (0..segments.len() as u32).map(|i| [2 * i, 2 * i + 1, 2 * i + 1]);
    let drawn = Nearest::new(ends, numbers.collect(), 0.5);
    Ok(Work {
        mesh,
        lines,
        closing,
        original,
        mask,
        drawn,
        kinds,
        pull,
    })
}

/// Edges at which the surface turns sharply, seen from as far as the faces of the
/// result are large. The roughness of a sculpt is sharp only between its own faces.
fn creases(mesh: &TriMesh) -> Vec<(u32, u32)> {
    let normals: Vec<Vec3> = (0..mesh.face_count() as u32)
        .into_par_iter()
        .map(|face| mesh.face_normal(face))
        .collect();
    let turns = |edge: u32, twin: u32| {
        let [a, b] = [edge, twin].map(|edge| normals[edge as usize / 3]);
        a != Vec3::ZERO && b != Vec3::ZERO && a.dot(b) < SHARP_COS
    };
    let edges = (0..mesh.face_count() as u32 * 3).into_par_iter();
    edges
        .filter(|&edge| {
            let Some(twin) = mesh.twin(edge).filter(|twin| edge < *twin) else {
                return false;
            };
            turns(edge, twin) && {
                let [a, b] = [mesh.origin(edge), mesh.dest(edge)];
                let middle = (mesh.positions[a as usize] + mesh.positions[b as usize]) * 0.5;
                let [a, b] = [edge, twin].map(|edge| side_normal(mesh, edge / 3, middle, &turns));
                a.dot(b) < SIDES_COS
            }
        })
        .map(|edge| (mesh.origin(edge), mesh.dest(edge)))
        .collect()
}

/// The mean direction of the surface on one side of a sharp edge, around a place on it.
fn side_normal(mesh: &TriMesh, first: u32, at: Vec3, turns: &impl Fn(u32, u32) -> bool) -> Vec3 {
    const REACH: f32 = 0.8;
    const MOST: usize = 150;
    let mut reached = vec![first];
    let mut sum = Vec3::ZERO;
    let mut index = 0;
    while let Some(&face) = reached.get(index) {
        index += 1;
        let [a, b, c] = mesh.triangles[face as usize].map(|v| mesh.positions[v as usize]);
        sum += (b - a).cross(c - a);
        for edge in face * 3..face * 3 + 3 {
            let Some(twin) = mesh.twin(edge).filter(|twin| !turns(edge, *twin)) else {
                continue;
            };
            let next = twin / 3;
            let corners = mesh.triangles[next as usize].map(|v| mesh.positions[v as usize]);
            let middle = (corners[0] + corners[1] + corners[2]) / 3.0;
            if reached.len() < MOST && middle.distance(at) < REACH && !reached.contains(&next) {
                reached.push(next);
            }
        }
    }
    sum.normalize_or_zero()
}

/// Divide long edges without changing the shape.
fn split_long(mesh: &mut TriMesh, lines: &mut Lines, limit: f32) {
    let length = |mesh: &TriMesh, edge: u32| {
        let [a, b] = [mesh.origin(edge), mesh.dest(edge)];
        mesh.positions[a as usize].distance(mesh.positions[b as usize])
    };
    loop {
        let mut long: Vec<(f32, u32)> = (0..mesh.face_count() as u32 * 3)
            .into_par_iter()
            .filter(|&edge| mesh.twin(edge).is_none_or(|twin| edge < twin))
            .map(|edge| (length(mesh, edge), edge))
            .filter(|(length, _)| *length > limit)
            .collect();
        long.par_sort_unstable_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
        let mut changed = false;
        for (_, edge) in long {
            if length(mesh, edge) <= limit {
                continue;
            }
            let [a, b] = [mesh.origin(edge), mesh.dest(edge)];
            let [i, j] = [a as usize, b as usize];
            let middle = (mesh.positions[i] + mesh.positions[j]) * 0.5;
            let normal = (mesh.normals[i] + mesh.normals[j]).normalize_or(mesh.normals[i]);
            if let Some(vertex) = mesh.split_edge(edge, middle, normal) {
                lines.split(a, b, vertex);
                changed = true;
            }
        }
        if !changed {
            return;
        }
    }
}

/// Edges below the first length are merged as long as none gets longer than the second.
#[derive(Clone, Copy)]
struct Lengths {
    shortest: f32,
    longest: f32,
}

impl Lengths {
    /// Short edges go in several rounds, the shortest first. Merging all at once would
    /// leave some vertices with far more surface around them than others.
    fn in_round(self, round: usize) -> f32 {
        self.shortest * [0.3, 0.55, 0.8].get(round).unwrap_or(&1.0)
    }
}

/// Merge the ends of an edge if the surface stays whole, nothing folds and no edge
/// gets too long. Edges to vertices from `first_closing` on may have any length.
fn merge(
    mesh: &mut TriMesh,
    [keep, gone]: [u32; 2],
    at: Vec3,
    longest: f32,
    first_closing: u32,
    rings: &mut [Vec<u32>; 2],
) -> bool {
    let Some(edge) = mesh.find_edge(keep, gone) else {
        return false;
    };
    if !mergeable(mesh, keep, gone, rings) {
        return false;
    }
    let long = |&v: &u32| {
        v < first_closing && mesh.positions[v as usize].distance_squared(at) > longest * longest
    };
    if rings.iter().flatten().any(long) || mesh.would_fold(keep, gone, at) {
        return false;
    }
    mesh.collapse_edge(edge, at);
    true
}

/// Merge short edges in all parts of a large surface at once. Vertices on lines and
/// between parts stay, so the parts are chosen differently a second time.
fn shorten_in_parts(
    mut surface: SurfaceMesh,
    lines: &mut Lines,
    limit: Lengths,
) -> Result<SurfaceMesh, OperationError> {
    for round in 0..2 {
        // Vertices get new numbers; the ones on lines are found by their place.
        let vertices = lines.vertices();
        let place = |p: Vec3| p.to_array().map(f32::to_bits);
        let mut at: HashMap<[u32; 3], Vec<u32>> = HashMap::new();
        for &v in &vertices {
            at.entry(place(surface.positions[v as usize]))
                .or_default()
                .push(v);
        }
        let ambiguous = at.values().any(|same| same.len() > 1);
        if ambiguous {
            // Lines touch here. The slower way below handles them.
            return Ok(surface);
        }
        let mut config = ChunkConfig::for_faces(surface.triangles.len());
        config.max_faces = config.max_faces * (5 + round * 2) / 5;
        let count = surface.positions.len();
        let mut mesh = surface
            .into_chunks(config)
            .map_err(|e| OperationError::Invalid(e.to_string()))?;
        let ids: Vec<_> = mesh.chunks.keys().copied().collect();
        let parts: Vec<_> = ids
            .par_iter()
            .map(|id| {
                let mut part = mesh.chunks[id].mesh.clone();
                shorten_part(&mut part, limit);
                let places = part.remove_dead();
                (part, places)
            })
            .collect();
        for (id, (part, places)) in ids.iter().zip(parts) {
            decimate::renumber(&mut mesh, *id, part, &places);
        }
        surface = mesh.surface();
        let mut places = vec![NONE; count];
        for (v, hard) in surface.hard.iter().enumerate() {
            if *hard && let Some(old) = at.get(&place(surface.positions[v])) {
                places[old[0] as usize] = v as u32;
            }
        }
        lines.renumber(&places);
    }
    Ok(surface)
}

/// Merge the short edges of parts that are not remeshed.
pub(super) fn simplified(surface: SurfaceMesh) -> Result<SurfaceMesh, OperationError> {
    let mut mesh = surface.connected()?;
    let lengths = Lengths {
        shortest: SHORTEST,
        longest: LONGEST_MERGED,
    };
    shorten_part(&mut mesh, lengths);
    mesh.remove_dead();
    let vertices = 0..mesh.vertex_count() as u32;
    Ok(SurfaceMesh {
        hard: vertices.map(|v| mesh.is_hard(v)).collect(),
        positions: mesh.positions,
        normals: mesh.normals,
        mask: mesh.mask,
        triangles: mesh.triangles,
        ..Default::default()
    })
}

fn shorten_part(mesh: &mut TriMesh, lengths: Lengths) {
    let fixed: Vec<bool> = (0..mesh.vertex_count() as u32)
        .map(|v| mesh.is_seam(v) || mesh.is_open(v))
        .collect();
    let mut rings = [Vec::new(), Vec::new()];
    for round in 0..7 {
        let limit = lengths.in_round(round);
        let mut merged = 0;
        for edge in 0..mesh.face_count() as u32 * 3 {
            let a = mesh.origin(edge);
            if a == NONE {
                continue;
            }
            let b = mesh.dest(edge);
            let [i, j] = [a as usize, b as usize];
            if a > b || fixed[i] || fixed[j] {
                continue;
            }
            let [p, q] = [mesh.positions[i], mesh.positions[j]];
            if p.distance_squared(q) >= limit * limit {
                continue;
            }
            let hard = [mesh.is_hard(a), mesh.is_hard(b)];
            let mut join =
                |ends: [u32; 2], at: Vec3| merge(mesh, ends, at, lengths.longest, NONE, &mut rings);
            let done = match hard {
                [true, true] => false,
                [true, false] => join([a, b], p),
                [false, true] => join([b, a], q),
                [false, false] => join([a, b], (p + q) * 0.5),
            };
            merged += usize::from(done);
        }
        if limit == lengths.shortest && merged * 100 < mesh.vertex_count() {
            return;
        }
    }
}

/// Close all openings with a fan around one new vertex each. Returns the first one.
fn close(mut surface: SurfaceMesh) -> Result<(TriMesh, u32), OperationError> {
    surface.hard = Vec::new();
    let first = surface.positions.len() as u32;
    let mesh = surface.connected()?;
    let borders = remesh::caps(&mesh);
    if borders.is_empty() {
        return Ok((mesh, first));
    }
    let mut surface = SurfaceMesh {
        positions: mesh.positions,
        normals: mesh.normals,
        triangles: mesh.triangles,
        ..Default::default()
    };
    for border in borders {
        let center = surface.positions.len() as u32;
        let sum: Vec3 = border
            .iter()
            .map(|(v, _)| surface.positions[*v as usize])
            .sum();
        surface.positions.push(sum / border.len() as f32);
        surface.normals.push(Vec3::Y);
        let fan = border.iter().map(|&(a, b)| [b, a, center]);
        surface.triangles.extend(fan);
    }
    Ok((surface.connected()?, first))
}

/// Merge all short edges, along lines too.
fn shorten(mesh: &mut TriMesh, lines: &mut Lines, lengths: Lengths, first_closing: u32) {
    let mut rings = [Vec::new(), Vec::new()];
    for round in 0..8 {
        let limit = lengths.in_round(round);
        let mut merged = 0;
        for edge in 0..mesh.face_count() as u32 * 3 {
            let a = mesh.origin(edge);
            if a == NONE {
                continue;
            }
            let b = mesh.dest(edge);
            if a > b || a >= first_closing || b >= first_closing {
                continue;
            }
            let [p, q] = [a, b].map(|v| mesh.positions[v as usize]);
            if p.distance_squared(q) >= limit * limit {
                continue;
            }
            let (keep, gone, at) = match [lines.contains(a), lines.contains(b)] {
                [false, false] => (a, b, (p + q) * 0.5),
                [true, false] => (a, b, p),
                [false, true] => (b, a, q),
                [true, true] => {
                    let [first, second] =
                        [(a, b), (b, a)].map(|(gone, keep)| line_error(mesh, lines, gone, keep));
                    if first.min(second) > LINE_TOLERANCE {
                        continue;
                    }
                    match first < second {
                        true => (b, a, q),
                        false => (a, b, p),
                    }
                }
            };
            let ends = [keep, gone];
            if lines.can_merge(keep, gone)
                && merge(mesh, ends, at, lengths.longest, first_closing, &mut rings)
            {
                lines.merge(keep, gone);
                merged += 1;
            }
        }
        if limit == lengths.shortest && merged * 200 < mesh.vertex_count() {
            return;
        }
    }
}

/// How far a line moves when `gone` becomes its neighbor `keep`.
fn line_error(mesh: &TriMesh, lines: &Lines, gone: u32, keep: u32) -> f32 {
    let at = |v: u32| mesh.positions[v as usize];
    match *lines.around(gone) {
        [(a, _), (b, _)] if a == keep || b == keep => {
            let other = if a == keep { b } else { a };
            distance_to_segment(at(gone), at(keep), at(other))
        }
        _ => f32::INFINITY,
    }
}

fn distance_to_segment(p: Vec3, a: Vec3, b: Vec3) -> f32 {
    p.distance(a + (b - a) * share_along(p, a, b))
}

/// Place of the point of a segment nearest to `p`, from 0 to 1.
fn share_along(p: Vec3, a: Vec3, b: Vec3) -> f32 {
    let along = (p - a).dot(b - a) / (b - a).length_squared();
    if along.is_finite() {
        along.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

/// Normals from the triangles of the surface alone.
fn refresh_normals(mesh: &mut TriMesh, closing: &[bool]) {
    let mut sums = vec![DVec3::ZERO; mesh.vertex_count()];
    for corners in &mesh.triangles {
        if corners.iter().any(|&v| closing[v as usize]) {
            continue;
        }
        let shares = face_shares(corners.map(|v| mesh.positions[v as usize]));
        for (&v, share) in corners.iter().zip(shares) {
            sums[v as usize] += share.as_dvec3();
        }
    }
    for (normal, sum) in mesh.normals.iter_mut().zip(sums) {
        if let Some(new) = sum.try_normalize() {
            *normal = new.as_vec3();
        }
    }
}

/// Distance between the points of a prepared guide.
const CURVE_STEP: f32 = 0.2;
/// Points of the guide between two places that the search for a path must visit.
const STRIDE: usize = 4;

/// A guide in even steps on the surface, or `None` if it is too short to matter.
fn follow_surface(original: &Nearest, points: &[Vec3]) -> Option<Vec<Vec3>> {
    let total: f32 = points.windows(2).map(|p| p[0].distance(p[1])).sum();
    if points.len() < 2 || total <= 1.0 || !total.is_finite() {
        return None;
    }
    let steps = (total / CURVE_STEP).ceil();
    let step = total / steps;
    let mut curve = vec![points[0]];
    let mut left = step;
    for pair in points.windows(2) {
        let length = pair[0].distance(pair[1]);
        let mut at = left;
        while at <= length && length > 0.0 {
            curve.push(pair[0].lerp(pair[1], at / length));
            at += step;
        }
        left = at - length;
    }
    if (curve.len() as f32) < steps + 0.5 {
        curve.push(points[points.len() - 1]);
    }
    let on_surface = |p: &Vec3| Some(original.find(*p, 4.0, |_| true)?.point);
    curve.iter().map(on_surface).collect()
}

/// The next vertex to visit in a search for a path, nearest first.
#[derive(PartialEq)]
struct Visit {
    cost: f32,
    vertex: u32,
}
impl Eq for Visit {}
impl PartialOrd for Visit {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Visit {
    fn cmp(&self, other: &Self) -> Ordering {
        self.cost
            .total_cmp(&other.cost)
            .then(self.vertex.cmp(&other.vertex))
    }
}

/// Lead a line of edges along a curve and move its vertices onto the curve. Returns
/// them in order.
fn embed(
    mesh: &mut TriMesh,
    lines: &mut Lines,
    closing: &[bool],
    curve: &[Vec3],
    kind: Kind,
) -> Vec<u32> {
    let open: Vec<[u32; 3]> = mesh.triangles.clone();
    let nearest = Nearest::new(mesh.positions.clone(), open, 0.5);
    let surface = |index: u32| {
        let corners = nearest.triangle(index);
        corners.iter().all(|&v| !closing[v as usize])
    };
    let vertex_at = |p: Vec3| {
        let found = nearest.find(p, 4.0, surface)?;
        let heaviest = found.weights.max_position();
        Some(nearest.triangle(found.triangle)[heaviest])
    };
    let last = curve.len() - 1;
    let closed = curve[0].distance(curve[last]) < 0.7 && last as f32 * CURVE_STEP > 4.0;
    // Vertices of the path with their place on the curve.
    let mut path: Vec<(u32, f32)> = Vec::new();
    let stops = (0..last).step_by(STRIDE).chain([last]);
    let mut previous: Option<(usize, u32)> = None;
    for stop in stops {
        let vertex = match closed && stop == last {
            true => Some(path[0].0),
            false => vertex_at(curve[stop]),
        };
        let Some(vertex) = vertex else {
            continue;
        };
        let Some((from, start)) = previous.replace((stop, vertex)) else {
            path.push((vertex, 0.0));
            continue;
        };
        let piece = &curve[from..=stop];
        let Some(way) = shortest(mesh, closing, start, vertex, piece) else {
            continue;
        };
        for vertex in way {
            let place = place_on(mesh.positions[vertex as usize], piece) + from as f32;
            // Leave out a small detour, but not the crossing of a larger loop.
            let recent = path.iter().rev().take(6);
            if let Some(back) = recent.map(|(v, _)| *v).position(|v| v == vertex)
                && path.len() > back + 1
            {
                path.truncate(path.len() - back);
            } else {
                path.push((vertex, place));
            }
        }
    }
    let loops = closed && path.len() > 4 && path[0].0 == path[path.len() - 1].0;
    if loops {
        path.pop();
    }
    if path.len() < 2 {
        return Vec::new();
    }
    // The places have to advance from vertex to vertex.
    const LEAST: f32 = 0.25;
    path[0].1 = path[0].1.max(0.0);
    for i in 1..path.len() {
        path[i].1 = path[i].1.max(path[i - 1].1 + LEAST);
    }
    let mut most = last as f32 - if loops { LEAST } else { 0.0 };
    for (_, place) in path.iter_mut().rev() {
        *place = place.min(most).max(0.0);
        most = *place - LEAST;
    }
    for &(vertex, place) in &path {
        if lines.contains(vertex) {
            continue;
        }
        let from = (place as usize).min(last - 1);
        let at = curve[from].lerp(curve[from + 1], place - from as f32);
        let position = &mut mesh.positions[vertex as usize];
        if position.distance(at) < 0.7 {
            *position = at;
        }
    }
    let path: Vec<u32> = path.into_iter().map(|(vertex, _)| vertex).collect();
    for pair in path.windows(2) {
        lines.join(pair[0], pair[1], kind);
    }
    if loops {
        lines.join(path[path.len() - 1], path[0], kind);
    }
    path
}

/// Place of the point of a curve nearest to `p`, in steps from its start.
fn place_on(p: Vec3, curve: &[Vec3]) -> f32 {
    let places = curve.windows(2).enumerate().map(|(i, ends)| {
        let share = share_along(p, ends[0], ends[1]);
        let distance = p.distance_squared(ends[0].lerp(ends[1], share));
        (distance, i as f32 + share)
    });
    let nearest = places.min_by(|a, b| a.0.total_cmp(&b.0));
    nearest.map_or(0.0, |(_, place)| place)
}

/// The vertices after `start` on the way to `end` that keeps closest to a curve.
fn shortest(
    mesh: &TriMesh,
    closing: &[bool],
    start: u32,
    end: u32,
    curve: &[Vec3],
) -> Option<Vec<u32>> {
    let mut reached: HashMap<u32, (f32, u32)> = HashMap::from([(start, (0.0, NONE))]);
    let mut queue = BinaryHeap::from([Reverse(Visit {
        cost: 0.0,
        vertex: start,
    })]);
    while let Some(Reverse(Visit { cost, vertex })) = queue.pop() {
        if vertex == end {
            let mut way = Vec::new();
            let mut at = end;
            while at != start {
                way.push(at);
                at = reached[&at].1;
            }
            way.reverse();
            return Some(way);
        }
        if reached[&vertex].0 < cost {
            continue;
        }
        // The stops are close to each other; a long search leads nowhere.
        if reached.len() > 5000 {
            return None;
        }
        let from = mesh.positions[vertex as usize];
        mesh.for_each_outgoing(vertex, |edge| {
            let next = mesh.dest(edge);
            if closing[next as usize] {
                return;
            }
            let at = mesh.positions[next as usize];
            let place = place_on(at, curve);
            let i = (place as usize).min(curve.len() - 2);
            let away = at.distance(curve[i].lerp(curve[i + 1], place - i as f32));
            let cost = cost + from.distance(at) * (1.0 + 30.0 * away * away);
            if reached.get(&next).is_none_or(|(known, _)| cost < *known) {
                reached.insert(next, (cost, vertex));
                queue.push(Reverse(Visit { cost, vertex: next }));
            }
        });
    }
    None
}

/// Let a guide turn the edges of the result around it into its direction, measured
/// along the surface.
fn spread_pull(
    mesh: &TriMesh,
    closing: &[bool],
    path: &[u32],
    guide: &GuideCurve,
    pull: &mut [(Vec3, f32)],
) {
    let radius = guide.radius.max(1.0);
    let mut reached: HashMap<u32, (f32, Vec3)> = HashMap::new();
    let mut queue = BinaryHeap::new();
    for (i, &vertex) in path.iter().enumerate() {
        let at = |i: usize| mesh.positions[path[i] as usize];
        let direction = at((i + 1).min(path.len() - 1)) - at(i.saturating_sub(1));
        reached.insert(vertex, (0.0, direction.normalize_or_zero()));
        queue.push(Reverse(Visit { cost: 0.0, vertex }));
    }
    while let Some(Reverse(Visit { cost, vertex })) = queue.pop() {
        let (known, direction) = reached[&vertex];
        if known < cost {
            continue;
        }
        let from = mesh.positions[vertex as usize];
        mesh.for_each_outgoing(vertex, |edge| {
            let next = mesh.dest(edge);
            let cost = cost + from.distance(mesh.positions[next as usize]);
            if closing[next as usize]
                || cost >= radius
                || reached.get(&next).is_some_and(|(known, _)| *known <= cost)
            {
                return;
            }
            reached.insert(next, (cost, direction));
            queue.push(Reverse(Visit { cost, vertex: next }));
        });
    }
    for (vertex, (distance, direction)) in reached {
        let fade = 1.0 - distance / radius;
        let strength = guide.strength.clamp(0.0, 1.0) * fade * fade;
        let pull = &mut pull[vertex as usize];
        if strength > pull.1 {
            *pull = (direction, strength);
        }
    }
}
