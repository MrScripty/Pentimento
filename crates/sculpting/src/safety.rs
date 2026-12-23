//! Structural validation for sculpt transactions.
//!
//! Sculpting keeps only the invariants that make a mesh unusable when broken:
//! finite values, valid half-edge topology, one global identity per vertex and
//! identical seam copies in every chunk. Self-contact, overlap and inverted or
//! flat faces are ordinary intermediate shapes in a sculpting tool. They are
//! never a reason to refuse a stroke.
//!
//! Every edit maintains these invariants by construction. Validation is the
//! boundary check around a stroke, where the public mesh may have been edited by
//! other code, so its cost is limited to chunks that differ from a validated
//! baseline.

use crate::chunking::{ChunkId, ChunkedMesh, MeshChunk};
use painting::half_edge::VertexId;
use std::collections::{HashMap, HashSet};

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum SafetyError {
    #[error("invalid sculpt topology: {0}")]
    Topology(String),
    #[error("sculpt surface contains a non-finite position, normal or UV")]
    NonFinite,
}

/// Validate the complete mesh.
pub fn validate_sculpt_surface(mesh: &ChunkedMesh) -> Result<(), SafetyError> {
    validate_since(mesh, None)
}

/// Validate every chunk that no longer shares storage with `baseline`, which must
/// itself be valid, together with the seams those chunks touch.
pub(crate) fn validate_since(
    mesh: &ChunkedMesh,
    baseline: Option<&ChunkedMesh>,
) -> Result<(), SafetyError> {
    let mut changed: Vec<ChunkId> = mesh
        .chunks
        .iter()
        .filter(|(id, chunk)| {
            !baseline
                .and_then(|old| old.chunks.get(id))
                .is_some_and(|old| chunk.shares_data_with(old))
        })
        .map(|(&id, _)| id)
        .collect();
    // A removed chunk leaves its neighbors open even though they did not change.
    if let Some(old) = baseline {
        let neighbors: HashSet<_> = old
            .chunks
            .iter()
            .filter(|(id, _)| !mesh.chunks.contains_key(id))
            .flat_map(|(_, chunk)| chunk.boundary_vertices.values().flatten())
            .map(|peer| peer.chunk_id)
            .collect();
        changed.extend(
            neighbors
                .into_iter()
                .filter(|id| mesh.chunks.contains_key(id)),
        );
    }
    changed.sort_unstable_by_key(|id| id.0);
    changed.dedup();
    // Unchanged chunks were proved against the baseline's counters. Undo goes back
    // to lower ones.
    if let Some(old) = baseline
        && (mesh.next_original_vertex_id < old.next_original_vertex_id
            || mesh.next_chunk_id() < old.next_chunk_id())
    {
        for (id, chunk) in &mesh.chunks {
            if id.0 >= mesh.next_chunk_id() {
                return Err(invalid("chunk key/identity mismatch"));
            }
            let allocated = |id: &VertexId| id.0 < mesh.next_original_vertex_id;
            if !chunk.local_to_original.values().all(allocated) {
                return Err(invalid("inconsistent global vertex identity"));
            }
        }
    }
    for &id in &changed {
        validate_chunk(mesh, id, &mesh.chunks[&id])?;
    }
    // Nothing in common with the baseline: this is a different mesh.
    validate_seams(mesh, &changed, changed.len() == mesh.chunks.len())
}

fn invalid(reason: &str) -> SafetyError {
    SafetyError::Topology(reason.into())
}

fn validate_chunk(mesh: &ChunkedMesh, id: ChunkId, chunk: &MeshChunk) -> Result<(), SafetyError> {
    if chunk.id != id || id.0 >= mesh.next_chunk_id() {
        return Err(invalid("chunk key/identity mismatch"));
    }
    chunk
        .mesh
        .validate()
        .map_err(|error| SafetyError::Topology(error.to_string()))?;
    if chunk.mesh.half_edges().len() != chunk.mesh.face_count() * 3 {
        return Err(invalid("chunk has non-triangular or removed faces"));
    }
    if chunk.local_to_original.len() != chunk.vertex_count()
        || chunk.original_to_local.len() != chunk.vertex_count()
    {
        return Err(invalid("incomplete global vertex identity"));
    }
    let mut incident = vec![0u32; chunk.vertex_count()];
    for edge in chunk.mesh.half_edges() {
        if edge.corner_uv.is_some_and(|uv| !uv.is_finite()) {
            return Err(SafetyError::NonFinite);
        }
        incident[edge.origin.0 as usize] += 1;
    }
    for vertex in chunk.mesh.vertices() {
        if !vertex.position.is_finite()
            || !vertex.normal.is_finite()
            || vertex.uv.is_some_and(|uv| !uv.is_finite())
        {
            return Err(SafetyError::NonFinite);
        }
        let original = chunk
            .local_to_original
            .get(&vertex.id)
            .ok_or_else(|| invalid("missing global vertex identity"))?;
        if original.0 >= mesh.next_original_vertex_id
            || chunk.original_to_local.get(original) != Some(&vertex.id)
        {
            return Err(invalid("inconsistent global vertex identity"));
        }
        // A seam vertex may own several fans here; its other faces are joined
        // through peer chunks and checked with them.
        if !chunk.boundary_vertices.contains_key(&vertex.id) {
            let mut fan = 0;
            chunk.mesh.for_each_outgoing(vertex.id, |_| fan += 1);
            if fan != incident[vertex.id.0 as usize] {
                return Err(invalid("disconnected vertex fans"));
            }
        }
    }
    Ok(())
}

