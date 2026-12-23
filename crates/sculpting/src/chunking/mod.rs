//! Mesh chunking system for localized GPU updates during sculpting.
//!
//! When tessellation changes mesh topology, rebuilding the entire vertex buffer
//! is expensive for large meshes. Chunking solves this by:
//!
//! 1. **Spatial partitioning**: Divide mesh into regions, each with its own buffer
//! 2. **Local updates**: Only rebuild the chunk being sculpted
//! 3. **Invisible to user**: All chunks behave as a single object
//! 4. **Merge on exit**: Chunks reunify when leaving sculpt mode
//!
//! # Architecture
//!
//! - [`MeshChunk`] - A spatial region of the mesh with its own half-edge data
//! - [`SharedChunk`] - Copy-on-write owner of one chunk plus its render flags
//! - [`ChunkedMesh`] - Manages all chunks and coordinates updates
//! - [`BoundaryVertex`] - Tracks vertices shared between adjacent chunks

mod boundary;
#[cfg(feature = "bevy")]
mod project;
mod raycast;
#[cfg(feature = "bevy")]
pub use project::ChunkedDocument;
pub mod merge;
pub mod partition;

pub use boundary::{BoundaryVertex, get_original_vertex_id, is_boundary_vertex};
pub use merge::{MergeResult, merge_chunks, merge_two_chunks, rebalance_chunks};
pub use partition::{PartitionConfig, partition_mesh, split_chunk};
pub use raycast::SurfaceHit;

use crate::ChunkConfig;
use glam::Vec3;
use painting::half_edge::{HalfEdgeMesh, VertexId};
use std::collections::HashMap;
use std::ops::{Deref, DerefMut};
use std::sync::Arc;

#[cfg(feature = "bevy")]
use bevy::prelude::*;

/// Unique identifier for a chunk within a ChunkedMesh.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ChunkId(pub u32);

/// Axis-aligned bounding box for spatial queries.
#[derive(Debug, Clone, Copy)]
pub struct Aabb {
    pub min: Vec3,
    pub max: Vec3,
}

impl Aabb {
    /// Create a new AABB from min/max corners.
    pub fn new(min: Vec3, max: Vec3) -> Self {
        Self { min, max }
    }

    /// Create an AABB that contains nothing (for accumulation).
    pub fn empty() -> Self {
        Self {
            min: Vec3::splat(f32::MAX),
            max: Vec3::splat(f32::MIN),
        }
    }

    /// Expand this AABB to include a point.
    pub fn include_point(&mut self, point: Vec3) {
        self.min = self.min.min(point);
        self.max = self.max.max(point);
    }

    /// Check if this AABB intersects a sphere.
    pub fn intersects_sphere(&self, center: Vec3, radius: f32) -> bool {
        // Find closest point on AABB to sphere center
        let closest = center.clamp(self.min, self.max);
        closest.distance_squared(center) <= radius * radius
    }

    /// Check if this AABB contains a point.
    pub fn contains_point(&self, point: Vec3) -> bool {
        point.x >= self.min.x
            && point.x <= self.max.x
            && point.y >= self.min.y
            && point.y <= self.max.y
            && point.z >= self.min.z
            && point.z <= self.max.z
    }

    /// Get the center of this AABB.
    pub fn center(&self) -> Vec3 {
        (self.min + self.max) * 0.5
    }

    /// Get the size (extent) of this AABB.
    pub fn size(&self) -> Vec3 {
        self.max - self.min
    }

    /// Get the longest axis (0=x, 1=y, 2=z).
    pub fn longest_axis(&self) -> usize {
        let size = self.size();
        if size.x >= size.y && size.x >= size.z {
            0
        } else if size.y >= size.z {
            1
        } else {
            2
        }
    }
}

/// A spatial chunk of mesh data.
///
/// Each chunk contains a subset of the mesh's vertices and faces,
/// with its own half-edge topology for independent editing.
#[derive(Debug, Clone)]
pub struct MeshChunk {
    /// Unique identifier for this chunk.
    pub id: ChunkId,
    /// Bounding box of this chunk's geometry.
    pub bounds: Aabb,
    /// Half-edge mesh for this chunk's vertices/faces.
    pub mesh: HalfEdgeMesh,
    /// Map from this chunk's local vertex IDs to the original mesh vertex IDs.
    pub local_to_original: HashMap<VertexId, VertexId>,
    /// Map from original mesh vertex IDs to this chunk's local vertex IDs.
    pub original_to_local: HashMap<VertexId, VertexId>,
    /// Vertices shared with adjacent chunks.
    /// Maps local vertex ID to list of (chunk_id, their_local_vertex_id).
    pub boundary_vertices: HashMap<VertexId, Vec<BoundaryVertex>>,
}

