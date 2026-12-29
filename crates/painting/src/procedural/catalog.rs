//! Every node and mask an artist can use: names, settings, ranges and sockets.
//!
//! This table is the only description of them. Documents are checked against it,
//! the compiler reads settings through it, and interfaces draw their menus and
//! controls from it, so none of them can offer something another lacks.

use serde::{Deserialize, Serialize};

use super::document::RampStop;

/// What travels along a link. A value, a colour and a vector can be joined to each
/// other: a value makes a grey, and a colour gives its brightness. A surface joins only
/// a surface.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum SocketType {
    Value,
    Color,
    Vector,
    /// Everything about how a material takes light, together.
    Surface,
}

impl SocketType {
    /// Whether a link may lead from this output to `input`.
    pub fn joins(self, input: Self) -> bool {
        (self == Self::Surface) == (input == Self::Surface)
    }
}

/// The control of a setting, with its limits and what it starts as.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub enum Control {
    Number {
        min: f32,
        max: f32,
        step: f32,
        /// Above 1, small values get more of the slider.
        power: f32,
        unit: &'static str,
        start: f32,
    },
    /// Linear red, green and blue.
    Color {
        start: [f32; 3],
    },
    Vector {
        min: f32,
        max: f32,
        step: f32,
        unit: &'static str,
        start: [f32; 3],
    },
    Toggle {
        start: bool,
    },
    Choice {
        options: &'static [ChoiceOption],
        start: &'static str,
    },
    Ramp {
        start: &'static [RampStop],
    },
    Seed,
    /// Takes the named property of the surface until something is linked.
    Surface {
        label: &'static str,
    },
    /// Has no value of its own. The label says what counts until something is linked.
    Link {
        label: &'static str,
    },
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct ChoiceOption {
    pub value: &'static str,
    pub label: &'static str,
}

/// One setting, which may also be an input socket.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Setting {
    pub key: &'static str,
    pub label: &'static str,
    pub hint: &'static str,
    pub control: Control,
    /// Present when the setting can be linked.
    pub socket: Option<SocketType>,
    /// Only used while another setting has one of these choices.
    pub when: Option<Condition>,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Condition {
    pub key: &'static str,
    pub is: &'static [&'static str],
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Output {
    pub key: &'static str,
    pub label: &'static str,
    pub socket: SocketType,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum NodeGroup {
    Surface,
    Paint,
    Noise,
    Pattern,
    Color,
    Math,
    Place,
    Output,
    Shading,
}

impl NodeGroup {
    pub const ALL: [(Self, &'static str); 9] = [
        (Self::Surface, "Surface"),
        (Self::Paint, "Paint"),
        (Self::Noise, "Noise"),
        (Self::Pattern, "Patterns"),
        (Self::Color, "Color"),
        (Self::Math, "Math"),
        (Self::Place, "Placement"),
        (Self::Shading, "Shading"),
        (Self::Output, "Output"),
    ];
}

/// Everything a material graph can be made of.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum NodeKind {
    Material,
    Position,
    Normal,
    Direction,
    Curvature,
    Occlusion,
    Thickness,
    Height,
    Facing,
    Light,
    Random,
    Value,
    ColorValue,
    PaintedMask,
    ColorBelow,
    Noise,
    Cells,
    WhiteNoise,
    Streaks,
    Wood,
    Veins,
    Stripes,
    Checker,
    Bricks,
    Tiles,
    Dots,
    Scratches,
    Ramp,
    Mix,
    HueSaturation,
    Levels,
    Split,
    Join,
    Math,
    VectorMath,
    MapRange,
    MixValues,
    HeightBlend,
    Mapping,
    Warp,
    StandardSurface,
    SkinSurface,
    LeafSurface,
    GlassSurface,
    ClearCoatSurface,
    GlowSurface,
    VelvetSurface,
    MixSurfaces,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct NodeInfo {
    pub kind: NodeKind,
    pub label: &'static str,
    pub hint: &'static str,
    pub group: NodeGroup,
    pub inputs: &'static [Setting],
    pub outputs: &'static [Output],
}

/// What a mask of the stack looks at.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MaskKind {
    Edges,
    Cavities,
    Facing,
    Occlusion,
    Thickness,
    Light,
    Height,
    Noise,
    Cells,
    Scratches,
    Painted,
    Graph,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct MaskInfo {
    pub kind: MaskKind,
    pub label: &'static str,
    pub hint: &'static str,
    pub settings: &'static [Setting],
}

/// The whole table, as sent to an interface.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Catalog {
    pub groups: Vec<(NodeGroup, &'static str)>,
    pub nodes: &'static [NodeInfo],
    pub masks: &'static [MaskInfo],
    /// Settings every mask has: how it is shaped, then how it joins those below.
    pub mask_shape: &'static [Setting],
    /// Older renderers can advertise a finite limit. This engine follows available storage.
    pub max_nodes: Option<usize>,
    pub max_masks: Option<usize>,
}

pub fn catalog() -> Catalog {
    Catalog {
        groups: NodeGroup::ALL.to_vec(),
        nodes: NODES,
        masks: MASKS,
        mask_shape: MASK_SHAPE,
        max_nodes: None,
        max_masks: None,
    }
}

impl NodeKind {
    pub fn info(self) -> &'static NodeInfo {
        // The table is short and only read while a document is checked or compiled.
        let found = NODES.iter().find(|n| n.kind == self);
        found.expect("every node is in the table")
    }
}

impl MaskKind {
    pub fn info(self) -> &'static MaskInfo {
        let found = MASKS.iter().find(|m| m.kind == self);
        found.expect("every mask is in the table")
    }
}

// How the tables below are written.

const fn setting(key: &'static str, label: &'static str, control: Control) -> Setting {
    let socket = match control {
        Control::Number { .. } => Some(SocketType::Value),
        Control::Color { .. } => Some(SocketType::Color),
        Control::Vector { .. } | Control::Surface { .. } => Some(SocketType::Vector),
        Control::Link { .. } => Some(SocketType::Surface),
        _ => None,
    };
    Setting {
        key,
        label,
        hint: "",
        control,
        socket,
        when: None,
    }
}

