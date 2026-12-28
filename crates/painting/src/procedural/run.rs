//! Runs compiled programs over the texels of a surface.

use glam::{Mat3, Vec2, Vec3};
use std::array::from_fn;
use std::f32::consts::TAU;
use std::ops::Range;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use super::bake;
use super::document::RampStop;
use super::inputs::{Bake, Lamp, SurfaceInputs};
use super::noise::{self, Bricks, Dots, Octaves, Scratches, Style, smooth, unit, units};
use super::program::{
    Along, Arithmetic, Axis, Between, Code, LightFrom, MaskBlend, MaskShape, Need, Plane, Program,
    Projection, Surface, VectorArithmetic, Wave,
};
use crate::pixel_filter::{decode, encode, from_hsv, to_hsv};
use crate::shading::{Property, Spread};
use crate::threads;
use crate::tip::noise3;

/// Points worked through together. Large enough to pay for reading a step, small
/// enough for all lanes to stay in the processor's nearest memory.
const BATCH: usize = 256;
/// Batches that one thread takes at a time.
const SHARE: usize = 16;
/// The most inputs a step has.
const INPUTS: usize = 13;

/// What was painted by hand, by place in the image.
#[derive(Clone, Copy, Default)]
pub struct Painted<'a> {
    /// The layer's own mask.
    pub mask: Option<&'a [f32]>,
    /// What the layers under it show, as associated linear colour.
    pub below: Option<&'a [[f32; 4]]>,
}

/// The channels a program made for a rectangle of the image, row by row. Places
/// without surface are zero. Channels that the layer leaves alone are absent.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Filled {
    pub width: u32,
    pub height: u32,
    /// Linear red, green and blue.
    pub color: Option<Vec<[f32; 3]>>,
    pub roughness: Option<Vec<f32>>,
    pub metallic: Option<Vec<f32>>,
    /// Relief in metres.
    pub relief: Option<Vec<f32>>,
    pub mask: Option<Vec<f32>>,
    /// In the order of [`Property::ALL`]. What is the same everywhere is so beside the
    /// surface too.
    pub shading: Option<Box<[Spread; Property::COUNT]>>,
}

/// A rectangle of an image: left, top, width and height.
pub type Region = (u32, u32, u32, u32);

/// Some rows of every wanted channel, which one thread fills.
struct Part<'a> {
    /// Texels by their number, without gaps inside a run.
    runs: Vec<Range<usize>>,
    /// First row in the image.
    top: usize,
    color: Option<&'a mut [[f32; 3]]>,
    /// Roughness, metal, relief and mask.
    single: [Option<&'a mut [f32]>; 4],
    /// Properties that change from place to place, each with its lane.
    shading: Vec<(usize, Option<&'a mut [f32]>)>,
}

/// Everything a step may look at besides lanes.
pub(super) struct Scene<'a> {
    pub inputs: &'a SurfaceInputs,
    pub measured: Vec<Arc<Vec<f32>>>,
    painted: Painted<'a>,
    /// The object's box in its own axes and in the scene's.
    boxes: [(Vec3, Vec3); 2],
}

/// The first `count` values, taken off the front of what is left.
fn cut<'a, T>(left: &mut Option<&'a mut [T]>, count: usize) -> Option<&'a mut [T]> {
    let (taken, rest) = left.take()?.split_at_mut(count);
    *left = Some(rest);
    Some(taken)
}

impl Program {
    /// Fill the whole image. `None` if `stop` was raised meanwhile.
    pub fn run(
        &self,
        inputs: &SurfaceInputs,
        painted: Painted,
        stop: &AtomicBool,
    ) -> Option<Filled> {
        let (width, height) = inputs.texels().dimensions();
        self.run_region(inputs, painted, (0, 0, width, height), stop)
    }

    /// Fill a rectangle of the image. `None` if it does not lie inside, if the paint
    /// is of another size, or if `stop` was raised meanwhile.
    pub fn run_region(
        &self,
        inputs: &SurfaceInputs,
        painted: Painted,
        region: Region,
        stop: &AtomicBool,
    ) -> Option<Filled> {
        let (width, height) = inputs.texels().dimensions();
        let (x, y, w, h) = region;
        let fits = x.checked_add(w).is_some_and(|end| end <= width)
            && y.checked_add(h).is_some_and(|end| end <= height);
        if !fits {
            return None;
        }
        let scene = self.scene(inputs, painted, stop)?;
        let mut out = self.empty(w, h);
        let parts = self.split(inputs, region, &mut out);
        let texels: usize = parts.iter().flat_map(|p| &p.runs).map(Range::len).sum();
        let threads = threads::for_layers(texels * self.ops.len().max(8), 1 << 14);
        let parts: Vec<Mutex<Part>> = parts.into_iter().map(Mutex::new).collect();
        threads::in_order(threads, parts.len(), |i| {
            // Each part belongs to the one thread that took its number.
            let mut part = parts[i].lock().unwrap_or_else(|e| e.into_inner());
            if !stop.load(Ordering::Relaxed) {
                self.fill(&scene, region, &mut part);
            }
        });
        drop(parts);
        (!stop.load(Ordering::Relaxed)).then_some(out)
    }

