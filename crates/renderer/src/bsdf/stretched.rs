//! The energy of a stretched highlight. No single width stands for two of them: across its
//! grain a brushed surface can lose three times the light that it loses along it.
use super::*;
use std::sync::LazyLock;

/// Steps of the wider width, of the ratio of both, of the cosine, and of the square of the
/// cosine between the direction and the wider one along the surface.
const SIZE: [usize; 4] = [16, 8, 16, 6];
const COUNT: usize = SIZE[0] * SIZE[1] * SIZE[2] * SIZE[3];
const STEPS: usize = 16;

struct Energy {
    /// The two coefficients of Schlick's approximation, as in [`lobes`].
    splits: Vec<Vec2>,
    averages: Vec<Vec2>,
}

fn place(i: usize, axis: usize) -> f32 {
    i as f32 / (SIZE[axis] - 1) as f32
}

fn split(lobe: &Ggx, view: Vec3) -> Vec2 {
    let mut sum = Vec2::ZERO;
    for i in 0..STEPS * STEPS {
        let u = Vec2::new(
            ((i % STEPS) as f32 + 0.5) / STEPS as f32,
            ((i / STEPS) as f32 + 0.5) / STEPS as f32,
        );
        let half = lobe.visible_normal(view, u);
        let light = (-view).reflect(half);
        if light.z > 0. {
            let rim = (1. - view.dot(half).clamp(0., 1.)).powi(5);
            sum += Vec2::new(1. - rim, rim) * lobe.visibility(view, light);
        }
    }
    sum / (STEPS * STEPS) as f32
}

static ENERGY: LazyLock<Energy> = LazyLock::new(|| {
    let mut splits = Vec::with_capacity(COUNT);
    let mut averages = Vec::with_capacity(SIZE[0] * SIZE[1]);
    for i in 0..SIZE[0] * SIZE[1] {
        let wide = place(i / SIZE[1], 0).powi(2);
        let ratio = place(i % SIZE[1], 1).powi(2);
        let (stretch, _) = Stretch::from_widths(Vec3::X, Vec2::new(wide, wide * ratio));
        let lobe = Ggx::stretched(Vec3::Z, &stretch, 0.);
        let mut rows = [Vec2::ZERO; SIZE[2]];
        for (c, row) in rows.iter_mut().enumerate() {
            let cosine = place(c, 2).max(0.001);
            let side = (1. - cosine * cosine).sqrt();
            for turn in 0..SIZE[3] {
                let along = place(turn, 3);
                let view = Vec3::new(side * along.sqrt(), side * (1. - along).sqrt(), cosine);
                splits.push(split(&lobe, view));
            }
            // Directions are even in the angle, where the square of its cosine is not.
            let turns = 32;
            for k in 0..turns {
                let along = (TAU / 4. * (k as f32 + 0.5) / turns as f32).cos().powi(2);
                let at = along * (SIZE[3] - 1) as f32;
                let low = splits.len() - SIZE[3] + (at as usize).min(SIZE[3] - 2);
                *row += splits[low]
                    .lerp(splits[low + 1], at - (at as usize).min(SIZE[3] - 2) as f32)
                    / turns as f32;
            }
        }
        // The same linear interpolation against 2 cos.
        let mut sum = Vec2::ZERO;
        for (i, pair) in rows.windows(2).enumerate() {
            let i = i as f32;
            sum += pair[0] * (i + 1. / 3.) + pair[1] * (i + 2. / 3.);
        }
        averages.push(sum / ((SIZE[2] - 1) * (SIZE[2] - 1)) as f32);
    }
    Energy { splits, averages }
});

/// All of it in the order of gpu/path/bsdf.wgsl.
#[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
pub(super) fn table() -> impl Iterator<Item = Vec2> {
    ENERGY.splits.iter().chain(&ENERGY.averages).copied()
}

impl Stretch {
    /// Coefficients for a direction at this cosine, or for the mean of all.
    pub(super) fn energy(&self, direction: Option<(Vec3, f32)>) -> Vec2 {
        let wide = self.widths.max_element();
        let mut at = [
            wide.sqrt(),
            (self.widths.min_element() / wide).sqrt(),
            0.,
            0.,
        ];
        if let Some((direction, cosine)) = direction {
            let along = direction.dot(self.along).powi(2) / (1. - cosine * cosine).max(1e-6);
            let along = if self.widths.x < self.widths.y {
                1. - along
            } else {
                along
            };
            (at[2], at[3]) = (cosine, along);
        }
        let axes = if direction.is_some() { 4 } else { 2 };
        let table = if direction.is_some() {
            &ENERGY.splits
        } else {
            &ENERGY.averages
        };
        let mut sum = Vec2::ZERO;
        for corner in 0..1 << axes {
            let (mut index, mut share) = (0, 1.);
            for axis in 0..axes {
                let place = at[axis].clamp(0., 1.) * (SIZE[axis] - 1) as f32;
                let low = (place as usize).min(SIZE[axis] - 2);
                let part = place - low as f32;
                let high = corner >> axis & 1;
                index = index * SIZE[axis] + low + high;
                share *= if high == 1 { part } else { 1. - part };
            }
            sum += table[index] * share;
        }
        sum
    }
}
