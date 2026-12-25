//! Live masks and materials: patterns worked out from the shape of an object.
//!
//! A [`MaterialGraph`] or [`MaskStack`] is a plain document. [`Program`] compiles
//! it, and runs it over the texels of [`SurfaceInputs`], which keep what took time
//! to learn about the shape. [`catalog`] lists every node and mask there is.
//!
//! All patterns are decided in space or on the surface, never in the texture, so
//! they cross UV seams without a trace. Lengths in documents are centimetres.

mod bake;
mod builtin;
pub mod catalog;
pub mod document;
mod inputs;
pub mod measure;
mod noise;
pub mod plan;
mod preview;
mod program;
mod run;
#[cfg(test)]
mod tests;

pub use builtin::{BuiltIn, built_in_materials};
pub use catalog::{MaskKind, NodeKind};
pub use document::{
    DocumentError, GraphLink, GraphNode, MaskLayer, MaskStack, MaterialGraph, ParamValue, RampStop,
    Values,
};
pub use inputs::{Placement, SurfaceInputs, Texels};
pub use preview::Preview;
pub use program::{EvenLook, Has, Prints, Program};
pub use run::{Filled, Painted, Region};
