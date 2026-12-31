//! Command types for IPC messages.

mod gizmo;
mod light_pattern;
mod live_layers;
mod look;
mod medium;
mod mesh_edit;
mod model;
mod modeling;
mod paint;
mod paint_tools;
mod painted_height;
mod render_page;
mod render_queue;
mod sculpt;
mod sculpt_flow;
mod sculpt_levels;
mod sculpt_preview;
mod tool_icons;

pub use gizmo::*;
pub use light_pattern::*;
pub use live_layers::*;
pub use look::*;
pub use medium::*;
pub use mesh_edit::*;
pub use model::*;
pub use modeling::*;
pub use paint::*;
pub use paint_tools::*;
pub use painted_height::*;
pub use render_page::*;
pub use render_queue::*;
pub use sculpt::*;
pub use sculpt_flow::*;
pub use sculpt_levels::*;
pub use sculpt_preview::*;

use crate::types::Transform3D;
use serde::{Deserialize, Serialize};

/// Camera control commands.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum CameraCommand {
    Orbit {
        delta_x: f32,
        delta_y: f32,
    },
    Pan {
        delta_x: f32,
        delta_y: f32,
    },
    Zoom {
        delta: f32,
    },
    SetPosition {
        position: [f32; 3],
    },
    SetTarget {
        target: [f32; 3],
    },
    /// Show the whole object being worked on, or every object if there is none.
    Frame,
    Reset,
}

/// Object manipulation commands.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ObjectCommand {
    Select { ids: Vec<String> },
    Deselect { ids: Vec<String> },
    Delete { ids: Vec<String> },
    Duplicate { ids: Vec<String> },
    Transform { id: String, transform: Transform3D },
    SetVisibility { id: String, visible: bool },
    Rename { id: String, name: String },
}

/// Material editing commands.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum MaterialCommand {
    UpdateProperty {
        material_id: String,
        property: String,
        value: serde_json::Value,
    },
    AssignTexture {
        material_id: String,
        slot: String,
        texture_id: String,
    },
    Create {
        name: String,
    },
    Delete {
        material_id: String,
    },
}
