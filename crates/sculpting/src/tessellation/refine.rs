//! Refinement of the surface under a brush, across chunk seams.
//!
//! Long edges of the triangles touching the brush are split, longest first, until
//! the surface can carry the requested detail. Short edges inside the brush are
//! then collapsed. New vertices keep the existing shape, so refining alone never
//! dents or bulges a surface.
//!
//! The work is limited per dab. A dab which reaches the limit leaves a valid,
//! partly refined surface, and the next dab continues.

use super::edge_split::{End, curved_midpoint};
use super::{ScreenSpaceConfig, TessellationStats};
use crate::budget::VertexBudget;
use crate::chunking::{ChunkId, ChunkedMesh, MeshChunk};
use crate::trimesh::{CollapseCheck, NONE, VertexFlags, prev};
use crate::types::{TessellationConfig, TessellationMode};
use glam::Vec3;
use rayon::prelude::*;
use std::collections::{BTreeMap, BTreeSet};

/// Finest useful detail: edges per brush radius. A large brush close to the
/// camera would otherwise ask for more triangles than one stroke can use.
const MAX_EDGES_PER_RADIUS: f32 = 48.0;
/// Around the brush, up to this many radii from its center, edges may be longer by
/// `GROWTH` times their distance to the brush.
const GRADED_REACH: f32 = 2.0;
const GROWTH: f32 = 1.0;
/// Topology edits per dab, keeping even the first dab on a coarse mesh interactive.
const MAX_SPLITS_PER_DAB: usize = 4096;
const MAX_COLLAPSES_PER_DAB: usize = 1024;

/// Result of refining under one dab.
#[derive(Debug, Default)]
pub struct Refinement {
    pub stats: TessellationStats,
    /// Chunks whose topology changed.
    pub chunks: BTreeSet<ChunkId>,
    /// Edited vertices in every chunk that holds them. Normals around them are
    /// stale.
    pub(crate) edited: Vec<(ChunkId, u32)>,
}

/// An edge by its endpoints. Splits renumber neither vertices nor faces.
struct Candidate {
    score: f32,
    chunk: ChunkId,
    from: u32,
    to: u32,
}

enum Action {
    Split(f32),
    Collapse(f32),
}

enum Detail {
    /// Squared edge lengths in mesh-local units.
    Length { split: f32, collapse: f32 },
    /// Dihedral angles in radians.
    Curvature {
        split: f32,
        collapse: f32,
        min_length: f32,
        over_budget: bool,
    },
}

impl Detail {
    fn length(target: f32, finest: f32, config: &TessellationConfig) -> Self {
        let split = target.max(finest) * config.split_ratio;
        let collapse = target * config.collapse_ratio;
        Self::Length {
            split: split * split,
            collapse: collapse * collapse,
        }
    }

    fn new(
        center: Vec3,
        radius: f32,
        config: &TessellationConfig,
        screen: &ScreenSpaceConfig,
        budget: &VertexBudget,
    ) -> Option<Self> {
        let finest = radius / MAX_EDGES_PER_RADIUS;
        match config.mode {
            TessellationMode::ScreenSpace => {
                let target = config.target_pixels / screen.pixels_per_unit(center)?;
                Some(Self::length(target, finest, config))
            }
            TessellationMode::Constant => Some(Self::length(config.target_length, finest, config)),
            TessellationMode::BudgetCurvature => Some(Self::Curvature {
                split: config.curvature_split_threshold,
                collapse: config.curvature_collapse_threshold,
                min_length: config.min_edge_length.max(finest),
                over_budget: budget.is_over_budget(),
            }),
        }
    }

    fn action(
        &self,
        mesh: &ChunkedMesh,
        chunk: &MeshChunk,
        edge: u32,
        length_squared: f32,
    ) -> Option<Action> {
        match *self {
            Self::Length { split, collapse } => {
                if length_squared > split {
                    Some(Action::Split(length_squared))
                } else {
                    (length_squared < collapse).then_some(Action::Collapse(length_squared))
                }
            }
            Self::Curvature {
                split,
                collapse,
                min_length,
                over_budget,
            } => {
                let angle = dihedral_angle(mesh, chunk, edge);
                // Angle times length approximates the distance between the edge
                // and the curved surface it stands for.
                let length = length_squared.sqrt();
                if angle > split && length > min_length && !over_budget {
                    Some(Action::Split(angle * length))
                } else {
                    (angle < collapse || over_budget).then_some(Action::Collapse(angle * length))
                }
            }
        }
    }
}