/// Check seam copies of the changed chunks: exact mutual references, identical
/// geometry, and one manifold fan over all copies.
fn validate_seams(
    mesh: &ChunkedMesh,
    changed: &[ChunkId],
    complete: bool,
) -> Result<(), SafetyError> {
    let mut seams: HashSet<VertexId> = HashSet::new();
    let mut involved: HashSet<ChunkId> = HashSet::new();
    for &id in changed {
        let chunk = &mesh.chunks[&id];
        for (local, peers) in &chunk.boundary_vertices {
            let original = chunk
                .local_to_original
                .get(local)
                .ok_or_else(|| invalid("unknown seam vertex"))?;
            let vertex = chunk
                .mesh
                .vertex(*local)
                .ok_or_else(|| invalid("unknown seam vertex"))?;
            if peers.is_empty() {
                return Err(invalid("seam vertex without copies"));
            }
            for (index, peer) in peers.iter().enumerate() {
                let neighbor = mesh
                    .chunks
                    .get(&peer.chunk_id)
                    .ok_or_else(|| invalid("seam copy in a missing chunk"))?;
                let back = neighbor
                    .boundary_vertices
                    .get(&peer.vertex_id)
                    .ok_or_else(|| invalid("one-sided seam reference"))?;
                if peer.chunk_id == id
                    || peer.original_vertex_id != *original
                    || peers[..index].iter().any(|p| p.chunk_id == peer.chunk_id)
                    || neighbor.local_to_original.get(&peer.vertex_id) != Some(original)
                    || back.len() != peers.len()
                    || !back
                        .iter()
                        .any(|p| p.chunk_id == id && p.vertex_id == *local)
                {
                    return Err(invalid("inconsistent seam reference"));
                }
                let copy = neighbor
                    .mesh
                    .vertex(peer.vertex_id)
                    .ok_or_else(|| invalid("unknown seam vertex"))?;
                if copy.position != vertex.position {
                    return Err(invalid("chunk boundary position mismatch"));
                }
                involved.insert(peer.chunk_id);
            }
            seams.insert(*original);
        }
        involved.insert(id);
    }
    if complete {
        // A missing relation passes every check over the relations that exist.
        let mut copies: HashMap<VertexId, usize> = HashMap::new();
        for chunk in mesh.chunks.values() {
            for original in chunk.original_to_local.keys() {
                *copies.entry(*original).or_default() += 1;
            }
        }
        for chunk in mesh.chunks.values() {
            for (original, local) in &chunk.original_to_local {
                let known = chunk.boundary_vertices.get(local).map_or(0, Vec::len);
                if copies[original] != known + 1 {
                    return Err(invalid("missing seam relation"));
                }
            }
        }
    }
    // Every face contributes one (previous, next) link to each of its corners.
    let mut links: HashMap<VertexId, Vec<(VertexId, VertexId)>> = HashMap::new();
    for id in involved {
        let chunk = &mesh.chunks[&id];
        for edge in chunk.mesh.half_edges() {
            let Some(original) = chunk
                .boundary_vertices
                .contains_key(&edge.origin)
                .then(|| chunk.local_to_original[&edge.origin])
                .filter(|original| seams.contains(original))
            else {
                continue;
            };
            let end = |id| {
                chunk
                    .mesh
                    .half_edge(id)
                    .and_then(|edge| chunk.local_to_original.get(&edge.origin))
                    .copied()
                    .ok_or_else(|| invalid("missing global vertex identity"))
            };
            links
                .entry(original)
                .or_default()
                .push((end(edge.prev)?, end(edge.next)?));
        }
    }
    links.values().try_for_each(|link| validate_link(link))
}

/// The links around a manifold vertex form exactly one path or one cycle.
fn validate_link(link: &[(VertexId, VertexId)]) -> Result<(), SafetyError> {
    for (i, a) in link.iter().enumerate() {
        if link[..i].iter().any(|b| a.0 == b.0 || a.1 == b.1) {
            return Err(invalid("non-manifold edge incidence"));
        }
    }
    let start = link
        .iter()
        .find(|a| link.iter().all(|b| b.0 != a.1))
        .unwrap_or(&link[0]);
    let mut current = start;
    let mut visited = 1;
    // Links run clockwise or counter-clockwise; follow them backwards.
    while let Some(previous) = link.iter().find(|b| b.1 == current.0) {
        if std::ptr::eq(previous, start) {
            break;
        }
        visited += 1;
        current = previous;
    }
    if visited != link.len() {
        return Err(invalid("disconnected vertex fans"));
    }
    Ok(())
}
