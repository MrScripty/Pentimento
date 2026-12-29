//! Paint tools, brush tips and whole-layer operations.
//!
//! As with sculpting, the catalog lives here: every frontend shows the same
//! tools, names and explanations, and none invents one the engine lacks.
use serde::{Deserialize, Serialize};

use super::UvLayerBlendMode;

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub enum PaintTool {
    #[default]
    Brush,
    Eraser,
    Smudge,
    Blur,
    Sharpen,
    Clone,
    Dodge,
    Burn,
    Fill,
    Gradient,
    Picker,
}

/// Sections of the tool strip.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum PaintToolGroup {
    Paint,
    Retouch,
    Fill,
    Sample,
}

/// One entry of the tool strip.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PaintToolInfo {
    pub tool: PaintTool,
    pub label: String,
    pub hint: String,
    pub group: PaintToolGroup,
    /// Letter that selects the tool while painting.
    pub shortcut: Option<String>,
    /// Outline as SVG path data in a 24 by 24 box; see `tool_icons`.
    pub icon: String,
}

impl PaintTool {
    pub const STRIP: [PaintTool; 11] = [
        Self::Brush,
        Self::Eraser,
        Self::Smudge,
        Self::Blur,
        Self::Sharpen,
        Self::Clone,
        Self::Dodge,
        Self::Burn,
        Self::Fill,
        Self::Gradient,
        Self::Picker,
    ];

    /// Lays dabs along the pointer's path.
    pub fn is_brush(self) -> bool {
        !matches!(self, Self::Fill | Self::Gradient | Self::Picker)
    }
    /// Lays the chosen colour, as opposed to changing what is already there.
    pub fn uses_color(self) -> bool {
        matches!(self, Self::Brush | Self::Fill | Self::Gradient)
    }

    pub fn info(self) -> PaintToolInfo {
        use PaintToolGroup::{Fill, Paint, Retouch, Sample};
        let (label, hint, group, shortcut) = match self {
            Self::Brush => (
                "Brush",
                "Paint with the current color. Shift-click draws a straight line.",
                Paint,
                "B",
            ),
            Self::Eraser => ("Eraser", "Remove paint from the active layer.", Paint, "E"),
            Self::Smudge => ("Smudge", "Drag wet paint along the stroke.", Retouch, "S"),
            Self::Blur => ("Blur", "Soften detail under the brush.", Retouch, "J"),
            Self::Sharpen => ("Sharpen", "Bring out detail under the brush.", Retouch, "K"),
            Self::Clone => (
                "Clone",
                "Copy paint from elsewhere. Ctrl-click sets where it is copied from.",
                Retouch,
                "C",
            ),
            Self::Dodge => ("Dodge", "Lighten what is already painted.", Retouch, "O"),
            Self::Burn => ("Burn", "Darken what is already painted.", Retouch, "U"),
            Self::Fill => (
                "Fill",
                "Click to fill an area with the current color.",
                Fill,
                "F",
            ),
            Self::Gradient => (
                "Gradient",
                "Drag to blend from the current color to the second one.",
                Fill,
                "G",
            ),
            Self::Picker => (
                "Pick color",
                "Click to take a color from the picture. Hold Alt for this with any tool.",
                Sample,
                "I",
            ),
        };
        PaintToolInfo {
            tool: self,
            label: label.into(),
            hint: hint.into(),
            group,
            shortcut: Some(shortcut.into()),
            icon: self.icon().into(),
        }
    }
}

/// Built-in brush tips.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
pub enum PaintTip {
    #[default]
    Round,
    Square,
    Bristle,
    Chalk,
    Charcoal,
    Sponge,
    Cloud,
    Spray,
    Splatter,
}

/// One entry of the tip menu.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PaintTipInfo {
    pub tip: PaintTip,
    pub label: String,
}

impl PaintTip {
    pub const ALL: [PaintTip; 9] = [
        Self::Round,
        Self::Square,
        Self::Bristle,
        Self::Chalk,
        Self::Charcoal,
        Self::Sponge,
        Self::Cloud,
        Self::Spray,
        Self::Splatter,
    ];
    pub fn name(self) -> &'static str {
        match self {
            Self::Round => "Round",
            Self::Square => "Square",
            Self::Bristle => "Bristle",
            Self::Chalk => "Chalk",
            Self::Charcoal => "Charcoal",
            Self::Sponge => "Sponge",
            Self::Cloud => "Clouds",
            Self::Spray => "Spray",
            Self::Splatter => "Splatter",
        }
    }
    pub fn info(self) -> PaintTipInfo {
        PaintTipInfo {
            tip: self,
            label: self.name().into(),
        }
    }
}

