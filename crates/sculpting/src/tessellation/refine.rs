//! Refinement of the surface under a brush, across chunk seams.
//!
//! Long edges of the triangles touching the brush are split, longest first, until
//! the surface can carry the requested detail. Short edges inside the brush are
//! then collapsed. New vertices keep the existing shape, so refining alone never
//! dents or bulges a surface.
//!
//! The work is limited per dab. A dab which reaches the limit leaves a valid,
//! partly refined surface, and the next dab continues.

use super::edge_collapse::{
    CollapseCheck, CollapseOrFlipResult, can_collapse_edge_safe, collapse_or_flip_edge,
};
use super::edge_split::curved_midpoint;
use super::{ScreenSpaceConfig, TessellationStats};
use crate::budget::VertexBudget;
use crate::chunking::{BoundaryVertex, ChunkId, ChunkedMesh, MeshChunk};
use crate::types::{TessellationConfig, TessellationMode};
use glam::Vec3;
use painting::half_edge::{Face, FaceId, HalfEdgeId, VertexId};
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
    /// Edited vertices by chunk and global identity. Normals around them are stale.
    pub(crate) edited: Vec<(ChunkId, VertexId)>,
}

/// An edge by its endpoints. Splits rewire half-edges but never renumber vertices.
struct Candidate {
    score: f32,
    chunk: ChunkId,
    from: VertexId,
    to: VertexId,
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
                let split = target.max(finest) * config.split_ratio;
                let collapse = target * config.collapse_ratio;
                Some(Self::Length {
                    split: split * split,
                    collapse: collapse * collapse,
                })
            }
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
        edge: HalfEdgeId,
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
    let (mut splits, mut collapses) = (Vec::new(), Vec::new());
    let reach = match detail {
        Detail::Length { .. } => radius * GRADED_REACH,
        Detail::Curvature { .. } => radius,
    };
    for id in mesh.chunks_intersecting_sphere(center, reach) {
        let chunk = &mesh.chunks[&id];
        for face in chunk.mesh.faces() {
            collect(
                mesh,
                id,
                chunk,
                face,
                center,
                radius,
                &detail,
                &mut splits,
                &mut collapses,
            );
        }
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
        splits.clear();
        let mut ignored = Vec::new();
        for copies in created {
            for (id, vertex) in copies.into_iter().flatten() {
                let chunk = &mesh.chunks[&id];
                chunk.mesh.for_each_outgoing(vertex, |edge| {
                    let face = chunk
                        .mesh
                        .half_edge(edge)
                        .and_then(|edge| edge.face)
                        .and_then(|face| chunk.mesh.face(face));
                    if let Some(face) = face {
                        collect(
                            mesh,
                            id,
                            chunk,
                            face,
                            center,
                            radius,
                            &detail,
                            &mut splits,
                            &mut ignored,
                        );
                    }
                });
            }
        }
    }
    if config.collapse_enabled && !collapses.is_empty() {
        collapse_pass(mesh, collapses, config, budgeted, budget, &mut result);
    }
    result
}

/// Queue the edges of one triangle that need work.
#[allow(clippy::too_many_arguments)]
fn collect(
    mesh: &ChunkedMesh,
    id: ChunkId,
    chunk: &MeshChunk,
    face: &Face,
    center: Vec3,
    radius: f32,
    detail: &Detail,
    splits: &mut Vec<Candidate>,
    collapses: &mut Vec<Candidate>,
) {
    let Some(corners) = chunk.mesh.get_triangle_vertices(face.id) else {
        return;
    };
    let positions = corners.map(|v| chunk.mesh.vertices()[v.0 as usize].position);
    let lengths = [0, 1, 2].map(|i| positions[i].distance_squared(positions[(i + 1) % 3]));
    if let Detail::Length { split, collapse } = *detail
        && lengths.iter().all(|&l| l >= collapse && l <= split)
    {
        return;
    }
    let distance = distance_squared_to_triangle(center, positions).sqrt();
    if distance > radius {
        // Triangles grow gradually away from the brush. Next to a sudden change of
        // size they would be long slivers, which shade badly and bend visibly.
        let Detail::Length { split, .. } = *detail else {
            return;
        };
        if distance > radius * GRADED_REACH {
            return;
        }
        let allowed = split.sqrt() + (distance - radius) * GROWTH;
        for i in 0..3 {
            if lengths[i] > allowed * allowed {
                splits.push(Candidate {
                    score: lengths[i],
                    chunk: id,
                    from: corners[i],
                    to: corners[(i + 1) % 3],
                });
            }
        }
        return;
    }
    let inside = positions.map(|p| p.distance_squared(center) <= radius * radius);
    let mut edge = face.half_edge;
    for i in 0..3 {
        let candidate = |score| Candidate {
            score,
            chunk: id,
            from: corners[i],
            to: corners[(i + 1) % 3],
        };
        // Both faces of an edge may queue it; the second attempt finds it gone.
        match detail.action(mesh, chunk, edge, lengths[i]) {
            Some(Action::Split(score)) => splits.push(candidate(score)),
            Some(Action::Collapse(score)) if inside[i] && inside[(i + 1) % 3] => {
                collapses.push(candidate(score));
            }
            _ => {}
        }
        edge = chunk.mesh.half_edges()[edge.0 as usize].next;
    }
}