    /// Learn what the steps need to know about the surface. `None` if the paint is of
    /// another size, or if `stop` was raised meanwhile.
    pub(super) fn scene<'a>(
        &self,
        inputs: &'a SurfaceInputs,
        painted: Painted<'a>,
        stop: &AtomicBool,
    ) -> Option<Scene<'a>> {
        let bakes: Vec<Bake> = self.needs.iter().map(|n| bake_of(n, inputs)).collect();
        let measured = inputs.prepare(&bakes, stop)?;
        self.scene_with(inputs, painted, measured)
    }

    /// The same with measurements that were already made.
    pub(super) fn scene_with<'a>(
        &self,
        inputs: &'a SurfaceInputs,
        painted: Painted<'a>,
        measured: Vec<Arc<Vec<f32>>>,
    ) -> Option<Scene<'a>> {
        let (width, height) = inputs.texels().dimensions();
        let count = width as usize * height as usize;
        let fits = painted.mask.is_none_or(|m| m.len() == count)
            && painted.below.is_none_or(|c| c.len() == count);
        fits.then(|| Scene {
            inputs,
            measured,
            painted,
            boxes: [false, true].map(|scene| {
                // The scene's box needs every vertex; few programs ask for it.
                let wanted = self.ops.iter().any(|op| match op.code {
                    Code::Surface(Surface::Height { scene: s, .. }) => s == scene,
                    Code::Surface(Surface::Within) => !scene,
                    _ => false,
                });
                if wanted {
                    inputs.bounds(scene)
                } else {
                    (Vec3::ZERO, Vec3::ONE)
                }
            }),
        })
    }

    /// Room for the channels this program makes.
    fn empty(&self, width: u32, height: u32) -> Filled {
        let count = width as usize * height as usize;
        let c = &self.channels;
        let single = |lane: Option<u32>| lane.map(|_| vec![0.0; count]);
        Filled {
            width,
            height,
            color: c.color.map(|_| vec![[0.0; 3]; count]),
            roughness: single(c.roughness),
            metallic: single(c.metallic),
            relief: single(c.height),
            mask: single(c.mask),
            shading: c.shading.map(|lanes| {
                let plane = |lane: u32| match self.constants.get(lane as usize) {
                    Some(value) => Spread::Even(*value),
                    None => Spread::Texels(vec![0.0; count].into()),
                };
                Box::new(lanes.map(plane))
            }),
        }
    }

    /// Divide a rectangle into groups of rows of about equal work.
    fn split<'a>(
        &self,
        inputs: &SurfaceInputs,
        (x, y, w, h): Region,
        out: &'a mut Filled,
    ) -> Vec<Part<'a>> {
        let texels = inputs.texels();
        let stride = texels.dimensions().0 as usize;
        let mut color = out.color.as_deref_mut();
        let mut single = [
            out.roughness.as_deref_mut(),
            out.metallic.as_deref_mut(),
            out.relief.as_deref_mut(),
            out.mask.as_deref_mut(),
        ];
        let lanes = self.channels.shading.into_iter().flatten();
        let channels = out.shading.iter_mut().flat_map(|all| all.iter_mut());
        let mut shading: Vec<(usize, Option<&mut [f32]>)> = lanes
            .zip(channels)
            .filter_map(|(lane, channel)| match channel {
                Spread::Texels(plane) => Some((lane as usize, Some(&mut plane[..]))),
                Spread::Even(_) => None,
            })
            .collect();
        let mut parts = Vec::new();
        let (mut top, mut runs, mut found) = (y, Vec::<Range<usize>>::new(), 0);
        for row in y..y + h {
            let start = row as usize * stride + x as usize;
            let run = texels.first_from(start)..texels.first_from(start + w as usize);
            found += run.len();
            match runs.last_mut() {
                // Over the full width, one row follows the other.
                Some(last) if last.end == run.start => last.end = run.end,
                _ => runs.push(run),
            }
            if found < BATCH * SHARE && row + 1 < y + h {
                continue;
            }
            let count = (row + 1 - top) as usize * w as usize;
            parts.push(Part {
                runs: std::mem::take(&mut runs),
                top: top as usize,
                color: cut(&mut color, count),
                single: single.each_mut().map(|channel| cut(channel, count)),
                shading: shading
                    .iter_mut()
                    .map(|(lane, plane)| (*lane, cut(plane, count)))
                    .collect(),
            });
            (top, found) = (row + 1, 0);
        }
        parts
    }

    fn fill(&self, scene: &Scene, (left, _, width, _): Region, part: &mut Part) {
        let stride = scene.inputs.texels().dimensions().0 as usize;
        let mut lanes: Vec<Vec<f32>> = vec![Vec::new(); self.lanes];
        for (i, lane) in lanes.iter_mut().enumerate() {
            *lane = vec![self.constants.get(i).copied().unwrap_or(0.0); BATCH];
        }
        let c = &self.channels;
        let single = [c.roughness, c.metallic, c.height, c.mask];
        let batches = part.runs.iter().flat_map(|run| {
            let batch = move |start: usize| start..(start + BATCH).min(run.end);
            run.clone().step_by(BATCH).map(batch)
        });
        for texels in batches {
            for op in &self.ops {
                let first = op.outputs.start as usize;
                // Steps write four lanes at most.
                let mut out: [Vec<f32>; 4] = from_fn(|i| {
                    let lane = first + i;
                    if lane < op.outputs.end as usize {
                        std::mem::take(&mut lanes[lane])
                    } else {
                        Vec::new()
                    }
                });
                let inputs: [&[f32]; INPUTS] = from_fn(|i| {
                    op.inputs
                        .get(i)
                        .map_or(&[][..], |lane| &lanes[*lane as usize][..])
                });
                step(&op.code, scene, texels.clone(), &inputs, &mut out);
                for (i, lane) in out.into_iter().enumerate() {
                    if first + i < op.outputs.end as usize {
                        lanes[first + i] = lane;
                    }
                }
            }
            // Whatever a graph calculates, what reaches the layer is a number.
            let finite = |v: f32| if v.is_finite() { v } else { 0.0 };
            for (i, texel) in texels.enumerate() {
                let place = scene.inputs.texels().index(texel) - part.top * stride;
                let at = place / stride * width as usize + place % stride - left as usize;
                if let (Some(color), Some(from)) = (&mut part.color, c.color) {
                    color[at] = from.map(|lane| finite(lanes[lane as usize][i]));
                }
                for (channel, from) in part.single.iter_mut().zip(single) {
                    if let (Some(channel), Some(lane)) = (channel, from) {
                        channel[at] = finite(lanes[lane as usize][i]);
                    }
                }
                for (lane, plane) in &mut part.shading {
                    if let Some(plane) = plane {
                        plane[at] = finite(lanes[*lane][i]);
                    }
                }
            }
        }
    }
}

