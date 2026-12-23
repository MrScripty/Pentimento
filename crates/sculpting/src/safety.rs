//! Structural validation for sculpt transactions.
//!
//! Sculpting keeps only the invariants that make a mesh unusable when broken:
//! finite values, valid adjacency, and identical, completely linked copies of
//! every vertex between chunks. Self-contact, overlap and inverted or flat faces
//! are ordinary intermediate shapes in a sculpting tool. They are never a reason
//! to refuse a stroke.
//!
//! Every edit maintains these invariants by construction. Validation is the
//! boundary check around a stroke, where the public mesh may have been edited by
//! other code, so its cost is limited to chunks that differ from a validated
//! baseline.

use crate::chunking::{ChunkId, ChunkedMesh, MeshChunk, Seam};
use rayon::prelude::*;
use std::collections::BTreeSet;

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
    let mut changed: BTreeSet<ChunkId> = mesh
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
        let removed = old.chunks.iter();
        let removed = removed.filter(|(id, _)| !mesh.chunks.contains_key(id));
        let neighbors = removed.flat_map(|(_, chunk)| chunk.seams().iter().map(|seam| seam.chunk));
        changed.extend(neighbors.filter(|id| mesh.chunks.contains_key(id)));
    }
    if mesh
        .chunks
        .last_key_value()
        .is_some_and(|(id, _)| id.0 >= mesh.next_chunk_id)
    {
        return Err(invalid("chunk key/identity mismatch"));
    }
    let changed: Vec<_> = changed.into_iter().collect();
    changed
        .par_iter()
        .map(|&id| validate_chunk(id, &mesh.chunks[&id]))
        .collect::<Result<Vec<_>, _>>()?;
    changed
        .par_iter()
        .map(|&id| validate_links(mesh, &mesh.chunks[&id]))
        .collect::<Result<Vec<_>, _>>()?;
    validate_fans(mesh, &changed)
}

fn invalid(reason: &str) -> SafetyError {
    SafetyError::Topology(reason.into())
}

fn validate_chunk(id: ChunkId, chunk: &MeshChunk) -> Result<(), SafetyError> {
    if chunk.id != id {
        return Err(invalid("chunk key/identity mismatch"));
    }
    chunk.mesh.validate().map_err(invalid)?;
    if !chunk.mesh.is_finite() {
        return Err(SafetyError::NonFinite);
    }
    let seams = chunk.seams();
    let linked = seams.chunk_by(|a, b| a.vertex == b.vertex).count();
    let marked = (0..chunk.vertex_count() as u32).filter(|&v| chunk.mesh.is_seam(v));
    let ordered = seams
        .windows(2)
        .all(|w| (w[0].vertex, w[0].chunk) < (w[1].vertex, w[1].chunk));
    let known = |seam: &Seam| {
        (seam.vertex as usize) < chunk.vertex_count()
            && chunk.mesh.is_seam(seam.vertex)
            && seam.chunk != id
    };
    if !ordered || !seams.iter().all(known) || marked.count() != linked {
        return Err(invalid("inconsistent seam list"));
    }
    Ok(())
}

/// Every copy of a vertex must know all others and agree with them.
fn validate_links(mesh: &ChunkedMesh, chunk: &MeshChunk) -> Result<(), SafetyError> {
    for peers in chunk.seams().chunk_by(|a, b| a.vertex == b.vertex) {
        let vertex = peers[0].vertex;
        for peer in peers {
            let Some(neighbor) = mesh.chunks.get(&peer.chunk) else {
                return Err(invalid("seam copy in a missing chunk"));
            };
            if peer.peer as usize >= neighbor.vertex_count() {
                return Err(invalid("unknown seam vertex"));
            }
            let back = neighbor.peers(peer.peer);
            let mutual = back.len() == peers.len()
                && back.iter().all(|link| {
                    if link.chunk == chunk.id {
                        link.peer == vertex
                    } else {
                        peers
                            .iter()
                            .any(|p| p.chunk == link.chunk && p.peer == link.peer)
                    }
                });
            if !mutual {
                return Err(invalid("inconsistent seam reference"));
            }
            let (here, there) = (vertex as usize, peer.peer as usize);
            if chunk.mesh.positions()[here] != neighbor.mesh.positions()[there]
                || chunk.mesh.mask(vertex) != neighbor.mesh.mask(peer.peer)
                || chunk.mesh.is_hard(vertex) != neighbor.mesh.is_hard(peer.peer)
            {
                return Err(invalid("chunk boundary mismatch"));
            }
        }
    }
    Ok(())
}

