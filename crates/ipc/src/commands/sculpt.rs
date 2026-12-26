//! Sculpt tools and settings, independent of the optional sculpting engine.
//!
//! The tool catalog lives here, so every frontend shows the same tools, names and
//! explanations and none of them invents a tool the engine does not have.
use super::{SculptFlowCommand, SculptGuideInfo, SculptLevelChange, SculptLevels};
use super::{SculptPreviewCommand, SculptPreviewInfo};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub enum SculptTool {
    /// Shown as "Draw". The name is kept for saved brushes.
    Push,
    /// Not offered in the interface any more; Pinch replaced it.
    Pull,
    Grab,
    Smooth,
    Flatten,
    Inflate,
    Pinch,
    Crease,
    DrawSharp,
    Clay,
    ClayStrips,
    Layer,
    Blob,
    Fill,
    Scrape,
    ElasticGrab,
    SnakeHook,
    Thumb,
    Nudge,
    Twist,
    Mask,
}

/// Sections of the tool shelf.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum SculptToolGroup {
    Build,
    Surface,
    Move,
    Mask,
}

/// One entry of the tool shelf.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SculptToolInfo {
    pub tool: SculptTool,
    pub label: String,
    pub hint: String,
    pub group: SculptToolGroup,
    /// Letter that selects the tool while sculpting.
    pub shortcut: Option<String>,
    /// Outline as SVG path data in a 24 by 24 box; see `tool_icons`.
    pub icon: String,
}

impl SculptTool {
    /// Tools offered to the user, in shelf order.
    pub const SHELF: [SculptTool; 20] = [
        Self::Push,
        Self::DrawSharp,
        Self::Clay,
        Self::ClayStrips,
        Self::Layer,
        Self::Inflate,
        Self::Blob,
        Self::Crease,
        Self::Smooth,
        Self::Flatten,
        Self::Fill,
        Self::Scrape,
        Self::Pinch,
        Self::Grab,
        Self::ElasticGrab,
        Self::SnakeHook,
        Self::Thumb,
        Self::Nudge,
        Self::Twist,
        Self::Mask,
    ];