pub(super) fn lamp(from: LightFrom, inputs: &SurfaceInputs) -> Lamp {
    match from {
        LightFrom::Sun => Lamp::Far(inputs.direction_from_scene(inputs.placement().sun)),
        LightFrom::Direction { to, scene: true } => Lamp::Far(inputs.direction_from_scene(to)),
        LightFrom::Direction { to, .. } => Lamp::Far(to.normalize_or(Vec3::Y)),
        LightFrom::Point { at, scene: true } => Lamp::Near(inputs.place_from_scene(at)),
        LightFrom::Point { at, .. } => Lamp::Near(at),
    }
}

pub(super) fn bake_of(need: &Need, inputs: &SurfaceInputs) -> Bake {
    match *need {
        Need::Edges { size } => Bake::Edges { size },
        Need::Cavities { size } => Bake::Cavities { size },
        Need::Occlusion { reach } => Bake::Occlusion { reach },
        Need::Thickness { reach } => Bake::Thickness { reach },
        Need::Shadow { from, softness } => Bake::Shadow {
            light: lamp(from, inputs),
            softness,
        },
    }
}

/// Three lanes as one place, direction or colour.
#[inline(always)]
fn triple(lanes: &[&[f32]], first: usize, i: usize) -> Vec3 {
    Vec3::new(lanes[first][i], lanes[first + 1][i], lanes[first + 2][i])
}

