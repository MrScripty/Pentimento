//! Shape of a brush tip and how each dab varies from the last.
//!
//! A tip is evaluated at a point's own place on the brush, in units of the brush
//! radius. Canvases and 3D surfaces use the same tips: a canvas supplies pixel
//! offsets, a surface supplies distances measured along the object.

use glam::{Vec2, Vec3};
use serde::{Deserialize, Serialize};

use crate::brush::BrushPreset;
use crate::tiles::calculate_hardness_falloff;

/// Built-in tip shapes. Textured tips are generated, so they stay sharp at any size.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum BrushTip {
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

/// How a brush changes from dab to dab. Defaults leave every dab identical.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct BrushDynamics {
    pub tip: BrushTip,
    /// Paint laid by one dab. Brush opacity caps what the whole stroke lays.
    pub flow: f32,
    /// Tip rotation in degrees.
    pub angle: f32,
    /// Turn the tip with the direction of the stroke.
    pub follow_path: bool,
    /// Height of the tip as a fraction of its width.
    pub roundness: f32,
    /// Random reductions and offsets, each 0 to 1.
    pub size_jitter: f32,
    pub flow_jitter: f32,
    pub angle_jitter: f32,
    pub color_jitter: f32,
    /// Random sideways offset, in brush diameters.
    pub scatter: f32,
    pub pressure_flow: bool,
    /// Strength of the paper-like texture fixed to the painted object.
    pub grain: f32,
    /// Size of the grain, in the brush's own unit (pixels or centimetres).
    pub grain_scale: f32,
}

impl Default for BrushDynamics {
    fn default() -> Self {
        Self {
            tip: BrushTip::Round,
            flow: 1.0,
            angle: 0.0,
            follow_path: false,
            roundness: 1.0,
            size_jitter: 0.0,
            flow_jitter: 0.0,
            angle_jitter: 0.0,
            color_jitter: 0.0,
            scatter: 0.0,
            pressure_flow: false,
            grain: 0.0,
            grain_scale: 4.0,
        }
    }
}

impl BrushDynamics {
    /// Every value finite and inside its supported range.
    pub fn sanitized(self) -> Self {
        let d = Self::default();
        let unit = |v: f32, fallback: f32| {
            if v.is_finite() {
                v.clamp(0.0, 1.0)
            } else {
                fallback
            }
        };
        let within = |v: f32, low: f32, high: f32, fallback: f32| {
            if v.is_finite() {
                v.clamp(low, high)
            } else {
                fallback
            }
        };
        Self {
            flow: within(self.flow, 0.01, 1.0, d.flow),
            angle: if self.angle.is_finite() {
                self.angle.rem_euclid(360.0)
            } else {
                d.angle
            },
            roundness: within(self.roundness, 0.05, 1.0, d.roundness),
            size_jitter: unit(self.size_jitter, 0.0),
            flow_jitter: unit(self.flow_jitter, 0.0),
            angle_jitter: unit(self.angle_jitter, 0.0),
            color_jitter: unit(self.color_jitter, 0.0),
            scatter: within(self.scatter, 0.0, 4.0, 0.0),
            grain: unit(self.grain, 0.0),
            grain_scale: within(self.grain_scale, 0.1, 256.0, d.grain_scale),
            ..self
        }
    }

    /// Variation of the next dab.
    pub fn vary(&self, pressure: f32, random: &mut BrushRandom) -> DabVariation {
        // Drawing every value keeps one setting from reshuffling the others.
        let [size, flow, turn, side, along, hue, light, saturation] =
            std::array::from_fn(|_| random.next());
        let seed = random.bits();
        let pressure = if self.pressure_flow { pressure } else { 1.0 };
        DabVariation {
            size: 1.0 - size * self.size_jitter * 0.95,
            flow: self.flow * pressure * (1.0 - flow * self.flow_jitter),
            angle: self.angle.to_radians()
                + (turn - 0.5) * std::f32::consts::TAU * self.angle_jitter,
            offset: Vec2::new(along - 0.5, side - 0.5) * 2.0 * self.scatter,
            color: [hue, light, saturation].map(|v| (v - 0.5) * self.color_jitter),
            seed,
        }
    }
}

/// Deterministic random values, so a repeated stroke repeats exactly.
#[derive(Clone, Copy, Debug)]
pub struct BrushRandom(u32);

impl Default for BrushRandom {
    fn default() -> Self {
        Self(0x9E37_79B9)
    }
}
impl BrushRandom {
    /// Seed zero reproduces the editor's default sequence.
    pub fn seeded(seed: u32) -> Self {
        if seed == 0 {
            Self::default()
        } else {
            Self(seed)
        }
    }

