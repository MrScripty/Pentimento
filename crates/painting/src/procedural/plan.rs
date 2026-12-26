//! Writes a program down for a processor that takes many texels at a time.
//!
//! A [`Plan`] says in plain numbers which steps to run over which lanes, so that a
//! graphics card needs one fixed set of shaders for every material there will be.
//! What a step knows about the surface is a [`Source`]: it is always worked out here,
//! by the same code as for [`Program::run`], and handed over as finished values.
//!
//! [`Program::run`] stays the reference. Whoever runs a plan has to agree with it.

use glam::{Mat3, Vec3};
use std::array::from_fn;
use std::ops::Range;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use super::inputs::{Bake, Identity, Lamp, SurfaceInputs};
use super::measure::Rays;
use super::noise::{Metric, Style};
use super::program::{
    Along, Arithmetic, Axis, Between, Code, MaskBlend, Op, Plane, Program, Projection, Surface,
    VectorArithmetic, Wave,
};
use super::run::{Painted, Scene, bake_of, lamp, surface};
use crate::blend::LayerBlend;
use crate::threads;

/// Numbers that describe one step: its code, the first lane it writes, three choices,
/// the lanes it reads and its settings.
pub const STEP: usize = 36;
const INPUTS: usize = 5;
const PARAMS: usize = 18;
/// Stands for a lane that is not there. It reads as zero.
pub const NO_LANE: u32 = u32::MAX;

/// What works through steps. Quick ones follow each other without a pause; the
/// others take one step each.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kernel {
    Quick,
    Warp,
    Noise,
    Cells,
    Streaks,
    Wood,
    Veins,
    Stripes,
    Plane,
    Patches,
    MaskShape,
}

impl Kernel {
    pub const ALL: [Self; 11] = [
        Self::Quick,
        Self::Warp,
        Self::Noise,
        Self::Cells,
        Self::Streaks,
        Self::Wood,
        Self::Veins,
        Self::Stripes,
        Self::Plane,
        Self::Patches,
        Self::MaskShape,
    ];
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Work {
    /// Put a source into its lanes, from this one on.
    Fetch { source: usize, lane: u32 },
    /// Run steps, of which the first starts at this word.
    Run {
        kernel: Kernel,
        first: u32,
        count: u32,
    },
}

/// Values that are worked out here.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Source {
    of: Of,
    /// Lanes it fills: one or three.
    pub lanes: usize,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Of {
    Surface(Surface),
    Measured(usize, Bake),
}

/// Tells whether values from before are still the right ones.
#[derive(Clone, Debug)]
pub struct SourceKey {
    source: Source,
    surface: Identity,
    /// Only where the source depends on it.
    place: Option<(Mat3, Vec3, u32)>,
}

impl PartialEq for SourceKey {
    fn eq(&self, other: &Self) -> bool {
        let same = match (self.source.of, other.source.of) {
            // Which of a program's measurements it is does not matter.
            (Of::Measured(_, a), Of::Measured(_, b)) => a == b,
            (a, b) => a == b,
        };
        same && self.surface == other.surface && self.place == other.place
    }
}

/// What rays need to know at each texel. [`Sources::key`] and [`Sources::write`] take
/// these like the sources of a plan.
pub const PLACE: Source = Source {
    of: Of::Surface(Surface::Position),
    lanes: 3,
};
pub const NORMAL: Source = Source {
    of: Of::Surface(Surface::Normal { flat: false }),
    lanes: 3,
};
pub const FLAT_NORMAL: Source = Source {
    of: Of::Surface(Surface::Normal { flat: true }),
    lanes: 3,
};
pub const FOOTPRINT: Source = Source {
    of: Of::Surface(Surface::Footprint),
    lanes: 1,
};

impl SourceKey {
    /// Whether the surface it was made for is still in use.
    pub fn is_alive(&self) -> bool {
        self.surface.is_alive()
    }
}

/// A program for one surface, as plain numbers.
#[derive(Clone, Debug, Default)]
pub struct Plan {
    pub words: Vec<u32>,
    /// Values of the first lanes, which never change.
    pub constants: Vec<f32>,
    /// All lanes, with the constant ones.
    pub lanes: usize,
    pub work: Vec<Work>,
    pub sources: Vec<Source>,
    /// Words of last steps that only read. Each gives a [`Texel`] for every point. The
    /// first takes the finished channels colour, roughness, metal, relief and mask
    /// there, and each of the others six properties of the shading that change from
    /// place to place, if there are such.
    pub finish: Vec<u32>,
}

/// The channels of one point in a small space: two shares of 65,535 to a number, first
/// red and green, then blue and roughness, then metal and mask, and last the relief in
/// metres. Channels that a layer leaves alone are zero.
pub type Texel = [u32; 4];

pub(crate) const SHARES: usize = 6;

/// The shares in a [`Texel`]: red, green, blue, roughness, metal and mask, or properties
/// of the shading.
pub(crate) fn shares(texel: &Texel) -> [f32; SHARES] {
    let share = |i: usize| (texel[i / 2] >> (16 * (i % 2)) & 0xffff) as f32 / 65535.0;
    from_fn(share)
}

/// Everything the sources of a plan are worked out from.
pub struct Sources<'a> {
    scene: Scene<'a>,
    /// In the order of the program's needs. Those that are missing follow rays.
    measured: Vec<Option<Arc<Vec<f32>>>>,
}