/// How the brush varies along a stroke. Fractions run from 0 to 1.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct PaintDynamics {
    pub tip: PaintTip,
    /// Paint laid by each dab. Opacity limits what the whole stroke lays.
    pub flow: f32,
    /// Degrees.
    pub angle: f32,
    /// Turn the tip with the stroke.
    pub follow_path: bool,
    /// Height of the tip as a share of its width.
    pub roundness: f32,
    pub size_jitter: f32,
    pub flow_jitter: f32,
    pub angle_jitter: f32,
    pub color_jitter: f32,
    /// Sideways spread in brush diameters, 0 to 4.
    pub scatter: f32,
    pub pressure_size: bool,
    pub pressure_flow: bool,
    /// Strength of the paper texture fixed to the painted surface.
    pub grain: f32,
    /// Size of that texture: pixels on a canvas, centimetres on an object.
    pub grain_scale: f32,
}

impl Default for PaintDynamics {
    fn default() -> Self {
        Self {
            tip: PaintTip::Round,
            flow: 1.0,
            angle: 0.0,
            follow_path: false,
            roundness: 1.0,
            size_jitter: 0.0,
            flow_jitter: 0.0,
            angle_jitter: 0.0,
            color_jitter: 0.0,
            scatter: 0.0,
            pressure_size: true,
            pressure_flow: false,
            grain: 0.0,
            grain_scale: 4.0,
        }
    }
}

/// Surface properties laid with the colour on an object. `None` leaves a
/// property as it is.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct PaintMaterial {
    pub color: bool,
    pub roughness: Option<f32>,
    pub metallic: Option<f32>,
    /// Centimetres added to the surface; negative digs in. While it is set, tools
    /// that soften, smear or copy paint do the same to height.
    #[serde(default)]
    pub height: Option<f32>,
    /// Bring the surface to `height` instead of adding it.
    #[serde(default)]
    pub level: bool,
}

/// Greatest height a stroke can lay, in centimetres.
pub const PAINT_HEIGHT_LIMIT: f32 = 100.0;

impl Default for PaintMaterial {
    fn default() -> Self {
        Self {
            color: true,
            roughness: None,
            metallic: None,
            height: None,
            level: false,
        }
    }
}

/// Changes to the height painted on the active layer.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub enum PaintHeightEdit {
    /// Raise bright paint by up to this many centimetres; dark paint stays low.
    FromColor { height: f32 },
    /// Multiply by a factor; -1 turns bumps into dents.
    Scale { factor: f32 },
    /// Radius in pixels.
    Smooth { radius: f32 },
    /// The detail that the sculpted levels above the shown one add to it.
    FromSculpt,
    /// Make the layer flat again.
    Clear,
}

/// What a click with the Fill tool covers.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
pub enum PaintFillArea {
    /// The connected area of similar colour.
    #[default]
    Similar,
    /// The whole layer, or the whole object.
    Everything,
    /// One flat side of the object.
    Face,
    /// The connected part of the object, however it is unwrapped.
    Part,
    /// One island of the UV layout.
    Island,
}

impl PaintFillArea {
    pub const ALL: [PaintFillArea; 5] = [
        Self::Similar,
        Self::Everything,
        Self::Face,
        Self::Part,
        Self::Island,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::Similar => "Similar color",
            Self::Everything => "Everything",
            Self::Face => "Flat side",
            Self::Part => "Separate part",
            Self::Island => "UV island",
        }
    }
    /// Offered on a canvas, which has no geometry.
    pub fn on_canvas(self) -> bool {
        matches!(self, Self::Similar | Self::Everything)
    }
}

/// One entry of the fill-area menu.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PaintFillAreaInfo {
    pub area: PaintFillArea,
    pub label: String,
    pub on_canvas: bool,
}

/// Settings of the Fill and Gradient tools.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct PaintFillSettings {
    pub area: PaintFillArea,
    /// Most difference that still counts as the same colour.
    pub tolerance: f32,
    /// Judge colours by the whole picture instead of the active layer.
    pub sample_all: bool,
    pub radial: bool,
    /// Fade the gradient to nothing instead of to the second colour.
    pub fade: bool,
}

impl Default for PaintFillSettings {
    fn default() -> Self {
        Self {
            area: PaintFillArea::Similar,
            tolerance: 0.1,
            sample_all: false,
            radial: false,
            fade: false,
        }
    }
}

