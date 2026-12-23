//! Boundary vertex tracking and synchronization.
//!
//! When a mesh is partitioned into chunks, vertices at chunk boundaries are
//! duplicated in each adjacent chunk. This module tracks these relationships.
//! Edits write every copy of a shared vertex through them, so they must be exact
//! whenever a dab runs.

use super::{ChunkId, ChunkedMesh};
use painting::half_edge::VertexId;
use std::collections::{HashMap, HashSet};

/// Reference to a vertex in another chunk that shares the same position.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BoundaryVertex {
    /// The chunk containing the mirrored vertex.
    pub chunk_id: ChunkId,
    /// The vertex ID in that chunk.
    pub vertex_id: VertexId,
    /// Original vertex ID from the source mesh (before chunking).
    pub original_vertex_id: VertexId,
}

impl BoundaryVertex {
    /// Create a new boundary vertex reference.
    pub fn new(chunk_id: ChunkId, vertex_id: VertexId, original_vertex_id: VertexId) -> Self {
        Self {
            chunk_id,
            vertex_id,
            original_vertex_id,
        }
    }
}

/// Build boundary vertex relationships between all chunks from scratch.
pub fn build_boundary_relationships(chunked_mesh: &mut ChunkedMesh) {
    let all: Vec<_> = chunked_mesh.chunks.keys().copied().collect();
    relink_chunks(chunked_mesh, &all, &HashSet::new(), &[]);
}

/// Rebuild the relationships of `changed` chunks after a local repartition.
///
/// `neighbors` must contain every chunk that shared a vertex with a changed or
/// removed chunk; no other chunk is visited.
pub(super) fn relink_chunks(
    mesh: &mut ChunkedMesh,
    changed: &[ChunkId],
    neighbors: &HashSet<ChunkId>,
    removed: &[ChunkId],
) {
    let neighbors: Vec<_> = neighbors
        .iter()
        .copied()
        .filter(|id| !changed.contains(id) && mesh.chunks.contains_key(id))
        .collect();
    let mut locations: HashMap<VertexId, Vec<(ChunkId, VertexId)>> = HashMap::new();
    for &id in changed {
        let Some(chunk) = mesh.chunks.get_mut(&id) else {
            continue;
        };
        if !chunk.boundary_vertices.is_empty() {
            chunk.boundary_vertices.clear();
        }
        for (&local, &original) in &chunk.local_to_original {
            locations.entry(original).or_default().push((id, local));
        }
    }
    for id in neighbors {
        let chunk = mesh.chunks.get_mut(&id).expect("filtered above");
        let stale: Vec<_> = chunk
            .boundary_vertices
            .iter()
            .filter(|(_, peers)| {
                peers
                    .iter()
                    .any(|p| changed.contains(&p.chunk_id) || removed.contains(&p.chunk_id))
            })
            .map(|(&local, _)| local)
            .collect();
        for local in stale {
            chunk.boundary_vertices.remove(&local);
        }
        for (original, copies) in &mut locations {
            if let Some(&local) = chunk.original_to_local.get(original) {
                copies.push((id, local));
            }
        }
    }
    for (original, mut copies) in locations {
        if copies.len() < 2 {
            continue;
        }
        // Reference order is part of the exact snapshot state, so it must not
        // depend on hash iteration.
        copies.sort_unstable_by_key(|(id, _)| id.0);
        for &(id, local) in &copies {
            let peers = copies
                .iter()
                .filter(|(other, _)| *other != id)
                .map(|&(other, vertex)| BoundaryVertex::new(other, vertex, original))
                .collect();
            if let Some(chunk) = mesh.chunks.get_mut(&id) {
                chunk.boundary_vertices.insert(local, peers);
            }
        }
    }
}

/// All chunks sharing at least one vertex with this chunk.
pub(super) fn neighbor_ids(mesh: &ChunkedMesh, id: ChunkId) -> HashSet<ChunkId> {
    mesh.chunks
        .get(&id)
        .into_iter()
        .flat_map(|chunk| chunk.boundary_vertices.values().flatten())
        .map(|peer| peer.chunk_id)
        .collect()
}

/// Check if a vertex is on a chunk boundary.
pub fn is_boundary_vertex(
    chunked_mesh: &ChunkedMesh,
    chunk_id: ChunkId,
    local_vertex_id: VertexId,
) -> bool {
    chunked_mesh
        .chunks
        .get(&chunk_id)
        .map(|chunk| chunk.boundary_vertices.contains_key(&local_vertex_id))
        .unwrap_or(false)
}

/// Get the original vertex ID for a local vertex in a chunk.
pub fn get_original_vertex_id(
    chunked_mesh: &ChunkedMesh,
    chunk_id: ChunkId,
    local_vertex_id: VertexId,
) -> Option<VertexId> {
    chunked_mesh
        .chunks
        .get(&chunk_id)
        .and_then(|chunk| chunk.local_to_original.get(&local_vertex_id).copied())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_boundary_vertex_creation() {
        let bv = BoundaryVertex::new(ChunkId(1), VertexId(5), VertexId(100));
        assert_eq!(bv.chunk_id, ChunkId(1));
        assert_eq!(bv.vertex_id, VertexId(5));
        assert_eq!(bv.original_vertex_id, VertexId(100));
    }
}
