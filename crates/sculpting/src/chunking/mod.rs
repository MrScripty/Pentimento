//! The sculpted surface as spatial chunks.
//!
//! A chunk is the unit of copying, scanning, checking and uploading, so the cost
//! of a dab, a stroke or an undo step follows the chunks under the brush, never
//! the size of the mesh.
//!
//! - [`MeshChunk`] holds one part of the surface as a [`TriMesh`].
//! - [`SharedChunk`] owns a chunk copy-on-write and remembers what changed.
//! - [`ChunkedMesh`] holds all chunks.
//!
//! Vertices between chunks exist once in each of them. [`Seam`] entries link the
//! copies, and every edit writes all of them.

mod balance;
mod bounds;
mod build;
mod data;
#[cfg(feature = "bevy")]
mod import;
#[cfg(feature = "bevy")]
mod project;
mod raycast;
mod seams;
#[cfg(feature = "bevy")]
mod touching;

pub use crate::trimesh::NO_DIAGONAL;
pub(crate) use balance::rebalance_touched;
pub use balance::{merge_two_chunks, rebalance_chunks, split_chunk};
pub use bounds::Aabb;
pub use build::{BuildError, Polygons, SurfaceMesh};
pub use data::ChunkData;
#[cfg(feature = "bevy")]
pub use import::ImportError;
#[cfg(feature = "bevy")]
pub use project::ChunkedDocument;
pub use raycast::SurfaceHit;
pub use seams::Seam;

use crate::ChunkConfig;
use crate::levels::Levels;
use crate::trimesh::TriMesh;
use glam::Vec3;
use rayon::prelude::*;
use std::collections::BTreeMap;
use std::ops::{Deref, DerefMut};
use std::sync::{Arc, Weak};

/// Identifies a chunk. Numbers are never reused within one mesh.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ChunkId(pub u32);

/// One part of the surface.
#[derive(Debug, Clone, PartialEq)]
pub struct MeshChunk {
    pub id: ChunkId,
    /// Contains every vertex. Edits only grow it; the end of a stroke tightens it.
    pub bounds: Aabb,
    pub mesh: TriMesh,
    /// Links to the copies of shared vertices, ordered by vertex and chunk.
    pub(crate) seams: Vec<Seam>,
}

impl MeshChunk {
    pub(crate) fn new(mesh: TriMesh) -> Self {
        Self {
            id: ChunkId(0), // Assigned when the chunk joins a mesh.
            bounds: Aabb::around(&mesh.positions),
            mesh,
            seams: Vec::new(),
        }
    }

    pub fn face_count(&self) -> usize {
        self.mesh.face_count()
    }

    pub fn vertex_count(&self) -> usize {
        self.mesh.vertex_count()
    }

    pub fn recalculate_bounds(&mut self) {
        self.bounds = Aabb::around(&self.mesh.positions);
    }

    fn retained_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + self.mesh.retained_bytes()
            + self.seams.capacity() * std::mem::size_of::<Seam>()
    }
}

/// A chunk that snapshots share until one of them changes it.
///
/// Reading goes through `Deref`. Mutable access copies the chunk first if a
/// snapshot still holds it, and says nothing about what changed: call
/// [`Self::mark_moved`] or [`Self::mark_topology_changed`] as well.
#[derive(Debug, Clone)]
pub struct SharedChunk {
    data: Arc<MeshChunk>,
    /// Vertices moved, or their normals or mask changed, since the last display.
    pub dirty: bool,
    /// Triangles changed since the last display.
    pub topology_changed: bool,
}

impl From<MeshChunk> for SharedChunk {
    fn from(chunk: MeshChunk) -> Self {
        Self {
            data: Arc::new(chunk),
            dirty: false,
            topology_changed: false,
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
    /// Whether both hold the same unmodified data. A cheap proof of equality.
    pub fn shares_data_with(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.data, &other.data)
    }

    /// A mark of the present data that does not keep it, see [`Self::is`].
    pub(crate) fn weak(&self) -> Weak<MeshChunk> {
        Arc::downgrade(&self.data)
    }

    /// Whether the chunk has not changed since the mark was taken.
    pub(crate) fn is(&self, mark: &Weak<MeshChunk>) -> bool {
        std::ptr::eq(Arc::as_ptr(&self.data), mark.as_ptr())
    }

    pub fn mark_moved(&mut self) {
        self.dirty = true;
    }

    pub fn mark_topology_changed(&mut self) {
        self.dirty = true;
        self.topology_changed = true;
    }

    pub fn clear_dirty(&mut self) {
        self.dirty = false;
        self.topology_changed = false;
    }
}

/// The complete sculpted surface. Cloning it is cheap: clones share all chunks.
#[derive(Debug, Clone, Default)]
pub struct ChunkedMesh {
    pub chunks: BTreeMap<ChunkId, SharedChunk>,
    pub(crate) next_chunk_id: u32,
    pub bounds: Aabb,
    pub config: ChunkConfig,
    /// Names the layout of the texture coordinates. Editing keeps it; whoever gives
    /// the surface other coordinates chooses a new number.
    pub uv_layout: u32,
    /// The other detail levels, if there are any. They stay valid only while no
    /// triangle and no chunk is added, removed or renumbered.
    pub(crate) levels: Option<Arc<Levels>>,
}

impl Default for Aabb {
    fn default() -> Self {
        Self::empty()
    }
}

impl ChunkedMesh {
    /// Free the masks of chunks where nothing is masked.
    pub(crate) fn drop_empty_masks(&mut self) {
        for chunk in self.chunks.values_mut() {
            let empty = |masks: &[f32]| masks.iter().all(|mask| *mask == 0.0);
            if chunk.mesh.masks().is_some_and(empty) {
                chunk.mesh.drop_empty_mask();
            }
        }
    }