impl MeshChunk {
    /// Get the number of faces in this chunk.
    pub fn face_count(&self) -> usize {
        self.mesh.face_count()
    }

    /// Get the number of vertices in this chunk.
    pub fn vertex_count(&self) -> usize {
        self.mesh.vertex_count()
    }

    /// Update the bounding box from current vertex positions.
    pub fn recalculate_bounds(&mut self) {
        let mut bounds = Aabb::empty();
        for vertex in self.mesh.vertices() {
            bounds.include_point(vertex.position);
        }
        self.bounds = bounds;
    }
}

/// Conservative allocation size of a hash table: at most capacity * 4/3 buckets
/// of one entry and one control byte.
fn table_bytes<K, V>(map: &HashMap<K, V>) -> usize {
    map.capacity()
        .saturating_mul(2 * (std::mem::size_of::<(K, V)>() + 1))
        .saturating_add(64)
}

impl MeshChunk {
    /// Charge every allocation owned by this chunk.
    fn retained_bytes(&self) -> usize {
        self.boundary_vertices
            .values()
            .map(|peers| {
                peers
                    .capacity()
                    .saturating_mul(std::mem::size_of::<BoundaryVertex>())
            })
            .fold(
                std::mem::size_of::<Self>()
                    .saturating_add(self.mesh.retained_bytes())
                    .saturating_add(table_bytes(&self.local_to_original))
                    .saturating_add(table_bytes(&self.original_to_local))
                    .saturating_add(table_bytes(&self.boundary_vertices)),
                usize::saturating_add,
            )
    }
}

/// Copy-on-write owner of one chunk.
///
/// Cloning shares the geometry, so checkpoints and history snapshots cost one
/// reference per chunk. The first mutable access after a clone detaches a private
/// copy of that chunk only. Render flags belong to each owner rather than to the
/// shared geometry: clearing them after an upload must not detach a chunk.
#[derive(Debug, Clone)]
pub struct SharedChunk {
    data: Arc<MeshChunk>,
    /// Whether vertex positions or normals have changed (need GPU buffer update).
    pub dirty: bool,
    /// Whether topology has changed (need full buffer rebuild).
    pub topology_changed: bool,
    /// Vertices to upload; `None` while dirty means every vertex.
    changed_vertices: Option<Vec<VertexId>>,
}

impl From<MeshChunk> for SharedChunk {
    fn from(chunk: MeshChunk) -> Self {
        Self {
            data: Arc::new(chunk),
            dirty: false,
            topology_changed: false,
            changed_vertices: None,
        }
    }
}

impl Deref for SharedChunk {
    type Target = MeshChunk;
    fn deref(&self) -> &MeshChunk {
        &self.data
    }
}

impl DerefMut for SharedChunk {
    fn deref_mut(&mut self) -> &mut MeshChunk {
        Arc::make_mut(&mut self.data)
    }
}

impl SharedChunk {
    /// Whether both owners still share one allocation, which proves equality.
    pub fn shares_data_with(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.data, &other.data)
    }

    /// Mark every vertex of this chunk as needing a GPU update.
    pub fn mark_dirty(&mut self) {
        self.dirty = true;
        self.changed_vertices = None;
    }

    /// Mark individual vertices as needing a GPU update.
    pub fn mark_vertices_dirty(&mut self, vertices: impl IntoIterator<Item = VertexId>) {
        if !self.dirty {
            self.dirty = true;
            self.changed_vertices = Some(Vec::new());
        }
        if let Some(changed) = &mut self.changed_vertices {
            changed.extend(vertices);
            // Several dabs can revisit the same vertices before one upload.
            if changed.len() > self.data.mesh.vertex_count() {
                self.changed_vertices = None;
            }
        }
    }

    /// Mark this chunk as having topology changes.
    pub fn mark_topology_changed(&mut self) {
        self.topology_changed = true;
        self.mark_dirty();
    }

    /// Vertices needing an upload; `None` means the whole chunk.
    pub fn changed_vertices(&self) -> Option<&[VertexId]> {
        self.changed_vertices.as_deref()
    }

    /// Clear dirty flags after GPU sync.
    pub fn clear_dirty(&mut self) {
        self.dirty = false;
        self.topology_changed = false;
        self.changed_vertices = None;
    }
}