/// Run one step over a batch.
fn step(
    code: &Code,
    scene: &Scene,
    texels: Range<usize>,
    a: &[&[f32]; INPUTS],
    out: &mut [Vec<f32>; 4],
) {
    let count = texels.len();
    // Loops over lanes of a known length need no bounds checks.
    macro_rules! one {
        (|$i:ident| $value:expr) => {
            for ($i, o) in out[0][..count].iter_mut().enumerate() {
                *o = $value;
            }
        };
    }
    macro_rules! three {
        (|$i:ident| $value:expr) => {{
            let [x, y, z, _] = out;
            let lanes = x[..count].iter_mut().zip(&mut y[..count]).zip(&mut z[..count]);
            for ($i, ((x, y), z)) in lanes.enumerate() {
                let v: Vec3 = $value;
                (*x, *y, *z) = (v.x, v.y, v.z);
            }
        }};
    }
    macro_rules! two {
        (|$i:ident| $value:expr) => {{
            let [x, y, ..] = out;
            for ($i, (x, y)) in x[..count].iter_mut().zip(&mut y[..count]).enumerate() {
                (*x, *y) = $value;
            }
        }};
    }
    match code {
        Code::Surface(s) => surface(*s, scene, texels, out),
        Code::Measured(at) => out[0][..count].copy_from_slice(&scene.measured[*at][texels]),
        Code::Lit(from) => {
            let lamp = lamp(*from, scene.inputs);
            one!(|i| {
                let n = triple(a, 0, i);
                let to = match lamp {
                    Lamp::Far(to) => to,
                    Lamp::Near(_) => lamp.from(scene.inputs.position(texels.start + i)).0,
                };
                bake::lit(n, to, a[3][i])
            });
        }
        Code::Facing => one!(|i| {
            let direction = triple(a, 3, i).normalize_or(Vec3::Y);
            let angle = a[6][i].clamp(0.0, 180.0).to_radians();
            bake::facing(triple(a, 0, i), direction, angle, a[7][i].clamp(0.0, 1.0))
        }),
        Code::Arithmetic(code) => arithmetic(*code, a[0], a[1], &mut out[0][..count]),
        Code::Clamp => one!(|i| a[0][i].clamp(0.0, 1.0)),
        Code::Brightness => one!(|i| 0.2126 * a[0][i] + 0.7152 * a[1][i] + 0.0722 * a[2][i]),
        Code::Mean => one!(|i| (a[0][i] + a[1][i] + a[2][i]) / 3.0),
        Code::Vector(VectorArithmetic::Cross) => {
            three!(|i| triple(a, 0, i).cross(triple(a, 3, i)));
        }
        Code::Vector(VectorArithmetic::Normalize) => {
            three!(|i| triple(a, 0, i).normalize_or_zero());
        }
        Code::Dot => one!(|i| triple(a, 0, i).dot(triple(a, 3, i))),
        Code::MapRange {
            smooth: eased,
            clamp,
        } => one!(|i| {
            let (low, high) = (a[1][i], a[2][i]);
            let range = high - low;
            let t = if range.abs() > 1.0e-9 {
                (a[0][i] - low) / range
            } else {
                f32::from(u8::from(a[0][i] >= high))
            };
            let t = if *clamp { t.clamp(0.0, 1.0) } else { t };
            let t = if *eased { smooth(t) } else { t };
            a[3][i] + (a[4][i] - a[3][i]) * t
        }),
        Code::Lerp => one!(|i| a[1][i] + (a[2][i] - a[1][i]) * a[0][i].clamp(0.0, 1.0)),
        Code::Mix(blend) => three!(|i| {
            let clamped = |v: Vec3| v.clamp(Vec3::ZERO, Vec3::ONE);
            let (above, below) = (clamped(triple(a, 1, i)), clamped(triple(a, 4, i)));
            let mixed = Vec3::from(blend.mix(above.to_array(), below.to_array()));
            below + (mixed - below) * a[0][i].clamp(0.0, 1.0)
        }),
        Code::HeightBlend => two!(|i| {
            let amount = a[0][i].clamp(0.0, 1.0);
            let (below, above) = (a[1][i], a[2][i]);
            let soft = a[3][i].clamp(0.01, 1.0) * 0.5;
            // The upper surface rises from beneath the lower one to above it.
            let level = above + (amount * 2.0 - 1.0) * (1.0 + soft);
            let mask = smooth((level - below) / (2.0 * soft) + 0.5);
            (mask, below + (above - below) * mask)
        }),
        Code::Ramp { stops, between } => three!(|i| ramp(stops, *between, a[0][i])),
        Code::Hsv => three!(|i| {
            let c = triple(a, 0, i).clamp(Vec3::ZERO, Vec3::ONE);
            let (h, s, v) = to_hsv(c.to_array().map(encode));
            let hue = (h + a[3][i] / 360.0).rem_euclid(1.0);
            let saturation = (s * a[4][i]).clamp(0.0, 1.0);
            let c = from_hsv(hue, saturation, (v * a[5][i]).clamp(0.0, 1.0));
            Vec3::from(c.map(decode))
        }),
        Code::Levels => one!(|i| {
            let (black, white) = (a[1][i], a[2][i]);
            let t = ((a[0][i] - black) / (white - black).max(1.0e-3)).clamp(0.0, 1.0);
            let t = t.powf(1.0 / a[3][i].max(0.01));
            a[4][i] + (a[5][i] - a[4][i]) * t
        }),
        Code::RandomColor => three!(|i| {
            let r = units(noise::scramble(a[0][i].to_bits() ^ 0x3C6E_F372));
            // Clear colours that differ in hue rather than in brightness.
            Vec3::from(from_hsv(r.x, 0.35 + 0.5 * r.y, 0.45 + 0.5 * r.z))
        }),
        Code::Mapping { turn, scale } => {
            three!(|i| *turn * (triple(a, 0, i) - triple(a, 3, i)) * *scale);
        }
        Code::Warp { seed } => three!(|i| {
            let size = a[5][i].max(1.0e-6);
            let (p, count) = (triple(a, 0, i), a[6][i].clamp(1.0, 6.0));
            let (mut push, mut q, mut strength) = (Vec3::ZERO, p / size, 1.0);
            let mut left = count;
            while left > 0.0 {
                push += noise::gradient3(q, *seed) * (strength * left.min(1.0));
                q = q * 2.1 + 5.7;
                strength *= 0.5;
                left -= 1.0;
            }
            p + push * a[4][i]
        }),
        Code::Noise { style, seed } => one!(|i| {
            let size = a[4][i].max(1.0e-6);
            let mut p = triple(a, 0, i) / size;
            let distortion = a[8][i];
            if distortion > 0.0 {
                p += noise::gradient3(p * 0.9 + 3.1, seed ^ 0xD157) * distortion;
            }
            let octaves = Octaves {
                count: a[5][i],
                roughness: a[6][i].clamp(0.0, 1.0),
                step: a[7][i].clamp(1.1, 8.0),
            };
            noise::layered(p, a[3][i] / size, octaves, *style, *seed)
        }),
        Code::Cells {
            metric,
            border,
            seed,
        } => {
            for i in 0..count {
                let p = triple(a, 0, i) / a[3][i].max(1.0e-6);
                let c = noise::cells(p, a[4][i], *metric, *border, *seed);
                out[0][i] = c.first;
                out[1][i] = c.second;
                out[2][i] = c.border;
                out[3][i] = unit(c.id);
            }
        }
        Code::Grains { seed } => one!(|i| {
            let c = triple(a, 0, i) / a[3][i].max(1.0e-6);
            let [x, y, z] = c.to_array().map(|v| noise::cell(v).0);
            unit(noise::hash(x, y, z, *seed))
        }),
        Code::Streaks { along, seed } => {
            // How often the pattern repeats around an axis has to be whole.
            let (low, high) = scene.inputs.bounds(false);
            one!(|i| {
                let streak = Streak {
                    place: triple(a, 0, i),
                    texel: a[3][i],
                    size: a[4][i].max(1.0e-6),
                    length: a[5][i].max(a[4][i]).max(1.0e-6),
                    detail: a[6][i].clamp(1.0, 12.0),
                    direction: triple(a, 7, i),
                };
                streak.value(*along, high.abs().max(low.abs()), *seed)
            });
        }
        Code::Wood { axis, seed } => two!(|i| {
            let (p, size) = (triple(a, 0, i), a[4][i].max(1.0e-6));
            wood(axis.last(p), a[3][i], size, a[5][i], a[6][i], *seed)
        }),
        Code::Veins { seed } => two!(|i| {
            let size = a[4][i].max(1.0e-6);
            let place = triple(a, 0, i) / size;
            veins(place, a[3][i] / size, a[5][i], a[6][i], a[7][i], *seed)
        }),
        Code::Stripes { axis, wave, seed } => one!(|i| {
            let size = a[4][i].max(1.0e-6);
            let p = triple(a, 0, i) / size;
            let push = if a[6][i] > 0.0 {
                noise::gradient(p * 0.7, *seed) * a[6][i]
            } else {
                0.0
            };
            stripe(axis.last(p).z + push, a[3][i] / size, *wave, a[5][i])
        }),
        Code::Plane {
            plane,
            projection,
            seed,
        } => two!(|i| {
            let settings = from_fn(|s| a[7 + s].get(i).copied().unwrap_or(0.0));
            let seen = |p: Vec2, side: u32| {
                on_plane(*plane, p, a[6][i], &settings, seed.wrapping_add(side * 101))
            };
            projected(*projection, triple(a, 0, i), triple(a, 3, i), seen)
        }),
        Code::Patches => one!(|i| {
            let p = triple(a, 0, i) / a[3][i].max(1.0e-6);
            let n = noise3(p + 7.0) * 0.65 + noise3(p * 2.7 + 3.0) * 0.35;
            ((n - 0.5) * 1.7 + 0.5).clamp(0.0, 1.0)
        }),
        Code::MaskShape(shape) => one!(|i| shaped(shape, triple(a, 0, i), a[3][i])),
        Code::MaskBlend { blend, opacity } => one!(|i| {
            let (below, v) = (a[0][i], a[1][i]);
            below + (joined(*blend, below, v) - below) * opacity
        }),
    }
}

