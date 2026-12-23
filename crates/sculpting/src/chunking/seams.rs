//! Links between the copies of a vertex in neighboring chunks.

use super::{ChunkId, ChunkedMesh, MeshChunk};
use crate::trimesh::VertexFlags;
use std::collections::BTreeSet;

/// One copy of a vertex of this chunk in another chunk.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Seam {
    /// The vertex in the chunk that owns this entry.
    pub vertex: u32,
    /// The other chunk.
    pub chunk: ChunkId,
    /// The vertex there.
    pub peer: u32,
}

impl MeshChunk {
    /// All seam entries, ordered by vertex and chunk.
    pub fn seams(&self) -> &[Seam] {
        &self.seams
    }

    fn peer_range(&self, vertex: u32) -> std::ops::Range<usize> {
        if !self.mesh.is_seam(vertex) {
            return 0..0;
        }
        let start = self.seams.partition_point(|seam| seam.vertex < vertex);
        let count = self.seams[start..]
            .iter()
            .take_while(|seam| seam.vertex == vertex)
            .count();
        start..start + count
    }

    /// The copies of a vertex in other chunks, in chunk order.
    pub fn peers(&self, vertex: u32) -> &[Seam] {
        &self.seams[self.peer_range(vertex)]
    }

    /// Whether the copy in this chunk stands for all copies of a vertex.
    #[inline]
    pub(crate) fn owns(&self, vertex: u32) -> bool {
        !self.mesh.is_seam(vertex)
            || self
                .peers(vertex)
                .first()
                .is_none_or(|first| self.id < first.chunk)
    }

    /// The same number for all copies of a vertex, and for no other vertex.
    #[inline]
    pub(crate) fn identity(&self, vertex: u32) -> u64 {
        let own = (self.id, vertex);
        let first = self.peers(vertex).first();
        let (chunk, vertex) = first.map_or(own, |seam| own.min((seam.chunk, seam.peer)));
        u64::from(chunk.0) << 32 | u64::from(vertex)
    }

    /// Vertices that another chunk stands for.
    pub(crate) fn foreign_vertices(&self) -> usize {
        self.seams
            .chunk_by(|a, b| a.vertex == b.vertex)
            .filter(|peers| peers[0].chunk < self.id)
            .count()
    }

    /// Replace the links of a vertex by all `copies` outside this chunk.
    fn set_peers(&mut self, vertex: u32, copies: &[(ChunkId, u32)]) {
        let old = self.peer_range(vertex);
        let at = if old.is_empty() {
            self.seams.partition_point(|seam| seam.vertex < vertex)
        } else {
            old.start
        };
        let id = self.id;
        let peers = copies.iter().filter(|(chunk, _)| *chunk != id);
        self.seams.splice(
            at..at + old.len(),
            peers.map(|&(chunk, peer)| Seam {
                vertex,
                chunk,
                peer,
            }),
        );
        self.mesh.flags[vertex as usize].set(VertexFlags::SEAM, copies.len() > 1);
    }

    /// Follow new vertex numbers. `NONE` marks removed vertices, which never lie
    /// on a seam.
    pub(crate) fn renumber_seams(&mut self, place: &[u32]) {
        for seam in &mut self.seams {
            seam.vertex = place[seam.vertex as usize];
        }
        self.seams.sort_unstable();
    }
}

impl ChunkedMesh {
    /// Link all copies of one vertex with each other. `copies` must be complete
    /// and ordered by chunk.
    pub(crate) fn link_copies(&mut self, copies: &[(ChunkId, u32)]) {
        for (id, vertex) in copies {
            if let Some(chunk) = self.chunks.get_mut(id) {
                chunk.set_peers(*vertex, copies);
            }
        }
    }

    /// Update the links pointing into a chunk after its vertices were renumbered.
    pub(crate) fn renumber_peers(&mut self, id: ChunkId, place: &[u32]) {
        for neighbor in self.neighbor_ids(id) {
            let chunk = self.chunks.get_mut(&neighbor).expect("linked chunk");
            let moved = |seam: &Seam| seam.chunk == id && place[seam.peer as usize] != seam.peer;
            if !chunk.seams.iter().any(moved) {
                continue;
            }
            for seam in &mut chunk.seams {
                if seam.chunk == id {
                    seam.peer = place[seam.peer as usize];
                }
            }
        }
    }

    /// Chunks sharing at least one vertex with a chunk.
    pub(crate) fn neighbor_ids(&self, id: ChunkId) -> BTreeSet<ChunkId> {
        let chunk = self.chunks.get(&id);
        let seams = chunk.into_iter().flat_map(|chunk| &chunk.seams);
        seams.map(|seam| seam.chunk).collect()
    }
}
