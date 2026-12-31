//! Mesh editing command types.

use serde::{Deserialize, Serialize};

/// Edit mode types for specialized editing (paint, sculpt, etc.).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum EditMode {
    /// Normal object/scene editing mode
    #[default]
    None,
    /// Paint mode - painting on a canvas plane
    Paint,
    /// Mesh edit mode - editing vertices, edges, and faces
    MeshEdit,
    /// Sculpt mode - 3D sculpting with dynamic tessellation
    Sculpt,
    /// Render page - light, look and traced pictures of the scene
    Render,
}

impl EditMode {
    /// Whether whole objects and lights are selected, moved and changed here.
    pub fn on_objects(self) -> bool {
        matches!(self, Self::None | Self::Render)
    }
}

/// Sub-object selection mode for mesh editing.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum MeshSelectionMode {
    /// Select individual vertices
    #[default]
    Vertex,
    /// Select edges
    Edge,
    /// Select faces
    Face,
}

/// Active tool in mesh edit mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum MeshEditTool {
    /// Select by clicking, or by dragging a box
    #[default]
    Select,
    /// Drag the selection
    Move,
    /// Turn the selection
    Rotate,
    /// Scale the selection
    Scale,
    /// Pull new faces out of the selected ones
    Extrude,
    /// Draw faces inwards
    Inset,
    /// Round off or cut off edges
    Bevel,
    /// Cut a loop of faces lengthwise
    LoopCut,
    /// Cut along drawn lines
    Knife,
}

/// Commands for controlling mesh edit mode.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum MeshEditCommand {
    /// Set the selection mode (vertex/edge/face)
    SetSelectionMode(MeshSelectionMode),
    /// Set the active tool
    SetTool(MeshEditTool),
    /// Select all elements
    SelectAll,
    /// Deselect all elements
    DeselectAll,
    /// Invert selection
    InvertSelection,
}