/// An edge between hard vertices is hard itself above this angle.
const HARD_ANGLE: f32 = std::f32::consts::FRAC_PI_6;

type VertexCopies = [Option<(ChunkId, VertexId)>; 2];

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
            .then_with(|| (a.chunk.0, a.from.0, a.to.0).cmp(&(b.chunk.0, b.from.0, b.to.0)))
    });
    let mut created = Vec::new();
    for candidate in candidates.iter() {
        if created.len() >= limit || (budgeted && !budget.can_split()) {
            break;
        }
        if let Some((original, copies)) = split_edge(mesh, candidate, config) {
            for (id, _) in copies.into_iter().flatten() {
                result.chunks.insert(id);
                result.edited.push((id, original));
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
) -> Option<(VertexId, VertexCopies)> {
    let &Candidate {
        chunk: id,
        from,
        to,
        ..
    } = candidate;
    let chunk = mesh.chunks.get(&id)?;
    let edge = chunk.mesh.find_half_edge(from, to)?;
    let twin = chunk.mesh.half_edge(edge)?.twin;
    let mate = match twin {
        Some(_) => None,
        None => seam_mate(mesh, chunk, from, to),
    };
    let opposite = |chunk: &MeshChunk, edge| -> Option<Vec3> {
        let edge = chunk.mesh.half_edge(edge)?;
        chunk.mesh.get_triangle_vertices(edge.face?)?;
        let previous = chunk.mesh.half_edge(edge.prev)?;
        Some(chunk.mesh.vertex(previous.origin)?.position)
    };
    let near = opposite(chunk, edge)?;
    let far = match (twin, mate) {
        (Some(twin), _) => Some(opposite(chunk, twin)?),
        (None, Some((peer, edge))) => Some(opposite(&mesh.chunks[&peer], edge)?),
        (None, None) => None,
    };
    let full = |id: ChunkId| mesh.chunks[&id].face_count() >= config.max_faces_per_chunk;
    if full(id) || mate.is_some_and(|(peer, _)| full(peer)) {
        return None;
    }

    let (a, b) = (chunk.mesh.vertex(from)?, chunk.mesh.vertex(to)?);
    let midpoint = a.position * 0.5 + b.position * 0.5;
    if midpoint == a.position || midpoint == b.position || !midpoint.is_finite() {
        return None; // The edge is at the limit of floating-point resolution.
    }
    let curved = curved_midpoint(a, b);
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
    let normal = (a.hard || b.hard)
        .then(|| {
            side_normals(mesh, chunk, edge)
                .into_iter()
                .flatten()
                .sum::<Vec3>()
        })
        .and_then(Vec3::try_normalize);
    // A diagonal across a flat side joins two hard vertices without being hard.
    let hard = a.hard && b.hard && dihedral_angle(mesh, chunk, edge) > HARD_ANGLE;

    let original = mesh.allocate_original_vertex_id();
    let mut insert = |id: ChunkId, edge: HalfEdgeId| -> Option<(ChunkId, VertexId)> {
        let chunk = mesh.chunks.get_mut(&id)?;
        let (vertex, _) = chunk.mesh.split_edge_topology(edge)?;
        chunk.mesh.set_vertex_position(vertex, position);
        let created = chunk.mesh.vertex_mut(vertex)?;
        created.hard = hard;
        created.normal = normal.unwrap_or(created.normal);
        chunk.bounds.include_point(position);
        chunk.local_to_original.insert(vertex, original);
        chunk.original_to_local.insert(original, vertex);
        for face in chunk.mesh.get_vertex_faces(vertex) {
            let normal = chunk.mesh.get_triangle_vertices(face).and_then(|corners| {
                let [a, b, c] = corners.map(|v| chunk.mesh.vertices()[v.0 as usize].position);
                (b - a).cross(c - a).try_normalize()
            });
            if let (Some(face), Some(normal)) = (chunk.mesh.face_mut(face), normal) {
                face.normal = normal;
            }
        }
        Some((id, vertex))
    };
    let first = insert(id, edge)?;
    // Both sides were checked above, so the second split cannot fail alone.
    let second = mate.map(|(peer, edge)| insert(peer, edge).expect("checked seam triangle"));
    if let Some(second) = second {
        for (here, there) in [(first, second), (second, first)] {
            if let Some(chunk) = mesh.chunks.get_mut(&here.0) {
                chunk.boundary_vertices.insert(
                    here.1,
                    vec![BoundaryVertex::new(there.0, there.1, original)],
                );
            }
        }
    }
    Some((original, [Some(first), second]))
}

/// The opposite half of a chunk-seam edge, in the neighboring chunk.
fn seam_mate(
    mesh: &ChunkedMesh,
    chunk: &MeshChunk,
    from: VertexId,
    to: VertexId,
) -> Option<(ChunkId, HalfEdgeId)> {
    let to = chunk.boundary_vertices.get(&to)?;
    chunk.boundary_vertices.get(&from)?.iter().find_map(|from| {
        let to = to.iter().find(|to| to.chunk_id == from.chunk_id)?;
        let edge = mesh
            .chunks
            .get(&from.chunk_id)?
            .mesh
            .find_half_edge(to.vertex_id, from.vertex_id)?;
        Some((from.chunk_id, edge))
    })
}

/// Normals of the faces on both sides of an edge, across chunk seams.
fn side_normals(mesh: &ChunkedMesh, chunk: &MeshChunk, edge: HalfEdgeId) -> [Option<Vec3>; 2] {
    let normal = |chunk: &MeshChunk, edge| {
        let face = chunk.mesh.half_edge(edge)?.face?;
        Some(chunk.mesh.face(face)?.normal)
    };
    let across = || {
        let half_edge = chunk.mesh.half_edge(edge)?;
        match half_edge.twin {
            Some(twin) => normal(chunk, twin),
            None => {
                let to = chunk.mesh.get_half_edge_dest(edge)?;
                let (peer, edge) = seam_mate(mesh, chunk, half_edge.origin, to)?;
                normal(&mesh.chunks[&peer], edge)
            }
        }
    };
    [normal(chunk, edge), across()]
}

/// Angle between the faces on both sides of an edge. An open border bounds the
/// shape like a sharp crease does.
fn dihedral_angle(mesh: &ChunkedMesh, chunk: &MeshChunk, edge: HalfEdgeId) -> f32 {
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
            .then_with(|| (a.chunk.0, a.from.0, a.to.0).cmp(&(b.chunk.0, b.from.0, b.to.0)))
    });
    struct Edits {
        removed_faces: Vec<FaceId>,
        removed_vertices: Vec<VertexId>,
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
        if chunk.boundary_vertices.contains_key(&from) || chunk.boundary_vertices.contains_key(&to)
        {
            continue;
        }
        let state = chunks.entry(id).or_insert_with(|| Edits {
            removed_faces: Vec::new(),
            removed_vertices: Vec::new(),
            settled: vec![false; chunk.vertex_count()],
        });
        if state.settled[from.0 as usize]
            || state.settled[to.0 as usize]
            || chunk.face_count() - state.removed_faces.len() <= config.min_faces
        {
            continue;
        }
        // Merging a vertex into a hard edge would dent the edge.
        if [from, to]
            .iter()
            .any(|v| chunk.mesh.vertices()[v.0 as usize].hard)
        {
            continue;
        }
        let Some(edge) = chunk.mesh.find_half_edge(from, to) else {
            continue;
        };
        if matches!(
            can_collapse_edge_safe(&chunk.mesh, edge),
            CollapseCheck::Rejected(_)
        ) {
            continue;
        }
        let mut neighborhood = chunk.mesh.get_adjacent_vertices(from);
        neighborhood.extend(chunk.mesh.get_adjacent_vertices(to));
        let originals = [from, to].map(|v| chunk.local_to_original[&v]);
        let chunk = mesh.chunks.get_mut(&id).expect("looked up above");
        match collapse_or_flip_edge(&mut chunk.mesh, edge) {
            Some(CollapseOrFlipResult::Collapsed(collapse)) => {
                state.removed_faces.extend(collapse.removed_faces);
                state.removed_vertices.push(collapse.removed_vertex);
                result.edited.push((id, originals[0]));
                result.stats.edges_collapsed += 1;
                if budgeted {
                    budget.record_collapse();
                }
            }
            Some(CollapseOrFlipResult::Flipped) => {
                result.edited.extend(originals.map(|v| (id, v)));
                result.stats.edges_flipped += 1;
            }
            None => continue,
        }
        edits += 1;
        result.chunks.insert(id);
        for vertex in neighborhood.into_iter().chain([from, to]) {
            state.settled[vertex.0 as usize] = true;
        }
    }
    for (id, state) in chunks {
        if state.removed_vertices.is_empty() {
            continue;
        }
        let moves = mesh.chunks.get_mut(&id).map(|chunk| {
            chunk
                .mesh
                .remove_tombstones(&state.removed_faces, &state.removed_vertices)
        });
        mesh.follow_vertex_moves(id, &state.removed_vertices, &moves.unwrap_or_default());
    }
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
    use crate::{PartitionConfig, merge_chunks, partition_mesh, validate_sculpt_surface};
    use bevy::prelude::{Cuboid, Meshable, Sphere};
    use painting::half_edge::HalfEdgeMesh;

    fn partition(source: &bevy::prelude::Mesh, max_faces: usize) -> ChunkedMesh {
        partition_mesh(
            &HalfEdgeMesh::from_bevy_mesh_welded(source).unwrap(),
            &PartitionConfig {
                target_faces: max_faces / 2,
                min_faces: 1,
                max_faces,
            },
        )
    }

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
        let merged = merge_chunks(mesh).mesh;
        merged
            .faces()
            .iter()
            .filter_map(|face| merged.get_triangle_vertices(face.id))
            .map(|corners| corners.map(|v| merged.vertex(v).unwrap().position))
            .filter(|&p| distance_squared_to_triangle(center, p) <= radius * radius)
            .flat_map(|[a, b, c]| [a.distance(b), b.distance(c), c.distance(a)])
            .fold(0.0, f32::max)
    }

    #[test]
    fn a_brush_inside_one_large_triangle_gets_detail_without_changing_the_shape() {
        // No edge or vertex of the source lies within the brush.
        let center = Vec3::new(0.2, 0.1, 0.5);
        for max_faces in [1000, 2] {
            let mut mesh = partition(&Cuboid::new(1.0, 1.0, 1.0).into(), max_faces);
            let result = refine(&mut mesh, center, 0.05, 0.01);
            assert!(result.stats.edges_split > 50);
            validate_sculpt_surface(&mesh).unwrap();
            assert!(longest_edge_near(&mesh, center, 0.05) <= 0.01 * 1.5 + 1e-6);
            let merged = merge_chunks(&mesh).mesh;
            assert!(merged.half_edges().iter().all(|edge| edge.twin.is_some()));
            for vertex in merged.vertices() {
                let distance = vertex.position.abs().max_element();
                assert!((distance - 0.5).abs() < 1e-6, "{}", vertex.position);
            }
        }
    }

    #[test]
    fn triangles_grow_gradually_away_from_the_brush() {
        let (center, radius) = (Vec3::new(0.1, 0.05, 0.5), 0.12);
        let mut mesh = partition(&Cuboid::new(1.0, 1.0, 1.0).into(), 1000);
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
            let mut mesh = partition(&source, max_faces);
            let far = |mesh: &ChunkedMesh| {
                let mut count = 0;
                for chunk in mesh.chunks.values() {
                    count += chunk
                        .mesh
                        .vertices()
                        .iter()
                        .filter(|v| v.position.z < 0.0)
                        .count();
                }
                count
            };
            let before = far(&mesh);
            refine(&mut mesh, center, 0.3, 0.05);
            validate_sculpt_surface(&mesh).unwrap();
            assert!(longest_edge_near(&mesh, center, 0.3) <= 0.05 * 1.5 + 1e-5);
            assert_eq!(before, far(&mesh));
            // New vertices follow the curvature instead of cutting chords.
            for vertex in merge_chunks(&mesh).mesh.vertices() {
                assert!((vertex.position.length() - 1.0).abs() < 0.02);
            }
        }
    }

    #[test]
    fn coarsening_keeps_a_valid_surface() {
        for max_faces in [10_000, 200] {
            let mut mesh = partition(&Sphere::new(1.0).mesh().uv(64, 32), max_faces);
            let before = mesh.total_face_count();
            for _ in 0..4 {
                refine(&mut mesh, Vec3::Z, 0.8, 0.5);
                validate_sculpt_surface(&mesh).unwrap();
            }
            // Seam vertices stay, so small chunks keep more of their faces.
            let limit = if max_faces > 1000 { 90 } else { 95 };
            let after = mesh.total_face_count();
            assert!(after * 100 < before * limit, "{before} to {after}");
        }
    }

    #[test]
    fn a_center_behind_the_camera_is_left_alone() {
        let mut mesh = partition(&Cuboid::new(1.0, 1.0, 1.0).into(), 1000);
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
            let mut mesh = partition(&Cuboid::new(1.0, 1.0, 1.0).into(), max_faces);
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
            for vertex in merge_chunks(&mesh).mesh.vertices() {
                // Flat faces have no curvature: only the creases were split.
                let p = vertex.position.abs();
                let on_crease = [p.x, p.y, p.z]
                    .into_iter()
                    .filter(|v| (v - 0.5).abs() < 1e-6);
                assert!(on_crease.count() >= 2, "{}", vertex.position);
            }
        }
    }
}