/// Refine the surface within `radius` of `center`.
pub fn refine_region(
    mesh: &mut ChunkedMesh,
    center: Vec3,
    radius: f32,
    config: &TessellationConfig,
    screen: &ScreenSpaceConfig,
    budget: &mut VertexBudget,
) -> Refinement {
    let mut result = Refinement::default();
    let budgeted = config.mode == TessellationMode::BudgetCurvature;
    if budgeted {
        budget.update_current(mesh.total_vertex_count());
    }
    let Some(detail) = Detail::new(center, radius, config, screen, budget) else {
        return result;
    };
    let reach = match detail {
        Detail::Length { .. } => radius * GRADED_REACH,
        Detail::Curvature { .. } => radius,
    };
    let brush = Brush {
        center,
        radius,
        detail,
    };
    let found: Vec<Candidates> = mesh
        .chunks_intersecting_sphere(center, reach)
        .into_par_iter()
        .map(|id| {
            let chunk = &mesh.chunks[&id];
            let mut found = Candidates::default();
            for face in 0..chunk.face_count() as u32 {
                brush.collect(mesh, chunk, face, &mut found);
            }
            found
        })
        .collect();
    let mut splits = Vec::new();
    let mut collapses = Vec::new();
    let (mut faces, mut fine) = (0, 0);
    for found in found {
        splits.extend(found.splits);
        collapses.extend(found.collapses);
        faces += found.faces;
        fine += found.fine;
    }
    // Slivers in a surface that is finer than strokes make it are the sides of small
    // shapes. Merging their vertices would roughen it, and roughness grows.
    if fine * 2 > faces {
        collapses.clear();
    }

    let mut remaining = MAX_SPLITS_PER_DAB;
    for _ in 0..config.max_tessellation_iterations {
        let pass = config.max_splits_per_pass.min(remaining);
        let created = split_pass(
            mesh,
            &mut splits,
            pass,
            config,
            budgeted,
            budget,
            &mut result,
        );
        remaining -= created.len();
        if created.is_empty() || remaining == 0 {
            break;
        }
        // Only triangles around new vertices can have changed.
        let mut found = Candidates::default();
        for (id, vertex) in created.into_iter().flatten().flatten() {
            let chunk = &mesh.chunks[&id];
            chunk.mesh.for_each_outgoing(vertex, |edge| {
                brush.collect(mesh, chunk, edge / 3, &mut found);
            });
        }
        splits = found.splits;
    }
    if config.collapse_enabled && !collapses.is_empty() {
        collapse_pass(mesh, collapses, config, budgeted, budget, &mut result);
    }
    result
}

/// Edges that need work.
#[derive(Default)]
struct Candidates {
    splits: Vec<Candidate>,
    collapses: Vec<Candidate>,
    /// Triangles under the brush, and those of them finer than strokes make them.
    faces: usize,
    fine: usize,
}

struct Brush {
    center: Vec3,
    radius: f32,
    detail: Detail,
}

