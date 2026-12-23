//! Reading chunks from project files of format 1 to 3.
//!
//! Those formats store linked half-edges and give every vertex a global number.
//! The numbers are checked and then dropped: the links between chunks carry the
//! same information.

use super::{ChunkId, ChunkedMesh, MeshChunk, Seam, SharedChunk};
use crate::trimesh::{NonManifold, TriMesh, VertexFlags};
use crate::types::ChunkConfig;
use crate::validate_sculpt_surface;
use glam::Vec2;
use painting::half_edge::{HalfEdgeDocument, HalfEdgeMesh};
use serde::Deserialize;
use std::collections::HashMap;

const MAX_CHUNKS: usize = 4096;
const MAX_RECORDS: usize = 1_000_000;

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChunkedDocument {
    next_chunk_id: u32,
    next_original_vertex_id: u32,
    config: [usize; 3],
    chunks: Vec<ChunkDocument>,
}

/// A copy of a vertex: its chunk, its vertex there and its global number.
type PeerDocument = (u32, u32, u32);

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ChunkDocument {
    id: u32,
    mesh: HalfEdgeDocument,
    local_to_original: Vec<(u32, u32)>,
    original_to_local: Vec<(u32, u32)>,
    /// Vertex, and its copies.
    boundaries: Vec<(u32, Vec<PeerDocument>)>,
}

impl ChunkedDocument {
    pub fn record_count(&self) -> usize {
        self.chunks.iter().fold(0usize, |n, c| {
            n.saturating_add(c.mesh.record_count())
                .saturating_add(c.local_to_original.len())
                .saturating_add(c.original_to_local.len())
                .saturating_add(c.boundaries.iter().map(|(_, v)| v.len() + 1).sum::<usize>())
        })
    }

    pub fn restore(self) -> Result<ChunkedMesh, String> {
        let [min_faces, max_faces, target_faces] = self.config;
        if self.chunks.is_empty()
            || self.chunks.len() > MAX_CHUNKS
            || self.record_count() > MAX_RECORDS
            || self.next_chunk_id == u32::MAX
            || self.next_original_vertex_id == u32::MAX
            || min_faces == 0
            || min_faces > target_faces
            || target_faces > max_faces
            || max_faces > MAX_RECORDS
        {
            return Err("Invalid or over-limit project chunks/configuration".into());
        }
        let mut result = ChunkedMesh::new(ChunkConfig {
            min_faces,
            max_faces,
            target_faces,
        });
        result.next_chunk_id = self.next_chunk_id;
        self.check_identities()?;
        for document in self.chunks {
            let mut mesh = surface(&document.mesh.restore()?).map_err(|e| e.to_string())?;
            let mut seams = Vec::new();
            for (vertex, copies) in document.boundaries {
                let flags = mesh.flags.get_mut(vertex as usize);
                flags
                    .ok_or("Unknown project seam vertex")?
                    .set(VertexFlags::SEAM, true);
                seams.extend(copies.into_iter().map(|(chunk, peer, _)| Seam {
                    vertex,
                    chunk: ChunkId(chunk),
                    peer,
                }));
            }
            seams.sort_unstable();
            let id = ChunkId(document.id);
            let mut chunk = MeshChunk::new(mesh);
            (chunk.id, chunk.seams) = (id, seams);
            if result.chunks.insert(id, SharedChunk::from(chunk)).is_some() {
                return Err("Duplicate project chunk IDs".into());
            }
        }
        result.recalculate_bounds();
        validate_sculpt_surface(&result).map_err(|e| format!("Project geometry rejected: {e}"))?;
        Ok(result)
    }

    /// Check that the global numbers tell the same story as the links.
    fn check_identities(&self) -> Result<(), String> {
        let mut copies: HashMap<u32, usize> = HashMap::new();
        for chunk in &self.chunks {
            let original: HashMap<_, _> = chunk.local_to_original.iter().copied().collect();
            let local: HashMap<_, _> = chunk.original_to_local.iter().copied().collect();
            let consistent = original.len() == chunk.local_to_original.len()
                && local.len() == chunk.original_to_local.len()
                && original.len() == local.len()
                && original.len() == chunk.mesh.vertex_count()
                && original.iter().all(|(vertex, number)| {
                    *number < self.next_original_vertex_id && local.get(number) == Some(vertex)
                })
                && chunk.boundaries.iter().all(|(vertex, copies)| {
                    let number = original.get(vertex);
                    !copies.is_empty() && copies.iter().all(|(_, _, other)| Some(other) == number)
                });
            if !consistent {
                return Err("Inconsistent project vertex identities".into());
            }
            for number in original.values() {
                *copies.entry(*number).or_default() += 1;
            }
        }
        for chunk in &self.chunks {
            let linked: HashMap<_, _> = chunk
                .boundaries
                .iter()
                .map(|(vertex, copies)| (*vertex, copies.len()))
                .collect();
            for (vertex, number) in &chunk.local_to_original {
                if copies[number] != linked.get(vertex).copied().unwrap_or(0) + 1 {
                    return Err("Missing project seam relation".into());
                }
            }
        }
        Ok(())
    }
}

fn surface(mesh: &HalfEdgeMesh) -> Result<TriMesh, NonManifold> {
    let vertices = mesh.vertices();
    let corners = mesh.faces().iter().map(|face| {
        let edges = mesh.get_face_half_edges(face.id);
        <[_; 3]>::try_from(edges)
            .map(|edges| edges.map(|edge| mesh.half_edge(edge).expect("checked reference")))
            .map_err(|_| NonManifold)
    });
    let corners = corners.collect::<Result<Vec<_>, _>>()?;
    let uv = |edge: &painting::half_edge::HalfEdge| {
        edge.corner_uv.or(vertices[edge.origin.0 as usize].uv)
    };
    let textured = corners.as_flattened().iter().any(|edge| uv(edge).is_some());
    let mut result = TriMesh::new(
        vertices.iter().map(|vertex| vertex.position).collect(),
        vertices.iter().map(|vertex| vertex.normal).collect(),
        corners
            .iter()
            .map(|corners| corners.map(|edge| edge.origin.0))
            .collect(),
        match textured {
            true => corners
                .iter()
                .map(|corners| corners.map(|edge| uv(edge).unwrap_or(Vec2::ZERO)))
                .collect(),
            false => Vec::new(),
        },
    )?;
    for (flags, vertex) in result.flags.iter_mut().zip(vertices) {
        flags.set(VertexFlags::HARD, vertex.hard);
    }
    Ok(result)
}
