//! Layers that fill themselves: materials made of nodes, and masks worked out from
//! the shape of an object.
//!
//! Graphs, stacks and the catalog of everything they can be made of travel as plain
//! values. The painting engine owns their meaning and checks every one it gets.

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub enum LiveLayerCommand {
    /// Add a layer filled by a built-in material above the active one.
    CreateMaterial { material: String },
    /// Set the graph that fills a layer. `edit` counts up with every change of the
    /// sender and comes back in [`LiveLayerState`]. Changes with the same `run`,
    /// other than 0, belong to one drag and are undone together.
    SetGraph {
        layer_id: u32,
        graph: Value,
        edit: u32,
        run: u32,
    },
    /// Set the live masks of a layer, from the first to the last. None at all
    /// leaves only the painted mask.
    SetMasks {
        layer_id: u32,
        masks: Value,
        edit: u32,
        run: u32,
    },
    /// Turn the layer into ordinary paint and an ordinary mask.
    Bake { layer_id: u32 },
    /// Send the catalog of nodes and masks, the materials to start from, and
    /// pictures of them once they are drawn.
    ShowMaterials,
    /// The graph that an editor shows and wants pictures for: that of a layer, or
    /// of one mask of its stack. No layer closes the editor.
    ShowGraph {
        layer_id: Option<u32>,
        mask: Option<u32>,
    },
}

/// What a list of layers tells about a live one.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct LiveLayerInfo {
    /// A material fills the layer, so only its mask can be painted.
    pub filled: bool,
    /// How many live masks it has.
    pub masks: u32,
}

/// The live part of the active layer.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct LiveLayerState {
    /// The object that has the layer, as in [`super::UvReceiverInfo`].
    pub mesh_id: u32,
    pub layer_id: u32,
    /// Absent for a layer that is painted by hand.
    pub graph: Option<Value>,
    pub masks: Value,
    /// The last `edit` that this state includes.
    pub edit: u32,
    /// The object does not show this state yet.
    pub working: bool,
}

/// A material to start from.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct MaterialInfo {
    pub key: String,
    pub label: String,
    pub hint: String,
}

/// A small picture, as the address of an image.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct MaterialPicture {
    pub key: String,
    pub image: String,
}
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct NodePicture {
    pub node: u32,
    pub image: String,
}