/// Settings of the painting tools that no brush preset holds.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct PaintToolSettings {
    pub tool: PaintTool,
    /// Second colour, for gradients and quick swapping.
    pub secondary: [f32; 4],
    /// How the brush mixes with what is on the layer.
    pub blend: UvLayerBlendMode,
    /// Mirror strokes. An object has X, Y and Z; a canvas uses X and Y.
    pub symmetry: [bool; 3],
    /// Distance the brush trails the pointer, 0 to 1, for steady lines.
    pub stabilizer: f32,
    pub fill: PaintFillSettings,
    pub material: PaintMaterial,
    /// The Clone tool knows where to copy from.
    pub clone_source: bool,
}

/// Colour adjustments and filters for the active layer or its mask.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub enum PaintFilter {
    Invert,
    /// Both from -1 to 1.
    BrightnessContrast {
        brightness: f32,
        contrast: f32,
    },
    /// Hue in degrees; the others from -1 to 1.
    HueSaturation {
        hue: f32,
        saturation: f32,
        lightness: f32,
    },
    /// Input black and white points, and a midtone gamma.
    Levels {
        black: f32,
        white: f32,
        gamma: f32,
    },
    /// Radius in pixels.
    Blur {
        radius: f32,
    },
    Sharpen {
        amount: f32,
        radius: f32,
    },
    /// Size in pixels.
    Noise {
        amount: f32,
        size: f32,
    },
    Posterize {
        steps: u32,
    },
}

/// Shape-aware coverage of an object, for worn edges, dirt, dust and the like.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
pub enum SurfaceMaskKind {
    /// Outward edges and ridges.
    #[default]
    Edges,
    /// Creases, corners and hollows.
    Cavities,
    /// Sides that face up.
    Top,
    /// From the bottom of the object to its top.
    Height,
    /// Scattered patches.
    Noise,
}

impl SurfaceMaskKind {
    pub const ALL: [SurfaceMaskKind; 5] = [
        Self::Edges,
        Self::Cavities,
        Self::Top,
        Self::Height,
        Self::Noise,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::Edges => "Edge wear",
            Self::Cavities => "Dirt in creases",
            Self::Top => "Dust from above",
            Self::Height => "Bottom to top",
            Self::Noise => "Patches",
        }
    }
}

/// One entry of the surface-mask menu.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SurfaceMaskInfo {
    pub kind: SurfaceMaskKind,
    pub label: String,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct SurfaceMaskSettings {
    pub kind: SurfaceMaskKind,
    /// Reach of the effect in centimetres; patch size for `Noise`.
    pub size: f32,
    /// How much is covered, 0 to 1.
    pub amount: f32,
    /// Hardness of the transition, 0 to 1.
    pub contrast: f32,
    /// Irregularity mixed into the border, 0 to 1.
    pub breakup: f32,
    pub invert: bool,
}

impl Default for SurfaceMaskSettings {
    fn default() -> Self {
        Self {
            kind: SurfaceMaskKind::Edges,
            size: 3.0,
            amount: 0.5,
            contrast: 0.5,
            breakup: 0.4,
            invert: false,
        }
    }
}

/// Operations on the whole active layer. Each is one undo step.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub enum PaintOperation {
    /// Remove everything from the layer.
    Clear,
    /// Cover the layer with the current colour.
    FillLayer,
    Filter {
        filter: PaintFilter,
    },
    /// Lay the current colour where the object's shape asks for it.
    FillSurface {
        mask: SurfaceMaskSettings,
    },
    /// Give the active layer a mask that follows the object's shape.
    MaskSurface {
        mask: SurfaceMaskSettings,
    },
    /// Resample every layer and its base image. Size is the longest side in pixels.
    Resize {
        size: u32,
    },
    /// Rework the height of the active layer.
    Height {
        edit: PaintHeightEdit,
    },
}

impl PaintOperation {
    /// Scale the longest side to the requested number of texels. The shorter
    /// side rounds down, retaining at least one pixel.
    pub fn texture_size([width, height]: [u32; 2], size: u32) -> [u32; 2] {
        let longest = width.max(height);
        if size == 0 || longest == 0 {
            return [0, 0];
        }
        [width, height].map(|v| (u64::from(v) * u64::from(size) / u64::from(longest)).max(1) as u32)
    }

    /// A custom edge length must be a positive decimal integer.
    pub fn custom_size(text: &str, current: [u32; 2]) -> Option<u32> {
        let text = text.trim();
        if !text.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let size = text.parse().ok()?;
        (size > 0 && size != current[0].max(current[1])).then_some(size)
    }
}

/// Quick choices for the longest side of painted objects.
pub const PAINT_TEXTURE_SIZES: [u32; 4] = [512, 1024, 2048, 4096];