    pub fn info(self) -> SculptToolInfo {
        use SculptToolGroup::*;
        let (label, group, shortcut, hint) = match self {
            Self::Push => ("Draw", Build, "D", "Raise the surface along its normal."),
            Self::Pull => (
                "Gather",
                Build,
                "",
                "Draw the surface toward the brush center.",
            ),
            Self::DrawSharp => (
                "Draw sharp",
                Build,
                "",
                "Raise or cut with a sharp edge. Good for wrinkles and panel lines.",
            ),
            Self::Clay => (
                "Clay",
                Build,
                "C",
                "Add flat layers of clay and fill the hollows first.",
            ),
            Self::ClayStrips => (
                "Clay strips",
                Build,
                "",
                "Lay down square strips of clay to block out forms.",
            ),
            Self::Layer => (
                "Layer",
                Build,
                "L",
                "Raise to one even height, however often the stroke crosses itself.",
            ),
            Self::Inflate => ("Inflate", Build, "I", "Swell the surface outward."),
            Self::Blob => ("Blob", Build, "", "Push the surface out into a round ball."),
            Self::Crease => (
                "Crease",
                Build,
                "",
                "Cut a line and pinch its sides together.",
            ),
            Self::Smooth => ("Smooth", Surface, "S", "Even out bumps and creases."),
            Self::Flatten => (
                "Flatten",
                Surface,
                "",
                "Press the area to its average plane.",
            ),
            Self::Fill => (
                "Fill",
                Surface,
                "",
                "Raise only the hollows to the average plane.",
            ),
            Self::Scrape => (
                "Scrape",
                Surface,
                "",
                "Shave only the bumps down to the average plane.",
            ),
            Self::Pinch => (
                "Pinch",
                Surface,
                "P",
                "Pull the surface together to sharpen edges.",
            ),
            Self::Grab => ("Grab", Move, "G", "Drag the area under the brush."),
            Self::ElasticGrab => (
                "Elastic grab",
                Move,
                "",
                "Drag the area like rubber, keeping its volume.",
            ),
            Self::SnakeHook => (
                "Snake hook",
                Move,
                "K",
                "Pull out horns, tentacles and other long shapes.",
            ),
            Self::Thumb => (
                "Thumb",
                Move,
                "",
                "Smear the area along the surface, like a thumb in clay.",
            ),
            Self::Nudge => ("Nudge", Move, "", "Push the surface along the stroke."),
            Self::Twist => (
                "Twist",
                Move,
                "",
                "Turn the area under the brush while dragging.",
            ),
            Self::Mask => (
                "Mask",
                SculptToolGroup::Mask,
                "M",
                "Paint protection. Other tools leave masked areas alone.",
            ),
        };
        SculptToolInfo {
            tool: self,
            label: label.into(),
            hint: hint.into(),
            group,
            shortcut: (!shortcut.is_empty()).then(|| shortcut.into()),
            icon: self.icon().into(),
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum SculptFalloff {
    Linear,
    Smooth,
    Sharp,
    Constant,
    Sphere,
}

/// Built-in relief stamped by the brush. The pattern repeats across the surface
/// at the size of the brush and turns with the stroke.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
pub enum SculptAlpha {
    #[default]
    None,
    Noise,
    Pores,
    Scales,
    Cracks,
    Fabric,
    Bark,
}

impl SculptAlpha {
    pub const ALL: [SculptAlpha; 7] = [
        Self::None,
        Self::Noise,
        Self::Pores,
        Self::Scales,
        Self::Cracks,
        Self::Fabric,
        Self::Bark,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::None => "None",
            Self::Noise => "Noise",
            Self::Pores => "Pores",
            Self::Scales => "Scales",
            Self::Cracks => "Cracks",
            Self::Fabric => "Fabric",
            Self::Bark => "Bark",
        }
    }
}

/// One entry of the relief menu.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SculptAlphaInfo {
    pub alpha: SculptAlpha,
    pub label: String,
}

/// How strokes change the density of the mesh.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub enum SculptDetail {
    /// Strokes only move vertices.
    Fixed,
    /// Triangles under the brush are kept near this many screen pixels.
    Screen { pixels: f32 },
    /// Triangles under the brush are kept near this edge length in mesh units.
    Constant { size: f32 },
}

impl Default for SculptDetail {
    fn default() -> Self {
        Self::Screen { pixels: 6.0 }
    }
}

/// How the sculpted object is shown. Never changes its material.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
pub enum SculptShading {
    #[default]
    Object,
    Clay,
    Wax,
    Metal,
    Normals,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum SculptAxis {
    X,
    Y,
    Z,
}

/// Whole-object filters.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum SculptFilter {
    Smooth,
    Sharpen,
    Inflate,
    Relax,
    Noise,
}

