//! Adaptive tessellation for sculpting.
//!
//! [`refine_region`] adds and removes detail under the brush, similar to Blender's
//! Dyntopo. In screen-space mode detail follows the view: zooming in makes edges
//! appear longer and refines them, zooming out coarsens them. In budget mode detail
//! follows curvature within a global vertex budget.
//!
//! Edges are processed in a fixed order for a given mesh, so results are
//! reproducible.

mod edge_collapse;
mod edge_split;
mod metrics;
mod refine;

pub use edge_collapse::{
    CollapseCheck, CollapseOrFlipResult, CollapseRejection, CollapseResult,
    calculate_collapse_position, can_collapse_edge, can_collapse_edge_safe, collapse_edge,
    collapse_or_flip_edge, would_cause_flip,
};
pub use metrics::{
    MeshQuality, ScreenSpaceConfig, calculate_mesh_quality, calculate_triangle_aspect_ratio,
    is_degenerate_triangle, is_valid_valence,
};
pub use refine::{Refinement, refine_region};

/// Statistics from refining under one or more dabs.
#[derive(Debug, Default, Clone, Copy)]
pub struct TessellationStats {
    /// Edges flipped without collapsing a vertex (also require a GPU rebuild).
    pub edges_flipped: usize,
    /// Number of edges that were split
    pub edges_split: usize,
    /// Number of edges that were collapsed
    pub edges_collapsed: usize,
}
