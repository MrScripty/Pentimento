//! 3D Sculpting system for Pentimento.
//!
//! This crate provides dynamic tessellation sculpting with:
//! - Brush-based deformation (Push, Pull, Smooth, etc.)
//! - Screen-space adaptive tessellation (like Blender DynTopo)
//! - Mesh chunking for optimized GPU updates
//! - Dab-based stroke recording for P2P sync and undo/redo
//!
//! # Architecture
//!
//! The sculpting system follows the same dab-based approach as the painting
//! system, enabling future P2P synchronization and deterministic undo/redo
//! via stroke replay.
//!
//! ## Key Components
//!
//! - **Types**: Core data structures for dabs, strokes, and configuration
//! - **Brush**: Dab generation from input events
//! - **Deformation**: Vertex displacement algorithms
//! - **Tessellation**: Edge split/collapse for constant mesh density
//! - **Chunking**: Spatial partitioning into copy-on-write chunks
//! - **Region**: The vertices under one dab, across chunk seams
//! - **Pipeline**: Orchestrates stroke → tessellate → deform → history
//! - **Gpu**: One render mesh, updated chunk by chunk

pub mod brush;
pub mod budget;
pub mod chunking;
pub mod deformation;
#[cfg(feature = "bevy")]
pub mod gpu;
pub mod history;
pub mod pipeline;
mod region;
pub mod safety;
pub mod tessellation;
pub mod types;

pub use brush::{
    BrushInput, BrushPreset, DabResult, FalloffCurve, STROKE_FLAG_INVERTED, SculptBrushEngine,
    StrokeModifiers, StrokeState,
};
pub use budget::VertexBudget;
pub use chunking::{
    Aabb, BoundaryVertex, ChunkId, ChunkedMesh, MergeResult, MeshChunk, PartitionConfig,
    SharedChunk, SurfaceHit, get_original_vertex_id, is_boundary_vertex, merge_chunks,
    merge_two_chunks, partition_mesh, rebalance_chunks, split_chunk,
};
pub use deformation::DabInfo;
#[cfg(feature = "bevy")]
pub use gpu::{RenderMesh, SyncResult};
pub use pipeline::{DabProcessResult, PipelineConfig, SculptingPipeline, StrokeEndResult};
pub use safety::{SafetyError, validate_sculpt_surface};
pub use tessellation::{
    CollapseResult, Refinement, ScreenSpaceConfig, TessellationStats, calculate_collapse_position,
    can_collapse_edge, collapse_edge, refine_region, would_cause_flip,
};
pub use types::{
    ChunkConfig, DeformationType, SculptDab, SculptStrokeHeader, SculptStrokePacket,
    TessellationConfig, TessellationMode,
};