/// Read a property of the surface for a batch.
pub(super) fn surface(s: Surface, scene: &Scene, texels: Range<usize>, out: &mut [Vec<f32>; 4]) {
    let inputs = scene.inputs;
    let placement = inputs.placement();
    let [first, second, third, _] = out;
    let mut three = |value: &dyn Fn(usize) -> Vec3| {
        for (o, i) in texels.clone().enumerate() {
            let v = value(i);
            (first[o], second[o], third[o]) = (v.x, v.y, v.z);
        }
    };
    let within = |v: f32, low: f32, high: f32| (v - low) / (high - low).max(1.0e-9);
    let turn: Mat3 = inputs.turn();
    match s {
        Surface::Position => return three(&|i| inputs.position(i)),
        Surface::Turned => return three(&|i| turn * inputs.position(i)),
        Surface::Scene => {
            return three(&|i| turn * inputs.position(i) + placement.origin);
        }
        Surface::Within => {
            let (low, high) = scene.boxes[0];
            return three(&|i| {
                let p = inputs.position(i);
                Vec3::from_array(from_fn(|c| within(p[c], low[c], high[c])))
            });
        }
        Surface::Uv => return three(&|i| inputs.uv(i).extend(0.0)),
        Surface::Normal { flat: true } => return three(&|i| inputs.flat_normal(i)),
        Surface::Normal { flat: false } => return three(&|i| inputs.normal(i)),
        Surface::SceneNormal { flat } => {
            let turn = inputs.turn_normals();
            return three(&|i| {
                let n = if flat {
                    inputs.flat_normal(i)
                } else {
                    inputs.normal(i)
                };
                (turn * n).normalize_or_zero()
            });
        }
        Surface::Along(along) => {
            return three(&|i| {
                let n = inputs.normal(i);
                let d = match along {
                    Along::Around(axis) => axis.vector().cross(inputs.position(i)),
                    Along::Axis(axis) => axis.vector(),
                    Along::U => inputs.tangents(i)[0],
                    Along::V => inputs.tangents(i)[1],
                    Along::Ridges => inputs.ridge(i, n),
                };
                (d - n * d.dot(n)).normalize_or(n.any_orthonormal_vector())
            });
        }
        Surface::ColorBelow => {
            return three(&|i| {
                let paint = scene.painted.below.map(|c| c[inputs.texels().index(i)]);
                paint.map_or(Vec3::ZERO, |[r, g, b, a]| {
                    if a > 0.0 {
                        Vec3::new(r, g, b) / a
                    } else {
                        Vec3::ZERO
                    }
                })
            });
        }
        _ => {}
    }
    let mut one = |value: &dyn Fn(usize) -> f32| {
        for (o, i) in texels.clone().enumerate() {
            first[o] = value(i);
        }
    };
    match s {
        Surface::Footprint => one(&|i| inputs.footprint(i)),
        Surface::Height {
            axis,
            scene: turned,
        } => {
            let (low, high) = scene.boxes[usize::from(turned)];
            let (low, high) = (axis.last(low).z, axis.last(high).z);
            let turn = if turned { turn } else { Mat3::IDENTITY };
            one(&|i| within(axis.last(turn * inputs.position(i)).z, low, high));
        }
        Surface::Part { seed } => one(&|i| unit(inputs.piece(i, false, seed))),
        Surface::Island { seed } => one(&|i| unit(inputs.piece(i, true, seed))),
        Surface::Object { seed } => {
            let value = unit(noise::hash(placement.object as i32, 7, 7, seed));
            one(&|_| value);
        }
        // Nothing is hidden before a mask is painted.
        Surface::PaintedMask => one(&|i| {
            let mask = scene.painted.mask;
            mask.map_or(1.0, |m| m[inputs.texels().index(i)])
        }),
        Surface::OpacityBelow => one(&|i| {
            let color = scene.painted.below;
            color.map_or(0.0, |c| c[inputs.texels().index(i)][3])
        }),
        _ => unreachable!("three-lane properties return above"),
    }
}