impl Program {
    /// Learn what the program needs to know about the surface, but for what takes many
    /// rays and was not measured before: [`Sources::rays`] tells what is missing.
    /// `None` if `stop` was raised meanwhile, or if the paint is of another size.
    pub fn sources<'a>(
        &self,
        inputs: &'a SurfaceInputs,
        painted: Painted<'a>,
        stop: &AtomicBool,
    ) -> Option<Sources<'a>> {
        let measured = self.needs.iter().map(|need| {
            let bake = bake_of(need, inputs);
            match (inputs.baked(bake), Rays::of(bake)) {
                (None, Some(_)) => Some(None),
                (None, None) => Some(inputs.prepare(&[bake], stop)?.pop()),
                (known, _) => Some(known),
            }
        });
        let measured = measured.collect::<Option<Vec<_>>>()?;
        Some(Sources {
            scene: self.scene_with(inputs, painted, Vec::new())?,
            measured,
        })
    }

    /// Write the program down for a surface.
    pub fn plan(&self, inputs: &SurfaceInputs) -> Plan {
        let mut writer = Writer {
            inputs,
            program: self,
            plan: Plan {
                constants: self.constants.clone(),
                lanes: self.lanes,
                ..Plan::default()
            },
        };
        let mut stops = Vec::new();
        for op in &self.ops {
            writer.step(op, &mut stops);
        }
        let c = &self.channels;
        let lane = |lane: Option<u32>| lane.unwrap_or(NO_LANE);
        let [r, g, b] = c.color.unwrap_or([NO_LANE; 3]);
        let single = [c.roughness, c.metallic, c.height, c.mask].map(lane);
        let [roughness, metallic, height, mask] = single;
        writer.finish(&[r, g, b, roughness, metallic, height, mask]);
        let shading: Vec<u32> = self.varying().into_iter().map(|(_, lane)| lane).collect();
        for six in shading.chunks(SHARES) {
            let lane = |i: usize| six.get(i).copied().unwrap_or(NO_LANE);
            // The height is no share, so nothing takes its place.
            writer.finish(&[
                lane(0),
                lane(1),
                lane(2),
                lane(3),
                lane(4),
                NO_LANE,
                lane(5),
            ]);
        }
        // The stops of ramps lie behind the steps, whose number is known only now.
        for (at, own) in stops {
            let first = writer.plan.words.len() as u32;
            writer.plan.words[at] = first;
            writer.plan.words.extend(own);
        }
        writer.plan
    }
}

