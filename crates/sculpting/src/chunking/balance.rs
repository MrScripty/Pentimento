//! Keeping chunks at a useful size while the surface grows and shrinks.

use super::{ChunkId, ChunkedMesh, MeshChunk, Seam};
use crate::ChunkConfig;
use crate::trimesh::{NO_DIAGONAL, NONE, TriMesh, VertexFlags};
use std::collections::{BTreeMap, BTreeSet};

/// What a rebalance did. Created chunks may themselves have been replaced again.
#[derive(Debug, Default)]
pub(crate) struct Rebalanced {
    pub splits: usize,
    pub merges: usize,
    pub created: Vec<ChunkId>,
}

/// Rebalance every chunk to the mesh's own sizing configuration. The chunks of a
/// surface with detail levels stay as they are.
pub fn rebalance_chunks(mesh: &mut ChunkedMesh) {
    let all: Vec<_> = mesh.chunks.keys().copied().collect();
    let min_faces = mesh.config.min_faces;
    rebalance_touched(mesh, min_faces, all);
}

/// Split `touched` chunks above the size limit, then merge the ones still below
/// `min_faces` into their smallest admissible neighbor.
///
/// New chunks continue the work of the chunks they replace, so the caller's
/// touched set should include the created ones.
pub(crate) fn rebalance_touched(
    mesh: &mut ChunkedMesh,
    min_faces: usize,
    touched: impl IntoIterator<Item = ChunkId>,
) -> Rebalanced {
    let config = ChunkConfig {
        min_faces,
        ..mesh.config.clone()
    };
    let mut result = Rebalanced::default();
    if mesh.levels.is_some() {
        return result;
    }
    // New chunk IDs follow processing order, which must be reproducible.
    let mut pending: BTreeSet<_> = touched.into_iter().collect();
    let mut kept = BTreeSet::new();
    while let Some(id) = pending.pop_first() {
        let Some(chunk) = mesh.chunks.get(&id) else {
            continue;
        };
        if chunk.face_count() > config.max_faces
            && let Some((left, right)) = split_chunk(mesh, id)
        {
            result.splits += 1;
            result.created.extend([left, right]);
            pending.extend([left, right]);
        } else {
            kept.insert(id);
        }
    }
    while let Some(id) = kept.pop_first() {
        if let Some(neighbor) = merge_partner(mesh, id, &config)
            && let Some(merged) = merge_two_chunks(mesh, id, neighbor)
        {
            result.merges += 1;
            result.created.push(merged);
            kept.insert(merged);
        }
    }
    result
}

/// Smallest neighbor an undersized chunk can merge with.
fn merge_partner(mesh: &ChunkedMesh, id: ChunkId, config: &ChunkConfig) -> Option<ChunkId> {
    let faces = mesh.chunks.get(&id)?.face_count();
    if faces >= config.min_faces {
        return None;
    }
    mesh.neighbor_ids(id)
        .into_iter()
        .filter_map(|neighbor| {
            let count = mesh.chunks.get(&neighbor)?.face_count();
            (faces + count <= config.max_faces).then_some((count, neighbor))
        })
        .min()
        .map(|(_, neighbor)| neighbor)
}