fn arithmetic(code: Arithmetic, a: &[f32], b: &[f32], out: &mut [f32]) {
    let count = out.len();
    let lanes = out.iter_mut().zip(&a[..count]).zip(&b[..count]);
    // One loop for each operation, so that the simple ones run several at a time.
    macro_rules! each {
        ($f:expr) => {{
            let f = $f;
            for ((o, a), b) in lanes {
                *o = f(*a, *b);
            }
        }};
    }
    match code {
        Arithmetic::Add => each!(|a: f32, b: f32| a + b),
        Arithmetic::Subtract => each!(|a: f32, b: f32| a - b),
        Arithmetic::Multiply => each!(|a: f32, b: f32| a * b),
        Arithmetic::Divide => each!(|a: f32, b: f32| if b == 0.0 { 0.0 } else { a / b }),
        Arithmetic::Power => each!(|a: f32, b: f32| a.max(0.0).powf(b)),
        Arithmetic::Minimum => each!(|a: f32, b: f32| a.min(b)),
        Arithmetic::Maximum => each!(|a: f32, b: f32| a.max(b)),
        Arithmetic::Invert => each!(|a: f32, _: f32| 1.0 - a),
        Arithmetic::Absolute => each!(|a: f32, _: f32| a.abs()),
        Arithmetic::Root => each!(|a: f32, _: f32| a.max(0.0).sqrt()),
        Arithmetic::Sine => each!(|a: f32, _: f32| a.sin()),
        Arithmetic::Fraction => each!(|a: f32, _: f32| a - a.floor()),
        Arithmetic::Floor => each!(|a: f32, _: f32| a.floor()),
        Arithmetic::Remainder => each!(|a: f32, b: f32| if b == 0.0 {
            0.0
        } else {
            a - b * (a / b).floor()
        }),
        Arithmetic::Greater => each!(|a: f32, b: f32| f32::from(u8::from(a > b))),
        Arithmetic::Less => each!(|a: f32, b: f32| f32::from(u8::from(a < b))),
    }
}

fn ramp(stops: &[RampStop], between: Between, v: f32) -> Vec3 {
    let index = stops.partition_point(|s| s.at <= v);
    let after = (index < stops.len()).then_some(index);
    let color = |i: usize| Vec3::from(stops[i].color);
    match after {
        Some(0) => color(0),
        None => color(stops.len() - 1),
        Some(i) if between == Between::Steps => color(i - 1),
        Some(i) => {
            let (low, high) = (stops[i - 1].at, stops[i].at);
            let t = (v - low) / (high - low);
            let t = if between == Between::Smooth {
                smooth(t)
            } else {
                t
            };
            color(i - 1).lerp(color(i), t)
        }
    }
}

struct Streak {
    place: Vec3,
    texel: f32,
    size: f32,
    length: f32,
    detail: f32,
    /// Unit vector along the surface.
    direction: Vec3,
}

impl Streak {
    fn value(&self, along: Along, extent: Vec3, seed: u32) -> f32 {
        let (mut sum, mut total, mut strength) = (0.0, 0.0, 1.0);
        let (mut size, mut length, mut left) = (self.size, self.length, self.detail);
        let mut seed = seed;
        while left > 0.0 {
            let part = strength * left.min(1.0);
            let shown = noise::fade(size / self.texel.max(1.0e-9));
            total += part;
            if shown > 0.0 {
                sum += part * shown * self.octave(along, extent, size, length, seed);
            }
            (size, length) = (size * 0.5, length * 0.62);
            strength *= 0.65;
            left -= 1.0;
            seed = seed.wrapping_add(0x51ED);
        }
        (0.5 + sum / total * 0.95).clamp(0.0, 1.0)
    }