impl Sources<'_> {
    /// Present for values that may be kept for the next time.
    pub fn key(&self, source: &Source) -> Option<SourceKey> {
        let inputs = self.scene.inputs;
        let place = match source.of {
            Of::Surface(Surface::PaintedMask | Surface::ColorBelow | Surface::OpacityBelow) => {
                return None;
            }
            Of::Surface(
                Surface::Turned
                | Surface::Scene
                | Surface::SceneNormal { .. }
                | Surface::Height { scene: true, .. }
                | Surface::Object { .. },
            ) => {
                let p = inputs.placement();
                Some((p.linear, p.origin, p.object))
            }
            _ => None,
        };
        Some(SourceKey {
            source: *source,
            surface: inputs.identity(),
            place,
        })
    }

    /// The surface that the values belong to.
    pub fn inputs(&self) -> &SurfaceInputs {
        self.scene.inputs
    }

    /// The rays that have to be followed before a source has any values.
    pub fn rays(&self, source: &Source) -> Option<Rays> {
        match source.of {
            Of::Measured(at, bake) if self.measured[at].is_none() => Rays::of(bake),
            _ => None,
        }
    }

    /// Write the values of a source for some points, one lane behind the other. Each
    /// lane takes `out.len() / source.lanes` places.
    pub fn write(&self, source: &Source, texels: Range<usize>, out: &mut [f32]) {
        const PART: usize = 1 << 12;
        let lane = out.len() / source.lanes.max(1);
        assert!(texels.len() <= lane, "a lane is too short for its points");
        // Every part of the points gets its piece of each lane.
        let mut lanes: Vec<_> = out
            .chunks_mut(lane.max(1))
            .map(|l| l.chunks_mut(PART))
            .collect();
        let parts: Vec<std::sync::Mutex<Vec<&mut [f32]>>> = (0..texels.len().div_ceil(PART))
            .map(|_| lanes.iter_mut().filter_map(Iterator::next).collect())
            .map(std::sync::Mutex::new)
            .collect();
        let threads = threads::for_layers(texels.len() * 4, 1 << 14);
        threads::in_order(threads, parts.len(), |i| {
            let start = texels.start + i * PART;
            let part = start..(start + PART).min(texels.end);
            let mut lanes = parts[i].lock().unwrap_or_else(|e| e.into_inner());
            match source.of {
                Of::Measured(at, _) => {
                    let values = self.measured[at].as_ref();
                    let values = values.expect("rays are followed elsewhere");
                    lanes[0][..part.len()].copy_from_slice(&values[part.clone()]);
                }
                Of::Surface(s) => {
                    let mut made: [Vec<f32>; 4] = from_fn(|_| vec![0.0; PART]);
                    surface(s, &self.scene, part.clone(), &mut made);
                    for (lane, made) in lanes.iter_mut().zip(&made) {
                        lane[..part.len()].copy_from_slice(&made[..part.len()]);
                    }
                }
            }
        });
    }
}

/// The settings of a step.
#[derive(Default)]
struct Settings {
    /// Meanings differ from step to step.
    variant: u32,
    other: u32,
    seed: u32,
    params: Vec<f32>,
}

struct Writer<'a> {
    inputs: &'a SurfaceInputs,
    program: &'a Program,
    plan: Plan,
}

