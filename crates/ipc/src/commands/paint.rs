//! Paint command types for the painting system.

use serde::{Deserialize, Serialize};

use super::{
    PaintDynamics, PaintFillSettings, PaintMaterial, PaintOperation, PaintTool, PaintToolSettings,
};

/// Canvas pixel source for the one-click color sampler.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ColorSampleSource {
    #[default]
    VisibleLayers,
    ActiveLayer,
}

/// Blend mode for painting operations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum BlendMode {
    #[default]
    Normal = 0,
    Erase = 1,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum PaintTarget {
    #[default]
    Canvas,
    DirectUv,
}

/// Authoritative target/transaction status for the existing paint controls.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct PaintTargetState {
    pub mode: PaintTarget,
    pub direct_available: bool,
    pub target_name: Option<String>,
    pub active: bool,
    pub notice: Option<String>,
    pub retained_bytes: usize,
    pub pending_bytes: usize,
    pub limit_bytes: usize,
    pub evicted_strokes: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uv_layers: Option<UvLayerState>,
}

/// Commands for controlling the painting system.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum PaintCommand {
    UvLayers {
        command: UvLayerCommand,
    },
    SetTarget {
        target: PaintTarget,
    },
    CancelStroke,
    /// Discard a staged UV projection preview; source Canvas edits remain.
    CancelUvProjection,
    SetColorSampling {
        enabled: bool,
    },
    SetColorSampleSource {
        source: ColorSampleSource,
    },
    /// Set brush color (RGBA, 0.0-1.0)
    SetBrushColor {
        color: [f32; 4],
    },
    /// Set brush size in pixels
    SetBrushSize {
        size: f32,
    },
    /// Set brush opacity (0.0-1.0)
    SetBrushOpacity {
        opacity: f32,
    },
    /// Set brush hardness (0.0-1.0)
    SetBrushHardness {
        hardness: f32,
    },
    /// Set round-tip dab spacing as a fraction of diameter (0.01-1.0).
    SetBrushSpacing {
        spacing: f32,
    },
    /// Set blend mode (Normal or Erase)
    SetBlendMode {
        mode: BlendMode,
    },
    /// Pick a tool. The eraser is the brush with `BlendMode::Erase`.
    SelectTool {
        tool: PaintTool,
    },
    SetDynamics {
        dynamics: PaintDynamics,
    },
    /// How brush, fill and gradient mix with what is on the layer.
    SetBrushBlend {
        mode: UvLayerBlendMode,
    },
    SetSecondaryColor {
        color: [f32; 4],
    },
    SwapColors,
    SetSymmetry {
        axes: [bool; 3],
    },
    SetStabilizer {
        amount: f32,
    },
    SetFill {
        fill: PaintFillSettings,
    },
    SetMaterial {
        material: PaintMaterial,
    },
    /// Work on the whole active layer of the current target.
    Operation {
        operation: PaintOperation,
    },
    /// Save the finished picture or object textures as PNG files.
    ExportImages {
        folder: String,
    },
    /// Select a brush preset by ID
    SelectBrushPreset {
        preset_id: u32,
    },
    /// Save the current paint brush, color and tool locally; same name replaces it.
    SaveBrushPreset {
        name: String,
    },
    /// Restore one backend-owned saved paint brush.
    SelectSavedBrushPreset {
        preset_id: u32,
    },
    /// Undo last stroke
    Undo,
    /// Restore the last undone canvas stroke.
    Redo,
    /// Show/hide the source canvas while retaining its projection and editing state.
    SetSourceVisible {
        visible: bool,
    },
    /// Enable/disable live projection mode (paint-as-project)
    SetLiveProjection {
        enabled: bool,
    },
    /// Project current canvas contents to all visible meshes (one-shot)
    ProjectToScene,
    /// Add a new layer (empty name for auto-generated)
    AddLayer {
        name: String,
    },
    /// Remove a layer by ID
    RemoveLayer {
        layer_id: u32,
    },
    /// Set the active (painting target) layer
    SetActiveLayer {
        layer_id: u32,
    },
    /// Toggle layer visibility
    SetLayerVisibility {
        layer_id: u32,
        visible: bool,
    },
    /// Set layer opacity (0.0-1.0)
    SetLayerOpacity {
        layer_id: u32,
        opacity: f32,
    },
    /// Reorder layer to a new index position
    ReorderLayer {
        layer_id: u32,
        new_index: u32,
    },
    /// Rename a layer
    RenameLayer {
        layer_id: u32,
        name: String,
    },
    DuplicateLayer {
        layer_id: u32,
    },
    /// Combine a layer with the one below it.
    MergeLayerDown {
        layer_id: u32,
    },
    SetLayerBlend {
        layer_id: u32,
        mode: UvLayerBlendMode,
    },
    SetLayerLock {
        layer_id: u32,
        locked: bool,
    },
    /// Painting recolours existing paint without adding or removing any.
    SetLayerAlphaLock {
        layer_id: u32,
        locked: bool,
    },
}

/// Layer metadata for UI synchronization.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct LayerInfo {
    /// Unique layer ID
    pub id: u32,
    /// Human-readable name
    pub name: String,
    /// Whether the layer is visible
    pub visible: bool,
    /// Layer opacity (0.0-1.0)
    pub opacity: f32,
    /// Whether this is the currently active (painting target) layer
    pub is_active: bool,
    #[serde(default)]
    pub blend_mode: UvLayerBlendMode,
    #[serde(default)]
    pub locked: bool,
    #[serde(default)]
    pub alpha_locked: bool,
}

