//! Occlusion, thickness and shadows, by following rays through the object.
//!
//! Occlusion and thickness change slowly over a surface. They are measured at
//! [`Probes`], spread evenly over the object rather than over its texture, and
//! blended from there to the texels. That takes a small part of the rays, evens
//! out what noise is left, and shows no seams.

use glam::{IVec3, Vec2, Vec3};
use std::collections::HashMap;
use std::f32::consts::{PI, TAU};
use std::sync::atomic::{AtomicBool, Ordering};

use super::inputs::{Lamp, SurfaceInputs};
use super::noise::{scramble, smooth, unit};
use crate::threads;

/// Probes aimed for on a large surface.
const PROBES: f64 = 160_000.0;
/// Up to this many texels, each is measured itself.
const FEW_TEXELS: usize = 60_000;
/// Reach of the blend between probes, in the spacing they are chosen at.
const BLEND: f32 = 1.6;
const RAYS: u32 = 64;
/// Points that one thread works through at a time.
const PART: usize = 256;

/// Values for numbered points, in parallel. Unfinished once `stop` is raised.
fn follow(count: usize, stop: &AtomicBool, value: impl Fn(usize) -> f32 + Sync) -> Vec<f32> {
    let threads = threads::for_layers(count, PART * 4);
    let parts = threads::in_order(threads, count.div_ceil(PART), |part| {
        if stop.load(Ordering::Relaxed) {
            return Vec::new();
        }
        (part * PART..count.min((part + 1) * PART))
            .map(&value)
            .collect()
    });
    let mut out = parts.into_iter().flatten().collect::<Vec<f32>>();
    out.resize(count, 0.0);
    out
}

#[derive(Clone, Copy)]
pub(super) struct Probe {
    pub texel: u32,
    pub at: Vec3,
    pub normal: Vec3,
}

/// Points spread over the surface, each at the middle of some texel.
pub(super) enum Probes {
    EveryTexel,
    Spread {
        /// Size of the cells below.
        cell: f32,
        probes: Vec<Probe>,
        /// The probes of each cell of space.
        cells: HashMap<IVec3, (u32, u32)>,
    },
}

fn cell_of(at: Vec3, size: f32) -> IVec3 {
    (at / size).floor().as_ivec3()
}

/// The side of space that a direction points to most.
fn side_of(n: Vec3) -> i32 {
    let a = n.abs();
    let axis = if a.x >= a.y && a.x >= a.z {
        0
    } else if a.y >= a.z {
        1
    } else {
        2
    };
    axis * 2 + i32::from(n[axis as usize] < 0.0)
}

impl Probes {
    pub fn new(inputs: &SurfaceInputs) -> Self {
        let count = inputs.texels().len();
        if count <= FEW_TEXELS {
            return Self::EveryTexel;
        }
        let area = inputs.area();
        let texel = (area / count as f64).sqrt();
        let spacing = ((area / PROBES).sqrt().max(texel * 1.5) as f32).max(f32::MIN_POSITIVE);
        // Of each small cube and side of space, the texel nearest to its middle.
        type Chosen = HashMap<(IVec3, i32), (f32, Probe)>;
        const SHARE: usize = 1 << 15;
        let threads = threads::for_layers(count, SHARE);
        let choose = |chosen: &mut Chosen, key, distance: f32, probe: Probe| {
            let best = chosen.entry(key).or_insert((distance, probe));
            if (distance, probe.texel) < (best.0, best.1.texel) {
                *best = (distance, probe);
            }
        };
        let parts = threads::in_order(threads, count.div_ceil(SHARE), |part| {
            let mut chosen = Chosen::new();
            for i in part * SHARE..count.min((part + 1) * SHARE) {
                let (at, normal) = (inputs.position(i), inputs.normal(i));
                let cell = cell_of(at, spacing);
                let middle = (cell.as_vec3() + 0.5) * spacing;
                let probe = Probe {
                    texel: i as u32,
                    at,
                    normal,
                };
                let key = (cell, side_of(normal));
                choose(&mut chosen, key, middle.distance_squared(at), probe);
            }
            chosen
        });
        let mut all = Chosen::new();
        for (key, (distance, probe)) in parts.into_iter().flatten() {
            choose(&mut all, key, distance, probe);
        }
        let cell = spacing * BLEND;
        let mut probes: Vec<(IVec3, Probe)> = all
            .into_values()
            .map(|(_, p)| (cell_of(p.at, cell), p))
            .collect();
        probes.sort_unstable_by_key(|(c, p)| (c.x, c.y, c.z, p.texel));
        let mut cells = HashMap::new();
        for (i, (c, _)) in probes.iter().enumerate() {
            let range = cells.entry(*c).or_insert((i as u32, i as u32));
            range.1 = i as u32 + 1;
        }
        Self::Spread {
            cell,
            probes: probes.into_iter().map(|(_, p)| p).collect(),
            cells,
        }
    }