impl Writer<'_> {
    /// Write a last step down, which takes these lanes to a [`Texel`].
    fn finish(&mut self, ends: &[u32]) {
        self.plan.finish.push(self.plan.words.len() as u32);
        self.describe(0, ends, 0, Settings::default());
    }

    fn fetch(&mut self, of: Of, lanes: usize, lane: u32) {
        let source = Source { of, lanes };
        let all = &mut self.plan.sources;
        let at = all.iter().position(|s| *s == source).unwrap_or(all.len());
        if at == all.len() {
            all.push(source);
        }
        self.plan.work.push(Work::Fetch { source: at, lane });
    }

    /// Write a step down without running it.
    fn describe(&mut self, code: u32, inputs: &[u32], output: u32, s: Settings) {
        let mut step = [0; STEP];
        step[0] = code;
        step[1] = output;
        step[2] = s.variant;
        step[3] = s.other;
        step[4] = s.seed;
        for i in 0..PARAMS - INPUTS {
            step[INPUTS + i] = inputs.get(i).copied().unwrap_or(NO_LANE);
        }
        for (to, from) in step[PARAMS..].iter_mut().zip(&s.params) {
            *to = from.to_bits();
        }
        self.plan.words.extend(step);
    }

    fn write(&mut self, kernel: Kernel, code: u32, inputs: &[u32], output: u32, s: Settings) {
        let first = self.plan.words.len() as u32;
        self.describe(code, inputs, output, s);
        match self.plan.work.last_mut() {
            Some(Work::Run {
                kernel: Kernel::Quick,
                count,
                ..
            }) if kernel == Kernel::Quick => *count += 1,
            _ => self.plan.work.push(Work::Run {
                kernel,
                first,
                count: 1,
            }),
        }
    }

    fn quick(&mut self, code: u32, op: &Op, settings: Settings) {
        self.write(Kernel::Quick, code, &op.inputs, op.outputs.start, settings);
    }

    /// `stops` collects the stops of ramps, and the word that has to name their place.
    fn step(&mut self, op: &Op, stops: &mut Vec<(usize, Vec<u32>)>) {
        let plain = Settings::default;
        let variant = |variant: u32| Settings { variant, ..plain() };
        let slow = |w: &mut Self, kernel, variant, other, seed, params| {
            let settings = Settings {
                variant,
                other,
                seed,
                params,
            };
            w.write(kernel, 0, &op.inputs, op.outputs.start, settings);
        };
        match &op.code {
            Code::Surface(s) => {
                self.fetch(Of::Surface(*s), op.outputs.len(), op.outputs.start);
            }
            Code::Measured(at) => {
                let bake = bake_of(&self.program.needs[*at], self.inputs);
                self.fetch(Of::Measured(*at, bake), 1, op.outputs.start);
            }
            Code::Lit(from) => {
                let (near, to) = match lamp(*from, self.inputs) {
                    Lamp::Far(to) => (false, to),
                    Lamp::Near(at) => (true, at),
                };
                let mut lanes = op.inputs.clone();
                if near {
                    // The light needs to know the place, which is no input of the step.
                    let first = self.plan.lanes as u32;
                    self.plan.lanes += 3;
                    self.fetch(Of::Surface(Surface::Position), 3, first);
                    lanes.extend(first..first + 3);
                }
                let settings = Settings {
                    params: to.to_array().to_vec(),
                    ..variant(near.into())
                };
                self.write(Kernel::Quick, 33, &lanes, op.outputs.start, settings);
            }
            Code::Facing => self.quick(32, op, plain()),
            Code::Arithmetic(a) => self.quick(arithmetic(*a), op, plain()),
            Code::Clamp => self.quick(16, op, plain()),
            Code::Brightness => self.quick(17, op, plain()),
            Code::Mean => self.quick(18, op, plain()),
            Code::Vector(VectorArithmetic::Cross) => self.quick(19, op, plain()),
            Code::Vector(VectorArithmetic::Normalize) => self.quick(20, op, plain()),
            Code::Dot => self.quick(21, op, plain()),
            Code::MapRange { smooth, clamp } => {
                let settings = Settings {
                    other: (*clamp).into(),
                    ..variant((*smooth).into())
                };
                self.quick(22, op, settings);
            }
            Code::Lerp => self.quick(23, op, plain()),
            Code::Mix(blend) => self.quick(24, op, variant(mixture(*blend))),
            Code::HeightBlend => self.quick(25, op, plain()),
            Code::Ramp {
                stops: own,
                between,
            } => {
                let settings = Settings {
                    seed: match between {
                        Between::Linear => 0,
                        Between::Smooth => 1,
                        Between::Steps => 2,
                    },
                    ..variant(own.len() as u32)
                };
                stops.push((
                    self.plan.words.len() + 3,
                    own.iter()
                        .flat_map(|s| [s.at, s.color[0], s.color[1], s.color[2]])
                        .map(f32::to_bits)
                        .collect(),
                ));
                self.quick(26, op, settings);
            }
            Code::Hsv => self.quick(27, op, plain()),
            Code::Levels => self.quick(28, op, plain()),
            Code::RandomColor => self.quick(29, op, plain()),
            Code::Mapping { turn, scale } => {
                let mut params = turn.to_cols_array().to_vec();
                params.extend(scale.to_array());
                self.quick(30, op, Settings { params, ..plain() });
            }
            Code::MaskBlend { blend, opacity } => {
                let settings = Settings {
                    params: vec![*opacity],
                    ..variant(joined(*blend))
                };
                self.quick(31, op, settings);
            }
            Code::Grains { seed } => {
                let seed = *seed;
                self.quick(34, op, Settings { seed, ..plain() });
            }
            Code::Warp { seed } => slow(self, Kernel::Warp, 0, 0, *seed, vec![]),
            Code::Noise { style, seed } => {
                let style = match style {
                    Style::Soft => 0,
                    Style::Billowy => 1,
                    Style::Ridged => 2,
                };
                slow(self, Kernel::Noise, style, 0, *seed, vec![]);
            }
            Code::Cells {
                metric,
                border,
                seed,
            } => {
                let metric = match metric {
                    Metric::Round => 0,
                    Metric::Square => 1,
                    Metric::Diamond => 2,
                };
                slow(self, Kernel::Cells, metric, (*border).into(), *seed, vec![]);
            }
            Code::Streaks { along, seed } => {
                let (low, high) = self.inputs.bounds(false);
                let extent = high.abs().max(low.abs()).to_array().to_vec();
                let (way, axis) = match along {
                    Along::Axis(axis) => (0, number(*axis)),
                    Along::Around(axis) => (1, number(*axis)),
                    Along::U | Along::V | Along::Ridges => (2, 0),
                };
                slow(self, Kernel::Streaks, way, axis, *seed, extent);
            }
            Code::Wood { axis, seed } => {
                slow(self, Kernel::Wood, 0, number(*axis), *seed, vec![]);
            }
            Code::Veins { seed } => slow(self, Kernel::Veins, 0, 0, *seed, vec![]),
            Code::Stripes { axis, wave, seed } => {
                let wave = match wave {
                    Wave::Sine => 0,
                    Wave::Triangle => 1,
                    Wave::Saw => 2,
                    Wave::Square => 3,
                };
                slow(self, Kernel::Stripes, wave, number(*axis), *seed, vec![]);
            }
            Code::Plane {
                plane,
                projection,
                seed,
            } => {
                let plane = match plane {
                    Plane::Checker => 0,
                    Plane::Bricks => 1,
                    Plane::Squares => 2,
                    Plane::Hexagons => 3,
                    Plane::Dots => 4,
                    Plane::Scratches => 5,
                };
                let view = match projection {
                    Projection::Box => 0,
                    Projection::Along(axis) => 1 + number(*axis),
                    Projection::Flat => 4,
                };
                slow(self, Kernel::Plane, plane, view, *seed, vec![]);
            }
            Code::Patches => slow(self, Kernel::Patches, 0, 0, 0, vec![]),
            Code::MaskShape(s) => {
                let params = vec![s.amount, s.contrast, s.breakup, s.grain];
                slow(self, Kernel::MaskShape, s.invert.into(), 0, 0, params);
            }
        }
    }
}