    fn bits(&mut self) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0
    }
    fn next(&mut self) -> f32 {
        (self.bits() >> 8) as f32 / (1u32 << 24) as f32
    }
}

/// What one dab changes about the brush.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DabVariation {
    pub size: f32,
    pub flow: f32,
    /// Radians.
    pub angle: f32,
    /// In brush diameters.
    pub offset: Vec2,
    color: [f32; 3],
    pub seed: u32,
}
impl DabVariation {
    /// Shift the colour's hue, lightness and saturation; alpha is kept.
    pub fn color(&self, color: [f32; 4]) -> [f32; 4] {
        if self.color == [0.0; 3] {
            return color;
        }
        let [hue, light, saturation] = self.color;
        let gray = color[0] * 0.2126 + color[1] * 0.7152 + color[2] * 0.0722;
        // Rotation about the grey axis.
        let (sin, cos) = (hue * std::f32::consts::PI).sin_cos();
        let v = Vec3::new(color[0], color[1], color[2]);
        let k = Vec3::splat(1.0 / 3.0f32.sqrt());
        let turned = v * cos + k.cross(v) * sin + k * k.dot(v) * (1.0 - cos);
        let v = (Vec3::splat(gray) + (turned - gray) * (1.0 + saturation)) * (1.0 + light);
        let v = v.clamp(Vec3::ZERO, Vec3::ONE);
        [v.x, v.y, v.z, color[3]]
    }
}

/// One dab's outline, ready to evaluate.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DabShape {
    pub tip: BrushTip,
    pub hardness: f32,
    pub roundness: f32,
    /// Radians from the brush's own axis.
    pub angle: f32,
    pub seed: u32,
}

impl DabShape {
    /// The brush as one dab varies it.
    pub fn new(preset: &BrushPreset, variation: &DabVariation) -> Self {
        Self {
            tip: preset.dynamics.tip,
            hardness: preset.hardness,
            roundness: preset.dynamics.roundness,
            angle: variation.angle,
            seed: variation.seed,
        }
    }

    pub fn round(hardness: f32) -> Self {
        Self {
            tip: BrushTip::Round,
            hardness,
            roundness: 1.0,
            angle: 0.0,
            seed: 0,
        }
    }

    /// Farthest covered point, in brush radii.
    pub fn reach(&self) -> f32 {
        match self.tip {
            BrushTip::Square => std::f32::consts::SQRT_2,
            _ => 1.0,
        }
    }

    /// Coverage at `position` with its true `distance` from the centre, both in
    /// brush radii. `edge` is the size of one texel there.
    pub fn coverage(&self, position: Vec2, distance: f32, edge: f32) -> f32 {
        if self.tip == BrushTip::Round && self.roundness >= 1.0 {
            return rim(distance, edge)
                * calculate_hardness_falloff(distance.min(1.0), self.hardness);
        }
        let p = Vec2::from_angle(-self.angle).rotate(position);
        // Squashing the tip steepens its short side by the same factor.
        let q = Vec2::new(p.x, p.y / self.roundness);
        let d = if self.tip == BrushTip::Square {
            q.abs().max_element()
        } else {
            q.length()
        };
        let slope = if d > 0.0 {
            (Vec2::new(q.x, q.y / self.roundness).length() / q.length()).max(1.0)
        } else {
            1.0
        };
        let outline = rim(d, edge * slope);
        if outline <= 0.0 {
            return 0.0;
        }
        let falloff = calculate_hardness_falloff(d.min(1.0), self.hardness);
        outline * falloff * self.texture(q, d, edge)
    }

