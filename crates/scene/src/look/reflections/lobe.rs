//! How much a rough surface reflects from each direction.
//!
//! The engine looks reflections up as if they were seen from straight above, so a lobe
//! is round and depends only on the cosine between a direction and the mirrored one.

use super::NEAR;
use bevy::math::Vec3;
use std::f32::consts::{FRAC_PI_2, PI, TAU};

pub(super) struct Lobe {
    /// Square of the roughness as the engine calculates with it.
    square: f32,
    /// What is reflected at the angle `NEAR`.
    edge: f32,
}

/// One of the samples of the sharp part, around +Z.
pub(super) struct Sample {
    pub direction: Vec3,
    pub weight: f32,
    /// The level of the panorama whose texels are as large as what it stands for.
    pub level: f32,
}

/// The weight that the engine gives a direction, up to a factor.
#[inline(always)]
fn weight(square: f32, facing: f32) -> f32 {
    // Half of the angle, since the surface between both directions counts.
    let half = (1.0 + facing) * 0.5;
    let spread = 1.0 - half + half * square;
    let shade = square.sqrt() * 0.5;
    facing * facing / (spread * spread * (facing * (1.0 - shade) + shade))
}

impl Lobe {
    pub fn new(roughness: f32) -> Self {
        // The engine draws nothing sharper.
        let square = roughness.max(0.089).powi(4);
        Self {
            square,
            edge: weight(square, NEAR.cos()),
        }
    }

    /// Angle across which a point of light is seen at more than half its brightness.
    pub fn width(&self) -> f32 {
        2.5 * self.square.sqrt()
    }

    #[inline(always)]
    pub fn whole(&self, facing: f32) -> f32 {
        weight(self.square, facing)
    }

    /// The part without the peak, which is smooth.
    #[inline(always)]
    pub fn far(&self, facing: f32) -> f32 {
        self.whole(facing).min(self.edge)
    }

    /// How much of all light the peak has.
    pub fn near_part(&self) -> f32 {
        const STEPS: usize = 10_000;
        let (mut near, mut all) = (0.0f64, 0.0f64);
        for step in 0..STEPS {
            // Most steps are close to the middle, where the peak is.
            let at = (step as f64 + 0.5) / STEPS as f64;
            let (sin, cos) = (at.powi(3) * f64::from(FRAC_PI_2)).sin_cos();
            let ring = sin * at * at;
            let whole = self.whole(cos as f32);
            all += f64::from(whole) * ring;
            near += f64::from(whole - self.far(cos as f32)) * ring;
        }
        (near / all) as f32
    }

    /// Samples of the peak, for a panorama whose finest level has this edge.
    pub fn samples(&self, count: usize, edge: usize) -> Vec<Sample> {
        // The microfacets that reflect within the angle, by how often they occur.
        let outermost = (1.0 + NEAR.cos()) * 0.5;
        let share = (1.0 - outermost) / (1.0 + (self.square - 1.0) * outermost);
        let texel = 4.0 / (edge * edge) as f32;
        let mut samples: Vec<Sample> = (0..count)
            .map(|i| {
                let part = (i as f32 + 0.5) / count as f32 * share;
                let turn = (i as u32).reverse_bits() as f32 / 2.0f32.powi(32) * TAU;
                let half = (1.0 - part) / (1.0 + (self.square - 1.0) * part);
                let facing = 2.0 * half - 1.0;
                let side = 2.0 * (half * (1.0 - half)).sqrt();
                let spread = 1.0 - half + half * self.square;
                let often = 1.0 / (spread * spread);
                let angle = share * 4.0 * PI / (self.square * often * count as f32);
                Sample {
                    direction: Vec3::new(side * turn.cos(), side * turn.sin(), facing),
                    weight: (self.whole(facing) - self.edge).max(0.0) / often,
                    level: 0.5 * (angle / texel).log2(),
                }
            })
            .collect();
        let all: f32 = samples.iter().map(|sample| sample.weight).sum();
        for sample in &mut samples {
            sample.weight /= all;
        }
        samples
    }
}