/// Manages all chunks for a sculpted mesh.
///
/// Coordinates chunk creation, updates, and merging.
#[derive(Debug, Clone)]
pub struct ChunkedMesh {
    /// All chunks indexed by ID.
    pub chunks: HashMap<ChunkId, SharedChunk>,
    /// Next available chunk ID.
    next_chunk_id: u32,
    /// Next available "original" vertex ID for tessellation-created vertices.
    /// This ensures globally unique IDs when registering new vertices from edge splits.
    /// Initialized to max_original_vertex_id + 1 during partitioning.
    pub next_original_vertex_id: u32,
    /// Overall bounding box of the entire mesh.
    pub bounds: Aabb,
    /// Configuration for chunk sizing.
    pub config: ChunkConfig,
}

impl ChunkedMesh {
    /// Compare all authoritative geometry, identities and allocation counters.
    /// Bounds and GPU dirty flags are disposable derived state. Chunks still
    /// sharing storage are equal without inspecting their contents.
    pub fn same_authoritative_state(&self, other: &Self) -> bool {
        self.next_chunk_id == other.next_chunk_id
            && self.next_original_vertex_id == other.next_original_vertex_id
            && self.config == other.config
            && self.chunks.len() == other.chunks.len()
            && self.chunks.iter().all(|(id, chunk)| {
                other.chunks.get(id).is_some_and(|rhs| {
                    chunk.shares_data_with(rhs)
                        || chunk.id == rhs.id
                            && chunk.mesh == rhs.mesh
                            && chunk.local_to_original == rhs.local_to_original
                            && chunk.original_to_local == rhs.original_to_local
                            && chunk.boundary_vertices == rhs.boundary_vertices
                })
            })
    }

    /// Bytes of chunk storage this mesh owns that `other` does not share.
    /// Counted from allocation capacities, including hash table buckets.
    pub fn unshared_bytes(&self, other: &Self) -> usize {
        self.chunks
            .iter()
            .filter(|(id, chunk)| {
                !other
                    .chunks
                    .get(id)
                    .is_some_and(|rhs| chunk.shares_data_with(rhs))
            })
            .map(|(_, chunk)| chunk.retained_bytes())
            .fold(self.shell_bytes(), usize::saturating_add)
    }

    /// Every allocation reachable from this mesh, shared or not.
    pub fn retained_bytes(&self) -> usize {
        self.chunks
            .values()
            .map(|chunk| chunk.retained_bytes())
            .fold(self.shell_bytes(), usize::saturating_add)
    }

    fn shell_bytes(&self) -> usize {
        std::mem::size_of::<Self>().saturating_add(table_bytes(&self.chunks))
    }

    /// Create a new empty chunked mesh with default configuration.
    pub fn new() -> Self {
        Self::with_config(ChunkConfig::default())
    }

    /// Create a new empty chunked mesh with custom configuration.
    pub fn with_config(config: ChunkConfig) -> Self {
        Self {
            chunks: HashMap::new(),
            next_chunk_id: 0,
            next_original_vertex_id: 0, // Will be set during partitioning
            bounds: Aabb::empty(),
            config,
        }
    }

    /// Get the total number of chunks.
    pub fn chunk_count(&self) -> usize {
        self.chunks.len()
    }

    /// Get the total number of vertices across all chunks.
    pub fn total_vertex_count(&self) -> usize {
        self.chunks.values().map(|c| c.vertex_count()).sum()
    }

    /// Get the total number of faces across all chunks.
    pub fn total_face_count(&self) -> usize {
        self.chunks.values().map(|c| c.face_count()).sum()
    }

    /// Get a chunk by ID.
    pub fn get_chunk(&self, id: ChunkId) -> Option<&SharedChunk> {
        self.chunks.get(&id)
    }

    /// Get a mutable chunk by ID.
    pub fn get_chunk_mut(&mut self, id: ChunkId) -> Option<&mut SharedChunk> {
        self.chunks.get_mut(&id)
    }

    pub(crate) fn next_chunk_id(&self) -> u32 {
        self.next_chunk_id
    }

    /// Allocate a new chunk ID.
    fn allocate_chunk_id(&mut self) -> ChunkId {
        let id = ChunkId(self.next_chunk_id);
        self.next_chunk_id += 1;
        id
    }

    /// Allocate a globally unique "original" vertex ID for tessellation-created vertices.
    ///
    /// This ensures that vertices created by edge splits in different chunks
    /// don't collide when chunks are later merged.
    pub fn allocate_original_vertex_id(&mut self) -> VertexId {
        let id = VertexId(self.next_original_vertex_id);
        self.next_original_vertex_id += 1;
        id
    }

    /// Add a chunk to the mesh.
    pub fn add_chunk(&mut self, chunk: impl Into<SharedChunk>) -> ChunkId {
        let id = self.allocate_chunk_id();
        let mut chunk = chunk.into();
        chunk.id = id;
        self.bounds.include_point(chunk.bounds.min);
        self.bounds.include_point(chunk.bounds.max);
        self.chunks.insert(id, chunk);
        id
    }

