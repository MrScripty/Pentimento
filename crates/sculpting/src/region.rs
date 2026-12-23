//! The working set of one dab: every global vertex under the brush exactly once,
//! with all of its chunk copies.
//!
//! All mesh access of a dab goes through a region, so its cost follows the chunks
//! under the brush. Tools compute targets from samples alone. Writing a target
//! updates every seam copy, and normals sum faces over all chunks around a
//! vertex, so results do not depend on how the mesh is partitioned.

use crate::brush::FalloffCurve;
use crate::chunking::{ChunkId, ChunkedMesh, SharedChunk};
use glam::{DVec3, Vec3};
use painting::half_edge::{FaceId, VertexId, corner_weighted};
use std::collections::{HashMap, HashSet};
use std::ops::Range;

/// What a tool may know about one vertex under the brush.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Sample {
    pub position: Vec3,
    pub normal: Vec3,
    /// Brush falloff at the vertex, 0 to 1.
    pub weight: f32,
}

/// One chunk copy of a vertex: (slot, local vertex index).
type VertexCopy = (u32, u32);

#[derive(Debug, Clone)]
struct Slot {
    id: ChunkId,
    /// Corner vertices of every face, indexed by face.
    triangles: Vec<[u32; 3]>,
    vertex_count: usize,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Region {
    slots: Vec<Slot>,
    slot_of: HashMap<ChunkId, u32>,
    pub samples: Vec<Sample>,
    ranges: Vec<Range<u32>>,
    copies: Vec<VertexCopy>,
    /// Copies moved since the last normal refresh.
    moved: Vec<VertexCopy>,
}

/// One-ring neighbors of the region's vertices as (sample, neighbor copy).
pub(crate) struct Neighbors(Vec<(u32, VertexCopy)>);

impl Region {
    /// Collect the vertices within `radius` of `center`.
    pub fn gather(
        mesh: &ChunkedMesh,
        center: Vec3,
        radius: f32,
        falloff: FalloffCurve,
        hardness: f32,
    ) -> Self {
        let mut region = Self::default();
        for id in mesh.chunks_intersecting_sphere(center, radius) {
            region.slot(mesh, id);
        }
        let radius_squared = radius * radius;
        for slot in 0..region.slots.len() {
            let id = region.slots[slot].id;
            let chunk = &mesh.chunks[&id];
            for vertex in chunk.mesh.vertices() {
                let distance_squared = vertex.position.distance_squared(center);
                if distance_squared > radius_squared {
                    continue;
                }
                let peers = chunk
                    .boundary_vertices
                    .get(&vertex.id)
                    .map_or(&[][..], Vec::as_slice);
                // Copies are identical, so the lowest chunk stands for them all.
                if peers.iter().any(|peer| peer.chunk_id.0 < id.0) {
                    continue;
                }
                let start = region.copies.len() as u32;
                region.copies.push((slot as u32, vertex.id.0));
                for peer in peers {
                    // Bounds contain every vertex, so this chunk already has a slot.
                    if let Some(&peer_slot) = region.slot_of.get(&peer.chunk_id) {
                        region.copies.push((peer_slot, peer.vertex_id.0));
                    }
                }
                region.ranges.push(start..region.copies.len() as u32);
                region.samples.push(Sample {
                    position: vertex.position,
                    normal: vertex.normal,
                    weight: falloff
                        .evaluate_with_hardness(distance_squared.sqrt() / radius, hardness),
                });
            }
        }
        region
    }

    /// A region that only refreshes normals around already edited vertices.
    pub fn around(mesh: &ChunkedMesh, edited: &[(ChunkId, VertexId)]) -> Self {
        let mut region = Self::default();
        for &(id, vertex) in edited {
            let slot = region.slot(mesh, id);
            region.moved.push((slot, vertex.0));
        }
        region
    }

    fn slot(&mut self, mesh: &ChunkedMesh, id: ChunkId) -> u32 {
        if let Some(&slot) = self.slot_of.get(&id) {
            return slot;
        }
        let chunk = &mesh.chunks[&id].mesh;
        let edges = chunk.half_edges();
        let origin = |id: painting::half_edge::HalfEdgeId| edges[id.0 as usize].origin.0;
        self.slots.push(Slot {
            id,
            triangles: chunk
                .faces()
                .iter()
                .map(|face| {
                    let edge = &edges[face.half_edge.0 as usize];
                    [edge.origin.0, origin(edge.next), origin(edge.prev)]
                })
                .collect(),
            vertex_count: chunk.vertex_count(),
        });
        let slot = self.slots.len() as u32 - 1;
        self.slot_of.insert(id, slot);
        slot
    }