/// The faces around a vertex of changed chunks must form one fan over all copies.
fn validate_fans(mesh: &ChunkedMesh, changed: &[ChunkId]) -> Result<(), SafetyError> {
    let mut involved: BTreeSet<ChunkId> = changed.iter().copied().collect();
    for id in changed {
        involved.extend(mesh.chunks[id].seams().iter().map(|seam| seam.chunk));
    }
    let involved: Vec<_> = involved.into_iter().collect();
    // Every face contributes one (previous, next) link to each of its corners.
    let mut links: Vec<[u64; 3]> = involved
        .par_iter()
        .flat_map_iter(|id| {
            let chunk = &*mesh.chunks[id];
            let own = changed.binary_search(id).is_ok();
            let concerned: Vec<bool> = (0..chunk.vertex_count() as u32)
                .map(|vertex| {
                    let mut peers = chunk.peers(vertex).iter();
                    chunk.mesh.is_seam(vertex)
                        && (own || peers.any(|p| changed.binary_search(&p.chunk).is_ok()))
                })
                .collect();
            let corners = (0..chunk.face_count() as u32 * 3)
                .filter(move |&edge| concerned[chunk.mesh.origin(edge) as usize]);
            corners.map(move |edge| {
                let [vertex, before, after] = [
                    chunk.mesh.origin(edge),
                    chunk.mesh.origin(crate::trimesh::prev(edge)),
                    chunk.mesh.dest(edge),
                ]
                .map(|vertex| chunk.identity(vertex));
                [vertex, before, after]
            })
        })
        .collect();
    links.par_sort_unstable();
    links
        .par_chunk_by(|a, b| a[0] == b[0])
        .map(validate_link)
        .collect::<Result<Vec<_>, _>>()
        .map(drop)
}

/// The links around a manifold vertex form exactly one path or one cycle.
fn validate_link(link: &[[u64; 3]]) -> Result<(), SafetyError> {
    for (i, a) in link.iter().enumerate() {
        if link[..i].iter().any(|b| a[1] == b[1] || a[2] == b[2]) {
            return Err(invalid("non-manifold edge incidence"));
        }
    }
    // Start where nothing continues, or anywhere on a cycle.
    let start = link
        .iter()
        .find(|a| link.iter().all(|b| b[1] != a[2]))
        .unwrap_or(&link[0]);
    let mut current = start;
    let mut visited = 1;
    while let Some(previous) = link.iter().find(|b| b[2] == current[1]) {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chunking::SurfaceMesh;
    use crate::types::ChunkConfig;
    use glam::Vec3;

    /// Two triangle fans that meet only in vertex 0, one triangle per chunk.
    fn bow_tie(triangles: Vec<[u32; 3]>) -> ChunkedMesh {
        let positions: Vec<_> = (0..7)
            .map(|i| Vec3::new((i as f32).sin(), (i as f32).cos(), i as f32) * i.min(1) as f32)
            .collect();
        SurfaceMesh {
            normals: vec![Vec3::Z; positions.len()],
            positions,
            triangles,
            ..Default::default()
        }
        .into_chunks(ChunkConfig {
            min_faces: 1,
            target_faces: 1,
            max_faces: 1,
        })
        .unwrap()
    }

    #[test]
    fn fans_are_checked_across_chunks() {
        let around = vec![[0, 1, 2], [0, 2, 3], [0, 3, 1]];
        assert_eq!(validate_sculpt_surface(&bow_tie(around)), Ok(()));
        let separate = vec![[0, 1, 2], [0, 2, 3], [0, 4, 5]];
        assert_eq!(
            validate_sculpt_surface(&bow_tie(separate)),
            Err(invalid("disconnected vertex fans"))
        );
        let third_face = vec![[0, 1, 2], [0, 2, 3], [0, 2, 4]];
        assert_eq!(
            validate_sculpt_surface(&bow_tie(third_face)),
            Err(invalid("non-manifold edge incidence"))
        );
    }
}