impl Brush {
    /// Queue the edges of one triangle that need work.
    fn collect(&self, mesh: &ChunkedMesh, chunk: &MeshChunk, face: u32, found: &mut Candidates) {
        let positions = chunk.mesh.corners(face);
        let lengths = [0, 1, 2].map(|i| positions[i].distance_squared(positions[(i + 1) % 3]));
        if let Detail::Length { split, collapse } = self.detail {
            if positions[0].distance_squared(self.center) <= self.radius * self.radius {
                found.faces += 1;
                found.fine += usize::from(lengths.iter().all(|&l| l < collapse));
            }
            if lengths.iter().all(|&l| l >= collapse && l <= split) {
                return;
            }
        }
        let edge = |i: usize| face * 3 + i as u32;
        let candidate = |i: usize, score| Candidate {
            score,
            chunk: chunk.id,
            from: chunk.mesh.origin(edge(i)),
            to: chunk.mesh.dest(edge(i)),
        };
        let (center, radius) = (self.center, self.radius);
        let distance = distance_squared_to_triangle(center, positions).sqrt();
        if distance > radius {
            // Triangles grow gradually away from the brush. Next to a sudden change
            // of size they would be long slivers, which shade badly and bend
            // visibly.
            let Detail::Length { split, .. } = self.detail else {
                return;
            };
            if distance > radius * GRADED_REACH {
                return;
            }
            let allowed = split.sqrt() + (distance - radius) * GROWTH;
            let long = (0..3).filter(|&i| lengths[i] > allowed * allowed);
            found.splits.extend(long.map(|i| candidate(i, lengths[i])));
            return;
        }
        let inside = positions.map(|p| p.distance_squared(center) <= radius * radius);
        let longest = lengths.into_iter().fold(0.0, f32::max);
        let by_length = matches!(self.detail, Detail::Length { .. });
        let removable = |i: usize| !by_length || lengths[i] * SLIVER_RATIO * SLIVER_RATIO < longest;
        for i in 0..3 {
            // Both faces of an edge may queue it; the second attempt finds it gone.
            match self.detail.action(mesh, chunk, edge(i), lengths[i]) {
                Some(Action::Split(score)) => found.splits.push(candidate(i, score)),
                Some(Action::Collapse(score))
                    if inside[i] && inside[(i + 1) % 3] && removable(i) =>
                {
                    found.collapses.push(candidate(i, score));
                }
                _ => {}
            }
        }
    }
}

/// By edge length, only the short side of a triangle squeezed to this ratio is
/// removed. Evenly small triangles are detail that someone made; they stay, however
/// coarse the triangles are that strokes add.
const SLIVER_RATIO: f32 = 4.0;

/// How far a new vertex may leave its edge, as a share of the height of the triangles
/// on both sides.
const LARGEST_BULGE: f32 = 0.25;

/// An edge between hard vertices is hard itself above this angle.
const HARD_ANGLE: f32 = std::f32::consts::FRAC_PI_6;

type VertexCopies = [Option<(ChunkId, u32)>; 2];

/// Split the highest scoring edges first and return the created vertices.
fn split_pass(
    mesh: &mut ChunkedMesh,
    candidates: &mut [Candidate],
    limit: usize,
    config: &TessellationConfig,
    budgeted: bool,
    budget: &mut VertexBudget,
    result: &mut Refinement,
) -> Vec<VertexCopies> {
    candidates.sort_unstable_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then_with(|| (a.chunk, a.from, a.to).cmp(&(b.chunk, b.from, b.to)))
    });
    let mut created = Vec::new();
    for candidate in candidates.iter() {
        if created.len() >= limit || (budgeted && !budget.can_split()) {
            break;
        }
        if let Some(copies) = split_edge(mesh, candidate, config) {
            for copy in copies.into_iter().flatten() {
                result.chunks.insert(copy.0);
                result.edited.push(copy);
            }
            if budgeted {
                budget.record_split();
            }
            result.stats.edges_split += 1;
            created.push(copies);
        }
    }
    created
}