    fn octave(&self, along: Along, extent: Vec3, size: f32, length: f32, seed: u32) -> f32 {
        let p = self.place;
        match along {
            Along::Axis(axis) => {
                // Stretching space itself keeps streaks whole over every bend.
                let q = axis.last(p);
                let q = Vec3::new(q.x / size, q.y / size, q.z / length);
                noise::gradient(q, seed)
            }
            Along::Around(axis) => {
                let q = axis.last(p);
                let across = axis.last(extent);
                let around = TAU * across.x.max(across.y);
                let period = (around / length).round().clamp(3.0, 4096.0);
                let angle = (q.y.atan2(q.x) / TAU + 0.5) * period;
                let radius = Vec2::new(q.x, q.y).length();
                let q = Vec3::new(q.z / size, radius / size, angle);
                noise::gradient_round(q, seed, period as i32)
            }
            Along::U | Along::V | Along::Ridges => {
                // The average along a line: long where the line runs, fine across.
                const MOST: f32 = 24.0;
                let steps = (length / size * 1.5).clamp(2.0, MOST);
                let count = steps.ceil() as i32;
                let gap = self.direction * (size * 0.66);
                let start = p - gap * ((count - 1) as f32 * 0.5);
                let sum: f32 = (0..count)
                    .map(|i| noise::gradient((start + gap * i as f32) / size, seed))
                    .sum();
                // Averages of many values lie close together.
                sum / (count as f32).sqrt() * 0.9
            }
        }
    }
}

/// Rings around the third axis, and fibres along it.
fn wood(p: Vec3, texel: f32, size: f32, distortion: f32, sharpness: f32, seed: u32) -> (f32, f32) {
    // A trunk changes far more slowly along its length than across.
    let slow = Vec3::new(p.x, p.y, p.z * 0.12) / (size * 5.0);
    let bend = noise::gradient3(slow, seed) + noise::gradient3(slow * 2.7 + 9.0, seed ^ 3) * 0.3;
    let off = Vec2::new(p.x, p.y) + Vec2::new(bend.x, bend.y) * (size * 3.0 * distortion);
    let radius = off.length() / size + bend.z * distortion * 0.6;
    let (ring, t) = noise::cell(radius);
    // Light spring wood darkens slowly to a sharp end.
    let soft = (0.5 * (1.0 - sharpness)).max(texel / size).clamp(0.02, 0.5);
    let dark = smooth(t / (1.0 - soft)) * (1.0 - smooth((t - 1.0 + soft) / soft));
    let year = 0.65 + 0.35 * unit(noise::hash(ring, 0, 0, seed));
    let shown = noise::fade(size / texel.max(1.0e-9) * 0.5);
    let rings = 0.35 + (dark * year - 0.35) * shown;

    let fine = size * 0.06;
    let q = Vec3::new(p.x / fine, p.y / fine, p.z / (fine * 45.0));
    let one = noise::gradient(q, seed ^ 0xF1B) * noise::fade(fine / texel.max(1.0e-9));
    let two =
        noise::gradient(q * 0.37 + 4.0, seed ^ 0xF1C) * noise::fade(fine * 2.7 / texel.max(1.0e-9));
    let fibers = 0.5 + one * 0.45 + two * 0.45;
    (rings.clamp(0.0, 1.0), fibers.clamp(0.0, 1.0))
}

/// Thin branching lines, and the cloudiness between them.
fn veins(p: Vec3, texel: f32, width: f32, distortion: f32, detail: f32, seed: u32) -> (f32, f32) {
    let octaves = Octaves {
        count: detail,
        roughness: 0.55,
        step: 2.05,
    };
    let push = noise::gradient3(p * 0.8, seed) + noise::gradient3(p * 2.1, seed ^ 11) * 0.45;
    let q = p + push * distortion;
    // Lines run where a smooth field passes through zero.
    let line = |q: Vec3, width: f32, texel: f32, seed: u32| {
        let field = noise::gradient(q, seed) + noise::gradient(q * 2.3, seed ^ 7) * 0.35;
        let width = width.max(texel * 1.5).max(1.0e-4);
        let near = (1.0 - field.abs() / width).max(0.0);
        near * near
    };
    // A vein thins out and comes back along its way.
    let vary = noise::layered(p * 0.9 + 21.0, texel, octaves, Style::Soft, seed ^ 21);
    let wide = width * 0.35 * (0.15 + 1.5 * vary * vary);
    let main = line(q, wide, texel, seed ^ 1);
    let fine = line(q * 2.4 + 5.0, wide * 0.8, texel * 2.4, seed ^ 2) * 0.6;
    let clouds = noise::layered(q * 0.7, texel * 0.7, octaves, Style::Soft, seed ^ 31);
    (
        main.max(fine * smooth(vary * 2.0 - 0.5)).clamp(0.0, 1.0),
        clouds,
    )
}

fn stripe(at: f32, texel: f32, wave: Wave, balance: f32) -> f32 {
    let (_, t) = noise::cell(at);
    let shown = noise::fade(0.5 / texel.max(1.0e-9));
    let v = match wave {
        Wave::Sine => 0.5 - 0.5 * (t * TAU).cos(),
        Wave::Triangle => 1.0 - (t * 2.0 - 1.0).abs(),
        Wave::Saw => t,
        Wave::Square => {
            // Both edges are as wide as a texel.
            let from_middle = balance * 0.5 - (t - 0.5).abs();
            return (from_middle / texel.max(1.0e-6) + 0.5).clamp(0.0, 1.0) * shown
                + balance * (1.0 - shown);
        }
    };
    0.5 + (v - 0.5) * shown
}