    /// Measure at every probe: `value` gets its place, its normal and a number.
    fn measure(
        &self,
        inputs: &SurfaceInputs,
        stop: &AtomicBool,
        value: impl Fn(Vec3, Vec3, Vec3, u32) -> f32 + Sync,
    ) -> Vec<f32> {
        match self {
            Self::EveryTexel => follow(inputs.texels().len(), stop, |i| {
                let normal = inputs.normal(i);
                value(inputs.position(i), normal, inputs.flat_normal(i), i as u32)
            }),
            Self::Spread { probes, .. } => follow(probes.len(), stop, |i| {
                let p = &probes[i];
                let flat = inputs.flat_normal(p.texel as usize);
                value(p.at, p.normal, flat, i as u32)
            }),
        }
    }

    /// Blend what was measured at the probes to every texel.
    pub fn spread(&self, inputs: &SurfaceInputs, found: &[f32], stop: &AtomicBool) -> Vec<f32> {
        let Self::Spread {
            cell,
            probes,
            cells,
        } = self
        else {
            return found.to_vec();
        };
        let count = inputs.texels().len();
        let threads = threads::for_layers(count, 1 << 14);
        const SHARE: usize = 1 << 13;
        let parts = threads::in_order(threads, count.div_ceil(SHARE), |part| {
            if stop.load(Ordering::Relaxed) {
                return Vec::new();
            }
            // Texels in a row share their neighbours, which are looked up once.
            let mut near: Vec<(Probe, f32)> = Vec::new();
            let mut here = IVec3::MAX;
            let texels = part * SHARE..count.min((part + 1) * SHARE);
            let blended = texels.map(|i| {
                let (at, normal) = (inputs.position(i), inputs.normal(i));
                let c = cell_of(at, *cell);
                if c != here {
                    here = c;
                    near.clear();
                    for offset in 0..27 {
                        let step = IVec3::new(offset % 3, offset / 3 % 3, offset / 9) - 1;
                        if let Some(&(from, to)) = cells.get(&(c + step)) {
                            let found = &found[from as usize..to as usize];
                            let probes = &probes[from as usize..to as usize];
                            near.extend(probes.iter().copied().zip(found.iter().copied()));
                        }
                    }
                }
                blend(&near, at, normal, *cell)
            });
            blended.collect::<Vec<f32>>()
        });
        let mut out: Vec<f32> = parts.into_iter().flatten().collect();
        out.resize(count, 0.0);
        out
    }
}

/// Average of the probes within `reach` that face the same way.
fn blend(near: &[(Probe, f32)], at: Vec3, normal: Vec3, reach: f32) -> f32 {
    let (mut sum, mut total) = (0.0, 0.0);
    for (p, value) in near {
        let close = 1.0 - p.at.distance_squared(at) / (reach * reach);
        let alike = p.normal.dot(normal);
        if close > 0.0 && alike > 0.0 {
            let weight = close * close * alike.powi(4);
            sum += value * weight;
            total += weight;
        }
    }
    if total > 1.0e-6 {
        return sum / total;
    }
    // A sliver between larger sides has no probe of its own.
    let nearest = near.iter().min_by(|a, b| {
        let far = |p: &Probe| p.at.distance_squared(at) * (2.0 - p.normal.dot(normal));
        far(&a.0).total_cmp(&far(&b.0))
    });
    nearest.map_or(0.0, |(_, v)| *v)
}

/// Directions around `n`, more of them the closer to it, evenly spread and turned
/// at random by `name`.
fn around(n: Vec3, rays: u32, name: u32) -> impl Iterator<Item = Vec3> {
    let (a, b) = n.any_orthonormal_pair();
    let h = scramble(name.wrapping_mul(0x9E37_79B1) ^ 0x1234_5678);
    let shift = Vec2::new(unit(h), unit(scramble(h)));
    (0..rays).map(move |i| {
        // Hammersley points, so that few rays cover all directions.
        let u = ((i as f32 + 0.5) / rays as f32 + shift.x).fract();
        let v = (i.reverse_bits() as f32 / 4_294_967_296.0 + shift.y).fract();
        let (sin, cos) = (v * TAU).sin_cos();
        let wide = u.sqrt();
        (a * (cos * wide) + b * (sin * wide) + n * (1.0 - u).max(0.0).sqrt()).normalize()
    })
}