    fn texture(&self, p: Vec2, distance: f32, edge: f32) -> f32 {
        // Softness that keeps texture detail from flickering below one texel.
        let soft = |frequency: f32| 0.08 + (edge * frequency).min(1.0) * 0.4;
        let step = |value: f32, threshold: f32, width: f32| {
            smooth((value - threshold + width) / (2.0 * width))
        };
        let shift = Vec2::new((self.seed & 0xFF) as f32, (self.seed >> 8 & 0xFF) as f32) * 7.31;
        match self.tip {
            BrushTip::Round | BrushTip::Square => 1.0,
            BrushTip::Bristle => {
                // Hairs keep their place on the brush, so they draw lines.
                let hairs = noise(Vec2::new(p.x * 0.6, p.y * 17.0 + 5.3));
                let clumps = noise(Vec2::new(p.x * 0.4 + 9.0, p.y * 5.0));
                step(hairs * 0.65 + clumps * 0.35, 0.47, soft(17.0))
            }
            BrushTip::Chalk => {
                let n = fractal(p * 5.0 + shift);
                step(n, 0.36 + 0.22 * distance, soft(10.0))
            }
            BrushTip::Charcoal => {
                let n = noise(Vec2::new(p.x * 6.0, p.y * 22.0) + shift);
                let coarse = noise(p * 3.0 + shift);
                step(n * 0.6 + coarse * 0.4, 0.42 + 0.2 * distance, soft(22.0))
            }
            BrushTip::Sponge => {
                let hole = cell(p * 4.5 + shift);
                smooth((hole - 0.22) / (0.18 + soft(4.5)))
            }
            BrushTip::Cloud => smooth(fractal(p * 2.2 + shift) * 2.2 - 0.6),
            BrushTip::Spray => {
                let grid = p * 15.0 + shift;
                let (dot, size) = dot(grid, 0.55 * (1.0 - distance * 0.75));
                smooth((size - dot) / (0.1 + edge * 15.0) + 0.5)
            }
            BrushTip::Splatter => {
                let grid = p * 3.4 + shift;
                let (blob, size) = dot(grid, 0.8 * (1.05 - distance));
                let fleck = p * 9.0 + shift * 1.7;
                let (small, small_size) = dot(fleck, 0.3 * (1.0 - distance));
                smooth((size - blob) / (0.08 + edge * 3.4) + 0.5)
                    .max(smooth((small_size - small) / (0.1 + edge * 9.0) + 0.5))
            }
        }
    }
}

/// Paper-like texture at a place on the painted object. `position` is in grains.
pub fn grain(position: Vec3, strength: f32) -> f32 {
    if strength <= 0.0 {
        return 1.0;
    }
    let n = noise3(position) * 0.6 + noise3(position * 2.3 + 11.7) * 0.4;
    1.0 - strength * (1.0 - smooth((n - 0.3) / 0.35))
}

/// Fraction of a texel inside the outline; all lengths in brush radii.
pub(crate) fn rim(distance: f32, edge: f32) -> f32 {
    if edge <= 0.0 {
        return if distance <= 1.0 { 1.0 } else { 0.0 };
    }
    ((1.0 - distance) / edge + 0.5).clamp(0.0, 1.0)
}

fn smooth(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}
fn hash(x: i32, y: i32, z: i32) -> u32 {
    let mut h = (x as u32).wrapping_mul(0x9E37_79B1)
        ^ (y as u32).wrapping_mul(0x85EB_CA77)
        ^ (z as u32).wrapping_mul(0xC2B2_AE3D);
    h ^= h >> 15;
    h = h.wrapping_mul(0x2C1B_3C6D);
    h ^= h >> 12;
    h = h.wrapping_mul(0x297A_2D39);
    h ^ (h >> 15)
}
fn unit(h: u32) -> f32 {
    (h >> 8) as f32 / (1u32 << 24) as f32
}
/// Smooth value noise in 0 to 1.
pub(crate) fn noise(p: Vec2) -> f32 {
    noise3(Vec3::new(p.x, p.y, 0.0))
}
pub fn noise3(p: Vec3) -> f32 {
    let base = p.floor();
    let f = p - base;
    let f = f * f * (Vec3::splat(3.0) - 2.0 * f);
    let (x, y, z) = (base.x as i32, base.y as i32, base.z as i32);
    let at = |dx: i32, dy: i32, dz: i32| {
        unit(hash(
            x.wrapping_add(dx),
            y.wrapping_add(dy),
            z.wrapping_add(dz),
        ))
    };
    let row = |dy: i32, dz: i32| at(0, dy, dz) + (at(1, dy, dz) - at(0, dy, dz)) * f.x;
    let sheet = |dz: i32| row(0, dz) + (row(1, dz) - row(0, dz)) * f.y;
    if f.z == 0.0 {
        return sheet(0);
    }
    sheet(0) + (sheet(1) - sheet(0)) * f.z
}
fn fractal(p: Vec2) -> f32 {
    noise(p) * 0.55 + noise(p * 2.1 + 3.7) * 0.3 + noise(p * 4.3 + 8.1) * 0.15
}
/// Distance to the nearest scattered point.
fn cell(p: Vec2) -> f32 {
    let base = p.floor();
    let mut best = f32::MAX;
    for dy in -1..=1 {
        for dx in -1..=1 {
            let c = base + Vec2::new(dx as f32, dy as f32);
            let h = hash(c.x as i32, c.y as i32, 1);
            let at = c + Vec2::new(unit(h), unit(h.rotate_left(16)));
            best = best.min(at.distance_squared(p));
        }
    }
    best.sqrt()
}
/// Distance to this cell's dot and the dot's radius; the radius is negative in
/// cells without one. `chance` is the share of cells that hold a dot.
fn dot(p: Vec2, chance: f32) -> (f32, f32) {
    let c = p.floor();
    let h = hash(c.x as i32, c.y as i32, 2);
    let radius = 0.14 + 0.3 * unit(h.rotate_left(11));
    // Dots stay inside their cell, so no neighbour has to be visited.
    let room = 1.0 - 2.0 * radius;
    let at = c + radius + Vec2::new(unit(h), unit(h.rotate_left(20))) * room;
    let exists = unit(h.rotate_left(5)) < chance;
    (at.distance(p), if exists { radius } else { -1.0 })
}