/// Split one edge in every chunk that holds it.
///
/// An edge on a chunk seam exists once in each of its two chunks. Both copies
/// split together and share the new vertex, so the seam stays closed.
fn split_edge(
    mesh: &mut ChunkedMesh,
    candidate: &Candidate,
    config: &TessellationConfig,
) -> Option<VertexCopies> {
    let &Candidate {
        chunk: id,
        from,
        to,
        ..
    } = candidate;
    let chunk = mesh.chunks.get(&id)?;
    let edge = chunk.mesh.find_edge(from, to)?;
    let twin = chunk.mesh.twin(edge);
    let mate = match twin {
        Some(_) => None,
        None => seam_mate(mesh, chunk, edge),
    };
    let opposite =
        |chunk: &MeshChunk, edge| chunk.mesh.positions()[chunk.mesh.origin(prev(edge)) as usize];
    let near = opposite(chunk, edge);
    let far = match (twin, mate) {
        (Some(twin), _) => Some(opposite(chunk, twin)),
        (None, Some((peer, edge))) => Some(opposite(&mesh.chunks[&peer], edge)),
        (None, None) => None,
    };
    let full = |id: ChunkId| mesh.chunks[&id].face_count() >= config.max_faces_per_chunk;
    if full(id) || mate.is_some_and(|(peer, _)| full(peer)) {
        return None;
    }

    let [a, b] = [from, to].map(|vertex| End {
        position: chunk.mesh.positions()[vertex as usize],
        normal: chunk.mesh.normals()[vertex as usize],
        hard: chunk.mesh.is_hard(vertex),
    });
    let midpoint = a.position * 0.5 + b.position * 0.5;
    if midpoint == a.position || midpoint == b.position || !midpoint.is_finite() {
        return None; // The edge is at the limit of floating-point resolution.
    }
    // On a stretched triangle even a small bulge would be a spike beside the next edge.
    let along = (b.position - a.position).normalize_or_zero();
    let height = |c: Vec3| (c - a.position).reject_from_normalized(along).length();
    let height = far.map_or(height(near), |far| height(near).min(height(far)));
    let bulge = curved_midpoint(a, b) - midpoint;
    let curved = midpoint + bulge.clamp_length_max(height * LARGEST_BULGE);
    let keeps_orientation = |c: Vec3| {
        let (a, b) = (a.position, b.position);
        let normal = (b - a).cross(c - a);
        (curved - a).cross(c - a).dot(normal) > 0.0
            && (b - curved).cross(c - curved).dot(normal) > 0.0
    };
    let position = if keeps_orientation(near) && far.is_none_or(keeps_orientation) {
        curved
    } else {
        midpoint
    };

    // The averages at hard vertices do not describe the sides between them.
    let sides = || {
        side_normals(mesh, chunk, edge)
            .into_iter()
            .flatten()
            .sum::<Vec3>()
    };
    let normal = (a.hard || b.hard)
        .then(sides)
        .and_then(Vec3::try_normalize)
        .or_else(|| (a.normal + b.normal).try_normalize())
        .unwrap_or(a.normal);
    // A diagonal across a flat side joins two hard vertices without being hard.
    let hard = a.hard && b.hard && dihedral_angle(mesh, chunk, edge) > HARD_ANGLE;

    let mut insert = |id: ChunkId, edge: u32| -> Option<(ChunkId, u32)> {
        let chunk = &mut **mesh.chunks.get_mut(&id)?;
        let vertex = chunk.mesh.split_edge(edge, position, normal)?;
        chunk.mesh.flags[vertex as usize].set(VertexFlags::HARD, hard);
        chunk.bounds.include_point(position);
        Some((id, vertex))
    };
    let first = insert(id, edge)?;
    // An edge of a chunk seam has only one face here, so its split cannot fail.
    let second = mate.map(|(peer, edge)| insert(peer, edge).expect("checked seam triangle"));
    if let Some(second) = second {
        mesh.link_copies(&[first.min(second), first.max(second)]);
    }
    Some([Some(first), second])
}

/// The opposite half of a chunk-seam edge, in the neighboring chunk.
fn seam_mate(mesh: &ChunkedMesh, chunk: &MeshChunk, edge: u32) -> Option<(ChunkId, u32)> {
    let to = chunk.peers(chunk.mesh.dest(edge));
    let mut from = chunk.peers(chunk.mesh.origin(edge)).iter();
    from.find_map(|from| {
        let to = to.iter().find(|to| to.chunk == from.chunk)?;
        let neighbor = &mesh.chunks[&from.chunk];
        Some((from.chunk, neighbor.mesh.find_edge(to.peer, from.peer)?))
    })
}

/// Normals of the faces on both sides of an edge, across chunk seams.
fn side_normals(mesh: &ChunkedMesh, chunk: &MeshChunk, edge: u32) -> [Option<Vec3>; 2] {
    let across = match chunk.mesh.twin(edge) {
        Some(twin) => Some(chunk.mesh.face_normal(twin / 3)),
        None => seam_mate(mesh, chunk, edge)
            .map(|(peer, edge)| mesh.chunks[&peer].mesh.face_normal(edge / 3)),
    };
    [Some(chunk.mesh.face_normal(edge / 3)), across]
}