/// Operations on the whole object. Each is one undo step and respects the mask
/// where it moves vertices.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub enum SculptOperation {
    ClearMask,
    FillMask,
    InvertMask,
    BlurMask,
    SharpenMask,
    GrowMask,
    ShrinkMask,
    /// Split every triangle in four and round the result.
    Subdivide,
    /// Rebuild an even mesh of about this many faces, joining overlaps.
    Remesh {
        faces: u32,
    },
    /// Reduce to this share of the faces, keeping the shape.
    Decimate {
        ratio: f32,
        /// Join the four-sided faces that are there instead of making triangles.
        #[serde(default)]
        quads: bool,
        /// Largest distance from the original, as a share of the longest side of the
        /// object. If given, `ratio` does not count.
        #[serde(default)]
        deviation: Option<f32>,
    },
    /// Copy one side over the other. `positive` keeps the side of the axis arrow.
    Symmetrize {
        axis: SculptAxis,
        positive: bool,
    },
    Filter {
        filter: SculptFilter,
        amount: f32,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum SculptCommand {
    SaveBrushPreset {
        name: String,
    },
    SelectSavedBrushPreset {
        preset_id: u32,
    },
    Undo,
    Redo,
    SetTool {
        tool: SculptTool,
    },
    SetRadius {
        radius: f32,
    },
    SetStrength {
        strength: f32,
    },
    SetHardness {
        hardness: f32,
    },
    /// Tangent-plane smoothing applied after each stamped dab (0 = off, 1 = full).
    SetAutoSmooth {
        amount: f32,
    },
    SetFalloff {
        falloff: SculptFalloff,
    },
    /// Distance between dabs as a share of the brush diameter.
    SetSpacing {
        spacing: f32,
    },
    /// Carve instead of raise. Ctrl reverses this for one stroke.
    SetSubtract {
        subtract: bool,
    },
    /// Mirror strokes across the object's own axes.
    SetSymmetry {
        axes: [bool; 3],
    },
    /// Distance the brush trails the pointer, 0 to 1, for steady lines.
    SetStabilizer {
        amount: f32,
    },
    SetFrontFacesOnly {
        enabled: bool,
    },
    SetPressure {
        size: bool,
        strength: bool,
    },
    SetAlpha {
        alpha: SculptAlpha,
    },
    SetDetail {
        detail: SculptDetail,
    },
    SetShading {
        shading: SculptShading,
    },
    SetWireframe {
        visible: bool,
    },
    /// Show the painted height on the sculpted surface, in the way that the object's
    /// [`super::PaintedHeightSettings`] say.
    SetPaintedHeight {
        visible: bool,
    },
    /// Return the active tool to its built-in settings.
    ResetTool,
    Operation {
        operation: SculptOperation,
    },
    /// Four-sided faces that follow the shape, and the guides for them.
    Flow {
        command: SculptFlowCommand,
    },
    /// Add, remove or choose detail levels. Each change is one undo step.
    Level {
        change: SculptLevelChange,
    },
    /// Try a remesh to quads or a reduction before the object changes.
    Preview {
        command: SculptPreviewCommand,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SculptBrushSettings {
    pub tool: SculptTool,
    /// Radius in mesh units, not screen pixels. Shared by all tools.
    pub radius: f32,
    pub strength: f32,
    pub hardness: f32,
    /// Effective post-dab smoothing amount. Grab always reports zero.
    pub autosmooth: f32,
    pub falloff: SculptFalloff,
    #[serde(default = "default_spacing")]
    pub spacing: f32,
    #[serde(default)]
    pub subtract: bool,
    #[serde(default)]
    pub symmetry: [bool; 3],
    #[serde(default)]
    pub stabilizer: f32,
    #[serde(default)]
    pub front_faces_only: bool,
    #[serde(default)]
    pub pressure_size: bool,
    #[serde(default = "enabled")]
    pub pressure_strength: bool,
    #[serde(default)]
    pub alpha: SculptAlpha,
    #[serde(default)]
    pub detail: SculptDetail,
    #[serde(default)]
    pub shading: SculptShading,
    #[serde(default)]
    pub wireframe: bool,
    #[serde(default = "enabled")]
    pub painted_height: bool,
}

fn default_spacing() -> f32 {
    0.1
}

fn enabled() -> bool {
    true
}

/// The object being sculpted.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct SculptMeshInfo {
    pub name: Option<String>,
    pub faces: usize,
    pub vertices: usize,
    pub masked: bool,
    /// Long operation in progress; strokes wait for it.
    pub busy: Option<String>,
    /// Four-sided faces, each made of two of `faces`.
    #[serde(default)]
    pub quads: usize,
    #[serde(default)]
    pub guides: SculptGuideInfo,
    #[serde(default)]
    pub levels: SculptLevels,
    /// What the last remesh to quads or reduction reached, until the object changes.
    #[serde(default)]
    pub outcome: Option<String>,
    /// The rebuild that is being tried, if there is one.
    #[serde(default)]
    pub preview: Option<SculptPreviewInfo>,
}