/// How much the surroundings within `reach` hide each probe, from 0 to 1.
pub(super) fn occlusion(
    inputs: &SurfaceInputs,
    probes: &Probes,
    reach: f32,
    stop: &AtomicBool,
) -> Vec<f32> {
    let clearance = inputs.clearance();
    probes.measure(inputs, stop, |at, normal, flat, name| {
        let from = at + flat * clearance;
        let mut hidden = 0.0;
        for d in around(normal, RAYS, name) {
            // Smooth shading bends away from the triangle; rays may not enter it.
            let below = d.dot(flat);
            let d = if below < 0.0 {
                d - flat * (2.0 * below)
            } else {
                d
            };
            if let Some(t) = inputs.ray(from, d, reach) {
                hidden += 1.0 - t / reach;
            }
        }
        // Even deep corners leave some directions open or far.
        smooth_top(hidden / RAYS as f32 * 1.35)
    })
}

/// Bends the end of the range so that it is reached without a step.
fn smooth_top(v: f32) -> f32 {
    let v = v.clamp(0.0, 1.35) / 1.35;
    1.0 - (1.0 - v).powf(1.35)
}

/// How far the object reaches behind each probe, from 0 to 1 at `reach`.
pub(super) fn thickness(
    inputs: &SurfaceInputs,
    probes: &Probes,
    reach: f32,
    stop: &AtomicBool,
) -> Vec<f32> {
    const RAYS: u32 = 32;
    let clearance = inputs.clearance();
    probes.measure(inputs, stop, |at, normal, flat, name| {
        let from = at - flat * clearance;
        let mut sum = 0.0;
        for d in around(-normal, RAYS, name) {
            let above = d.dot(flat);
            let d = if above > 0.0 {
                d - flat * (2.0 * above)
            } else {
                d
            };
            sum += inputs.ray(from, d, reach).map_or(1.0, |t| t / reach);
        }
        sum / RAYS as f32
    })
}

/// Tangent of half the angle under which a light is seen, which is in degrees.
pub(super) fn width_of(softness: f32) -> f32 {
    (softness.clamp(0.0, 90.0) * 0.5).to_radians().tan()
}

/// Share of a light that is not blocked, for every texel. `softness` is the width
/// of the light as seen from the surface, in degrees.
pub(super) fn shadow(
    inputs: &SurfaceInputs,
    light: Lamp,
    softness: f32,
    stop: &AtomicBool,
) -> Vec<f32> {
    /// Rays that decide whether a texel lies at the edge of a shadow.
    const FEW: u32 = 5;
    const MANY: u32 = 24;
    let clearance = inputs.clearance() * 2.0;
    let wide = width_of(softness);
    follow(inputs.texels().len(), stop, |i| {
        let (at, flat) = (inputs.position(i), inputs.flat_normal(i));
        let (to, distance) = light.from(at);
        let facing = inputs.normal(i).dot(to);
        if facing <= 0.0 {
            return 0.0;
        }
        // Where only smooth shading faces the light, the triangle itself would
        // block it; start beyond the plane instead.
        let from = at + flat * clearance + to * (clearance * 0.5);
        let (a, b) = to.any_orthonormal_pair();
        let (u, v) = flat.any_orthonormal_pair();
        let texel = inputs.footprint(i) * 0.5;
        let name = scramble(i as u32);
        let open = |ray: u32, rays: u32| {
            let turn = TAU * (ray as f32 * 0.618_034 + unit(name));
            let out = if ray == 0 {
                0.0
            } else {
                (ray as f32 / (rays - 1) as f32).sqrt()
            };
            let (sin, cos) = turn.sin_cos();
            let d = (to + (a * cos + b * sin) * (out * wide)).normalize();
            let start = from + (u * sin - v * cos) * (out * texel);
            // Shading that is smoother than the triangles would show them here.
            if d.dot(flat) <= 0.0 {
                return smooth(facing / 0.1);
            }
            let blocked = inputs.ray(start, d, distance).is_some();
            f32::from(u8::from(!blocked))
        };
        let few: f32 = (0..FEW).map(|r| open(r, FEW)).sum();
        if few == 0.0 || few == FEW as f32 {
            return few / FEW as f32;
        }
        (0..MANY).map(|r| open(r, MANY)).sum::<f32>() / MANY as f32
    })
}

/// How a surface with normal `n` catches light from `to`. `wrap` lets it reach
/// around the edge of the lit side.
#[inline(always)]
pub(super) fn lit(n: Vec3, to: Vec3, wrap: f32) -> f32 {
    ((n.dot(to) + wrap) / (1.0 + wrap)).clamp(0.0, 1.0)
}

/// Whether a normal lies within `angle` (radians) of a direction; `softness` 1
/// eases from the direction itself all the way to that angle.
#[inline(always)]
pub(super) fn facing(n: Vec3, direction: Vec3, angle: f32, softness: f32) -> f32 {
    let rim = angle.min(PI).cos();
    let width = (softness * (1.0 - rim)).max(1.0e-4);
    ((n.dot(direction) - rim) / width).clamp(0.0, 1.0)
}
