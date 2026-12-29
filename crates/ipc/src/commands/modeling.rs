//! Modeling in mesh edit mode: operations with numbers, actions and their state.

use super::MeshEditTool;
use serde::{Deserialize, Serialize};

/// Sections of the tool strip in mesh edit mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ModelToolGroup {
    Select,
    Move,
    Build,
    Cut,
}

/// One entry of the tool strip.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelToolInfo {
    pub tool: MeshEditTool,
    pub label: String,
    pub hint: String,
    pub group: ModelToolGroup,
    /// Keys that start the tool at the pointer without choosing it.
    pub shortcut: Option<String>,
    /// Outline as SVG path data in a 24 by 24 box; see `tool_icons`.
    pub icon: String,
}

impl MeshEditTool {
    /// Tools offered to the user, in the order of the strip.
    pub const SHELF: [MeshEditTool; 9] = [
        Self::Select,
        Self::Move,
        Self::Rotate,
        Self::Scale,
        Self::Extrude,
        Self::Inset,
        Self::Bevel,
        Self::LoopCut,
        Self::Knife,
    ];

    pub fn info(self) -> ModelToolInfo {
        use ModelToolGroup::{Build, Cut, Move, Select};
        let (label, group, shortcut, hint) = match self {
            Self::Select => (
                "Select",
                Select,
                "",
                "Click an element or drag a box. Shift adds, Ctrl takes away, Alt picks a loop.",
            ),
            Self::Move => ("Move", Move, "G", "Drag an arrow to move the selection."),
            Self::Rotate => ("Rotate", Move, "R", "Drag a ring to turn the selection."),
            Self::Scale => ("Scale", Move, "S", "Drag a handle to resize the selection."),
            Self::Extrude => (
                "Extrude",
                Build,
                "E",
                "Drag to pull new faces out of the selection.",
            ),
            Self::Inset => (
                "Inset",
                Build,
                "I",
                "Drag to draw a smaller copy inside the selected faces.",
            ),
            Self::Bevel => (
                "Bevel",
                Build,
                "Ctrl B",
                "Drag to cut off or round the selected edges.",
            ),
            Self::LoopCut => (
                "Loop cut",
                Cut,
                "Ctrl R",
                "Point at an edge to cut the faces around it. Scroll for more cuts.",
            ),
            Self::Knife => (
                "Knife",
                Cut,
                "K",
                "Click points across faces, then press Enter to cut.",
            ),
        };
        ModelToolInfo {
            tool: self,
            label: label.into(),
            hint: hint.into(),
            group,
            shortcut: (!shortcut.is_empty()).then(|| shortcut.into()),
            icon: self.icon().into(),
        }
    }
}

/// Where extruded faces go.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ExtrudeAlong {
    /// Joined faces go together in their average direction.
    #[default]
    Together,
    /// Joined faces stay joined, and each goes where it faces.
    Normals,
    /// Every face goes by itself.
    Each,
}

/// An operation on the selection with numbers that can be changed afterwards.
/// Lengths are in units of the scene.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum ModelOperation {
    /// `soft` is the radius within which the surroundings follow, or 0.
    Move {
        offset: [f32; 3],
        soft: f32,
    },
    /// Turn around the middle of the selection, in degrees.
    Rotate {
        axis: [f32; 3],
        angle: f32,
        soft: f32,
    },
    /// Scale from the middle of the selection. `local` uses the axes of the object.
    Scale {
        factors: [f32; 3],
        local: bool,
        soft: f32,
    },
    Extrude {
        distance: f32,
        along: ExtrudeAlong,
    },
    /// Pull faces out of open edges.
    ExtrudeEdges {
        offset: [f32; 3],
    },
    Inset {
        width: f32,
        depth: f32,
        each: bool,
    },
    Bevel {
        width: f32,
        segments: u32,
    },
    /// `slide` goes from -1 to 1 between the neighbouring edges.
    LoopCut {
        cuts: u32,
        slide: f32,
    },
    Subdivide {
        cuts: u32,
    },
    MergeByDistance {
        distance: f32,
    },
    Bridge {
        segments: u32,
        twist: i32,
    },
}

/// An operation without numbers.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ModelAction {
    MergeAtCenter,
    MergeAtFirst,
    MergeAtLast,
    /// Merge every connected part of the selection in its own middle.
    Collapse,
    DeleteVertices,
    DeleteEdges,
    DeleteFaces,
    DissolveVertices,
    DissolveEdges,
    DissolveFaces,
    /// Cut faces between their selected vertices.
    Connect,
    /// Close holes with new faces.
    Fill,
    FlipNormals,
    FaceOutside,
    ShadeSmooth,
    ShadeFlat,
    MarkHard,
    ClearHard,
}

/// Menus that keys open at the pointer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ModelMenu {
    Delete,
    Merge,
}

/// Commands for modeling in mesh edit mode.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum ModelingCommand {
    /// Apply an operation to the selection at once.
    Run(ModelOperation),
    /// Change the numbers of the last operation.
    Adjust(ModelOperation),
    Act(ModelAction),
    SelectMore,
    SelectLess,
    /// Everything connected to the selection.
    SelectLinked,
    /// The edges that continue the selected ones.
    SelectLoop,
    Undo,
    Redo,
    /// Show and pick elements behind the surface, too.
    SetSeeThrough(bool),
    /// Radius within which the surroundings follow a move, or 0.
    SetSoftRadius(f32),
    /// Finish the running tool.
    Apply,
    /// Leave the running tool without a change.
    Cancel,
    SetMenu(Option<ModelMenu>),
}

/// What modeling interfaces show besides mode, tool and selection.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ModelingState {
    /// Vertices, edges and faces of the object.
    pub totals: [usize; 3],
    pub can_undo: bool,
    pub can_redo: bool,
    pub see_through: bool,
    pub soft_radius: f32,
    /// What the running tool does and which keys it takes.
    pub running: Option<String>,
    /// The last operation while its numbers can still be changed.
    pub last: Option<ModelOperation>,
    pub menu: Option<ModelMenu>,
}

impl ModelOperation {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Move { .. } => "Move",
            Self::Rotate { .. } => "Rotate",
            Self::Scale { .. } => "Scale",
            Self::Extrude { .. } => "Extrude",
            Self::ExtrudeEdges { .. } => "Extrude edges",
            Self::Inset { .. } => "Inset",
            Self::Bevel { .. } => "Bevel",
            Self::LoopCut { .. } => "Loop cut",
            Self::Subdivide { .. } => "Subdivide",
            Self::MergeByDistance { .. } => "Merge by distance",
            Self::Bridge { .. } => "Bridge",
        }
    }
}