/// Request to add a paint canvas and enter paint mode.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AddPaintCanvasRequest {
    /// Canvas width in pixels (defaults to 1024)
    pub width: Option<u32>,
    /// Canvas height in pixels (defaults to 1024)
    pub height: Option<u32>,
}

/// Backend-owned brush settings. Size is the full-pressure diameter in canvas pixels.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct PaintBrushSettings {
    pub preset_id: u32,
    pub customized: bool,
    pub color: [f32; 4],
    pub size: f32,
    pub opacity: f32,
    pub hardness: f32,
    pub spacing: f32,
    pub blend_mode: BlendMode,
    #[serde(default)]
    pub dynamics: PaintDynamics,
    #[serde(default)]
    pub tools: PaintToolSettings,
}

/// Supported preset metadata; frontends must not invent unsupported tip types.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PaintBrushPresetInfo {
    pub id: u32,
    pub name: String,
}

/// Sample stroke of one brush.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BrushPreview {
    pub id: u32,
    /// Coverage row by row from the top left, two hexadecimal digits a pixel.
    pub coverage: String,
}

/// UV target commands are separate from source Canvas layer commands.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
pub enum UvLayerBlendMode {
    #[default]
    Normal,
    Multiply,
    Screen,
    Overlay,
    Darken,
    Lighten,
    ColorDodge,
    ColorBurn,
    HardLight,
    SoftLight,
    Difference,
    Exclusion,
    Add,
    Subtract,
    Hue,
    Saturation,
    Color,
    Luminosity,
}

impl UvLayerBlendMode {
    /// Menu order.
    pub const ALL: [UvLayerBlendMode; 18] = [
        Self::Normal,
        Self::Darken,
        Self::Multiply,
        Self::ColorBurn,
        Self::Subtract,
        Self::Lighten,
        Self::Screen,
        Self::ColorDodge,
        Self::Add,
        Self::Overlay,
        Self::SoftLight,
        Self::HardLight,
        Self::Difference,
        Self::Exclusion,
        Self::Hue,
        Self::Saturation,
        Self::Color,
        Self::Luminosity,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::Normal => "Normal",
            Self::Multiply => "Multiply",
            Self::Screen => "Screen",
            Self::Overlay => "Overlay",
            Self::Darken => "Darken",
            Self::Lighten => "Lighten",
            Self::ColorDodge => "Color dodge",
            Self::ColorBurn => "Color burn",
            Self::HardLight => "Hard light",
            Self::SoftLight => "Soft light",
            Self::Difference => "Difference",
            Self::Exclusion => "Exclusion",
            Self::Add => "Add",
            Self::Subtract => "Subtract",
            Self::Hue => "Hue",
            Self::Saturation => "Saturation",
            Self::Color => "Color",
            Self::Luminosity => "Luminosity",
        }
    }
}

/// One entry of the blend-mode menu.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BlendModeInfo {
    pub mode: UvLayerBlendMode,
    pub label: String,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
pub enum UvLayerPaintTarget {
    #[default]
    Color,
    Mask,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum UvLayerCommand {
    SelectReceiver {
        mesh_id: u32,
    },
    Enable,
    Create {
        name: String,
    },
    Duplicate {
        layer_id: u32,
    },
    Delete {
        layer_id: u32,
    },
    Select {
        layer_id: u32,
    },
    Rename {
        layer_id: u32,
        name: String,
    },
    Reorder {
        layer_id: u32,
        new_index: usize,
    },
    Visible {
        layer_id: u32,
        visible: bool,
    },
    Opacity {
        layer_id: u32,
        opacity: f32,
    },
    Lock {
        layer_id: u32,
        locked: bool,
    },
    AlphaLock {
        layer_id: u32,
        locked: bool,
    },
    /// Combine a layer with the one below it.
    MergeDown {
        layer_id: u32,
    },
    BlendMode {
        layer_id: u32,
        mode: UvLayerBlendMode,
    },
    AddMask {
        layer_id: u32,
    },
    RemoveMask {
        layer_id: u32,
    },
    MaskEnabled {
        layer_id: u32,
        enabled: bool,
    },
    PaintTarget {
        layer_id: u32,
        target: UvLayerPaintTarget,
    },
    Undo,
    Redo,
    /// Materials and masks that fill a layer by themselves.
    Live {
        command: super::LiveLayerCommand,
    },
}
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct UvLayerInfo {
    pub id: u32,
    pub name: String,
    pub visible: bool,
    pub opacity: f32,
    pub locked: bool,
    #[serde(default)]
    pub alpha_locked: bool,
    pub is_active: bool,
    #[serde(default)]
    pub blend_mode: UvLayerBlendMode,
    #[serde(default)]
    pub has_mask: bool,
    #[serde(default)]
    pub mask_enabled: bool,
    #[serde(default)]
    pub paint_target: UvLayerPaintTarget,
    /// Present when something fills the layer or its mask by itself.
    #[serde(default)]
    pub live: Option<super::LiveLayerInfo>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct UvReceiverInfo {
    pub mesh_id: u32,
    pub name: String,
    pub layered: bool,
}
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct UvLayerState {
    pub receivers: Vec<UvReceiverInfo>,
    pub receiver: Option<u32>,
    pub enabled: bool,
    /// Texture width and height in pixels.
    #[serde(default)]
    pub size: [u32; 2],
    /// Whether the object has sculpted levels finer than the one shown.
    #[serde(default)]
    pub finer_levels: bool,
    pub layers: Vec<UvLayerInfo>,
    pub can_undo: bool,
    pub can_redo: bool,
    pub active: bool,
    #[serde(default)]
    pub projection_preview: bool,
    pub conflicted: bool,
    pub notice: Option<String>,
}
