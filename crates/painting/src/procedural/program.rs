//! Turns documents into a flat list of steps.
//!
//! Every step reads and writes lanes: one number for each point of a batch. A
//! colour or vector is three lanes, so taking one apart or using a value as a
//! grey costs nothing. Only steps that a result depends on are kept, and lanes
//! are shared by results that are never needed at the same time.

use glam::{Mat3, Vec3};
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::Range;

use super::catalog::{Control, MASK_SHAPE, MaskKind, NodeKind, Setting, SocketType};
use super::document::{
    DocumentError, GraphLink, GraphNode, MaskLayer, MaskStack, MaterialGraph, RampStop, Settings,
};
use super::noise::{Metric, Style};
use crate::blend::LayerBlend;
use crate::shading::{LONGEST, ORDINARY, Property};

/// Metres to a centimetre, the unit of lengths in documents.
const CENTIMETRE: f32 = 0.01;

pub(super) type Lane = u32;
type Triple = [Lane; 3];

/// A property of the surface itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Surface {
    /// In the object's axes at its real size.
    Position,
    /// Turned like the object, but not moved with it.
    Turned,
    Scene,
    /// From 0 to 1 within the object's box.
    Within,
    Uv,
    Footprint,
    Normal {
        flat: bool,
    },
    SceneNormal {
        flat: bool,
    },
    Along(Along),
    /// From 0 to 1 between the ends of the object.
    Height {
        axis: Axis,
        scene: bool,
    },
    Part {
        seed: u32,
    },
    Island {
        seed: u32,
    },
    Object {
        seed: u32,
    },
    PaintedMask,
    ColorBelow,
    OpacityBelow,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Axis {
    X,
    Y,
    Z,
}

impl Axis {
    fn named(name: &str) -> Self {
        match name {
            "X" => Self::X,
            "Z" => Self::Z,
            _ => Self::Y,
        }
    }
    pub fn vector(self) -> Vec3 {
        match self {
            Self::X => Vec3::X,
            Self::Y => Vec3::Y,
            Self::Z => Vec3::Z,
        }
    }
    /// The place seen along this axis: two coordinates across it, then along it.
    #[inline(always)]
    pub fn last(self, p: Vec3) -> Vec3 {
        match self {
            Self::X => Vec3::new(p.y, p.z, p.x),
            Self::Y => Vec3::new(p.z, p.x, p.y),
            Self::Z => p,
        }
    }
}

/// Directions along a surface.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Along {
    Around(Axis),
    Axis(Axis),
    U,
    V,
    Ridges,
}

impl Along {
    fn named(name: &str, axis: Axis) -> Self {
        match name {
            "Along" => Self::Axis(axis),
            "Across" => Self::U,
            "Up" => Self::V,
            "Ridges" => Self::Ridges,
            _ => Self::Around(axis),
        }
    }
}

/// How plane patterns are laid on an object.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Projection {
    Box,
    Along(Axis),
    Flat,
}