fn number(axis: Axis) -> u32 {
    match axis {
        Axis::X => 0,
        Axis::Y => 1,
        Axis::Z => 2,
    }
}

fn arithmetic(code: Arithmetic) -> u32 {
    match code {
        Arithmetic::Add => 0,
        Arithmetic::Subtract => 1,
        Arithmetic::Multiply => 2,
        Arithmetic::Divide => 3,
        Arithmetic::Power => 4,
        Arithmetic::Minimum => 5,
        Arithmetic::Maximum => 6,
        Arithmetic::Invert => 7,
        Arithmetic::Absolute => 8,
        Arithmetic::Root => 9,
        Arithmetic::Sine => 10,
        Arithmetic::Fraction => 11,
        Arithmetic::Floor => 12,
        Arithmetic::Remainder => 13,
        Arithmetic::Greater => 14,
        Arithmetic::Less => 15,
    }
}

fn joined(blend: MaskBlend) -> u32 {
    match blend {
        MaskBlend::Replace => 0,
        MaskBlend::Multiply => 1,
        MaskBlend::Add => 2,
        MaskBlend::Subtract => 3,
        MaskBlend::Lighten => 4,
        MaskBlend::Darken => 5,
        MaskBlend::Screen => 6,
        MaskBlend::Overlay => 7,
        MaskBlend::Difference => 8,
    }
}

fn mixture(blend: LayerBlend) -> u32 {
    let at = LayerBlend::ALL.iter().position(|b| *b == blend);
    at.expect("every blend is listed") as u32
}