#[cfg(test)]
mod tests {
    use super::*;

    const TIPS: [BrushTip; 9] = [
        BrushTip::Round,
        BrushTip::Square,
        BrushTip::Bristle,
        BrushTip::Chalk,
        BrushTip::Charcoal,
        BrushTip::Sponge,
        BrushTip::Cloud,
        BrushTip::Spray,
        BrushTip::Splatter,
    ];

    fn coverage(shape: &DabShape) -> Vec<f32> {
        let mut out = Vec::new();
        for y in -80..=80 {
            for x in -80..=80 {
                let p = Vec2::new(x as f32, y as f32) / 50.0;
                out.push(shape.coverage(p, p.length(), 0.02));
            }
        }
        out
    }

    #[test]
    fn every_tip_is_bounded_visible_and_stays_inside_its_reach() {
        let mut seen: Vec<Vec<f32>> = Vec::new();
        for tip in TIPS {
            let shape = DabShape {
                tip,
                seed: 1234,
                ..DabShape::round(0.7)
            };
            let values = coverage(&shape);
            assert!(values.iter().all(|v| (0.0..=1.0).contains(v)), "{tip:?}");
            let painted = values.iter().filter(|v| **v > 0.5).count();
            assert!(painted > 400, "{tip:?} paints only {painted} samples");
            for y in -80..=80 {
                for x in -80..=80 {
                    let p = Vec2::new(x as f32, y as f32) / 50.0;
                    if p.length() > shape.reach() + 0.05 {
                        assert_eq!(shape.coverage(p, p.length(), 0.02), 0.0, "{tip:?} {p}");
                    }
                }
            }
            assert!(!seen.contains(&values), "{tip:?} repeats another tip");
            seen.push(values);
        }
    }

    #[test]
    fn a_squashed_tip_turns_with_its_angle() {
        let mut shape = DabShape {
            roundness: 0.25,
            ..DabShape::round(1.0)
        };
        let (long, short) = (Vec2::new(0.8, 0.0), Vec2::new(0.0, 0.8));
        assert!(shape.coverage(long, 0.8, 0.01) > 0.99);
        assert_eq!(shape.coverage(short, 0.8, 0.01), 0.0);
        shape.angle = std::f32::consts::FRAC_PI_2;
        assert_eq!(shape.coverage(long, 0.8, 0.01), 0.0);
        assert!(shape.coverage(short, 0.8, 0.01) > 0.99);
    }

    #[test]
    fn variation_is_repeatable_and_absent_by_default() {
        let mut a = BrushRandom::default();
        let plain = BrushDynamics::default().vary(0.4, &mut a);
        assert_eq!((plain.size, plain.flow, plain.angle), (1.0, 1.0, 0.0));
        assert_eq!(plain.offset, Vec2::ZERO);
        assert_eq!(plain.color([0.2, 0.4, 0.6, 0.5]), [0.2, 0.4, 0.6, 0.5]);

        let wild = BrushDynamics {
            size_jitter: 1.0,
            flow_jitter: 1.0,
            angle_jitter: 1.0,
            color_jitter: 1.0,
            scatter: 1.0,
            pressure_flow: true,
            ..Default::default()
        };
        let run = || {
            let mut random = BrushRandom::default();
            (0..50)
                .map(|_| wild.vary(0.8, &mut random))
                .collect::<Vec<_>>()
        };
        assert_eq!(run(), run());
        for v in run() {
            assert!((0.0..=1.0).contains(&v.size) && (0.0..=0.8).contains(&v.flow));
            assert!(v.offset.abs().max_element() <= 1.0);
            let c = v.color([0.9, 0.1, 0.3, 0.5]);
            assert!(c.iter().all(|c| (0.0..=1.0).contains(c)) && c[3] == 0.5);
        }
    }

    #[test]
    fn unusable_settings_are_replaced() {
        let bad = BrushDynamics {
            flow: f32::NAN,
            angle: f32::INFINITY,
            roundness: 0.0,
            scatter: 90.0,
            grain_scale: 0.0,
            size_jitter: -1.0,
            ..Default::default()
        }
        .sanitized();
        assert_eq!((bad.flow, bad.angle, bad.roundness), (1.0, 0.0, 0.05));
        assert_eq!((bad.scatter, bad.size_jitter), (4.0, 0.0));
        assert!(bad.grain_scale > 0.0);
    }
}