impl Projection {
    fn named(name: &str) -> Self {
        match name {
            "X" | "Y" | "Z" => Self::Along(Axis::named(name)),
            "Flat" => Self::Flat,
            _ => Self::Box,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Plane {
    Checker,
    Bricks,
    Squares,
    Hexagons,
    Dots,
    Scratches,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Arithmetic {
    Add,
    Subtract,
    Multiply,
    Divide,
    Power,
    Minimum,
    Maximum,
    Invert,
    Absolute,
    Root,
    Sine,
    Fraction,
    Floor,
    Remainder,
    Greater,
    Less,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum VectorArithmetic {
    Cross,
    Normalize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Wave {
    Sine,
    Triangle,
    Saw,
    Square,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Between {
    Linear,
    Smooth,
    Steps,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum MaskBlend {
    Replace,
    Multiply,
    Add,
    Subtract,
    Lighten,
    Darken,
    Screen,
    Overlay,
    Difference,
}

/// Where a light mask's light comes from.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum LightFrom {
    Sun,
    Direction { to: Vec3, scene: bool },
    Point { at: Vec3, scene: bool },
}

/// Slow measurements a program needs before it can run.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Need {
    Edges { size: f32 },
    Cavities { size: f32 },
    Occlusion { reach: f32 },
    Thickness { reach: f32 },
    Shadow { from: LightFrom, softness: f32 },
}

/// What a step does. Inputs and outputs are listed beside each.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Code {
    /// → 1 or 3
    Surface(Surface),
    /// → 1
    Measured(usize),
    /// normal 3, wrap → 1
    Lit(LightFrom),
    /// normal 3, direction 3, angle in degrees, softness → 1
    Facing,
    /// a, b → 1
    Arithmetic(Arithmetic),
    /// a → 1
    Clamp,
    /// colour 3 → 1
    Brightness,
    /// vector 3 → 1
    Mean,
    /// a 3, b 3 → 3
    Vector(VectorArithmetic),
    /// a 3, b 3 → 1
    Dot,
    /// value, from low, from high, to low, to high → 1
    MapRange { smooth: bool, clamp: bool },
    /// amount, a, b → 1
    Lerp,
    /// amount, above 3, below 3 → 3
    Mix(LayerBlend),
    /// amount, below, above, softness → mask, height
    HeightBlend,
    /// value → 3
    Ramp {
        stops: Vec<RampStop>,
        between: Between,
    },
    /// colour 3, hue in degrees, saturation, brightness → 3
    Hsv,
    /// value, black, white, middle, low, high → 1
    Levels,
    /// a random number → 3
    RandomColor,
    /// position 3, move 3 → 3
    Mapping { turn: Mat3, scale: Vec3 },
    /// position 3, footprint, strength, size, detail → 3
    Warp { seed: u32 },
    /// position 3, footprint, size, detail, roughness, step, distortion → 1
    Noise { style: Style, seed: u32 },
    /// position 3, size, jitter → near, second, border, random
    Cells {
        metric: Metric,
        border: bool,
        seed: u32,
    },
    /// position 3, size → 1
    Grains { seed: u32 },
    /// position 3, footprint, size, length, detail, direction 3 → 1
    Streaks { along: Along, seed: u32 },
    /// position 3, footprint, size, distortion, sharpness → rings, fibres
    Wood { axis: Axis, seed: u32 },
    /// position 3, footprint, size, width, distortion, detail → veins, clouds
    Veins { seed: u32 },
    /// position 3, footprint, size, balance, distortion → 1
    Stripes { axis: Axis, wave: Wave, seed: u32 },
    /// position 3, normal 3, footprint, up to 6 settings → value, random
    Plane {
        plane: Plane,
        projection: Projection,
        seed: u32,
    },
    /// The scattered patches of the first mask tool. position 3, size → 1
    Patches,
    /// position 3, value → 1
    MaskShape(MaskShape),
    /// below, value → 1
    MaskBlend { blend: MaskBlend, opacity: f32 },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct MaskShape {
    pub amount: f32,
    pub contrast: f32,
    pub breakup: f32,
    /// Size of the breakup in metres.
    pub grain: f32,
    pub invert: bool,
}

#[derive(Clone, Debug)]
pub(super) struct Op {
    pub code: Code,
    pub inputs: Vec<Lane>,
    pub outputs: Range<Lane>,
}

/// The channels a program fills. Lanes of those that a layer leaves alone are absent.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Channels {
    pub color: Option<Triple>,
    pub roughness: Option<Lane>,
    pub metallic: Option<Lane>,
    pub height: Option<Lane>,
    pub mask: Option<Lane>,
    /// In the order of [`Property::ALL`].
    pub shading: Option<[Lane; Property::COUNT]>,
}

impl Channels {
    /// Every lane that is read at the end.
    fn ends(&self) -> impl Iterator<Item = Lane> + use<> {
        let single = [self.roughness, self.metallic, self.height, self.mask];
        let color = self.color.into_iter().flatten();
        let shading = self.shading.into_iter().flatten();
        color.chain(single.into_iter().flatten()).chain(shading)
    }
}

/// The channels a program fills.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Has {
    pub color: bool,
    pub roughness: bool,
    pub metallic: bool,
    pub height: bool,
    pub mask: bool,
    pub shading: bool,
}

/// Tells for each channel whether two programs fill it the same way. A channel that
/// is left alone has a number of its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Prints {
    pub color: u64,
    pub roughness: u64,
    pub metallic: u64,
    pub height: u64,
    pub mask: u64,
    pub shading: u64,
}

/// A compiled document, ready to run over any surface.
#[derive(Clone, Debug)]
pub struct Program {
    pub(super) ops: Vec<Op>,
    /// Values of the first lanes, which never change.
    pub(super) constants: Vec<f32>,
    pub(super) lanes: usize,
    pub(super) needs: Vec<Need>,
    pub(super) channels: Channels,
}

impl Program {
    /// A material graph alone.
    pub fn material(graph: &MaterialGraph) -> Result<Self, DocumentError> {
        Self::layer(Some(graph), &MaskStack::default())
    }

    /// A stack of masks alone.
    pub fn masks(stack: &MaskStack) -> Result<Self, DocumentError> {
        Self::layer(None, stack)
    }

    /// All that fills one layer: a graph, held back by a stack of masks.
    pub fn layer(graph: Option<&MaterialGraph>, masks: &MaskStack) -> Result<Self, DocumentError> {
        masks.check()?;
        let mut b = Builder::default();
        let mut channels = Channels::default();
        if let Some(graph) = graph {
            graph.check()?;
            channels = b.material(graph)?;
        }
        if masks.masks.iter().any(|m| m.on) {
            let stack = b.masks(masks)?;
            channels.mask = Some(match channels.mask {
                Some(own) => b.arithmetic(Arithmetic::Multiply, own, stack),
                None => stack,
            });
        }
        Ok(b.finish(channels))
    }

    /// What one output of one node shows, as a colour.
    pub fn node(graph: &MaterialGraph, id: u32, output: &str) -> Result<Self, DocumentError> {
        graph.check()?;
        let node = graph.node(id).ok_or(DocumentError::Link(id))?;
        let output = node.output(output).ok_or(DocumentError::Link(id))?;
        let mut b = Builder::default();
        let made = b.nodes(graph)?;
        let (lanes, _) = made[&(id, output.key)];
        let channels = match b.looks.get(&id) {
            Some(look) => look.clone().channels(&mut b),
            None => Channels {
                color: Some(lanes),
                ..Channels::default()
            },
        };
        Ok(b.finish(channels))
    }

    /// The channels of a program that gives the same everywhere: a colour, roughness,
    /// metalness and shading, each if it is filled. `None` if anything changes from
    /// place to place, or if there is height or a mask that holds something back.
    pub fn even(&self) -> Option<EvenLook> {
        let c = &self.channels;
        let known = |lane: Lane| self.constants.get(lane as usize).copied();
        let one = |lane: Option<Lane>| match lane {
            Some(lane) => known(lane).map(Some),
            None => Some(None),
        };
        let whole = |lane: Option<Lane>, plain: f32| one(lane).map(|v| v.unwrap_or(plain));
        if whole(c.mask, 1.0)? != 1.0 || whole(c.height, 0.0)? != 0.0 {
            return None;
        }
        fn all<const N: usize>(
            lanes: Option<[Lane; N]>,
            known: impl Fn(Lane) -> Option<f32>,
        ) -> Option<Option<[f32; N]>> {
            let Some(lanes) = lanes else {
                return Some(None);
            };
            let mut out = [0.0; N];
            for (out, lane) in out.iter_mut().zip(lanes) {
                *out = known(lane)?;
            }
            Some(Some(out))
        }
        Some(EvenLook {
            color: all(c.color, known)?,
            roughness: one(c.roughness)?,
            metallic: one(c.metallic)?,
            shading: all(c.shading, known)?,
        })
    }

    pub fn makes(&self) -> Has {
        let c = &self.channels;
        Has {
            color: c.color.is_some(),
            roughness: c.roughness.is_some(),
            metallic: c.metallic.is_some(),
            height: c.height.is_some(),
            mask: c.mask.is_some(),
            shading: c.shading.is_some(),
        }
    }

    /// Whether the mask holds nothing back.
    pub(crate) fn is_unmasked(&self) -> bool {
        self.channels
            .mask
            .is_none_or(|lane| self.constants.get(lane as usize) == Some(&1.0))
    }

    /// Properties that change from place to place, each with its lane. The others are
    /// known from [`Program::even_shading`].
    pub(crate) fn varying(&self) -> Vec<(Property, Lane)> {
        let lanes = self.channels.shading.into_iter().flatten();
        let all = Property::ALL.into_iter().zip(lanes);
        all.filter(|(_, lane)| *lane as usize >= self.constants.len())
            .collect()
    }

    /// The properties that are the same everywhere.
    pub(crate) fn even_shading(&self) -> Option<[Option<f32>; Property::COUNT]> {
        let known = |lane: Lane| self.constants.get(lane as usize).copied();
        self.channels.shading.map(|lanes| lanes.map(known))
    }

    /// What each channel follows from, as far as the program decides it.
    pub fn prints(&self) -> Prints {
        fn print(parts: impl Hash) -> u64 {
            let mut hasher = DefaultHasher::new();
            parts.hash(&mut hasher);
            hasher.finish()
        }
        let mut lanes: Vec<u64> = vec![0; self.lanes];
        for (lane, value) in lanes.iter_mut().zip(&self.constants) {
            *lane = print(value.to_bits());
        }
        for op in &self.ops {
            // Written out, settings tell every float from every other.
            let code = match &op.code {
                Code::Measured(at) => format!("{:?}", self.needs[*at]),
                code => format!("{code:?}"),
            };
            let from: Vec<u64> = op.inputs.iter().map(|l| lanes[*l as usize]).collect();
            let made = print((code, from));
            for (i, lane) in op.outputs.clone().enumerate() {
                lanes[lane as usize] = print((made, i));
            }
        }
        let c = &self.channels;
        let one = |lane: Option<Lane>| lane.map_or(0, |l| lanes[l as usize]);
        Prints {
            color: c.color.map_or(0, |c| print(c.map(|l| lanes[l as usize]))),
            roughness: one(c.roughness),
            metallic: one(c.metallic),
            height: one(c.height),
            mask: one(c.mask),
            shading: c.shading.map_or(0, |c| print(c.map(|l| lanes[l as usize]))),
        }
    }

    /// The same program without what only channels that are not wanted need.
    pub fn only(&self, wanted: Has) -> Self {
        let mut out = self.clone();
        let c = &mut out.channels;
        c.color = c.color.filter(|_| wanted.color);
        c.roughness = c.roughness.filter(|_| wanted.roughness);
        c.metallic = c.metallic.filter(|_| wanted.metallic);
        c.height = c.height.filter(|_| wanted.height);
        c.mask = c.mask.filter(|_| wanted.mask);
        c.shading = c.shading.filter(|_| wanted.shading);
        let mut used = vec![false; self.lanes];
        c.ends().for_each(|lane| used[lane as usize] = true);
        out.ops.clear();
        for op in self.ops.iter().rev() {
            if !op.outputs.clone().any(|lane| used[lane as usize]) {
                continue;
            }
            // Before this step, its lanes may have held something else.
            op.outputs.clone().for_each(|l| used[l as usize] = false);
            op.inputs.iter().for_each(|l| used[*l as usize] = true);
            out.ops.push(op.clone());
        }
        out.ops.reverse();
        out.needs = needs_of(&mut out.ops, &self.needs);
        out
    }

    fn reads(&self, any: &[Surface]) -> bool {
        self.ops
            .iter()
            .any(|op| matches!(op.code, Code::Surface(s) if any.contains(&s)))
    }

    /// The result changes when the layer's mask is painted.
    pub fn uses_painted_mask(&self) -> bool {
        self.reads(&[Surface::PaintedMask])
    }

    /// The result changes when the layers below change their colour.
    pub fn uses_color_below(&self) -> bool {
        self.reads(&[Surface::ColorBelow, Surface::OpacityBelow])
    }

    /// The result changes when the scene's sun moves.
    pub fn uses_sun(&self) -> bool {
        self.ops
            .iter()
            .any(|op| op.code == Code::Lit(LightFrom::Sun))
    }

    /// The result changes when the object is moved or turned.
    pub fn uses_place(&self) -> bool {
        self.uses_sun()
            || self.ops.iter().any(|op| match op.code {
                Code::Surface(s) => matches!(
                    s,
                    Surface::Turned
                        | Surface::Scene
                        | Surface::SceneNormal { .. }
                        | Surface::Height { scene: true, .. }
                ),
                Code::Lit(LightFrom::Direction { scene, .. } | LightFrom::Point { scene, .. }) => {
                    scene
                }
                _ => false,
            })
    }
}

/// What [`Program::even`] found. Channels that the program leaves alone are absent.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct EvenLook {
    pub color: Option<[f32; 3]>,
    pub roughness: Option<f32>,
    pub metallic: Option<f32>,
    pub shading: Option<crate::shading::Shades>,
}

/// A whole surface, as nodes for shading hand it on.
#[derive(Clone)]
struct Look {
    color: Triple,
    roughness: Lane,
    metallic: Lane,
    shading: [Lane; Property::COUNT],
}

impl Look {
    fn set(&mut self, property: Property, lane: Lane) {
        self.shading[property as usize] = lane;
    }
    /// All lanes, each at the same place in every look.
    fn lanes(&mut self) -> impl Iterator<Item = &mut Lane> {
        let single = [&mut self.roughness, &mut self.metallic];
        self.color.iter_mut().chain(single).chain(&mut self.shading)
    }
    fn channels(self, b: &mut Builder) -> Channels {
        Channels {
            color: Some(self.color.map(|c| b.clamped(c))),
            roughness: Some(b.clamped(self.roughness)),
            metallic: Some(b.clamped(self.metallic)),
            shading: Some(self.shading),
            ..Channels::default()
        }
    }
}

/// Output of a node, by the node and the key of the output.
type Made = HashMap<(u32, &'static str), (Triple, SocketType)>;

#[derive(Default)]
struct Builder {
    ops: Vec<Op>,
    /// Lanes before allocation: constants and results count up in one sequence.
    next: Lane,
    constants: HashMap<u32, Lane>,
    surface: HashMap<Surface, Triple>,
    needs: Vec<Need>,
    /// Size of a texel in the scale of a mapped position.
    footprints: HashMap<Triple, Lane>,
    /// What each node for shading gives.
    looks: HashMap<u32, Look>,
}

impl Builder {
    fn constant(&mut self, v: f32) -> Lane {
        *self.constants.entry(v.to_bits()).or_insert_with(|| {
            self.next += 1;
            self.next - 1
        })
    }
    fn constants(&mut self, v: [f32; 3]) -> Triple {
        v.map(|v| self.constant(v))
    }

    fn push(&mut self, code: Code, inputs: Vec<Lane>, outputs: u32) -> Lane {
        let first = self.next;
        self.next += outputs;
        self.ops.push(Op {
            code,
            inputs,
            outputs: first..self.next,
        });
        first
    }
    fn one(&mut self, code: Code, inputs: &[Lane]) -> Lane {
        self.push(code, inputs.to_vec(), 1)
    }
    fn three(&mut self, code: Code, inputs: &[Lane]) -> Triple {
        let first = self.push(code, inputs.to_vec(), 3);
        [first, first + 1, first + 2]
    }
    fn arithmetic(&mut self, a: Arithmetic, x: Lane, y: Lane) -> Lane {
        self.one(Code::Arithmetic(a), &[x, y])
    }

    /// The value of a lane that never changes.
    fn known(&self, lane: Lane) -> Option<f32> {
        let found = self.constants.iter().find(|(_, l)| **l == lane);
        found.map(|(bits, _)| f32::from_bits(*bits))
    }
    // What is the same everywhere stays so through the following, so that it needs
    // neither a step nor a plane.
    fn clamped(&mut self, lane: Lane) -> Lane {
        match self.known(lane) {
            Some(v) => self.constant(v.clamp(0.0, 1.0)),
            None => self.one(Code::Clamp, &[lane]),
        }
    }
    fn times(&mut self, x: Lane, y: Lane) -> Lane {
        match (self.known(x), self.known(y)) {
            (Some(a), Some(b)) => self.constant(a * b),
            (Some(0.0), _) | (_, Some(1.0)) => x,
            (_, Some(0.0)) | (Some(1.0), _) => y,
            _ => self.arithmetic(Arithmetic::Multiply, x, y),
        }
    }
    /// From `a` to `b`, by an amount from 0 to 1.
    fn between(&mut self, amount: Lane, a: Lane, b: Lane) -> Lane {
        match (self.known(amount), self.known(a), self.known(b)) {
            _ if a == b => a,
            (Some(0.0), ..) => a,
            (Some(1.0), ..) => b,
            (Some(t), Some(a), Some(b)) => self.constant(a + (b - a) * t),
            _ => self.one(Code::Lerp, &[amount, a, b]),
        }
    }

    fn surface(&mut self, s: Surface) -> Triple {
        if let Some(lanes) = self.surface.get(&s) {
            return *lanes;
        }
        let single = matches!(
            s,
            Surface::Footprint
                | Surface::Height { .. }
                | Surface::Part { .. }
                | Surface::Island { .. }
                | Surface::Object { .. }
                | Surface::PaintedMask
                | Surface::OpacityBelow
        );
        let lanes = if single {
            [self.one(Code::Surface(s), &[]); 3]
        } else {
            self.three(Code::Surface(s), &[])
        };
        self.surface.insert(s, lanes);
        lanes
    }

    fn measured(&mut self, need: Need) -> Lane {
        let at = match self.needs.iter().position(|n| *n == need) {
            Some(at) => at,
            None => {
                self.needs.push(need);
                self.needs.len() - 1
            }
        };
        self.one(Code::Measured(at), &[])
    }

    fn footprint(&mut self, position: Triple) -> Lane {
        match self.footprints.get(&position) {
            Some(lane) => *lane,
            None => self.surface(Surface::Footprint)[0],
        }
    }

    fn light(&mut self, from: LightFrom, normal: Triple, wrap: Lane, shadow: Option<f32>) -> Lane {
        let [x, y, z] = normal;
        let lit = self.one(Code::Lit(from), &[x, y, z, wrap]);
        match shadow {
            Some(softness) => {
                let shadow = self.measured(Need::Shadow { from, softness });
                self.arithmetic(Arithmetic::Multiply, lit, shadow)
            }
            None => lit,
        }
    }

    fn material(&mut self, graph: &MaterialGraph) -> Result<Channels, DocumentError> {
        let made = self.nodes(graph)?;
        let node = graph.material().ok_or(DocumentError::NoMaterial)?;
        let at = Node::new(node, graph.links.iter().filter(|l| l.to == node.id), &made);
        let lay = |key| at.set.on(key);
        let depth = at.set.number("depth") * CENTIMETRE;
        let mut channels = match at.look("surface", self) {
            Some(look) => look.channels(self),
            None => Channels {
                color: Some(at.triple(self, "color").map(|c| self.clamped(c))),
                roughness: Some(self.share(&at, "roughness")),
                metallic: Some(self.share(&at, "metallic")),
                ..Channels::default()
            },
        };
        // What is not wanted needs no steps in the end.
        channels.color = channels.color.filter(|_| lay("lay_color"));
        channels.roughness = channels.roughness.filter(|_| lay("lay_roughness"));
        channels.metallic = channels.metallic.filter(|_| lay("lay_metallic"));
        if lay("lay_height") {
            let (v, depth) = (at.value(self, "height"), self.constant(depth));
            channels.height = Some(self.arithmetic(Arithmetic::Multiply, v, depth));
        }
        channels.mask = Some(self.share(&at, "mask"));
        Ok(channels)
    }

    /// An ordinary surface with the settings that a node for shading has.
    fn plain_look(&mut self, n: &Node) -> Look {
        let mut look = Look {
            color: n.triple(self, "color"),
            roughness: n.value(self, "roughness"),
            metallic: self.constant(0.0),
            shading: ORDINARY.map(|v| self.constant(v)),
        };
        let reflections = n.value(self, "reflections");
        look.set(Property::Reflections, self.clamped(reflections));
        look
    }

    /// An amount from 0 to 1.
    fn share(&mut self, n: &Node, key: &str) -> Lane {
        let value = n.value(self, key);
        self.clamped(value)
    }
    /// A length of a node for shading, as a share of the longest there is.
    fn depth(&mut self, n: &Node, key: &str) -> Lane {
        let metres = n.metres(self, key);
        let share = self.scaled(metres, LONGEST.recip());
        self.clamped(share)
    }

    fn skin(&mut self, n: &Node) -> Look {
        let mut look = self.plain_look(n);
        let (amount, reach) = (self.share(n, "amount"), self.depth(n, "reach"));
        look.set(Property::Scatter, amount);
        let entered = self.times(amount, reach);
        let spread = n.triple(self, "spread");
        for (property, lane) in Property::REACH.into_iter().zip(spread) {
            let share = self.clamped(lane);
            look.set(property, self.times(entered, share));
        }
        let glow = self.share(n, "glow");
        look.set(Property::Glow, self.times(amount, glow));
        look
    }

    fn leaf(&mut self, n: &Node) -> Look {
        let mut look = self.plain_look(n);
        let amount = self.share(n, "amount");
        look.set(Property::Through, amount);
        let color = n.triple(self, "far_side");
        for (property, lane) in Property::THROUGH_COLOR.into_iter().zip(color) {
            let share = self.clamped(lane);
            look.set(property, self.times(amount, share));
        }
        let thickness = self.depth(n, "thickness");
        look.set(Property::Thickness, self.times(amount, thickness));
        look
    }

    fn mix_looks(&mut self, n: &Node) -> Look {
        let amount = self.share(n, "factor");
        let [mut a, mut b] = ["a", "b"].map(|key| n.look(key, self).unwrap_or(self.start_look()));
        for (a, b) in a.lanes().zip(b.lanes()) {
            *a = self.between(amount, *a, *b);
        }
        a
    }

    /// The surface that counts where none is linked: a Standard one as it starts.
    fn start_look(&mut self) -> Look {
        let set = Settings {
            values: &Default::default(),
            known: [NodeKind::StandardSurface.info().inputs, &[]],
        };
        let mut shading = ORDINARY;
        shading[Property::Reflections as usize] = set.number("reflections");
        Look {
            color: self.constants(set.triple("color")),
            roughness: self.constant(set.number("roughness")),
            metallic: self.constant(set.number("metallic")),
            shading: shading.map(|v| self.constant(v)),
        }
    }

    /// Every node's outputs, in an order where links lead forward. What turns out
    /// not to be needed is dropped at the end.
    fn nodes(&mut self, graph: &MaterialGraph) -> Result<Made, DocumentError> {
        // Resolve each link once. Scanning every link and node per operation
        // made long chains quadratic even though their evaluation is linear.
        let mut nodes = HashMap::new();
        nodes
            .try_reserve(graph.nodes.len())
            .map_err(|_| DocumentError::TooLarge)?;
        for node in &graph.nodes {
            nodes.insert(node.id, (node, Vec::new()));
        }
        for link in &graph.links {
            let (_, inputs) = nodes
                .get_mut(&link.to)
                .ok_or(DocumentError::Link(link.to))?;
            inputs.push(link);
        }
        let mut made = Made::new();
        made.try_reserve(graph.nodes.len())
            .map_err(|_| DocumentError::TooLarge)?;
        for id in graph.order()? {
            let (node, inputs) = nodes.get(&id).ok_or(DocumentError::Link(id))?;
            let outputs = self.node(&Node::new(node, inputs.iter().copied(), &made));
            for (key, lanes) in outputs {
                let output = node.output(key).expect("the catalog names every output");
                made.insert((id, output.key), (lanes, output.socket));
            }
        }
        Ok(made)
    }

    fn node(&mut self, n: &Node) -> Vec<(&'static str, Triple)> {
        let one = |key, lane: Lane| vec![(key, [lane; 3])];
        let seed = n.set.seed();
        match n.node.kind {
            NodeKind::Material => Vec::new(),
            NodeKind::Position => vec![
                ("object", self.surface(Surface::Position)),
                ("world", self.surface(Surface::Scene)),
                ("box", self.surface(Surface::Within)),
                ("uv", self.surface(Surface::Uv)),
            ],
            NodeKind::Normal => {
                let flat = n.set.on("flat");
                let normal = if n.scene() {
                    Surface::SceneNormal { flat }
                } else {
                    Surface::Normal { flat }
                };
                vec![("vector", self.surface(normal))]
            }
            NodeKind::Direction => {
                let along = Along::named(n.set.choice("along"), n.axis());
                vec![("vector", self.surface(Surface::Along(along)))]
            }
            NodeKind::Curvature => {
                let size = n.length("size");
                let edges = self.measured(Need::Edges { size });
                let cavities = self.measured(Need::Cavities { size });
                let (half, difference) = (
                    self.constant(0.5),
                    self.arithmetic(Arithmetic::Subtract, edges, cavities),
                );
                let both = self.arithmetic(Arithmetic::Multiply, difference, half);
                let both = self.arithmetic(Arithmetic::Add, both, half);
                vec![
                    ("edges", [edges; 3]),
                    ("cavities", [cavities; 3]),
                    ("curvature", [both; 3]),
                ]
            }
            NodeKind::Occlusion => {
                let reach = n.length("reach");
                let hidden = self.measured(Need::Occlusion { reach });
                let open = self.arithmetic(Arithmetic::Invert, hidden, hidden);
                vec![("hidden", [hidden; 3]), ("open", [open; 3])]
            }
            NodeKind::Thickness => {
                let reach = n.length("reach");
                let thick = self.measured(Need::Thickness { reach });
                let thin = self.arithmetic(Arithmetic::Invert, thick, thick);
                vec![("thick", [thick; 3]), ("thin", [thin; 3])]
            }
            NodeKind::Height => {
                let height = Surface::Height {
                    axis: n.axis(),
                    scene: n.scene(),
                };
                vec![("value", self.surface(height))]
            }
            NodeKind::Facing => {
                let normal = match n.linked("normal") {
                    Some(_) => n.triple(self, "normal"),
                    None if n.scene() => self.surface(Surface::SceneNormal { flat: false }),
                    None => self.surface(Surface::Normal { flat: false }),
                };
                let mut inputs = normal.to_vec();
                inputs.extend(n.triple(self, "direction"));
                inputs.extend([n.value(self, "angle"), n.value(self, "softness")]);
                one("value", self.one(Code::Facing, &inputs))
            }
            NodeKind::Light => {
                let normal = self.surface(Surface::Normal { flat: false });
                let wrap = n.value(self, "wrap");
                let shadow = n.set.on("shadows").then(|| n.set.number("softness"));
                one(
                    "value",
                    self.light(light_from(&n.set), normal, wrap, shadow),
                )
            }
            NodeKind::Random => {
                let value = self.surface(match n.set.choice("by") {
                    "Island" => Surface::Island { seed },
                    "Object" => Surface::Object { seed },
                    _ => Surface::Part { seed },
                });
                let color = self.three(Code::RandomColor, &value[..1]);
                vec![("value", value), ("color", color)]
            }
            NodeKind::Value => one("value", n.value(self, "value")),
            NodeKind::ColorValue => vec![("color", n.triple(self, "color"))],
            NodeKind::PaintedMask => vec![("value", self.surface(Surface::PaintedMask))],
            NodeKind::ColorBelow => vec![
                ("color", self.surface(Surface::ColorBelow)),
                ("opacity", self.surface(Surface::OpacityBelow)),
            ],
            NodeKind::Noise => {
                let style = match n.set.choice("style") {
                    "Billowy" => Style::Billowy,
                    "Ridged" => Style::Ridged,
                    _ => Style::Soft,
                };
                let mut inputs = n.place(self);
                inputs.push(n.metres(self, "size"));
                for key in ["detail", "roughness", "step", "distortion"] {
                    inputs.push(n.value(self, key));
                }
                let mut noise = |seed| self.one(Code::Noise { style, seed }, &inputs);
                let color = [seed, seed ^ 0x4000_0001, seed ^ 0x4000_0002].map(&mut noise);
                vec![("value", [color[0]; 3]), ("color", color)]
            }
            NodeKind::Cells => {
                let metric = match n.set.choice("shape") {
                    "Square" => Metric::Square,
                    "Diamond" => Metric::Diamond,
                    _ => Metric::Round,
                };
                let mut inputs = n.position(self).to_vec();
                inputs.extend([n.metres(self, "size"), n.value(self, "jitter")]);
                let code = |border| Code::Cells {
                    metric,
                    border,
                    seed,
                };
                // Borders take a second search, so they are a step of their own.
                let first = self.push(code(false), inputs.clone(), 4);
                let border = self.push(code(true), inputs, 4) + 2;
                let color = self.three(Code::RandomColor, &[first + 3]);
                vec![
                    ("near", [first; 3]),
                    ("second", [first + 1; 3]),
                    ("border", [border; 3]),
                    ("random", [first + 3; 3]),
                    ("color", color),
                ]
            }
            NodeKind::WhiteNoise => {
                let mut inputs = n.position(self).to_vec();
                inputs.push(n.metres(self, "size"));
                let value = self.one(Code::Grains { seed }, &inputs);
                let color = self.three(Code::RandomColor, &[value]);
                vec![("value", [value; 3]), ("color", color)]
            }
            NodeKind::Streaks => {
                let along = Along::named(n.set.choice("along"), n.axis());
                let position = self.surface(Surface::Position);
                let mut inputs = position.to_vec();
                inputs.push(self.footprint(position));
                inputs.extend([n.metres(self, "size"), n.metres(self, "length")]);
                inputs.push(n.value(self, "detail"));
                inputs.extend(self.surface(Surface::Along(along)));
                one("value", self.one(Code::Streaks { along, seed }, &inputs))
            }
            NodeKind::Wood => {
                let mut inputs = n.place(self);
                inputs.push(n.metres(self, "size"));
                for key in ["distortion", "sharpness"] {
                    inputs.push(n.value(self, key));
                }
                let axis = n.axis();
                let rings = self.push(Code::Wood { axis, seed }, inputs, 2);
                vec![("rings", [rings; 3]), ("fibers", [rings + 1; 3])]
            }
            NodeKind::Veins => {
                let mut inputs = n.place(self);
                inputs.push(n.metres(self, "size"));
                for key in ["width", "distortion", "detail"] {
                    inputs.push(n.value(self, key));
                }
                let veins = self.push(Code::Veins { seed }, inputs, 2);
                vec![("veins", [veins; 3]), ("clouds", [veins + 1; 3])]
            }
            NodeKind::Stripes => {
                let wave = match n.set.choice("shape") {
                    "Triangle" => Wave::Triangle,
                    "Saw" => Wave::Saw,
                    "Square" => Wave::Square,
                    _ => Wave::Sine,
                };
                let mut inputs = n.place(self);
                inputs.push(n.metres(self, "size"));
                for key in ["balance", "distortion"] {
                    inputs.push(n.value(self, key));
                }
                let axis = n.axis();
                one(
                    "value",
                    self.one(Code::Stripes { axis, wave, seed }, &inputs),
                )
            }
            NodeKind::Checker => {
                let size = n.metres(self, "size");
                let first = self.plane(n, Plane::Checker, &[size], 0);
                one("value", first)
            }
            NodeKind::Bricks => {
                let mut settings = ["width", "height", "joint", "bevel"]
                    .map(|key| n.metres(self, key))
                    .to_vec();
                settings.extend(["uneven", "shift"].map(|key| n.value(self, key)));
                let first = self.plane(n, Plane::Bricks, &settings, seed);
                vec![("bricks", [first; 3]), ("random", [first + 1; 3])]
            }
            NodeKind::Tiles => {
                let shape = match n.set.choice("shape") {
                    "Square" => Plane::Squares,
                    _ => Plane::Hexagons,
                };
                let settings = ["size", "joint", "bevel"].map(|key| n.metres(self, key));
                let first = self.plane(n, shape, &settings, seed);
                vec![("tiles", [first; 3]), ("random", [first + 1; 3])]
            }
            NodeKind::Dots => {
                let mut settings = vec![n.metres(self, "size")];
                let keys = ["radius", "jitter", "vary", "hardness"];
                settings.extend(keys.map(|key| n.value(self, key)));
                let first = self.plane(n, Plane::Dots, &settings, seed);
                vec![("dots", [first; 3]), ("random", [first + 1; 3])]
            }
            NodeKind::Scratches => {
                let mut settings = ["size", "width"].map(|key| n.metres(self, key)).to_vec();
                let keys = ["amount", "angle", "stray", "bend"];
                settings.extend(keys.map(|key| n.value(self, key)));
                one("value", self.plane(n, Plane::Scratches, &settings, seed))
            }
            NodeKind::Ramp => {
                let between = match n.set.choice("between") {
                    "Smooth" => Between::Smooth,
                    "Steps" => Between::Steps,
                    _ => Between::Linear,
                };
                let stops = n.set.ramp("ramp");
                let value = n.value(self, "value");
                vec![("color", self.three(Code::Ramp { stops, between }, &[value]))]
            }
            NodeKind::Mix => {
                let name = n.set.choice("blend");
                let blend = LayerBlend::ALL
                    .into_iter()
                    .find(|b| format!("{b:?}") == name)
                    .unwrap_or_default();
                let mut inputs = vec![n.value(self, "factor")];
                inputs.extend(n.triple(self, "above"));
                inputs.extend(n.triple(self, "below"));
                vec![("color", self.three(Code::Mix(blend), &inputs))]
            }
            NodeKind::HueSaturation => {
                let mut inputs = n.triple(self, "color").to_vec();
                let keys = ["hue", "saturation", "brightness"];
                inputs.extend(keys.map(|key| n.value(self, key)));
                vec![("color", self.three(Code::Hsv, &inputs))]
            }
            NodeKind::Levels => {
                let color = n.triple(self, "color");
                let keys = ["black", "white", "middle", "low", "high"];
                let settings = keys.map(|key| n.value(self, key));
                let mut level = |lane| {
                    let mut inputs = vec![lane];
                    inputs.extend(settings);
                    self.one(Code::Levels, &inputs)
                };
                // A grey is one lane, and needs the work once.
                let color = if color[0] == color[1] && color[0] == color[2] {
                    [level(color[0]); 3]
                } else {
                    color.map(level)
                };
                vec![("color", color)]
            }
            NodeKind::Split => {
                let [x, y, z] = n.triple(self, "vector");
                vec![("x", [x; 3]), ("y", [y; 3]), ("z", [z; 3])]
            }
            NodeKind::Join => {
                let parts = ["x", "y", "z"].map(|key| n.value(self, key));
                vec![("vector", parts)]
            }
            NodeKind::Math => {
                use Arithmetic as A;
                let operation = match n.set.choice("operation") {
                    "Add" => A::Add,
                    "Subtract" => A::Subtract,
                    "Divide" => A::Divide,
                    "Power" => A::Power,
                    "Minimum" => A::Minimum,
                    "Maximum" => A::Maximum,
                    "Invert" => A::Invert,
                    "Absolute" => A::Absolute,
                    "Root" => A::Root,
                    "Sine" => A::Sine,
                    "Fraction" => A::Fraction,
                    "Floor" => A::Floor,
                    "Remainder" => A::Remainder,
                    "Greater" => A::Greater,
                    "Less" => A::Less,
                    _ => A::Multiply,
                };
                let (a, b) = (n.value(self, "a"), n.value(self, "b"));
                let mut value = self.arithmetic(operation, a, b);
                if n.set.on("clamp") {
                    value = self.one(Code::Clamp, &[value]);
                }
                one("value", value)
            }
            NodeKind::VectorMath => self.vector_math(n),
            NodeKind::MapRange => {
                let keys = ["value", "from_low", "from_high", "to_low", "to_high"];
                let inputs = keys.map(|key| n.value(self, key));
                let code = Code::MapRange {
                    smooth: n.set.choice("curve") == "Smooth",
                    clamp: n.set.on("clamp"),
                };
                one("value", self.one(code, &inputs))
            }
            NodeKind::MixValues => {
                let inputs = ["factor", "a", "b"].map(|key| n.value(self, key));
                one("value", self.one(Code::Lerp, &inputs))
            }
            NodeKind::HeightBlend => {
                let keys = ["amount", "below", "above", "softness"];
                let inputs = keys.map(|key| n.value(self, key)).to_vec();
                let mask = self.push(Code::HeightBlend, inputs, 2);
                vec![("mask", [mask; 3]), ("height", [mask + 1; 3])]
            }
            NodeKind::Mapping => {
                let position = n.position(self);
                let shift = n.triple(self, "move");
                let [x, y, z] = n.set.triple("turn").map(f32::to_radians);
                let turn =
                    Mat3::from_rotation_z(z) * Mat3::from_rotation_y(y) * Mat3::from_rotation_x(x);
                let scale = Vec3::from(n.set.triple("scale")).recip();
                let mut inputs = position.to_vec();
                inputs.extend(shift.map(|lane| self.scaled(lane, CENTIMETRE)));
                let code = Code::Mapping {
                    turn: turn.transpose(),
                    scale,
                };
                let moved = self.three(code, &inputs);
                // Patterns fade their detail by the size of a texel, which scales too.
                let mean = (scale.x * scale.y * scale.z).cbrt();
                let footprint = self.footprint(position);
                let footprint = self.scaled(footprint, mean);
                self.footprints.insert(moved, footprint);
                vec![("vector", moved)]
            }
            NodeKind::Warp => {
                let mut inputs = n.place(self);
                inputs.extend(["strength", "size"].map(|key| n.metres(self, key)));
                inputs.push(n.value(self, "detail"));
                let warped = self.three(Code::Warp { seed }, &inputs);
                self.footprints.insert(warped, inputs[3]);
                vec![("vector", warped)]
            }
            NodeKind::StandardSurface => {
                let mut look = self.plain_look(n);
                look.metallic = n.value(self, "metallic");
                for (property, key) in
                    Property::FINISH
                        .into_iter()
                        .zip(["transmission", "coat", "emission", "sheen"])
                {
                    look.set(property, self.share(n, key));
                }
                self.gives(n, look)
            }
            NodeKind::SkinSurface => {
                let look = self.skin(n);
                self.gives(n, look)
            }
            NodeKind::LeafSurface => {
                let look = self.leaf(n);
                self.gives(n, look)
            }
            NodeKind::GlassSurface => {
                let mut look = self.plain_look(n);
                look.set(Property::Transmission, self.share(n, "amount"));
                self.gives(n, look)
            }
            NodeKind::ClearCoatSurface => {
                let mut look = self.plain_look(n);
                look.set(Property::Coat, self.share(n, "amount"));
                self.gives(n, look)
            }
            NodeKind::GlowSurface => {
                let mut look = self.plain_look(n);
                look.set(Property::Emission, self.share(n, "amount"));
                self.gives(n, look)
            }
            NodeKind::VelvetSurface => {
                let mut look = self.plain_look(n);
                look.set(Property::Sheen, self.share(n, "amount"));
                self.gives(n, look)
            }
            NodeKind::MixSurfaces => {
                let look = self.mix_looks(n);
                self.gives(n, look)
            }
        }
    }

    /// Keep the surface that a node gives. Its colour stands for it elsewhere.
    fn gives(&mut self, n: &Node, look: Look) -> Vec<(&'static str, Triple)> {
        let color = look.color;
        self.looks.insert(n.node.id, look);
        vec![("surface", color)]
    }

    fn scaled(&mut self, lane: Lane, by: f32) -> Lane {
        let known = self.constants.iter().find(|(_, l)| **l == lane);
        if let Some(bits) = known.map(|(bits, _)| *bits) {
            return self.constant(f32::from_bits(bits) * by);
        }
        let by = self.constant(by);
        self.arithmetic(Arithmetic::Multiply, lane, by)
    }

    fn plane(&mut self, n: &Node, plane: Plane, settings: &[Lane], seed: u32) -> Lane {
        let place = n.place(self);
        let mut inputs = place[..3].to_vec();
        inputs.extend(self.surface(Surface::Normal { flat: false }));
        inputs.push(place[3]);
        inputs.extend(settings);
        let projection = Projection::named(n.set.choice("projection"));
        let code = Code::Plane {
            plane,
            projection,
            seed,
        };
        self.push(code, inputs, 2)
    }

    fn vector_math(&mut self, n: &Node) -> Vec<(&'static str, Triple)> {
        let (a, b) = (n.triple(self, "a"), n.triple(self, "b"));
        let both = [a, b].concat();
        let each =
            |s: &mut Self, code: Arithmetic| [0, 1, 2].map(|c| s.arithmetic(code, a[c], b[c]));
        let length = |s: &mut Self, v: Triple| {
            let square = s.one(Code::Dot, &[v, v].concat());
            s.arithmetic(Arithmetic::Root, square, square)
        };
        let vector = match n.set.choice("operation") {
            "Subtract" => each(self, Arithmetic::Subtract),
            "Multiply" => each(self, Arithmetic::Multiply),
            "Cross" => self.three(Code::Vector(VectorArithmetic::Cross), &both),
            "Normalize" => self.three(Code::Vector(VectorArithmetic::Normalize), &both),
            "Dot" => [self.one(Code::Dot, &both); 3],
            "Length" => [length(self, a); 3],
            "Distance" => {
                let between = each(self, Arithmetic::Subtract);
                [length(self, between); 3]
            }
            _ => each(self, Arithmetic::Add),
        };
        let value = if vector[0] == vector[1] {
            vector[0]
        } else {
            self.one(Code::Mean, &vector)
        };
        vec![("vector", vector), ("value", [value; 3])]
    }

    fn masks(&mut self, stack: &MaskStack) -> Result<Lane, DocumentError> {
        let mut below = self.constant(1.0);
        for (i, mask) in stack.masks.iter().filter(|m| m.on).enumerate() {
            let set = Settings {
                values: &mask.values,
                known: [mask.kind.info().settings, MASK_SHAPE],
            };
            let value = self.mask_source(mask, &set)?;
            // Patches move with their own setting; everything else is irregular in
            // the way the object is.
            let scene = mask.kind == MaskKind::Noise && set.choice("space") == "World";
            let place = self.surface(if scene {
                Surface::Turned
            } else {
                Surface::Position
            });
            let coarse = if mask.kind == MaskKind::Noise {
                0.35
            } else {
                0.8
            };
            let shape = MaskShape {
                amount: set.number("amount"),
                contrast: set.number("contrast"),
                breakup: set.number("breakup"),
                grain: set.number("breakup_size") * CENTIMETRE * coarse,
                invert: set.on("invert"),
            };
            let shaped = self.one(
                Code::MaskShape(shape),
                &[place[0], place[1], place[2], value],
            );
            // There is nothing for the first mask to join.
            let blend = match set.choice("blend") {
                _ if i == 0 => MaskBlend::Replace,
                "Replace" => MaskBlend::Replace,
                "Add" => MaskBlend::Add,
                "Subtract" => MaskBlend::Subtract,
                "Lighten" => MaskBlend::Lighten,
                "Darken" => MaskBlend::Darken,
                "Screen" => MaskBlend::Screen,
                "Overlay" => MaskBlend::Overlay,
                "Difference" => MaskBlend::Difference,
                _ => MaskBlend::Multiply,
            };
            let opacity = set.number("opacity");
            below = self.one(Code::MaskBlend { blend, opacity }, &[below, shaped]);
        }
        Ok(below)
    }

    fn mask_source(&mut self, mask: &MaskLayer, set: &Settings) -> Result<Lane, DocumentError> {
        let length = |key| set.number(key) * CENTIMETRE;
        let scene = || set.choice("space") == "World";
        Ok(match mask.kind {
            MaskKind::Edges => self.measured(Need::Edges {
                size: length("size"),
            }),
            MaskKind::Cavities => self.measured(Need::Cavities {
                size: length("size"),
            }),
            MaskKind::Occlusion => self.measured(Need::Occlusion {
                reach: length("reach"),
            }),
            MaskKind::Thickness => {
                let thick = self.measured(Need::Thickness {
                    reach: length("reach"),
                });
                self.arithmetic(Arithmetic::Invert, thick, thick)
            }
            MaskKind::Facing => {
                let normal = self.surface(if scene() {
                    Surface::SceneNormal { flat: false }
                } else {
                    Surface::Normal { flat: false }
                });
                let direction = self.constants(set.triple("direction"));
                let mut inputs = [normal, direction].concat();
                inputs.extend(["angle", "softness"].map(|k| self.constant(set.number(k))));
                self.one(Code::Facing, &inputs)
            }
            MaskKind::Light => {
                let normal = self.surface(Surface::Normal { flat: false });
                let wrap = self.constant(set.number("wrap"));
                let shadow = set.on("shadows").then(|| set.number("softness"));
                self.light(light_from(set), normal, wrap, shadow)
            }
            MaskKind::Height => {
                let height = Surface::Height {
                    axis: Axis::named(set.choice("axis")),
                    scene: scene(),
                };
                self.surface(height)[0]
            }
            MaskKind::Noise => {
                let place = if scene() {
                    Surface::Turned
                } else {
                    Surface::Position
                };
                let mut inputs = self.surface(place).to_vec();
                inputs.push(self.constant(length("size")));
                self.one(Code::Patches, &inputs)
            }
            MaskKind::Cells => {
                let mut inputs = self.surface(Surface::Position).to_vec();
                inputs.extend([self.constant(length("size")), self.constant(1.0)]);
                let code = Code::Cells {
                    metric: Metric::Round,
                    border: true,
                    seed: set.seed(),
                };
                let border = self.push(code, inputs, 4) + 2;
                // From the crack itself to the inside of the cell.
                let [width, none, all] =
                    [set.number("width").max(0.001) * 0.5, 0.0, 1.0].map(|v| self.constant(v));
                let range = Code::MapRange {
                    smooth: true,
                    clamp: true,
                };
                self.one(range, &[border, none, width, all, none])
            }
            MaskKind::Scratches => {
                let position = self.surface(Surface::Position);
                let mut inputs = position.to_vec();
                inputs.extend(self.surface(Surface::Normal { flat: false }));
                inputs.push(self.footprint(position));
                inputs.extend(["size", "width"].map(|k| self.constant(length(k))));
                inputs.push(self.constant(set.number("density")));
                inputs.extend([0.0, 1.0, 0.4].map(|v| self.constant(v)));
                let code = Code::Plane {
                    plane: Plane::Scratches,
                    projection: Projection::Box,
                    seed: set.seed(),
                };
                self.push(code, inputs, 2)
            }
            MaskKind::Painted => self.surface(Surface::PaintedMask)[0],
            MaskKind::Graph => {
                let graph = mask.graph.as_ref();
                let graph = graph.ok_or(DocumentError::MaskGraph(mask.id))?;
                let channels = self.material(graph)?;
                channels.mask.expect("a material always has a mask")
            }
        })
    }

    /// Drop what no result needs and share lanes.
    fn finish(self, channels: Channels) -> Program {
        let mut wanted = vec![false; self.next as usize];
        let results: Vec<Lane> = channels.ends().collect();
        for lane in &results {
            wanted[*lane as usize] = true;
        }
        let mut kept = Vec::new();
        for op in self.ops.into_iter().rev() {
            if op.outputs.clone().any(|o| wanted[o as usize]) {
                for i in &op.inputs {
                    wanted[*i as usize] = true;
                }
                kept.push(op);
            }
        }
        kept.reverse();

        // The last step that reads each lane; results are read at the end.
        let mut last = vec![0usize; self.next as usize];
        for (step, op) in kept.iter().enumerate() {
            for lane in op.inputs.iter().copied().chain(op.outputs.clone()) {
                last[lane as usize] = step;
            }
        }
        for lane in &results {
            last[*lane as usize] = usize::MAX;
        }
        let mut place = vec![Lane::MAX; self.next as usize];
        let mut constants: Vec<_> = self
            .constants
            .iter()
            .filter(|(_, lane)| wanted[**lane as usize])
            .collect();
        constants.sort();
        for (slot, (_, lane)) in constants.iter().enumerate() {
            place[**lane as usize] = slot as Lane;
        }
        let mut lanes = constants.len();
        let constants: Vec<f32> = constants.iter().map(|(b, _)| f32::from_bits(**b)).collect();
        // Free runs of neighbouring lanes by their length.
        let mut free: HashMap<u32, Vec<Lane>> = HashMap::new();
        let mut held: Vec<(usize, Range<Lane>)> = Vec::new();
        for (step, op) in kept.iter_mut().enumerate() {
            let count = op.outputs.end - op.outputs.start;
            let first = free.get_mut(&count).and_then(Vec::pop).unwrap_or_else(|| {
                lanes += count as usize;
                (lanes - count as usize) as Lane
            });
            for (i, lane) in op.outputs.clone().enumerate() {
                place[lane as usize] = first + i as Lane;
            }
            let until = op.outputs.clone().map(|l| last[l as usize]).max();
            held.push((until.unwrap_or(step), first..first + count));
            // Only now, so that a step never writes to what it still reads.
            held.retain(|(until, lanes)| {
                let over = *until <= step;
                if over {
                    free.entry(lanes.end - lanes.start)
                        .or_default()
                        .push(lanes.start);
                }
                !over
            });
            op.outputs = first..first + count;
            for i in &mut op.inputs {
                *i = place[*i as usize];
            }
        }
        let find = |lane: Lane| place[lane as usize];
        let needs = needs_of(&mut kept, &self.needs);
        Program {
            ops: kept,
            constants,
            lanes,
            needs,
            channels: Channels {
                color: channels.color.map(|c| c.map(find)),
                roughness: channels.roughness.map(find),
                metallic: channels.metallic.map(find),
                height: channels.height.map(find),
                mask: channels.mask.map(find),
                shading: channels.shading.map(|c| c.map(find)),
            },
        }
    }
}

/// The measurements that steps read, numbered anew. Those that nobody reads any more
/// are not made.
fn needs_of(ops: &mut [Op], all: &[Need]) -> Vec<Need> {
    let mut needs = Vec::new();
    for op in ops {
        if let Code::Measured(at) = &mut op.code {
            let need = all[*at];
            *at = needs.iter().position(|n| *n == need).unwrap_or_else(|| {
                needs.push(need);
                needs.len() - 1
            });
        }
    }
    needs
}

fn light_from(set: &Settings) -> LightFrom {
    let scene = set.choice("space") == "World";
    match set.choice("from") {
        "Direction" => LightFrom::Direction {
            to: Vec3::from(set.triple("direction")),
            scene,
        },
        "Point" => LightFrom::Point {
            at: Vec3::from(set.triple("point")) * CENTIMETRE,
            scene,
        },
        _ => LightFrom::Sun,
    }
}

/// A node with its settings and what is linked to it.
struct Node<'a> {
    node: &'a GraphNode,
    set: Settings<'a>,
    /// Key of the input, and what its link brings.
    links: Vec<(&'a str, Triple, SocketType)>,
    /// Key of the input, and the node its link comes from.
    from: Vec<(&'a str, u32)>,
}

impl<'a> Node<'a> {
    fn new(
        node: &'a GraphNode,
        into: impl Iterator<Item = &'a GraphLink> + Clone,
        made: &Made,
    ) -> Self {
        let from = into.clone().map(|l| (l.input.as_str(), l.from)).collect();
        let links = into.filter_map(|l| {
            let (lanes, socket) = made.get(&(l.from, l.output.as_str()))?;
            Some((l.input.as_str(), *lanes, *socket))
        });
        Self {
            node,
            from,
            links: links.collect(),
            set: Settings {
                values: &node.values,
                known: [node.kind.info().inputs, &[]],
            },
        }
    }
    fn setting(&self, key: &str) -> &'static Setting {
        self.node
            .input(key)
            .expect("the compiler asks for settings of the catalog")
    }
    fn linked(&self, key: &str) -> Option<(Triple, SocketType)> {
        let found = self.links.iter().find(|(k, ..)| *k == key);
        found.map(|(_, lanes, socket)| (*lanes, *socket))
    }
    /// The surface that is linked to an input.
    fn look(&self, key: &str, b: &Builder) -> Option<Look> {
        let (_, from) = self.from.iter().find(|(k, _)| *k == key)?;
        b.looks.get(from).cloned()
    }
    fn axis(&self) -> Axis {
        Axis::named(self.set.choice("axis"))
    }
    fn scene(&self) -> bool {
        self.set.choice("space") == "World"
    }
    /// A length that does not change from texel to texel, in metres.
    fn length(&self, key: &str) -> f32 {
        self.set.number(key) * CENTIMETRE
    }
    /// One lane: a link's value or the setting.
    fn value(&self, b: &mut Builder, key: &str) -> Lane {
        match self.linked(key) {
            None => {
                let v = self.set.number(key);
                b.constant(v)
            }
            Some((lanes, _)) if lanes[0] == lanes[1] && lanes[0] == lanes[2] => lanes[0],
            Some((lanes, SocketType::Vector)) => b.one(Code::Mean, &lanes),
            Some((lanes, _)) => b.one(Code::Brightness, &lanes),
        }
    }
    /// A length in centimetres as one lane of metres.
    fn metres(&self, b: &mut Builder, key: &str) -> Lane {
        let lane = self.value(b, key);
        b.scaled(lane, CENTIMETRE)
    }
    fn triple(&self, b: &mut Builder, key: &str) -> Triple {
        match (self.linked(key), self.setting(key).control) {
            (Some((lanes, _)), _) => lanes,
            (None, Control::Surface { .. }) => b.surface(if key == "normal" {
                Surface::Normal { flat: false }
            } else {
                Surface::Position
            }),
            (None, _) => {
                let v = self.set.triple(key);
                b.constants(v)
            }
        }
    }
    fn position(&self, b: &mut Builder) -> Triple {
        self.triple(b, "position")
    }
    /// The position and the size of a texel there.
    fn place(&self, b: &mut Builder) -> Vec<Lane> {
        let position = self.position(b);
        let mut inputs = position.to_vec();
        inputs.push(b.footprint(position));
        inputs
    }
}

#[cfg(test)]
mod tests {
    use super::super::document::{GraphLink, ParamValue};
    use super::*;

    fn graph(nodes: &[NodeKind], links: &[(u32, &str, u32, &str)]) -> MaterialGraph {
        let nodes = nodes.iter().enumerate().map(|(id, kind)| GraphNode {
            id: id as u32,
            kind: *kind,
            values: Default::default(),
            at: [0.0; 2],
        });
        let links = links.iter().map(|(from, output, to, input)| GraphLink {
            from: *from,
            output: (*output).into(),
            to: *to,
            input: (*input).into(),
        });
        MaterialGraph {
            nodes: nodes.collect(),
            links: links.collect(),
        }
    }

    #[test]
    fn only_steps_that_reach_the_output_are_kept() {
        use NodeKind as N;
        let kinds = [N::Material, N::Noise, N::Occlusion, N::Cells];
        let unused = Program::material(&graph(&kinds, &[])).unwrap();
        assert!(unused.needs.is_empty());
        // What is the same everywhere needs no steps at all.
        assert!(unused.ops.is_empty());
        let used = Program::material(&graph(&kinds, &[(2, "open", 0, "roughness")])).unwrap();
        assert_eq!(used.needs.len(), 1);
        assert!(
            !used
                .ops
                .iter()
                .any(|op| matches!(op.code, Code::Noise { .. }))
        );
    }

    #[test]
    fn new_surfaces_mix_their_properties_and_accept_pattern_inputs() {
        use NodeKind as N;
        for (node, property) in [
            (N::GlassSurface, Property::Transmission),
            (N::ClearCoatSurface, Property::Coat),
            (N::GlowSurface, Property::Emission),
            (N::VelvetSurface, Property::Sheen),
        ] {
            let kinds = [
                N::Material,
                node,
                N::StandardSurface,
                N::MixSurfaces,
                N::Noise,
            ];
            let mut links = vec![
                (1, "surface", 3, "a"),
                (2, "surface", 3, "b"),
                (3, "surface", 0, "surface"),
            ];
            let mixed = Program::material(&graph(&kinds, &links)).unwrap();
            assert_eq!(
                mixed.even().unwrap().shading.unwrap()[property as usize],
                0.5
            );
            links.push((4, "value", 1, "amount"));
            let patterned = Program::material(&graph(&kinds, &links)).unwrap();
            assert!(patterned.even().is_none() && patterned.makes().shading);
        }
    }

    #[test]
    fn surfaces_are_known_in_full_until_something_changes_from_place_to_place() {
        use NodeKind as N;
        let kinds = [N::Material, N::SkinSurface, N::LeafSurface, N::MixSurfaces];
        let links = [
            (1, "surface", 3, "a"),
            (2, "surface", 3, "b"),
            (3, "surface", 0, "surface"),
        ];
        let program = Program::material(&graph(&kinds, &links)).unwrap();
        assert!(program.ops.is_empty());
        let look = program.even().unwrap();
        let shading = look.shading.unwrap();
        let of = |p: Property| shading[p as usize];
        // Half skin that lets red spread by a centimetre, and half a leaf.
        assert_eq!(of(Property::Scatter), 0.5);
        assert!((of(Property::ReachRed) - 0.005).abs() < 1.0e-6);
        assert!((of(Property::ReachGreen) - 0.005 * 0.35).abs() < 1.0e-6);
        assert_eq!(of(Property::Glow), 0.5);
        assert_eq!(of(Property::Through), 0.25);
        assert!((of(Property::ThroughGreen) - 0.125).abs() < 1.0e-6);
        assert!((look.color.unwrap()[0] - 0.345).abs() < 1.0e-6);
        assert!((look.roughness.unwrap() - 0.475).abs() < 1.0e-6);

        // The own settings of the material rest while a surface is linked.
        let mut own = graph(&kinds, &links);
        own.nodes[0]
            .values
            .insert("metallic".into(), ParamValue::Number(1.0));
        assert_eq!(Program::material(&own).unwrap().even(), Some(look));
        own.nodes[0]
            .values
            .insert("lay_color".into(), ParamValue::Toggle(false));
        assert_eq!(Program::material(&own).unwrap().even().unwrap().color, None);

        let mut kinds = kinds.to_vec();
        kinds.push(N::Noise);
        let mut links = links.to_vec();
        links.push((4, "value", 3, "factor"));
        let mixed = Program::material(&graph(&kinds, &links)).unwrap();
        assert!(mixed.even().is_none() && mixed.makes().shading);
        // Without a surface nothing is said about shading.
        let plain = Program::material(&graph(&[N::Material], &[])).unwrap();
        assert_eq!(plain.even().unwrap().shading, None);
        assert_eq!(plain.prints().shading, 0);
        assert_ne!(mixed.prints().shading, program.prints().shading);
    }

    #[test]
    fn a_step_never_writes_what_it_reads_and_lanes_are_shared() {
        use NodeKind as N;
        // A long chain needs no more lanes than a short one.
        let mut kinds = vec![N::Material, N::Noise];
        let mut links = vec![(1, "value", 2, "a")];
        for id in 2..200 {
            kinds.push(N::Math);
            if id > 2 {
                links.push((id - 1, "value", id, "a"));
            }
        }
        links.push((199, "value", 0, "roughness"));
        let program = Program::material(&graph(&kinds, &links)).unwrap();
        assert!(program.ops.len() > 198);
        assert!(program.lanes < 40, "{} lanes", program.lanes);
        for op in &program.ops {
            assert!(op.inputs.iter().all(|i| !op.outputs.contains(i)));
            assert!(op.outputs.start as usize >= program.constants.len());
            assert!(op.outputs.end as usize <= program.lanes);
        }
    }

    #[test]
    fn a_program_tells_which_channels_a_change_reaches() {
        use NodeKind as N;
        let made = |roughness: f32, size: f32| {
            let kinds = [N::Material, N::Noise, N::Occlusion, N::Noise];
            let links = [(1, "color", 0, "color"), (2, "open", 0, "metallic")];
            let mut g = graph(&kinds, &links);
            let value = |v| ParamValue::Number(v);
            g.nodes[0]
                .values
                .insert("roughness".into(), value(roughness));
            g.nodes[1].values.insert("size".into(), value(size));
            Program::material(&g).unwrap()
        };
        let (before, rough, noise) = (made(0.5, 5.0), made(0.6, 5.0), made(0.5, 6.0));
        let prints = before.prints();
        assert_eq!(prints, made(0.5, 5.0).prints());
        let other = rough.prints();
        assert_ne!(prints.roughness, other.roughness);
        assert_eq!(
            (prints.color, prints.metallic),
            (other.color, other.metallic)
        );
        let other = noise.prints();
        assert_ne!(prints.color, other.color);
        assert_eq!(
            (prints.roughness, prints.mask),
            (other.roughness, other.mask)
        );

        let wanted = Has {
            color: false,
            metallic: false,
            ..before.makes()
        };
        let part = before.only(wanted);
        assert_eq!(part.makes(), wanted);
        assert_eq!(part.prints().roughness, prints.roughness);
        assert!(part.needs.is_empty() && part.ops.len() < before.ops.len());
    }

    #[test]
    fn every_node_and_mask_compiles_alone() {
        for info in super::super::catalog::NODES {
            if info.kind == NodeKind::Material {
                continue;
            }
            let g = graph(&[NodeKind::Material, info.kind], &[]);
            for output in info.outputs {
                Program::node(&g, 1, output.key).unwrap();
                for input in info.inputs.iter().filter(|i| i.socket.is_some()) {
                    // Every output also fits every input, if both or neither of them
                    // are surfaces.
                    if !output.socket.joins(input.socket.unwrap()) {
                        continue;
                    }
                    let end = match output.socket {
                        SocketType::Surface => "surface",
                        _ => "color",
                    };
                    let two = graph(
                        &[NodeKind::Material, info.kind, info.kind],
                        &[(1, output.key, 2, input.key), (2, output.key, 0, end)],
                    );
                    Program::material(&two).unwrap();
                }
            }
        }
        assert!(Program::node(&graph(&[NodeKind::Material], &[]), 0, "x").is_err());
    }
}

#[cfg(test)]
mod capacity_tests {
    use super::super::document::Values;
    use super::*;
    #[test]
    fn thousands_of_linked_nodes_compile_iteratively() {
        let mut graph = MaterialGraph::default();
        for id in 1..=4097 {
            let end = id == 4097;
            graph.nodes.push(GraphNode {
                id,
                kind: if end {
                    NodeKind::Material
                } else {
                    NodeKind::Math
                },
                values: Values::new(),
                at: [0.; 2],
            });
            if id > 1 {
                graph.links.push(GraphLink {
                    from: id - 1,
                    to: id,
                    output: "value".into(),
                    input: if end { "roughness" } else { "a" }.into(),
                });
            }
        }
        let bytes = serde_json::to_vec(&graph).unwrap();
        let loaded: MaterialGraph = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(graph, loaded);
        let program = Program::material(&loaded).unwrap();
        assert!(program.channels.roughness.is_some());
    }
}