/// Replace a chunk by its two halves along its longest side.
pub fn split_chunk(mesh: &mut ChunkedMesh, id: ChunkId) -> Option<(ChunkId, ChunkId)> {
    let chunk = mesh.chunks.get(&id)?.clone();
    let count = chunk.face_count();
    if count < 2 {
        return None;
    }
    let axis = chunk.bounds.longest_axis();
    // Both triangles of a four-sided face stay together.
    let mut faces: Vec<(f32, u32)> = (0..count as u32)
        .filter(|&face| chunk.mesh.other_half(face).is_none_or(|half| face < half))
        .map(|face| (chunk.mesh.corners(face).iter().map(|p| p[axis]).sum(), face))
        .collect();
    let middle = faces.len() / 2;
    if middle == 0 {
        return None;
    }
    faces.select_nth_unstable_by(middle, |a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    let half = |faces: &[(f32, u32)]| {
        let faces = faces.iter().map(|(_, face)| *face);
        let mut faces: Vec<_> = faces
            .flat_map(|face| [Some(face), chunk.mesh.other_half(face)])
            .flatten()
            .collect();
        faces.sort_unstable();
        chunk.mesh.extract(&faces)
    };
    let halves = [half(&faces[..middle]), half(&faces[middle..])];
    mesh.chunks.remove(&id);
    let mut places = vec![[NONE; 2]; chunk.vertex_count()];
    let mut created = [ChunkId(0); 2];
    for (side, (surface, sources)) in halves.into_iter().enumerate() {
        for (local, &source) in sources.iter().enumerate() {
            places[source as usize][side] = local as u32;
        }
        created[side] = mesh.add_chunk(MeshChunk::new(surface));
    }
    let mut groups = Vec::new();
    for (vertex, place) in places.iter().enumerate() {
        let peers = chunk.peers(vertex as u32);
        let both = place.iter().all(|&local| local != NONE);
        if peers.is_empty() && !both {
            continue;
        }
        let mut copies: Vec<_> = peers.iter().map(|seam| (seam.chunk, seam.peer)).collect();
        let new = created
            .iter()
            .zip(place)
            .filter(|(_, local)| **local != NONE);
        copies.extend(new.map(|(&id, &local)| (id, local)));
        groups.push(copies);
    }
    mesh.relink(&[id], &created, &groups);
    Some((created[0], created[1]))
}

/// Join two chunks into one.
pub fn merge_two_chunks(mesh: &mut ChunkedMesh, a: ChunkId, b: ChunkId) -> Option<ChunkId> {
    if a == b {
        return None;
    }
    let (first, second) = (mesh.chunks.get(&a)?.clone(), mesh.chunks.get(&b)?.clone());
    // Shared vertices keep the place of their copy in the first chunk.
    let mut place = vec![NONE; second.vertex_count()];
    for seam in first.seams.iter().filter(|seam| seam.chunk == b) {
        place[seam.peer as usize] = seam.vertex;
    }
    let mut surface = first.mesh.clone();
    for (vertex, place) in place.iter_mut().enumerate() {
        if *place == NONE {
            *place = surface.push_copy(&second.mesh, vertex as u32);
        }
    }
    surface.append_faces(&second.mesh, &place);
    surface.connect().ok()?;
    for flags in &mut surface.flags {
        flags.set(VertexFlags::SEAM, false);
    }
    mesh.chunks.remove(&a);
    mesh.chunks.remove(&b);
    let merged = mesh.add_chunk(MeshChunk::new(surface));
    let mut groups: BTreeMap<u32, Vec<(ChunkId, u32)>> = BTreeMap::new();
    for (chunk, place) in [(&first, None), (&second, Some(&place))] {
        for seam in chunk
            .seams
            .iter()
            .filter(|seam| seam.chunk != a && seam.chunk != b)
        {
            let vertex = place.map_or(seam.vertex, |place| place[seam.vertex as usize]);
            let copies = groups.entry(vertex).or_default();
            // A vertex that both chunks held names each other copy twice.
            if !copies.contains(&(seam.chunk, seam.peer)) {
                copies.push((seam.chunk, seam.peer));
            }
        }
    }
    let groups: Vec<_> = groups
        .into_iter()
        .map(|(vertex, mut copies)| {
            copies.push((merged, vertex));
            copies
        })
        .collect();
    mesh.relink(&[a, b], &[merged], &groups);
    Some(merged)
}

impl ChunkedMesh {
    /// Replace the links to `removed` chunks by links to `created` ones. Each group
    /// lists all copies of one vertex.
    fn relink(&mut self, removed: &[ChunkId], created: &[ChunkId], groups: &[Vec<(ChunkId, u32)>]) {
        let mut added: BTreeMap<ChunkId, Vec<Seam>> = BTreeMap::new();
        for copies in groups {
            for &(id, vertex) in copies {
                let new = created.contains(&id);
                let links = copies
                    .iter()
                    .filter(|(other, _)| *other != id && (new || created.contains(other)));
                added
                    .entry(id)
                    .or_default()
                    .extend(links.map(|&(chunk, peer)| Seam {
                        vertex,
                        chunk,
                        peer,
                    }));
            }
        }
        for (id, links) in added {
            let chunk = self.chunks.get_mut(&id).expect("linked chunk");
            chunk.seams.retain(|seam| !removed.contains(&seam.chunk));
            if created.contains(&id) {
                for link in &links {
                    chunk.mesh.flags[link.vertex as usize].set(VertexFlags::SEAM, true);
                }
            }
            chunk.seams.extend(links);
            chunk.seams.sort_unstable();
        }
    }
}

impl TriMesh {
    /// The surface of some faces, with the source of each of its vertices.
    fn extract(&self, faces: &[u32]) -> (Self, Vec<u32>) {
        let mut place = vec![NONE; self.vertex_count()];
        let mut sources = Vec::with_capacity(faces.len() / 2 + 64);
        let mut result = Self::default();
        for &face in faces {
            result
                .triangles
                .push(self.triangles[face as usize].map(|vertex| {
                    let place = &mut place[vertex as usize];
                    if *place == NONE {
                        *place = sources.len() as u32;
                        sources.push(vertex);
                    }
                    *place
                }));
            result.uvs.extend(self.uvs.get(face as usize));
            result.diagonals.extend(self.diagonals.get(face as usize));
        }
        for &source in &sources {
            result.push_copy(self, source);
        }
        for flags in &mut result.flags {
            flags.set(VertexFlags::SEAM, false);
        }
        result.drop_empty_mask();
        result
            .connect()
            .expect("part of a manifold surface is manifold");
        (result, sources)
    }

    /// Append a vertex of another surface without its triangles.
    fn push_copy(&mut self, from: &Self, vertex: u32) -> u32 {
        let index = self.positions.len();
        self.positions.push(from.positions[vertex as usize]);
        self.normals.push(from.normals[vertex as usize]);
        self.flags.push(from.flags[vertex as usize]);
        self.outgoing.push(NONE);
        for (own, other) in [(&mut self.mask, &from.mask), (&mut self.layer, &from.layer)] {
            match (own.is_empty(), other.get(vertex as usize)) {
                (true, None) => {}
                (_, value) => {
                    own.resize(index, 0.0);
                    own.push(value.copied().unwrap_or(0.0));
                }
            }
        }
        index as u32
    }

    /// Append the triangles of another surface, whose vertex `v` is `place[v]`
    /// here. The adjacency must be rebuilt afterwards.
    fn append_faces(&mut self, from: &Self, place: &[u32]) {
        let faces = from.triangles.iter();
        self.triangles
            .extend(faces.map(|corners| corners.map(|v| place[v as usize])));
        self.uvs.extend_from_slice(&from.uvs);
        if !self.diagonals.is_empty() || !from.diagonals.is_empty() {
            let count = self.triangles.len();
            self.diagonals
                .resize(count - from.triangles.len(), NO_DIAGONAL);
            self.diagonals.extend_from_slice(&from.diagonals);
            self.diagonals.resize(count, NO_DIAGONAL);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chunking::build::tests::{grid, soup};
    use crate::validate_sculpt_surface;

    #[test]
    fn splitting_and_merging_keep_the_surface_and_its_links() {
        let source = grid(40);
        let config = |max_faces| ChunkConfig {
            min_faces: max_faces / 4,
            target_faces: max_faces / 2,
            max_faces,
        };
        let mut mesh = source.clone().into_chunks(config(400)).unwrap();
        for max_faces in [60, 3000, 150] {
            mesh.config = config(max_faces);
            rebalance_chunks(&mut mesh);
            validate_sculpt_surface(&mesh).unwrap();
            assert!(mesh.chunks.values().all(|c| c.face_count() <= max_faces));
            assert_eq!(mesh.total_vertex_count(), source.positions.len());
            assert_eq!(soup(&mesh.surface()), soup(&source));
        }
        mesh.config = config(10_000);
        rebalance_chunks(&mut mesh);
        assert_eq!(mesh.chunk_count(), 1);
        assert!(mesh.chunks.values().all(|chunk| chunk.seams().is_empty()));
    }
}