/// Angle between the faces on both sides of an edge. An open border bounds the
/// shape like a sharp crease does.
fn dihedral_angle(mesh: &ChunkedMesh, chunk: &MeshChunk, edge: u32) -> f32 {
    match side_normals(mesh, chunk, edge) {
        [Some(a), Some(b)] => a.dot(b).clamp(-1.0, 1.0).acos(),
        _ => std::f32::consts::PI,
    }
}

/// Collapse the lowest scoring edges first, one independent neighborhood each.
///
/// Vertices on a chunk seam stay, which keeps every edit inside one chunk.
/// Rebalancing moves the seams, so no strip stays dense for long.
fn collapse_pass(
    mesh: &mut ChunkedMesh,
    mut candidates: Vec<Candidate>,
    config: &TessellationConfig,
    budgeted: bool,
    budget: &mut VertexBudget,
    result: &mut Refinement,
) {
    candidates.sort_unstable_by(|a, b| {
        a.score
            .total_cmp(&b.score)
            .then_with(|| (a.chunk, a.from, a.to).cmp(&(b.chunk, b.from, b.to)))
    });
    struct Edits {
        removed: usize,
        settled: Vec<bool>,
    }
    let over_budget = budgeted && budget.is_over_budget();
    let mut chunks: BTreeMap<ChunkId, Edits> = BTreeMap::new();
    let mut edits = 0;
    for Candidate {
        chunk: id,
        from,
        to,
        ..
    } in candidates
    {
        if edits >= MAX_COLLAPSES_PER_DAB || (over_budget && !budget.is_over_budget()) {
            break;
        }
        let chunk = &mesh.chunks[&id];
        let surface = &chunk.mesh;
        // Merging a vertex into a hard edge would dent the edge.
        if [from, to]
            .iter()
            .any(|&v| surface.is_seam(v) || surface.is_hard(v))
        {
            continue;
        }
        let state = chunks.entry(id).or_insert_with(|| Edits {
            removed: 0,
            settled: vec![false; chunk.vertex_count()],
        });
        if state.settled[from as usize]
            || state.settled[to as usize]
            || chunk.face_count() - state.removed <= config.min_faces
        {
            continue;
        }
        let Some(edge) = surface.find_edge(from, to) else {
            continue;
        };
        let check = surface.check_collapse(edge);
        if check == CollapseCheck::Rejected {
            continue;
        }
        let mut neighborhood = surface.neighbors(from);
        neighborhood.extend(surface.neighbors(to));
        let chunk = mesh.chunks.get_mut(&id).expect("looked up above");
        match check {
            CollapseCheck::Safe(position) => {
                chunk.mesh.collapse_edge(edge, position);
                state.removed += 2;
                result.edited.push((id, from));
                result.stats.edges_collapsed += 1;
                if budgeted {
                    budget.record_collapse();
                }
            }
            _ => {
                if !chunk.mesh.flip_edge(edge) {
                    continue;
                }
                result.edited.extend([(id, from), (id, to)]);
                result.stats.edges_flipped += 1;
            }
        }
        edits += 1;
        result.chunks.insert(id);
        for vertex in neighborhood.into_iter().chain([from, to]) {
            state.settled[vertex as usize] = true;
        }
    }
    let mut places = BTreeMap::new();
    for (id, _) in chunks.into_iter().filter(|(_, state)| state.removed > 0) {
        let chunk = &mut **mesh.chunks.get_mut(&id).expect("edited above");
        let place = chunk.mesh.remove_dead();
        chunk.renumber_seams(&place);
        mesh.renumber_peers(id, &place);
        places.insert(id, place);
    }
    result.edited.retain_mut(|(id, vertex)| {
        if let Some(place) = places.get(id) {
            *vertex = place[*vertex as usize];
        }
        *vertex != NONE
    });
}