    /// Mutable access to every slot's chunk. Chunks detach from shared snapshots
    /// only when actually written.
    fn chunks_mut<'a>(&self, mesh: &'a mut ChunkedMesh) -> Vec<Option<&'a mut SharedChunk>> {
        let mut chunks: Vec<_> = self.slots.iter().map(|_| None).collect();
        for (id, chunk) in &mut mesh.chunks {
            if let Some(&slot) = self.slot_of.get(id) {
                chunks[slot as usize] = Some(chunk);
            }
        }
        chunks
    }

    /// Move sample `i` to `targets[i]` in every copy and return how many global
    /// vertices changed. A non-finite target leaves that vertex where it is.
    pub fn write(&mut self, mesh: &mut ChunkedMesh, targets: &[Vec3]) -> usize {
        debug_assert_eq!(targets.len(), self.samples.len());
        let mut chunks = self.chunks_mut(mesh);
        let mut changed = 0;
        for (i, &target) in targets.iter().enumerate() {
            if target == self.samples[i].position || !target.is_finite() {
                continue;
            }
            self.samples[i].position = target;
            changed += 1;
            for &(slot, local) in
                &self.copies[self.ranges[i].start as usize..self.ranges[i].end as usize]
            {
                let Some(chunk) = chunks[slot as usize].as_deref_mut() else {
                    continue;
                };
                chunk.mesh.set_vertex_position(VertexId(local), target);
                self.moved.push((slot, local));
            }
        }
        changed
    }

    /// Recompute the normals of every face and vertex affected by the moves since
    /// the last refresh, grow chunk bounds around them and mark them for upload.
    /// Returns the chunks that changed.
    pub fn refresh_normals(&mut self, mesh: &mut ChunkedMesh) -> Vec<ChunkId> {
        if self.moved.is_empty() {
            return Vec::new();
        }
        self.moved.sort_unstable();
        self.moved.dedup();
        let moved = std::mem::take(&mut self.moved);

        // Faces touching a moved vertex change, and with them the normals of all
        // their corners, including corners that did not move.
        let mut rings: Vec<Vec<bool>> = vec![Vec::new(); self.slots.len()];
        {
            let mut chunks = self.chunks_mut(mesh);
            for run in moved.chunk_by(|a, b| a.0 == b.0) {
                let slot = run[0].0 as usize;
                let Some(chunk) = chunks[slot].as_deref_mut() else {
                    continue;
                };
                let mut is_moved = vec![false; self.slots[slot].vertex_count];
                let mut bounds = chunk.bounds;
                for &(_, local) in run {
                    is_moved[local as usize] = true;
                    if let Some(vertex) = chunk.mesh.vertex(VertexId(local)) {
                        bounds.include_point(vertex.position);
                    }
                }
                let mut ring = is_moved.clone();
                let mut faces = Vec::new();
                let vertices = chunk.mesh.vertices();
                for (face, corners) in self.slots[slot].triangles.iter().enumerate() {
                    if corners.iter().any(|&v| is_moved[v as usize]) {
                        let [a, b, c] = corners.map(|v| vertices[v as usize].position);
                        faces.push((face as u32, (b - a).cross(c - a).try_normalize()));
                        for &v in corners {
                            ring[v as usize] = true;
                        }
                    }
                }
                rings[slot] = ring;
                let chunk = &mut **chunk;
                chunk.bounds = bounds;
                for (face, normal) in faces {
                    // A face flattened to a line keeps its last direction.
                    if let (Some(face), Some(normal)) = (chunk.mesh.face_mut(FaceId(face)), normal)
                    {
                        face.normal = normal;
                    }
                }
            }
        }

        // The ring can cross into chunks that hold no moved vertex.
        for slot in 0..self.slots.len() {
            let mut copies = Vec::new();
            if let Some(chunk) = mesh.chunks.get(&self.slots[slot].id)
                && !rings[slot].is_empty()
            {
                for (local, peers) in &chunk.boundary_vertices {
                    if rings[slot][local.0 as usize] {
                        copies.extend(peers.iter().map(|peer| (peer.chunk_id, peer.vertex_id.0)));
                    }
                }
            }
            for (id, local) in copies {
                if !mesh.chunks.contains_key(&id) {
                    continue;
                }
                let peer = self.slot(mesh, id) as usize;
                rings.resize(self.slots.len(), Vec::new());
                if rings[peer].is_empty() {
                    rings[peer] = vec![false; self.slots[peer].vertex_count];
                }
                rings[peer][local as usize] = true;
            }
        }

        // f64 sums of f32 terms do not depend on the order of the faces.
        let mut sums: Vec<Vec<DVec3>> = Vec::with_capacity(self.slots.len());
        for (slot, ring) in self.slots.iter().zip(&rings) {
            let mut sum = Vec::new();
            if let Some(chunk) = mesh.chunks.get(&slot.id)
                && !ring.is_empty()
            {
                sum = vec![DVec3::ZERO; slot.vertex_count];
                let vertices = chunk.mesh.vertices();
                for (corners, face) in slot.triangles.iter().zip(chunk.mesh.faces()) {
                    if !corners.iter().any(|&v| ring[v as usize]) {
                        continue;
                    }
                    let at = corners.map(|v| vertices[v as usize].position);
                    for (i, &v) in corners.iter().enumerate() {
                        if ring[v as usize] {
                            let (next, previous) = (at[(i + 1) % 3], at[(i + 2) % 3]);
                            sum[v as usize] +=
                                corner_weighted(face.normal, at[i], next, previous).as_dvec3();
                        }
                    }
                }
            }
            sums.push(sum);
        }
        let mut updates: Vec<(u32, u32, Vec3)> = Vec::new();
        for (slot, ring) in rings.iter().enumerate() {
            let Some(chunk) = mesh.chunks.get(&self.slots[slot].id) else {
                continue;
            };
            for (local, _) in ring.iter().enumerate().filter(|(_, marked)| **marked) {
                let mut sum = sums[slot][local];
                if let Some(peers) = chunk.boundary_vertices.get(&VertexId(local as u32)) {
                    for peer in peers {
                        if let Some(&peer_slot) = self.slot_of.get(&peer.chunk_id) {
                            sum += sums[peer_slot as usize][peer.vertex_id.0 as usize];
                        }
                    }
                }
                if let Some(normal) = sum.try_normalize() {
                    updates.push((slot as u32, local as u32, normal.as_vec3()));
                }
            }
        }
        let mut chunks = self.chunks_mut(mesh);
        let mut affected = Vec::new();
        let mut moved = moved.into_iter().peekable();
        let mut updates = updates.into_iter().peekable();
        for (slot, chunk) in chunks.iter_mut().enumerate() {
            let mut changed: Vec<VertexId> = Vec::new();
            while let Some((_, local)) = moved.next_if(|m| m.0 as usize == slot) {
                changed.push(VertexId(local));
            }
            while let Some((_, local, normal)) = updates.next_if(|u| u.0 as usize == slot) {
                let Some(chunk) = chunk.as_deref_mut() else {
                    continue;
                };
                let id = VertexId(local);
                // The shading at a hard vertex can change while the average stays.
                if chunk
                    .mesh
                    .vertex(id)
                    .is_some_and(|v| v.hard || v.normal != normal)
                    && let Some(vertex) = chunk.mesh.vertex_mut(id)
                {
                    vertex.normal = normal;
                    changed.push(id);
                }
            }
            if let Some(chunk) = chunk
                && !changed.is_empty()
            {
                chunk.mark_vertices_dirty(changed);
                affected.push(self.slots[slot].id);
            }
        }
        affected
    }

    /// Find the one-ring of every sample. Interior vertices have every neighbor.
    /// Vertices on an open border have only their two border neighbors, so
    /// smoothing slides along the border instead of shrinking the sheet.
    pub fn neighbors(&self, mesh: &ChunkedMesh) -> Neighbors {
        const NONE: u32 = u32::MAX;
        let mut sample_of: Vec<Vec<u32>> = self
            .slots
            .iter()
            .map(|slot| vec![NONE; slot.vertex_count])
            .collect();
        for (sample, range) in self.ranges.iter().enumerate() {
            for &(slot, local) in &self.copies[range.start as usize..range.end as usize] {
                sample_of[slot as usize][local as usize] = sample as u32;
            }
        }
        let mut links = Vec::with_capacity(self.samples.len() * 6);
        // Directed edges without a twin in their own chunk, by global identity.
        let mut open: HashMap<(VertexId, VertexId), [VertexCopy; 2]> = HashMap::new();
        for (index, slot) in self.slots.iter().enumerate() {
            let chunk = &mesh.chunks[&slot.id];
            let samples = &sample_of[index];
            for corners in &slot.triangles {
                for i in 0..3 {
                    // In a closed fan each neighbor follows the vertex in exactly
                    // one face, so this visits every neighbor once.
                    let sample = samples[corners[i] as usize];
                    if sample != NONE {
                        links.push((sample, (index as u32, corners[(i + 1) % 3])));
                    }
                }
            }
            let edges = chunk.mesh.half_edges();
            for edge in edges.iter().filter(|edge| edge.twin.is_none()) {
                let (from, to) = (edge.origin, edges[edge.next.0 as usize].origin);
                if samples[from.0 as usize] == NONE && samples[to.0 as usize] == NONE {
                    continue;
                }
                open.insert(
                    (chunk.local_to_original[&from], chunk.local_to_original[&to]),
                    [(index as u32, from.0), (index as u32, to.0)],
                );
            }
        }
        // An edge met from both sides is a chunk seam, not an open border.
        let border: Vec<_> = open
            .iter()
            .filter(|((from, to), _)| !open.contains_key(&(*to, *from)))
            .flat_map(|(_, &[from, to])| [(from, to), (to, from)])
            .filter_map(|((slot, local), neighbor)| {
                let sample = sample_of[slot as usize][local as usize];
                (sample != NONE).then_some((sample, neighbor))
            })
            .collect();
        if !border.is_empty() {
            let on_border: HashSet<u32> = border.iter().map(|(sample, _)| *sample).collect();
            links.retain(|(sample, _)| !on_border.contains(sample));
            links.extend(border);
        }
        Neighbors(links)
    }

    /// Mean position of each sample's neighbors in the current mesh.
    pub fn neighbor_means(&self, mesh: &ChunkedMesh, neighbors: &Neighbors) -> Vec<Vec3> {
        let chunks: Vec<_> = self
            .slots
            .iter()
            .map(|slot| mesh.chunks[&slot.id].mesh.vertices())
            .collect();
        let mut sums = vec![(DVec3::ZERO, 0u32); self.samples.len()];
        for &(sample, (slot, local)) in &neighbors.0 {
            let sum = &mut sums[sample as usize];
            sum.0 += chunks[slot as usize][local as usize].position.as_dvec3();
            sum.1 += 1;
        }
        sums.iter()
            .zip(&self.samples)
            .map(|((sum, count), sample)| match count {
                0 => sample.position,
                _ => (*sum / f64::from(*count)).as_vec3(),
            })
            .collect()
    }

    /// Replace each sample's normal by the average over about `passes` rings of its
    /// neighborhood, so that it describes the shape rather than single triangles.
    /// Following edges keeps the two sides of a thin part apart.
    pub fn average_normals(&mut self, mesh: &ChunkedMesh, neighbors: &Neighbors, passes: usize) {
        const OUTSIDE: u32 = u32::MAX;
        let mut sample_of: Vec<Vec<u32>> = self
            .slots
            .iter()
            .map(|slot| vec![OUTSIDE; slot.vertex_count])
            .collect();
        for (sample, range) in self.ranges.iter().enumerate() {
            for &(slot, local) in &self.copies[range.start as usize..range.end as usize] {
                sample_of[slot as usize][local as usize] = sample as u32;
            }
        }
        let (mut inside, mut fixed) = (Vec::new(), vec![Vec3::ZERO; self.samples.len()]);
        for &(sample, (slot, local)) in &neighbors.0 {
            match sample_of[slot as usize][local as usize] {
                OUTSIDE => {
                    let chunk = &mesh.chunks[&self.slots[slot as usize].id];
                    fixed[sample as usize] += chunk.mesh.vertices()[local as usize].normal;
                }
                neighbor => inside.push((sample, neighbor)),
            }
        }
        for _ in 0..passes {
            let mut sums = fixed.clone();
            for &(sample, neighbor) in &inside {
                sums[sample as usize] += self.samples[neighbor as usize].normal;
            }
            for (sum, sample) in sums.iter().zip(&mut self.samples) {
                sample.normal = (*sum + sample.normal)
                    .try_normalize()
                    .unwrap_or(sample.normal);
            }
        }
    }

    /// Bounding sphere of the region's current positions.
    pub fn bounding_sphere(&self) -> Option<(Vec3, f32)> {
        let mut bounds = crate::chunking::Aabb::empty();
        for sample in &self.samples {
            bounds.include_point(sample.position);
        }
        (!self.samples.is_empty()).then(|| (bounds.center(), bounds.size().length() * 0.5))
    }

    pub fn is_empty(&self) -> bool {
        self.samples.is_empty()
    }
}