/// A pattern on a plane at one place: its value and the random number of the piece.
fn on_plane(plane: Plane, p: Vec2, texel: f32, s: &[f32; 6], seed: u32) -> (f32, f32) {
    let least = |v: f32| v.max(1.0e-6);
    let named = |(v, name): (f32, u32)| (v, unit(name));
    match plane {
        Plane::Checker => {
            let q = p / least(s[0]);
            let soft = (texel / least(s[0])).clamp(1.0e-4, 0.5);
            // Positive on one kind of squares, with a step at every line.
            let side = |v: f32| {
                let (i, t) = noise::cell(v);
                let near = (t.min(1.0 - t) / soft + 0.5).min(1.0);
                let far = near * 2.0 - 1.0;
                if i & 1 == 0 { far } else { -far }
            };
            (0.5 + 0.5 * side(q.x) * side(q.y), 0.0)
        }
        Plane::Bricks => named(noise::bricks(
            p,
            texel,
            Bricks {
                size: Vec2::new(least(s[0]), least(s[1])),
                joint: s[2],
                bevel: s[3],
                wobble: s[4],
                shift: s[5],
            },
            seed,
        )),
        Plane::Squares => named(noise::bricks(
            p,
            texel,
            Bricks {
                size: Vec2::splat(least(s[0])),
                joint: s[1],
                bevel: s[2],
                wobble: 0.0,
                shift: 0.0,
            },
            seed,
        )),
        Plane::Hexagons => named(noise::hexagons(p, texel, least(s[0]), s[1], s[2], seed)),
        Plane::Dots => named(noise::dots(
            p,
            texel,
            Dots {
                spacing: least(s[0]),
                radius: s[1].clamp(0.0, 1.0) * 0.5,
                jitter: s[2].clamp(0.0, 1.0),
                vary: s[3].clamp(0.0, 1.0),
                hardness: s[4].clamp(0.0, 1.0),
            },
            seed,
        )),
        Plane::Scratches => {
            let lines = Scratches {
                length: least(s[0]),
                width: least(s[1]),
                density: s[2],
                angle: s[3].to_radians(),
                stray: s[4],
                bend: s[5],
            };
            (noise::scratches(p, texel, lines, seed), 0.0)
        }
    }
}

/// Lay a plane pattern on the surface. From all sides, the three views blend into
/// each other where the surface turns from one to the next.
fn projected(
    projection: Projection,
    p: Vec3,
    n: Vec3,
    seen: impl Fn(Vec2, u32) -> (f32, f32),
) -> (f32, f32) {
    // Y is up in both views from the side, so that rows of bricks stay level.
    let view = |axis: Axis| match axis {
        Axis::X => Vec2::new(p.z, p.y),
        Axis::Y => Vec2::new(p.x, p.z),
        Axis::Z => Vec2::new(p.x, p.y),
    };
    match projection {
        Projection::Flat => seen(Vec2::new(p.x, p.y), 0),
        Projection::Along(axis) => seen(view(axis), 0),
        Projection::Box => {
            let weights = n.abs().powf(12.0);
            let weights = weights / weights.element_sum().max(1.0e-9);
            let mut sum = (0.0, 0.0);
            let mut most = 0.0;
            let mut total = 0.0;
            for (i, axis) in [Axis::X, Axis::Y, Axis::Z].into_iter().enumerate() {
                let weight = weights[i];
                if weight < 0.02 {
                    continue;
                }
                let (value, piece) = seen(view(axis), i as u32);
                sum.0 += value * weight;
                total += weight;
                // A piece has one number, never a mixture of two.
                if weight > most {
                    (most, sum.1) = (weight, piece);
                }
            }
            if total > 0.0 {
                (sum.0 / total, sum.1)
            } else {
                seen(view(Axis::Z), 2)
            }
        }
    }
}

/// Threshold, contrast and irregular border of a mask, as the first mask tools
/// have always shaped them.
#[inline(always)]
fn shaped(s: &MaskShape, at: Vec3, value: f32) -> f32 {
    let threshold = 1.0 - s.amount;
    let width = 1.0 - s.contrast * 0.96;
    // Nothing at all to find stays bare however much is asked for.
    let present = (value * 20.0).clamp(0.0, 1.0);
    let rough = if s.breakup > 0.0 {
        let q = at / s.grain;
        noise3(q + 19.0) * 0.6 + noise3(q * 3.1) * 0.4 - 0.5
    } else {
        0.0
    };
    let v = value + rough * s.breakup * 1.2 * present;
    // The ends of `amount` mean nothing and everything.
    let t = threshold * (1.0 + width) - width * 0.5;
    let k = smooth((v - t) / width.max(0.02) + 0.5) * present;
    if s.invert { 1.0 - k } else { k }
}

#[inline(always)]
fn joined(blend: MaskBlend, below: f32, v: f32) -> f32 {
    match blend {
        MaskBlend::Replace => v,
        MaskBlend::Multiply => below * v,
        MaskBlend::Add => (below + v).min(1.0),
        MaskBlend::Subtract => (below - v).max(0.0),
        MaskBlend::Lighten => below.max(v),
        MaskBlend::Darken => below.min(v),
        MaskBlend::Screen => below + v - below * v,
        MaskBlend::Overlay if below <= 0.5 => 2.0 * below * v,
        MaskBlend::Overlay => 1.0 - 2.0 * (1.0 - below) * (1.0 - v),
        MaskBlend::Difference => (below - v).abs(),
    }
}
