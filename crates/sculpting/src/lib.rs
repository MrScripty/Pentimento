//! 3D Sculpting system for Pentimento.
//!
//! This crate provides dynamic tessellation sculpting with:
//! - Brush-based tools (Draw, Clay, Smooth, Grab, Mask and more)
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
//! - **Influence**: How strongly a dab acts on each point
//! - **Alpha**: Relief patterns stamped by a brush
//! - **Deformation**: Vertex displacement algorithms
//! - **Tessellation**: Edge split/collapse for constant mesh density
//! - **Chunking**: Spatial partitioning into copy-on-write chunks
//! - **Region**: The vertices under one dab, across chunk seams
//! - **Pipeline**: Orchestrates stroke → tessellate → deform → history
//! - **Operations**: Subdivide, remesh, decimate, symmetrize, filters and masks
//! - **Levels**: Detail levels that keep their relief while lower ones change
//! - **Render**: Meshes to show each chunk, or all of them as one
//! - **Displaced**: The surface moved out by painted height, as it is shown

pub mod alpha;
pub mod author;
mod broad_normals;
pub mod brush;
pub mod budget;
pub mod chunking;
pub mod deformation;
#[cfg(feature = "bevy")]
mod displaced;
pub mod history;
mod influence;
pub mod levels;
mod normals;
pub mod operations;
pub mod pipeline;
mod region;
#[cfg(feature = "bevy")]
mod render;
pub mod safety;
pub mod tessellation;
pub mod trimesh;
pub mod types;

pub use alpha::Alpha;
pub use brush::{
    BrushInput, BrushPreset, DabResult, FalloffCurve, STROKE_FLAG_INVERTED, STROKE_FLAG_MIRROR_X,
    STROKE_FLAG_SMOOTH_MASK, SculptBrushEngine, StrokeModifiers, StrokeState,
};
pub use budget::VertexBudget;
#[cfg(feature = "bevy")]
pub use chunking::ImportError;
pub use chunking::{
    Aabb, BuildError, ChunkData, ChunkId, ChunkedMesh, MeshChunk, Seam, SharedChunk, SurfaceHit,
    SurfaceMesh, merge_two_chunks, rebalance_chunks, split_chunk,
};
pub use deformation::DabInfo;
#[cfg(feature = "bevy")]
pub use displaced::Displacement;
pub use levels::LevelChange;
pub use operations::flow::{
    FLOW_FACES, FlowSettings, GuideCurve, Original, Planner, Rebuild, Rebuilt, ReduceSettings,
    flow, flow_from, reduce_from,
};
pub use operations::{Cancel, Filter, MaskOperation, Operation, OperationError};
pub use pipeline::{DabProcessResult, PipelineConfig, SculptingPipeline, StrokeEndResult};
pub use safety::{SafetyError, validate_sculpt_surface};
pub use tessellation::{Refinement, ScreenSpaceConfig, TessellationStats, refine_region};
pub use types::{
    ChunkConfig, DeformationType, SculptDab, SculptStrokeHeader, SculptStrokePacket,
    TessellationConfig, TessellationMode,
};

/// A joined render mesh in chunks of at most `max_faces`.
#[cfg(all(test, feature = "bevy"))]
pub(crate) fn test_mesh(source: &bevy::mesh::Mesh, max_faces: usize) -> ChunkedMesh {
    let config = ChunkConfig {
        min_faces: 1,
        target_faces: (max_faces / 2).max(1),
        max_faces,
    };
    let surface = SurfaceMesh::from_bevy_mesh(source, true).unwrap();
    surface.into_chunks(config).unwrap()
}