const fn number(
    key: &'static str,
    label: &'static str,
    [min, max]: [f32; 2],
    step: f32,
    start: f32,
) -> Setting {
    let control = Control::Number {
        min,
        max,
        step,
        power: 1.0,
        unit: "",
        start,
    };
    setting(key, label, control)
}

/// From 0 to 1.
const fn share(key: &'static str, label: &'static str, start: f32) -> Setting {
    number(key, label, [0.0, 1.0], 0.01, start)
}

const MOST_CENTIMETRES: f32 = 10_000.0;

/// A length on the object.
const fn length(key: &'static str, label: &'static str, start: f32) -> Setting {
    let control = Control::Number {
        min: 0.01,
        max: MOST_CENTIMETRES,
        step: 0.01,
        power: 5.0,
        unit: "cm",
        start,
    };
    setting(key, label, control)
}

/// A length that may be nothing.
const fn reach(key: &'static str, label: &'static str, start: f32) -> Setting {
    let control = Control::Number {
        min: 0.0,
        max: MOST_CENTIMETRES,
        step: 0.01,
        power: 5.0,
        unit: "cm",
        start,
    };
    setting(key, label, control)
}

/// The longest way through a material that is worked out, in centimetres.
pub(super) const MOST_DEPTH: f32 = 100.0;

/// How far light goes inside a material.
const fn depth(key: &'static str, label: &'static str, start: f32) -> Setting {
    let control = Control::Number {
        min: 0.0,
        max: MOST_DEPTH,
        step: 0.01,
        power: 4.0,
        unit: "cm",
        start,
    };
    setting(key, label, control)
}

/// A whole surface, which only a link can give.
const fn surface(key: &'static str, label: &'static str, until: &'static str) -> Setting {
    setting(key, label, Control::Link { label: until })
}

const fn color(key: &'static str, label: &'static str, start: [f32; 3]) -> Setting {
    setting(key, label, Control::Color { start })
}

const fn vector(
    key: &'static str,
    label: &'static str,
    [min, max]: [f32; 2],
    unit: &'static str,
    start: [f32; 3],
) -> Setting {
    let control = Control::Vector {
        min,
        max,
        step: 0.01,
        unit,
        start,
    };
    setting(key, label, control)
}

const fn toggle(key: &'static str, label: &'static str, start: bool) -> Setting {
    setting(key, label, Control::Toggle { start })
}

const fn choice(
    key: &'static str,
    label: &'static str,
    options: &'static [ChoiceOption],
    start: &'static str,
) -> Setting {
    setting(key, label, Control::Choice { options, start })
}

/// A literal, so that lists of them can stand directly in the tables.
macro_rules! option {
    ($value:literal, $label:literal) => {
        ChoiceOption {
            value: $value,
            label: $label,
        }
    };
}

const SEED: Setting = setting("seed", "Variation", Control::Seed);
const POSITION: Setting = setting(
    "position",
    "Position",
    Control::Surface {
        label: "Place on the object",
    },
);
const NORMAL: Setting = setting(
    "normal",
    "Direction of the surface",
    Control::Surface {
        label: "Smooth surface",
    },
);

