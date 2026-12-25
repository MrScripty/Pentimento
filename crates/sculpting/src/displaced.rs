//! The sculpted surface as it is shown while its painted height moves it out.
//!
//! The sculpted geometry stays as it is and strokes work on it. Only the meshes that
//! are drawn and the rays of the pointer follow the height. All copies of a vertex
//! move alike, across chunks, texture seams and hard edges, see
//! [`painting::displacement`].

use crate::chunking::{ChunkId, ChunkedMesh, MeshChunk, SharedChunk};
use crate::render::Shown;
use glam::Vec3;
use painting::HeightMap;
use painting::displacement::{Side, offset, settle};
use rayon::prelude::*;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, Mutex, Weak};

/// Chunks whose places are remembered for the next rays.
const KEPT: usize = 64;

/// A chunk, and where its vertices are shown.
type Known = (Weak<MeshChunk>, Arc<Vec<Vec3>>);

/// What moves the shown surface: the height at every texel, and how much of it.
pub struct Displacement {
    map: Arc<HeightMap>,
    amount: f32,
    /// Places of vertices by chunk, as long as the chunk stays the same.
    known: Mutex<HashMap<ChunkId, Known>>,
}

impl Displacement {
    /// `map` belongs to the texture layout of the surfaces it is used with.
    pub fn new(map: Arc<HeightMap>, amount: f32) -> Self {
        Self {
            map,
            amount,
            known: Mutex::default(),
        }
    }

    /// No vertex of a chunk moves farther than this.
    pub(crate) fn reach(&self, chunk: &MeshChunk) -> f32 {
        // Sides that meet at a sharp edge push it out farther than any of them.
        let most = if chunk.mesh.has_hard() { 4.0 } else { 1.0 };
        self.map.most() * self.amount.abs() * most * 1.001
    }

    /// Where the vertices of a chunk are seen.
    pub(crate) fn places(&self, mesh: &ChunkedMesh, chunk: &SharedChunk) -> Arc<Vec<Vec3>> {
        let mut known = self.known.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((of, places)) = known.get(&chunk.id)
            && chunk.is(of)
        {
            return places.clone();
        }
        let near = around(mesh, [chunk.id]);
        let shown = Shown::of(mesh, &near);
        let sides = Sides::of(mesh, &shown);
        let places = Arc::new(sides.places(chunk, &shown[&chunk.id], self));
        if known.len() >= KEPT {
            known.clear();
        }
        known.insert(chunk.id, (chunk.weak(), places.clone()));
        places
    }
}

/// Some chunks and all that share vertices with them.
pub(crate) fn around(
    mesh: &ChunkedMesh,
    chunks: impl IntoIterator<Item = ChunkId>,
) -> BTreeSet<ChunkId> {
    let mut near = BTreeSet::new();
    for id in chunks {
        near.insert(id);
        near.extend(mesh.chunks[&id].seams().iter().map(|seam| seam.chunk));
    }
    near
}

/// What the surface looks like at the vertices that chunks share, by chunk and vertex.
pub(crate) struct Sides(BTreeMap<ChunkId, Vec<(u32, Side)>>);

impl Sides {
    pub fn of(mesh: &ChunkedMesh, shown: &BTreeMap<ChunkId, Shown>) -> Self {
        let of_chunk = |(id, shown): (&ChunkId, &Shown)| {
            let chunk = &mesh.chunks[id];
            let mut shared = vec![false; chunk.vertex_count()];
            for seam in chunk.seams() {
                shared[seam.vertex as usize] = true;
            }
            let all = shown.sources.iter().enumerate();
            let all = all.filter(|(_, vertex)| shared[**vertex as usize]);
            let mut sides: Vec<_> = all.map(|(i, v)| (*v, shown.side(i))).collect();
            // Copies with other attributes come last.
            sides.sort_by_key(|(vertex, _)| *vertex);
            (*id, sides)
        };
        Self(shown.par_iter().map(of_chunk).collect())
    }

    /// Where the vertices of a chunk are seen. All chunks around it are known.
    pub fn places(
        &self,
        chunk: &MeshChunk,
        shown: &Shown,
        displacement: &Displacement,
    ) -> Vec<Vec3> {
        let positions = chunk.mesh.positions();
        let further = shown.sources.iter().enumerate().skip(positions.len());
        let mut further: Vec<_> = further.map(|(i, vertex)| (*vertex, i)).collect();
        further.sort_unstable();
        let mut further = further.into_iter().peekable();
        let mut seams = chunk.seams().iter().peekable();
        let mut sides = Vec::new();
        let place = |(vertex, position): (usize, &Vec3)| {
            sides.clear();
            sides.push(shown.side(vertex));
            while let Some((_, i)) = further.next_if(|(of, _)| *of as usize == vertex) {
                sides.push(shown.side(i));
            }
            while let Some(seam) = seams.next_if(|seam| seam.vertex as usize == vertex) {
                let there = &self.0[&seam.chunk];
                let first = there.partition_point(|(of, _)| *of < seam.peer);
                let there = there[first..].iter();
                let there = there.take_while(|(of, _)| *of == seam.peer);
                sides.extend(there.map(|(_, side)| *side));
            }
            if sides.len() > 1 {
                settle(&mut sides);
            }
            *position + offset(&sides, &displacement.map, displacement.amount)
        };
        positions.iter().enumerate().map(place).collect()
    }
}

#[cfg(test)]
#[path = "displaced_tests.rs"]
mod tests;