    /// Remove a chunk from the mesh.
    pub fn remove_chunk(&mut self, id: ChunkId) -> Option<SharedChunk> {
        self.chunks.remove(&id)
    }

    /// Find all chunks whose bounds intersect a sphere, in ID order.
    ///
    /// Chunks bound their own size, so even large meshes have at most a few
    /// thousand boxes; testing them directly needs no index to keep in sync.
    pub fn chunks_intersecting_sphere(&self, center: Vec3, radius: f32) -> Vec<ChunkId> {
        let mut result: Vec<_> = self
            .chunks
            .iter()
            .filter(|(_, chunk)| chunk.bounds.intersects_sphere(center, radius))
            .map(|(&id, _)| id)
            .collect();
        result.sort_unstable_by_key(|id| id.0);
        result
    }

    /// Get all chunks that are marked dirty.
    pub fn dirty_chunks(&self) -> Vec<ChunkId> {
        self.chunks
            .iter()
            .filter(|(_, c)| c.dirty)
            .map(|(&id, _)| id)
            .collect()
    }

    /// Get all chunks that have topology changes.
    pub fn topology_changed_chunks(&self) -> Vec<ChunkId> {
        self.chunks
            .iter()
            .filter(|(_, c)| c.topology_changed)
            .map(|(&id, _)| id)
            .collect()
    }

    /// Recompute the overall bounds from the chunk bounds.
    pub fn recalculate_bounds(&mut self) {
        self.bounds = Aabb::empty();
        for chunk in self.chunks.values() {
            self.bounds.include_point(chunk.bounds.min);
            self.bounds.include_point(chunk.bounds.max);
        }
    }

    /// Refresh both sides of every boundary reference after local compaction.
    /// Global IDs survive topology edits; cached neighbor-local IDs do not.
    pub fn rebuild_boundary_relationships(&mut self) {
        boundary::build_boundary_relationships(self);
    }

    /// Follow a chunk whose vertices moved to new local IDs during compaction.
    /// `moves` are `(old, new)` pairs in the order the storage moved.
    pub(crate) fn follow_vertex_moves(
        &mut self,
        chunk_id: ChunkId,
        removed: &[VertexId],
        moves: &[(VertexId, VertexId)],
    ) {
        let Some(chunk) = self.chunks.get_mut(&chunk_id) else {
            return;
        };
        for vertex in removed {
            if let Some(original) = chunk.local_to_original.remove(vertex) {
                chunk.original_to_local.remove(&original);
            }
        }
        let mut moved_seams = Vec::new();
        for (old, new) in moves {
            if let Some(original) = chunk.local_to_original.remove(old) {
                chunk.local_to_original.insert(*new, original);
                chunk.original_to_local.insert(original, *new);
            }
            if let Some(peers) = chunk.boundary_vertices.remove(old) {
                moved_seams.extend(
                    peers
                        .iter()
                        .map(|peer| (peer.chunk_id, peer.vertex_id, *new)),
                );
                chunk.boundary_vertices.insert(*new, peers);
            }
        }
        for (peer_chunk, peer_vertex, new) in moved_seams {
            if let Some(peer) = self.chunks.get_mut(&peer_chunk)
                && let Some(refs) = peer.boundary_vertices.get_mut(&peer_vertex)
            {
                for reference in refs.iter_mut().filter(|r| r.chunk_id == chunk_id) {
                    reference.vertex_id = new;
                }
            }
        }
    }
}

impl Default for ChunkedMesh {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_aabb_intersects_sphere() {
        let aabb = Aabb::new(Vec3::ZERO, Vec3::ONE);

        // Sphere at center should intersect
        assert!(aabb.intersects_sphere(Vec3::splat(0.5), 0.1));

        // Sphere outside should not intersect
        assert!(!aabb.intersects_sphere(Vec3::splat(3.0), 0.5));

        // Sphere touching edge should intersect
        assert!(aabb.intersects_sphere(Vec3::new(1.5, 0.5, 0.5), 0.5));
    }

    #[test]
    fn test_aabb_longest_axis() {
        let aabb = Aabb::new(Vec3::ZERO, Vec3::new(10.0, 5.0, 2.0));
        assert_eq!(aabb.longest_axis(), 0); // X is longest

        let aabb = Aabb::new(Vec3::ZERO, Vec3::new(2.0, 10.0, 5.0));
        assert_eq!(aabb.longest_axis(), 1); // Y is longest

        let aabb = Aabb::new(Vec3::ZERO, Vec3::new(2.0, 5.0, 10.0));
        assert_eq!(aabb.longest_axis(), 2); // Z is longest
    }
}