impl Setting {
    const fn hint(self, hint: &'static str) -> Self {
        Self { hint, ..self }
    }
    /// Not a socket: changing it means work that cannot differ from texel to texel.
    const fn fixed(self) -> Self {
        Self {
            socket: None,
            ..self
        }
    }
    const fn when(self, key: &'static str, is: &'static [&'static str]) -> Self {
        Self {
            when: Some(Condition { key, is }),
            ..self
        }
    }
    const fn unit(self, new: &'static str) -> Self {
        let Control::Number {
            min,
            max,
            step,
            power,
            start,
            ..
        } = self.control
        else {
            panic!("only numbers have a unit");
        };
        let control = Control::Number {
            min,
            max,
            step,
            power,
            unit: new,
            start,
        };
        Self { control, ..self }
    }
}

const fn output(key: &'static str, label: &'static str, socket: SocketType) -> Output {
    Output { key, label, socket }
}
const VALUE: Output = output("value", "Value", SocketType::Value);
const COLOR: Output = output("color", "Color", SocketType::Color);
const VECTOR: Output = output("vector", "Vector", SocketType::Vector);
const SURFACE: Output = output("surface", "Surface", SocketType::Surface);
const EACH: Output = output("random", "Random by piece", SocketType::Value);

const AXES: &[ChoiceOption] = &[option!("X", "X"), option!("Y", "Y"), option!("Z", "Z")];
const SPACES: &[ChoiceOption] = &[
    option!("World", "The scene"),
    option!("Object", "The object"),
];
const DIRECTIONS: &[ChoiceOption] = &[
    option!("Around", "Around an axis"),
    option!("Along", "Along an axis"),
    option!("Across", "Across the texture"),
    option!("Up", "Up the texture"),
    option!("Ridges", "Along ridges and grooves"),
];
const PROJECTIONS: &[ChoiceOption] = &[
    option!("Box", "From all sides"),
    option!("X", "Along X"),
    option!("Y", "Along Y"),
    option!("Z", "Along Z"),
    option!("Flat", "As linked"),
];
const LIGHTS: &[ChoiceOption] = &[
    option!("Sun", "The scene's sun"),
    option!("Direction", "A direction"),
    option!("Point", "A point"),
];
const PIECES: &[ChoiceOption] = &[
    option!("Part", "Separate parts"),
    option!("Island", "UV islands"),
    option!("Object", "Objects"),
];
const BLENDS: &[ChoiceOption] = &[
    option!("Normal", "Normal"),
    option!("Multiply", "Multiply"),
    option!("Screen", "Screen"),
    option!("Overlay", "Overlay"),
    option!("Darken", "Darken"),
    option!("Lighten", "Lighten"),
    option!("ColorDodge", "Color dodge"),
    option!("ColorBurn", "Color burn"),
    option!("HardLight", "Hard light"),
    option!("SoftLight", "Soft light"),
    option!("Difference", "Difference"),
    option!("Exclusion", "Exclusion"),
    option!("Add", "Add"),
    option!("Subtract", "Subtract"),
    option!("Hue", "Hue"),
    option!("Saturation", "Saturation"),
    option!("Color", "Color"),
    option!("Luminosity", "Luminosity"),
];
const MASK_BLENDS: &[ChoiceOption] = &[
    option!("Multiply", "Multiply"),
    option!("Add", "Add"),
    option!("Subtract", "Subtract"),
    option!("Lighten", "Lighten"),
    option!("Darken", "Darken"),
    option!("Screen", "Screen"),
    option!("Overlay", "Overlay"),
    option!("Difference", "Difference"),
    option!("Replace", "Replace"),
];

const REFLECTIONS: Setting = share("reflections", "Reflections", 0.5)
    .hint("How strongly the surface mirrors what is around it. 0.5 suits almost everything.");

const OCCLUSION_REACH: Setting = length("reach", "Reach", 20.0)
    .fixed()
    .hint("How far away other surfaces still count.");
const LIGHT_FROM: Setting = choice("from", "Light from", LIGHTS, "Sun");
const LIGHT_DIRECTION: Setting = vector(
    "direction",
    "Towards the light",
    [-1.0, 1.0],
    "",
    [0.4, 0.8, 0.4],
)
.fixed()
.when("from", &["Direction"]);
const LIGHT_POINT: Setting = vector(
    "point",
    "Place of the light",
    [-MOST_CENTIMETRES, MOST_CENTIMETRES],
    "cm",
    [100.0, 200.0, 100.0],
)
.fixed()
.when("from", &["Point"]);
const LIGHT_SPACE: Setting =
    choice("space", "Measured in", SPACES, "World").when("from", &["Direction", "Point"]);
const LIGHT_WRAP: Setting =
    share("wrap", "Reach around", 0.0).hint("Lets light creep past the edge of the lit side.");
const LIGHT_SHADOWS: Setting = toggle("shadows", "Cast shadows", true);
const LIGHT_SOFTNESS: Setting = number("softness", "Shadow softness", [0.0, 45.0], 0.5, 4.0)
    .unit("°")
    .fixed()
    .when("shadows", &["true"]);

const FACING_DIRECTION: Setting =
    vector("direction", "Direction", [-1.0, 1.0], "", [0.0, 1.0, 0.0]);
const FACING_ANGLE: Setting = number("angle", "Angle", [1.0, 180.0], 1.0, 90.0)
    .unit("°")
    .hint("Widest angle from the direction that still counts.");
const FACING_SOFTNESS: Setting = share("softness", "Softness", 1.0);

const DETAIL: Setting =
    number("detail", "Detail", [1.0, 12.0], 0.1, 5.0).hint("How many finer layers are added.");
const ROUGHNESS: Setting =
    share("roughness", "Roughness", 0.5).hint("Strength of the finer layers.");

pub static NODES: &[NodeInfo] = &[
    NodeInfo {
        kind: NodeKind::Material,
        label: "Material",
        hint: "What the layer is filled with. A graph has one.",
        group: NodeGroup::Output,
        inputs: &[
            surface("surface", "Surface", "The settings below").hint(
                "A node from Shading. It gives the color, the roughness and the metal instead of the settings below.",
            ),
            toggle("lay_color", "Fill the color", true),
            color("color", "Color", [0.5, 0.5, 0.5]).when("lay_color", &["true"]),
            toggle("lay_roughness", "Fill the roughness", true),
            share("roughness", "Roughness", 0.5).when("lay_roughness", &["true"]),
            toggle("lay_metallic", "Fill the metal", true),
            share("metallic", "Metal", 0.0).when("lay_metallic", &["true"]),
            toggle("lay_height", "Fill the height", false),
            number("height", "Height", [-1.0, 1.0], 0.01, 0.0).when("lay_height", &["true"]),
            reach("depth", "Height of 1", 0.5)
                .fixed()
                .when("lay_height", &["true"]),
            share("mask", "Mask", 1.0).hint("Where the layer shows."),
        ],
        outputs: &[],
    },
    NodeInfo {
        kind: NodeKind::Position,
        label: "Position",
        hint: "Where each point of the surface lies.",
        group: NodeGroup::Surface,
        inputs: &[],
        outputs: &[
            output("object", "On the object", SocketType::Vector),
            output("world", "In the scene", SocketType::Vector),
            output("box", "Within its box", SocketType::Vector),
            output("uv", "On the texture", SocketType::Vector),
        ],
    },
    NodeInfo {
        kind: NodeKind::Normal,
        label: "Normal",
        hint: "Which way the surface faces.",
        group: NodeGroup::Surface,
        inputs: &[
            choice("space", "Measured in", SPACES, "World"),
            toggle("flat", "Flat sides", false).hint("Ignores smooth shading."),
        ],
        outputs: &[VECTOR],
    },
    NodeInfo {
        kind: NodeKind::Direction,
        label: "Surface direction",
        hint: "A direction that runs along the surface.",
        group: NodeGroup::Surface,
        inputs: &[
            choice("along", "Runs", DIRECTIONS, "Around"),
            choice("axis", "Axis", AXES, "Y").when("along", &["Around", "Along"]),
        ],
        outputs: &[VECTOR],
    },
    NodeInfo {
        kind: NodeKind::Curvature,
        label: "Edges and creases",
        hint: "Finds ridges, corners and hollows of the shape.",
        group: NodeGroup::Surface,
        inputs: &[length("size", "Reach", 3.0).fixed()],
        outputs: &[
            output("edges", "Edges", SocketType::Value),
            output("cavities", "Creases", SocketType::Value),
            output("curvature", "Both, 0.5 is flat", SocketType::Value),
        ],
    },
    NodeInfo {
        kind: NodeKind::Occlusion,
        label: "Hidden corners",
        hint: "Places that little light from the surroundings reaches.",
        group: NodeGroup::Surface,
        inputs: &[OCCLUSION_REACH],
        outputs: &[
            output("hidden", "Hidden", SocketType::Value),
            output("open", "Open", SocketType::Value),
        ],
    },
    NodeInfo {
        kind: NodeKind::Thickness,
        label: "Thickness",
        hint: "How much of the object lies beneath the surface.",
        group: NodeGroup::Surface,
        inputs: &[length("reach", "Counts as thick", 20.0).fixed()],
        outputs: &[
            output("thick", "Thick", SocketType::Value),
            output("thin", "Thin", SocketType::Value),
        ],
    },
    NodeInfo {
        kind: NodeKind::Height,
        label: "Bottom to top",
        hint: "From one end of the object to the other.",
        group: NodeGroup::Surface,
        inputs: &[
            choice("axis", "Along", AXES, "Y"),
            choice("space", "Measured in", SPACES, "World"),
        ],
        outputs: &[VALUE],
    },
    NodeInfo {
        kind: NodeKind::Facing,
        label: "Facing",
        hint: "Sides that face a direction, such as up.",
        group: NodeGroup::Surface,
        inputs: &[
            FACING_DIRECTION,
            choice("space", "Measured in", SPACES, "World"),
            FACING_ANGLE,
            FACING_SOFTNESS,
            NORMAL,
        ],
        outputs: &[VALUE],
    },
    NodeInfo {
        kind: NodeKind::Light,
        label: "Light",
        hint: "How much a light reaches the surface.",
        group: NodeGroup::Surface,
        inputs: &[
            LIGHT_FROM,
            LIGHT_DIRECTION,
            LIGHT_POINT,
            LIGHT_SPACE,
            LIGHT_WRAP,
            LIGHT_SHADOWS,
            LIGHT_SOFTNESS,
        ],
        outputs: &[VALUE],
    },
    NodeInfo {
        kind: NodeKind::Random,
        label: "Random by part",
        hint: "One value for each part, UV island or object.",
        group: NodeGroup::Surface,
        inputs: &[choice("by", "One for each of", PIECES, "Part"), SEED],
        outputs: &[VALUE, COLOR],
    },
    NodeInfo {
        kind: NodeKind::Value,
        label: "Value",
        hint: "One number for several nodes.",
        group: NodeGroup::Math,
        inputs: &[number("value", "Value", [-100.0, 100.0], 0.01, 0.5).fixed()],
        outputs: &[VALUE],
    },
    NodeInfo {
        kind: NodeKind::ColorValue,
        label: "Color",
        hint: "One color for several nodes.",
        group: NodeGroup::Color,
        inputs: &[color("color", "Color", [0.5, 0.5, 0.5]).fixed()],
        outputs: &[COLOR],
    },
    NodeInfo {
        kind: NodeKind::PaintedMask,
        label: "Painted mask",
        hint: "The mask you paint on this layer by hand.",
        group: NodeGroup::Paint,
        inputs: &[],
        outputs: &[VALUE],
    },
    NodeInfo {
        kind: NodeKind::ColorBelow,
        label: "Color below",
        hint: "What the layers under this one show together.",
        group: NodeGroup::Paint,
        inputs: &[],
        outputs: &[COLOR, output("opacity", "Opacity", SocketType::Value)],
    },
    NodeInfo {
        kind: NodeKind::Noise,
        label: "Noise",
        hint: "Cloudy irregularity in several sizes.",
        group: NodeGroup::Noise,
        inputs: &[
            choice(
                "style",
                "Style",
                &[
                    option!("Soft", "Clouds"),
                    option!("Billowy", "Billows"),
                    option!("Ridged", "Ridges"),
                ],
                "Soft",
            ),
            length("size", "Size", 10.0),
            DETAIL,
            ROUGHNESS,
            number("step", "Finer by", [1.2, 4.0], 0.01, 2.0)
                .hint("How much smaller each finer layer is."),
            number("distortion", "Distortion", [0.0, 10.0], 0.01, 0.0),
            POSITION,
            SEED,
        ],
        outputs: &[VALUE, COLOR],
    },
    NodeInfo {
        kind: NodeKind::Cells,
        label: "Cells",
        hint: "Pebbles, cracks, scales and leather.",
        group: NodeGroup::Noise,
        inputs: &[
            length("size", "Size", 10.0),
            share("jitter", "Irregularity", 1.0),
            choice(
                "shape",
                "Shape",
                &[
                    option!("Round", "Round"),
                    option!("Square", "Square"),
                    option!("Diamond", "Diamond"),
                ],
                "Round",
            ),
            POSITION,
            SEED,
        ],
        outputs: &[
            output("near", "Distance to the middle", SocketType::Value),
            output("second", "Distance to the next", SocketType::Value),
            output("border", "Distance to the border", SocketType::Value),
            EACH,
            output("color", "Color by piece", SocketType::Color),
        ],
    },
    NodeInfo {
        kind: NodeKind::WhiteNoise,
        label: "Grains",
        hint: "An unrelated value for every small cube of space.",
        group: NodeGroup::Noise,
        inputs: &[length("size", "Size", 0.5), POSITION, SEED],
        outputs: &[VALUE, COLOR],
    },
    NodeInfo {
        kind: NodeKind::Streaks,
        label: "Streaks",
        hint: "Noise drawn out along the surface, for brushed metal and hair.",
        group: NodeGroup::Noise,
        inputs: &[
            choice("along", "Runs", DIRECTIONS, "Around"),
            choice("axis", "Axis", AXES, "Y").when("along", &["Around", "Along"]),
            length("size", "Width", 0.4),
            length("length", "Length", 15.0),
            number("detail", "Detail", [1.0, 6.0], 0.1, 2.0),
            SEED,
        ],
        outputs: &[VALUE],
    },
    NodeInfo {
        kind: NodeKind::Wood,
        label: "Wood rings",
        hint: "Yearly rings around a trunk, and fine fibers along it.",
        group: NodeGroup::Pattern,
        inputs: &[
            choice("axis", "Trunk along", AXES, "Y"),
            length("size", "Ring width", 3.0),
            share("distortion", "Unevenness", 0.4),
            share("sharpness", "Sharpness", 0.6),
            POSITION,
            SEED,
        ],
        outputs: &[
            output("rings", "Rings", SocketType::Value),
            output("fibers", "Fibers", SocketType::Value),
        ],
    },
    NodeInfo {
        kind: NodeKind::Veins,
        label: "Marble veins",
        hint: "Thin branching lines through stone.",
        group: NodeGroup::Pattern,
        inputs: &[
            length("size", "Size", 30.0),
            share("width", "Thickness", 0.15),
            share("distortion", "Distortion", 0.6),
            DETAIL,
            POSITION,
            SEED,
        ],
        outputs: &[
            output("veins", "Veins", SocketType::Value),
            output("clouds", "Clouds", SocketType::Value),
        ],
    },
    NodeInfo {
        kind: NodeKind::Stripes,
        label: "Stripes",
        hint: "Repeating bands or waves.",
        group: NodeGroup::Pattern,
        inputs: &[
            choice("axis", "Across", AXES, "Y"),
            choice(
                "shape",
                "Shape",
                &[
                    option!("Sine", "Waves"),
                    option!("Triangle", "Triangles"),
                    option!("Saw", "Saw teeth"),
                    option!("Square", "Bands"),
                ],
                "Sine",
            ),
            length("size", "Size", 5.0),
            share("balance", "Balance", 0.5).when("shape", &["Square"]),
            number("distortion", "Distortion", [0.0, 5.0], 0.01, 0.0),
            POSITION,
            SEED,
        ],
        outputs: &[VALUE],
    },
    NodeInfo {
        kind: NodeKind::Checker,
        label: "Checker",
        hint: "Squares of two kinds in turn.",
        group: NodeGroup::Pattern,
        inputs: &[
            length("size", "Size", 10.0),
            choice("projection", "Projected", PROJECTIONS, "Box"),
            POSITION,
        ],
        outputs: &[VALUE],
    },
    NodeInfo {
        kind: NodeKind::Bricks,
        label: "Bricks",
        hint: "Rows of bricks with joints between them.",
        group: NodeGroup::Pattern,
        inputs: &[
            length("width", "Brick width", 21.0),
            length("height", "Brick height", 7.0),
            reach("joint", "Joint", 1.0),
            reach("bevel", "Rounded edge", 0.6),
            share("uneven", "Unevenness", 0.3),
            share("shift", "Shift of rows", 0.5),
            choice("projection", "Projected", PROJECTIONS, "Box"),
            POSITION,
            SEED,
        ],
        outputs: &[output("bricks", "Bricks", SocketType::Value), EACH],
    },
    NodeInfo {
        kind: NodeKind::Tiles,
        label: "Tiles",
        hint: "Square or six-sided tiles with joints between them.",
        group: NodeGroup::Pattern,
        inputs: &[
            choice(
                "shape",
                "Shape",
                &[option!("Square", "Square"), option!("Hexagon", "Six-sided")],
                "Hexagon",
            ),
            length("size", "Size", 10.0),
            reach("joint", "Joint", 0.5),
            reach("bevel", "Rounded edge", 0.4),
            choice("projection", "Projected", PROJECTIONS, "Box"),
            POSITION,
            SEED,
        ],
        outputs: &[output("tiles", "Tiles", SocketType::Value), EACH],
    },
    NodeInfo {
        kind: NodeKind::Dots,
        label: "Dots",
        hint: "Rivets, studs, holes and spots.",
        group: NodeGroup::Pattern,
        inputs: &[
            length("size", "Distance", 5.0),
            share("radius", "Dot size", 0.6),
            share("jitter", "Scatter", 0.0),
            share("vary", "Different sizes", 0.0),
            share("hardness", "Hardness", 0.5),
            choice("projection", "Projected", PROJECTIONS, "Box"),
            POSITION,
            SEED,
        ],
        outputs: &[output("dots", "Dots", SocketType::Value), EACH],
    },
    NodeInfo {
        kind: NodeKind::Scratches,
        label: "Scratches",
        hint: "Fine lines from wear and handling.",
        group: NodeGroup::Pattern,
        inputs: &[
            length("size", "Length", 12.0),
            length("width", "Width", 0.12),
            share("amount", "Amount", 0.5),
            number("angle", "Main direction", [-180.0, 180.0], 1.0, 0.0).unit("°"),
            share("stray", "In all directions", 1.0),
            share("bend", "Bend", 0.4),
            choice("projection", "Projected", PROJECTIONS, "Box"),
            POSITION,
            SEED,
        ],
        outputs: &[VALUE],
    },
    NodeInfo {
        kind: NodeKind::Ramp,
        label: "Color ramp",
        hint: "Turns a value into colors.",
        group: NodeGroup::Color,
        inputs: &[
            share("value", "Value", 0.5),
            setting(
                "ramp",
                "Colors",
                Control::Ramp {
                    start: &[
                        RampStop {
                            at: 0.0,
                            color: [0.0; 3],
                        },
                        RampStop {
                            at: 1.0,
                            color: [1.0; 3],
                        },
                    ],
                },
            ),
            choice(
                "between",
                "Between colors",
                &[
                    option!("Linear", "Even"),
                    option!("Smooth", "Smooth"),
                    option!("Steps", "Steps"),
                ],
                "Linear",
            ),
        ],
        outputs: &[COLOR],
    },
    NodeInfo {
        kind: NodeKind::Mix,
        label: "Mix colors",
        hint: "Lays one color over another, as layers do.",
        group: NodeGroup::Color,
        inputs: &[
            choice("blend", "Blending", BLENDS, "Normal"),
            share("factor", "Amount", 0.5),
            color("below", "Below", [0.0, 0.0, 0.0]),
            color("above", "Above", [1.0, 1.0, 1.0]),
        ],
        outputs: &[COLOR],
    },
    NodeInfo {
        kind: NodeKind::HueSaturation,
        label: "Hue and saturation",
        hint: "Shifts the colors.",
        group: NodeGroup::Color,
        inputs: &[
            color("color", "Color", [0.5, 0.5, 0.5]),
            number("hue", "Hue", [-180.0, 180.0], 1.0, 0.0).unit("°"),
            number("saturation", "Saturation", [0.0, 3.0], 0.01, 1.0),
            number("brightness", "Brightness", [0.0, 3.0], 0.01, 1.0),
        ],
        outputs: &[COLOR],
    },
    NodeInfo {
        kind: NodeKind::Levels,
        label: "Levels",
        hint: "Sets what counts as black, white and the middle.",
        group: NodeGroup::Color,
        inputs: &[
            color("color", "Color or value", [0.5, 0.5, 0.5]),
            share("black", "Black point", 0.0),
            share("white", "White point", 1.0),
            number("middle", "Midtones", [0.1, 10.0], 0.01, 1.0),
            share("low", "Darkest result", 0.0),
            share("high", "Brightest result", 1.0),
        ],
        outputs: &[COLOR],
    },
    NodeInfo {
        kind: NodeKind::Split,
        label: "Split",
        hint: "Takes a color or vector apart.",
        group: NodeGroup::Math,
        inputs: &[vector(
            "vector",
            "Color or vector",
            [-1000.0, 1000.0],
            "",
            [0.0; 3],
        )],
        outputs: &[
            output("x", "X or red", SocketType::Value),
            output("y", "Y or green", SocketType::Value),
            output("z", "Z or blue", SocketType::Value),
        ],
    },
    NodeInfo {
        kind: NodeKind::Join,
        label: "Join",
        hint: "Puts a color or vector together.",
        group: NodeGroup::Math,
        inputs: &[
            number("x", "X or red", [-1000.0, 1000.0], 0.01, 0.0),
            number("y", "Y or green", [-1000.0, 1000.0], 0.01, 0.0),
            number("z", "Z or blue", [-1000.0, 1000.0], 0.01, 0.0),
        ],
        outputs: &[VECTOR],
    },
    NodeInfo {
        kind: NodeKind::Math,
        label: "Math",
        hint: "Calculates with values.",
        group: NodeGroup::Math,
        inputs: &[
            choice(
                "operation",
                "Operation",
                &[
                    option!("Add", "Add"),
                    option!("Subtract", "Subtract"),
                    option!("Multiply", "Multiply"),
                    option!("Divide", "Divide"),
                    option!("Power", "Power"),
                    option!("Minimum", "Smaller of both"),
                    option!("Maximum", "Larger of both"),
                    option!("Invert", "Invert"),
                    option!("Absolute", "Without sign"),
                    option!("Root", "Square root"),
                    option!("Sine", "Sine"),
                    option!("Fraction", "Fraction"),
                    option!("Floor", "Round down"),
                    option!("Remainder", "Remainder"),
                    option!("Greater", "Is greater"),
                    option!("Less", "Is less"),
                ],
                "Multiply",
            ),
            number("a", "First", [-100.0, 100.0], 0.01, 0.5),
            number("b", "Second", [-100.0, 100.0], 0.01, 0.5).when(
                "operation",
                &[
                    "Add",
                    "Subtract",
                    "Multiply",
                    "Divide",
                    "Power",
                    "Minimum",
                    "Maximum",
                    "Remainder",
                    "Greater",
                    "Less",
                ],
            ),
            toggle("clamp", "Keep from 0 to 1", false),
        ],
        outputs: &[VALUE],
    },
    NodeInfo {
        kind: NodeKind::VectorMath,
        label: "Vector math",
        hint: "Calculates with places and directions.",
        group: NodeGroup::Math,
        inputs: &[
            choice(
                "operation",
                "Operation",
                &[
                    option!("Add", "Add"),
                    option!("Subtract", "Subtract"),
                    option!("Multiply", "Multiply"),
                    option!("Cross", "Cross product"),
                    option!("Dot", "Dot product"),
                    option!("Normalize", "Make length 1"),
                    option!("Length", "Length"),
                    option!("Distance", "Distance"),
                ],
                "Add",
            ),
            vector("a", "First", [-1000.0, 1000.0], "", [0.0; 3]),
            vector("b", "Second", [-1000.0, 1000.0], "", [0.0; 3]).when(
                "operation",
                &["Add", "Subtract", "Multiply", "Cross", "Dot", "Distance"],
            ),
        ],
        outputs: &[VECTOR, VALUE],
    },
    NodeInfo {
        kind: NodeKind::MapRange,
        label: "Map range",
        hint: "Moves values from one range to another.",
        group: NodeGroup::Math,
        inputs: &[
            number("value", "Value", [-100.0, 100.0], 0.01, 0.5),
            number("from_low", "From lowest", [-100.0, 100.0], 0.01, 0.0),
            number("from_high", "From highest", [-100.0, 100.0], 0.01, 1.0),
            number("to_low", "To lowest", [-100.0, 100.0], 0.01, 0.0),
            number("to_high", "To highest", [-100.0, 100.0], 0.01, 1.0),
            choice(
                "curve",
                "Curve",
                &[option!("Linear", "Even"), option!("Smooth", "Eased")],
                "Linear",
            ),
            toggle("clamp", "Stay in the range", true),
        ],
        outputs: &[VALUE],
    },
    NodeInfo {
        kind: NodeKind::MixValues,
        label: "Mix values",
        hint: "Goes from one value to another.",
        group: NodeGroup::Math,
        inputs: &[
            share("factor", "Amount", 0.5),
            number("a", "First", [-100.0, 100.0], 0.01, 0.0),
            number("b", "Second", [-100.0, 100.0], 0.01, 1.0),
        ],
        outputs: &[VALUE],
    },
    NodeInfo {
        kind: NodeKind::HeightBlend,
        label: "Blend by height",
        hint: "Lets one material settle into the hollows of another.",
        group: NodeGroup::Math,
        inputs: &[
            share("amount", "Amount", 0.5),
            share("below", "Height below", 0.5),
            share("above", "Height above", 0.5),
            share("softness", "Softness", 0.2),
        ],
        outputs: &[
            output("mask", "Mask of the upper", SocketType::Value),
            output("height", "Height together", SocketType::Value),
        ],
    },
    NodeInfo {
        kind: NodeKind::Mapping,
        label: "Move, turn, scale",
        hint: "Places a pattern on the object.",
        group: NodeGroup::Place,
        inputs: &[
            POSITION,
            vector(
                "move",
                "Move",
                [-MOST_CENTIMETRES, MOST_CENTIMETRES],
                "cm",
                [0.0; 3],
            ),
            vector("turn", "Turn", [-360.0, 360.0], "°", [0.0; 3]).fixed(),
            vector("scale", "Scale", [0.001, 1000.0], "", [1.0; 3])
                .fixed()
                .hint("Above 1 the pattern gets larger."),
        ],
        outputs: &[VECTOR],
    },
    NodeInfo {
        kind: NodeKind::Warp,
        label: "Warp",
        hint: "Bends any pattern that is linked to it.",
        group: NodeGroup::Place,
        inputs: &[
            POSITION,
            reach("strength", "Strength", 3.0),
            length("size", "Size", 15.0),
            number("detail", "Detail", [1.0, 6.0], 0.1, 2.0),
            SEED,
        ],
        outputs: &[VECTOR],
    },
    NodeInfo {
        kind: NodeKind::StandardSurface,
        label: "Standard",
        hint: "An ordinary surface, such as paint, stone or metal.",
        group: NodeGroup::Shading,
        inputs: &[
            color("color", "Color", [0.5, 0.5, 0.5]),
            share("roughness", "Roughness", 0.5),
            share("metallic", "Metal", 0.0),
            REFLECTIONS,
            share("transmission", "Transmission", 0.0),
            share("coat", "Coat strength", 0.0),
            share("emission", "Emission", 0.0),
            share("sheen", "Sheen", 0.0),
        ],
        outputs: &[SURFACE],
    },
    NodeInfo {
        kind: NodeKind::SkinSurface,
        label: "Skin and wax",
        hint: "Light enters, spreads below the surface and comes out nearby.",
        group: NodeGroup::Shading,
        inputs: &[
            color("color", "Color", [0.6, 0.32, 0.23]),
            share("roughness", "Roughness", 0.45),
            REFLECTIONS,
            share("amount", "Amount", 1.0).hint("How much of the light spreads."),
            depth("reach", "Reach", 1.0).hint("How far light spreads below the surface."),
            color("spread", "Color of the spread light", [1.0, 0.35, 0.2])
                .hint("Light of this color goes farthest. Red goes far in skin."),
            share("glow", "Glow of thin parts", 1.0)
                .hint("How much light from behind shows through thin parts."),
        ],
        outputs: &[SURFACE],
    },
    NodeInfo {
        kind: NodeKind::LeafSurface,
        label: "Thin leaf",
        hint: "A thin sheet that light goes through, such as a leaf, a petal or paper.",
        group: NodeGroup::Shading,
        inputs: &[
            color("color", "Color", [0.09, 0.2, 0.04]),
            share("roughness", "Roughness", 0.5),
            REFLECTIONS,
            share("amount", "Light that goes through", 0.5),
            color("far_side", "Color of that light", [0.28, 0.5, 0.06]),
            depth("thickness", "Thickness", 0.0)
                .hint("For leaves modeled with two sides, how far apart those are."),
        ],
        outputs: &[SURFACE],
    },
    NodeInfo {
        kind: NodeKind::GlassSurface,
        label: "Glass",
        hint: "Refracts light through a tinted surface.",
        group: NodeGroup::Shading,
        inputs: &[
            color("color", "Color", [0.86, 0.95, 1.0]),
            share("roughness", "Roughness", 0.06),
            REFLECTIONS,
            share("amount", "Transmission", 1.0),
        ],
        outputs: &[SURFACE],
    },
    NodeInfo {
        kind: NodeKind::ClearCoatSurface,
        label: "Clear coat",
        hint: "Adds a smooth reflective finish over the base color.",
        group: NodeGroup::Shading,
        inputs: &[
            color("color", "Color", [0.42, 0.05, 0.025]),
            share("roughness", "Roughness", 0.42),
            REFLECTIONS,
            share("amount", "Coat strength", 1.0),
        ],
        outputs: &[SURFACE],
    },
    NodeInfo {
        kind: NodeKind::GlowSurface,
        label: "Glow",
        hint: "Emits light in the surface color.",
        group: NodeGroup::Shading,
        inputs: &[
            color("color", "Color", [1.0, 0.3, 0.05]),
            share("roughness", "Roughness", 0.5),
            REFLECTIONS,
            share("amount", "Emission", 1.0),
        ],
        outputs: &[SURFACE],
    },
    NodeInfo {
        kind: NodeKind::VelvetSurface,
        label: "Velvet",
        hint: "Soft fibers catch light at grazing angles.",
        group: NodeGroup::Shading,
        inputs: &[
            color("color", "Color", [0.25, 0.02, 0.06]),
            share("roughness", "Roughness", 0.9),
            REFLECTIONS,
            share("amount", "Sheen", 1.0),
        ],
        outputs: &[SURFACE],
    },
    NodeInfo {
        kind: NodeKind::MixSurfaces,
        label: "Mix surfaces",
        hint: "Goes from one surface to another, by an amount or a mask.",
        group: NodeGroup::Shading,
        inputs: &[
            share("factor", "Amount", 0.5),
            surface("a", "First", "An ordinary surface"),
            surface("b", "Second", "An ordinary surface"),
        ],
        outputs: &[SURFACE],
    },
];

/// Settings that every mask of the stack has.
pub static MASK_SHAPE: &[Setting] = &[
    share("amount", "Amount", 0.5).fixed(),
    share("contrast", "Contrast", 0.5).fixed(),
    share("breakup", "Breakup", 0.0)
        .fixed()
        .hint("Makes the border irregular."),
    length("breakup_size", "Breakup size", 3.0).fixed(),
    toggle("invert", "Everywhere else instead", false),
    choice("blend", "Combine", MASK_BLENDS, "Multiply"),
    share("opacity", "Opacity", 1.0).fixed(),
];

pub static MASKS: &[MaskInfo] = &[
    MaskInfo {
        kind: MaskKind::Edges,
        label: "Edge wear",
        hint: "Worn paint along edges and ridges.",
        settings: &[length("size", "Reach", 3.0).fixed()],
    },
    MaskInfo {
        kind: MaskKind::Cavities,
        label: "Dirt in creases",
        hint: "Dirt gathered in creases and corners.",
        settings: &[length("size", "Reach", 3.0).fixed()],
    },
    MaskInfo {
        kind: MaskKind::Facing,
        label: "Facing a direction",
        hint: "Dust or snow on sides that face up, or any other way.",
        settings: &[
            FACING_DIRECTION.fixed(),
            choice("space", "Measured in", SPACES, "World"),
            FACING_ANGLE.fixed(),
            FACING_SOFTNESS.fixed(),
        ],
    },
    MaskInfo {
        kind: MaskKind::Occlusion,
        label: "Hidden corners",
        hint: "Grime where little light from the surroundings reaches.",
        settings: &[OCCLUSION_REACH],
    },
    MaskInfo {
        kind: MaskKind::Thickness,
        label: "Thin places",
        hint: "Parts of the object that are thin, such as ears and rims.",
        settings: &[length("reach", "Counts as thick", 20.0).fixed()],
    },
    MaskInfo {
        kind: MaskKind::Light,
        label: "Light and shadow",
        hint: "Sun-bleached or damp sides, by where light falls.",
        settings: &[
            LIGHT_FROM,
            LIGHT_DIRECTION,
            LIGHT_POINT,
            LIGHT_SPACE,
            LIGHT_WRAP.fixed(),
            LIGHT_SHADOWS,
            LIGHT_SOFTNESS,
        ],
    },
    MaskInfo {
        kind: MaskKind::Height,
        label: "Bottom to top",
        hint: "From one end of the object to the other.",
        settings: &[
            choice("axis", "Along", AXES, "Y"),
            choice("space", "Measured in", SPACES, "World"),
        ],
    },
    MaskInfo {
        kind: MaskKind::Noise,
        label: "Patches",
        hint: "Scattered patches, for rust or stains.",
        settings: &[
            length("size", "Patch size", 3.0).fixed(),
            choice("space", "Moves with", SPACES, "Object"),
        ],
    },
    MaskInfo {
        kind: MaskKind::Cells,
        label: "Cracks",
        hint: "Lines between irregular cells.",
        settings: &[
            length("size", "Cell size", 10.0).fixed(),
            share("width", "Width", 0.15).fixed(),
            SEED,
        ],
    },
    MaskInfo {
        kind: MaskKind::Scratches,
        label: "Scratches",
        hint: "Fine lines from wear and handling.",
        settings: &[
            length("size", "Length", 12.0).fixed(),
            length("width", "Width", 0.12).fixed(),
            share("density", "Number", 0.5).fixed(),
            SEED,
        ],
    },
    MaskInfo {
        kind: MaskKind::Painted,
        label: "Painted by hand",
        hint: "The mask you paint on this layer.",
        settings: &[],
    },
    MaskInfo {
        kind: MaskKind::Graph,
        label: "Node graph",
        hint: "The mask made by a graph of its own.",
        settings: &[],
    },
];

#[cfg(test)]
mod tests {
    use super::super::document::ParamValue;
    use super::*;