/// Squared distance from a point to a triangle (Ericson, Real-Time Collision
/// Detection, 5.1.5).
fn distance_squared_to_triangle(p: Vec3, [a, b, c]: [Vec3; 3]) -> f32 {
    let (ab, ac, ap) = (b - a, c - a, p - a);
    let (d1, d2) = (ab.dot(ap), ac.dot(ap));
    if d1 <= 0.0 && d2 <= 0.0 {
        return ap.length_squared();
    }
    let bp = p - b;
    let (d3, d4) = (ab.dot(bp), ac.dot(bp));
    if d3 >= 0.0 && d4 <= d3 {
        return bp.length_squared();
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        return p.distance_squared(a + ab * (d1 / (d1 - d3)));
    }
    let cp = p - c;
    let (d5, d6) = (ab.dot(cp), ac.dot(cp));
    if d6 >= 0.0 && d5 <= d6 {
        return cp.length_squared();
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        return p.distance_squared(a + ac * (d2 / (d2 - d6)));
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && d4 - d3 >= 0.0 && d5 - d6 >= 0.0 {
        let w = (d4 - d3) / ((d4 - d3) + (d5 - d6));
        return p.distance_squared(b + (c - b) * w);
    }
    let scale = 1.0 / (va + vb + vc);
    p.distance_squared(a + ab * (vb * scale) + ac * (vc * scale))
}

#[cfg(all(test, feature = "bevy"))]
mod tests {
    use super::*;
    use crate::{test_mesh, validate_sculpt_surface};
    use bevy::prelude::{Cuboid, Meshable, Sphere};

    /// One pixel per local unit, so `target_pixels` is a local edge length.
    fn unit_screen() -> ScreenSpaceConfig {
        ScreenSpaceConfig::new(glam::Mat4::IDENTITY, 2.0, 2.0)
    }

    fn config(target: f32) -> TessellationConfig {
        TessellationConfig {
            target_pixels: target,
            ..Default::default()
        }
    }

    fn refine(mesh: &mut ChunkedMesh, center: Vec3, radius: f32, target: f32) -> Refinement {
        refine_region(
            mesh,
            center,
            radius,
            &config(target),
            &unit_screen(),
            &mut VertexBudget::default(),
        )
    }

    fn longest_edge_near(mesh: &ChunkedMesh, center: Vec3, radius: f32) -> f32 {
        let chunks = mesh.chunks.values();
        chunks
            .flat_map(|chunk| (0..chunk.face_count() as u32).map(|face| chunk.mesh.corners(face)))
            .filter(|&p| distance_squared_to_triangle(center, p) <= radius * radius)
            .flat_map(|[a, b, c]| [a.distance(b), b.distance(c), c.distance(a)])
            .fold(0.0, f32::max)
    }

    #[test]
    fn a_brush_inside_one_large_triangle_gets_detail_without_changing_the_shape() {
        // No edge or vertex of the source lies within the brush.
        let center = Vec3::new(0.2, 0.1, 0.5);
        for max_faces in [1000, 2] {
            let mut mesh = test_mesh(&Cuboid::new(1.0, 1.0, 1.0).into(), max_faces);
            let result = refine(&mut mesh, center, 0.05, 0.01);
            assert!(result.stats.edges_split > 50);
            validate_sculpt_surface(&mesh).unwrap();
            assert!(longest_edge_near(&mesh, center, 0.05) <= 0.01 * 1.5 + 1e-6);
            let surface = mesh.surface();
            // A closed surface has three edges for every two faces.
            let (vertices, faces) = (surface.positions.len(), surface.triangles.len());
            assert_eq!(vertices, faces / 2 + 2);
            for position in surface.positions {
                let distance = position.abs().max_element();
                assert!((distance - 0.5).abs() < 1e-6, "{position}");
            }
        }
    }

    #[test]
    fn triangles_grow_gradually_away_from_the_brush() {
        let (center, radius) = (Vec3::new(0.1, 0.05, 0.5), 0.12);
        let mut mesh = test_mesh(&Cuboid::new(1.0, 1.0, 1.0).into(), 1000);
        for _ in 0..6 {
            refine(&mut mesh, center, radius, 0.01);
        }
        for step in 0..20 {
            // Longest edge of the triangles within this distance of the brush.
            let distance = step as f32 / 20.0 * radius;
            let longest = longest_edge_near(&mesh, center, radius + distance);
            assert!(longest < 0.03 + distance * 1.1, "{longest} at {distance}");
        }
    }

    #[test]
    fn detail_crosses_chunk_seams_and_stays_local() {
        let center = Vec3::Z;
        let source = Sphere::new(1.0).mesh().uv(24, 12);
        for max_faces in [10_000, 20] {
            let mut mesh = test_mesh(&source, max_faces);
            let far = |mesh: &ChunkedMesh| {
                let positions = mesh.surface().positions;
                positions.iter().filter(|p| p.z < 0.0).count()
            };
            let before = far(&mesh);
            refine(&mut mesh, center, 0.3, 0.05);
            validate_sculpt_surface(&mesh).unwrap();
            assert!(longest_edge_near(&mesh, center, 0.3) <= 0.05 * 1.5 + 1e-5);
            assert_eq!(before, far(&mesh));
            // New vertices follow the curvature instead of cutting chords.
            for position in mesh.surface().positions {
                assert!((position.length() - 1.0).abs() < 0.02);
            }
        }
    }

    #[test]
    fn removing_slivers_keeps_a_valid_surface() {
        for max_faces in [10_000, 200] {
            // A squeezed sphere: its triangles are ten times as long as wide.
            let source = Sphere::new(1.0).mesh().uv(64, 32);
            let source = source.scaled_by(Vec3::new(0.1, 1.0, 1.0));
            let mut mesh = test_mesh(&source, max_faces);
            let before = mesh.total_face_count();
            for _ in 0..4 {
                refine(&mut mesh, Vec3::Z, 0.8, 0.15);
                validate_sculpt_surface(&mesh).unwrap();
            }
            let after = mesh.total_face_count();
            assert!(after * 100 < before * 98, "{before} to {after}");
        }
    }

    #[test]
    fn slivers_of_a_finer_surface_stay() {
        let source = Sphere::new(1.0).mesh().uv(64, 32);
        let source = source.scaled_by(Vec3::new(0.1, 1.0, 1.0));
        let mut mesh = test_mesh(&source, 10_000);
        let before = mesh.total_face_count();
        refine(&mut mesh, Vec3::Z, 0.8, 0.5);
        assert_eq!(mesh.total_face_count(), before);
    }

    #[test]
    fn a_center_behind_the_camera_is_left_alone() {
        let mut mesh = test_mesh(&Cuboid::new(1.0, 1.0, 1.0).into(), 1000);
        let screen = ScreenSpaceConfig::new(
            glam::camera::rh::proj::directx::perspective(1.0, 1.0, 0.1, 10.0),
            800.0,
            800.0,
        );
        let result = refine_region(
            &mut mesh,
            Vec3::new(0.0, 0.0, 0.5),
            0.2,
            &config(6.0),
            &screen,
            &mut VertexBudget::default(),
        );
        assert_eq!(result.stats.edges_split, 0);
        assert!(result.chunks.is_empty());
    }

    #[test]
    fn curvature_mode_measures_creases_across_seams_and_respects_the_budget() {
        for max_faces in [1000, 1] {
            let mut mesh = test_mesh(&Cuboid::new(1.0, 1.0, 1.0).into(), max_faces);
            let mut budget = VertexBudget::from_pixel_coverage(1, 1.0); // Floor: 100.
            let config = TessellationConfig {
                mode: TessellationMode::BudgetCurvature,
                collapse_enabled: false,
                ..Default::default()
            };
            for _ in 0..200 {
                refine_region(
                    &mut mesh,
                    Vec3::ZERO,
                    1.0,
                    &config,
                    &unit_screen(),
                    &mut budget,
                );
            }
            validate_sculpt_surface(&mesh).unwrap();
            assert!(mesh.total_vertex_count() >= 100);
            for position in mesh.surface().positions {
                // Flat faces have no curvature: only the creases were split.
                let p = position.abs();
                let on_crease = [p.x, p.y, p.z]
                    .into_iter()
                    .filter(|v| (v - 0.5).abs() < 1e-6);
                assert!(on_crease.count() >= 2, "{position}");
            }
        }
    }
}
