//! Pentimento painting system - stroke and dab data structures
//!
//! This crate provides the core data types for the painting system:
//! - [`types::StrokePacket`] - A complete stroke with header and dabs
//! - [`types::Dab`] - A single brush dab (GPU-compatible with bytemuck)
//! - [`validation`] - Helpers for coordinate conversion and validation
//! - [`surface`] - CPU 16-bit RGBA surface for painting
//! - [`tiles`] - Tile management with dirty tracking
//! - [`log`] - Stroke log storage and Iroh-ready hooks
//! - [`brush`] - Brush engine for dab generation
//! - [`pipeline`] - Complete painting pipeline
//! - [`projection`] - Tangent-space helpers
//! - [`surface_mesh`] - Welded triangle surface with picking and closest-point queries
//! - [`surface_brush`] - Brush that follows the curvature of a 3D surface
//! - [`memory`] - Whether large work fits into the free memory
//! - [`unwrap`] - Automatic UV layout for objects without paintable UVs
//! - [`displacement`] - Geometry moved by painted height
//! - [`shading`] - Light below the surface and other properties of a material
//! - [`procedural`] - Live masks and materials made by node graphs
//! - [`half_edge`] - Half-edge mesh data structure for mesh editing

pub mod blend;
pub mod block_codec;
pub mod brush;
pub mod constants;
pub mod displacement;
#[cfg(feature = "bevy")]
pub mod half_edge;
pub mod layer;
pub mod lent;
pub mod live_layer;
pub mod log;
pub mod material;
pub mod memory;
pub mod mesh_surface;
pub mod pipeline;
pub mod pixel_codec;
pub mod pixel_filter;
pub mod plane;
pub mod poly_mesh;
pub mod preview;
pub mod procedural;
pub mod projection;
pub mod projection_target;
pub mod raycast;
pub mod relief;
pub mod shading;
pub mod slopes;
pub mod spare;
pub mod srgb;
pub mod stroke_paint;
pub mod surface;
mod surface_bends;
pub mod surface_brush;
pub mod surface_fill;
pub mod surface_mesh;
mod surface_patch;
pub mod surface_tools;
pub mod threads;
pub mod tiles;
pub mod tip;
pub mod types;
pub mod unwrap;
pub mod uv_layers;
pub mod uv_stroke;
pub mod validation;
mod vertex_colors;
mod weld;

pub use blend::LayerBlend;
pub use brush::*;
pub use constants::*;
pub use displacement::{HeightMap, ShownHit, ShownSurface};
#[cfg(feature = "bevy")]
pub use half_edge::*;
pub use layer::{Layer, LayerStack};
pub use live_layer::{LiveLayer, LivePlanes};
pub use log::*;
pub use material::MaterialPaint;
pub use mesh_surface::*;
pub use pipeline::*;
pub use pixel_filter::PixelFilter;
pub use preview::stroke_preview;
pub use projection::*;
pub use projection_target::*;
pub use raycast::*;
pub use relief::HeightPaint;
pub use shading::{Packing, Property, Shades, Shading, Spread};
pub use slopes::Slopes;
pub use stroke_paint::{BrushEffect, BrushTexel, ChangedBlock, StrokePaint, StrokeStyle};
pub use surface::*;
pub use surface_brush::{
    SURFACE_BRUSH_UNIT, SurfaceAtlas, SurfaceBrush, SurfaceDab, SurfaceStroke, SurfaceTracker,
    mirrored_dabs,
};
pub use surface_fill::{FillArea, SurfaceMask, SurfaceMaskKind};
pub use surface_mesh::{
    FaceSides, RayIndex, RayMesh, SurfaceHit, SurfaceMesh, SurfaceMeshError, SurfacePoint, step_of,
};
pub use tiles::*;
pub use tip::{BrushDynamics, BrushRandom, BrushTip, DabShape, DabVariation, grain};
pub use types::*;
pub use validation::*;