    /// Whether any vertex is masked.
    pub fn is_masked(&self) -> bool {
        let mut chunks = self.chunks.values();
        chunks.any(|chunk| {
            chunk
                .mesh
                .masks()
                .is_some_and(|m| m.iter().any(|m| *m > 0.0))
        })
    }

    pub fn new(config: ChunkConfig) -> Self {
        Self {
            config,
            ..Self::default()
        }
    }

    /// Exact equality of geometry, topology, chunk identities and detail levels,
    /// regardless of display flags and derived bounds.
    pub fn same_authoritative_state(&self, other: &Self) -> bool {
        self.next_chunk_id == other.next_chunk_id
            && self.config == other.config
            && self.chunks.len() == other.chunks.len()
            && match (&self.levels, &other.levels) {
                (Some(a), Some(b)) => Arc::ptr_eq(a, b) || a.same_state(b),
                (None, None) => true,
                _ => false,
            }
            && self.chunks.iter().zip(&other.chunks).all(|(a, b)| {
                a.0 == b.0
                    && (a.1.shares_data_with(b.1)
                        || a.1.id == b.1.id && a.1.mesh == b.1.mesh && a.1.seams == b.1.seams)
            })
    }

    /// Four-sided faces, each made of two triangles.
    pub fn quad_count(&self) -> usize {
        let halves = |chunk: &SharedChunk| {
            let mesh = &chunk.mesh;
            let faces = 0..mesh.diagonals.len() as u32;
            faces.filter(|f| mesh.other_half(*f).is_some()).count()
        };
        let chunks: Vec<_> = self.chunks.values().collect();
        chunks.into_par_iter().map(halves).sum::<usize>() / 2
    }

    /// Memory of the chunks and detail levels which `other` does not share, plus the
    /// chunk table.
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
            .sum::<usize>()
            + self.table_bytes()
            + self.level_bytes(other.levels.as_deref())
    }

    pub fn retained_bytes(&self) -> usize {
        let chunks = self.chunks.values().map(|chunk| chunk.retained_bytes());
        chunks.sum::<usize>() + self.table_bytes() + self.level_bytes(None)
    }

    fn level_bytes(&self, shared: Option<&Levels>) -> usize {
        let levels = self.levels.as_ref();
        levels.map_or(0, |levels| levels.unshared_bytes(shared))
    }

    fn table_bytes(&self) -> usize {
        // B-tree nodes are at least half full.
        std::mem::size_of::<Self>()
            + self.chunks.len() * 2 * std::mem::size_of::<(ChunkId, SharedChunk)>()
    }

    pub fn chunk_count(&self) -> usize {
        self.chunks.len()
    }

    /// Vertices of the surface, counting one between chunks once.
    pub fn total_vertex_count(&self) -> usize {
        self.chunks
            .values()
            .map(|chunk| chunk.vertex_count() - chunk.foreign_vertices())
            .sum()
    }

    pub fn total_face_count(&self) -> usize {
        self.chunks.values().map(|c| c.face_count()).sum()
    }

    pub(crate) fn add_chunk(&mut self, mut chunk: MeshChunk) -> ChunkId {
        let id = ChunkId(self.next_chunk_id);
        self.next_chunk_id += 1;
        chunk.id = id;
        self.bounds.include_point(chunk.bounds.min);
        self.bounds.include_point(chunk.bounds.max);
        let mut chunk = SharedChunk::from(chunk);
        chunk.mark_topology_changed();
        self.chunks.insert(id, chunk);
        id
    }

    /// Chunks that may hold vertices within a sphere, in ID order.
    pub fn chunks_intersecting_sphere(&self, center: Vec3, radius: f32) -> Vec<ChunkId> {
        self.chunks
            .iter()
            .filter(|(_, chunk)| chunk.bounds.intersects_sphere(center, radius))
            .map(|(&id, _)| id)
            .collect()
    }

    pub fn dirty_chunks(&self) -> Vec<ChunkId> {
        self.chunks
            .iter()
            .filter(|(_, c)| c.dirty)
            .map(|(&id, _)| id)
            .collect()
    }

    /// Mutable access to several chunks at once, in the order of `ids`, which must
    /// be ascending.
    pub(crate) fn select_mut(&mut self, ids: &[ChunkId]) -> Vec<&mut SharedChunk> {
        debug_assert!(ids.is_sorted());
        let mut wanted = ids.iter().peekable();
        let chosen: Vec<_> = self
            .chunks
            .iter_mut()
            .filter(|(id, _)| wanted.next_if(|wanted| wanted == id).is_some())
            .map(|(_, chunk)| chunk)
            .collect();
        debug_assert_eq!(chosen.len(), ids.len());
        chosen
    }

    /// Recalculate the total bounds from those of the chunks.
    pub fn recalculate_bounds(&mut self) {
        self.bounds = Aabb::empty();
        for chunk in self.chunks.values() {
            self.bounds.include_point(chunk.bounds.min);
            self.bounds.include_point(chunk.bounds.max);
        }
    }
}