    fn check(settings: &[Setting], what: &str) {
        for (i, s) in settings.iter().enumerate() {
            assert!(
                settings[i + 1..].iter().all(|o| o.key != s.key),
                "{what} has two settings {}",
                s.key
            );
            assert!(!s.label.is_empty());
            let start = ParamValue::start(&s.control);
            if let Some(start) = start {
                assert!(start.fits(&s.control), "{what}.{} starts outside", s.key);
            }
            if let Some(when) = s.when {
                let other = settings.iter().find(|o| o.key == when.key).unwrap();
                match other.control {
                    Control::Choice { options, .. } => {
                        for v in when.is {
                            assert!(options.iter().any(|o| o.value == *v), "{what} {v}");
                        }
                    }
                    Control::Toggle { .. } => assert_eq!(when.is, ["true"]),
                    _ => panic!("{what}.{} depends on a plain setting", s.key),
                }
            }
        }
    }

    #[test]
    fn every_entry_is_complete_and_unambiguous() {
        for (i, n) in NODES.iter().enumerate() {
            assert!(
                NODES[i + 1..]
                    .iter()
                    .all(|o| o.kind != n.kind && o.label != n.label)
            );
            assert!(!n.hint.is_empty());
            check(n.inputs, n.label);
            for (i, o) in n.outputs.iter().enumerate() {
                assert!(n.outputs[i + 1..].iter().all(|p| p.key != o.key));
            }
        }
        for m in MASKS {
            let mut all = m.settings.to_vec();
            all.extend(MASK_SHAPE);
            check(&all, m.label);
            // A stack has no links.
            assert!(all.iter().all(|s| s.socket.is_none()), "{}", m.label);
        }
    }

    #[test]
    fn mixing_offers_every_blend_mode_of_layers() {
        let names: Vec<_> = crate::blend::LayerBlend::ALL
            .iter()
            .map(|b| format!("{b:?}"))
            .collect();
        assert!(
            BLENDS
                .iter()
                .map(|b| b.value)
                .eq(names.iter().map(String::as_str))
        );
    }
}
