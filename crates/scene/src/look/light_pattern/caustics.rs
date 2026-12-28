//! The net of light below water.
//!
//! Parallel rays fall through a surface of many small waves, which bend them, and are
//! counted where they arrive. Waves act as lenses, so bright lines appear where the
//! sheet of rays is folded. The waves fit the tile a whole number of times, so the net
//! has no seam, and every ray arrives somewhere, so its average is one.

#[cfg(not(target_arch = "wasm32"))]
use super::super::environment;
#[cfg(not(target_arch = "wasm32"))]
use bevy::asset::RenderAssetUsages;
use bevy::prelude::*;
#[cfg(not(target_arch = "wasm32"))]
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use rayon::prelude::*;
use std::f32::consts::TAU;

/// Texels along a side of the tile.
pub(super) const EDGE: usize = 1024;
/// Rays along a side of the tile. Four for each texel leave no grain between lines.
const RAYS: usize = 2 * EDGE;
/// Number of waves, and how many times the shortest and longest fit the tile.
const WAVES: usize = 46;
const LONGEST: f32 = 2.0;
const SHORTEST: f32 = 11.0;
/// How much lower shorter waves are.
const SLOPE: f32 = 2.2;

/// One wave, which runs along `turns` with its phase at the corner of the tile.
struct Wave {
    turns: Vec2,
    height: f32,
    phase: f32,
}

/// Numbers without an order between zero and one, the same ones each time.
fn numbers() -> impl FnMut() -> f32 {
    let mut state = 0x9e37_79b9_u32;
    move || {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        state as f32 / u32::MAX as f32
    }
}

fn waves() -> Vec<Wave> {
    let mut next = numbers();
    let most = SHORTEST as i32;
    let mut turns: Vec<(f32, Vec2)> = (0..=most)
        .flat_map(|y| (-most..=most).map(move |x| IVec2::new(x, y)))
        // A wave and the one that runs the other way are the same.
        .filter(|turns| turns.y > 0 || turns.x > 0)
        .map(|turns| turns.as_vec2())
        .filter(|turns| (LONGEST..=SHORTEST).contains(&turns.length()))
        .map(|turns| (next(), turns))
        .collect();
    turns.sort_by(|a, b| a.0.total_cmp(&b.0));
    let chosen = turns.into_iter().take(WAVES);
    let wave = |(_, turns): (f32, Vec2)| Wave {
        turns,
        height: turns.length().powf(-SLOPE) * (0.6 + 0.8 * next()),
        phase: TAU * next(),
    };
    chosen.map(wave).collect()
}

/// Where the rays of one row arrive, in tiles.
fn arrivals(waves: &[Wave], depth: f32, row: usize) -> Vec<Vec2> {
    let place = |i: usize| (i as f32 + 0.5) / RAYS as f32;
    let mut places: Vec<Vec2> = (0..RAYS).map(|x| Vec2::new(place(x), place(row))).collect();
    for wave in waves {
        // The angle grows by the same amount from ray to ray, so turning a pair of
        // numbers takes the place of a sine for each.
        let first = TAU * wave.turns.dot(places_start(row)) + wave.phase;
        let mut angle = Vec2::from_angle(first);
        let step = Vec2::from_angle(TAU * wave.turns.x / RAYS as f32);
        let bend = wave.turns * (depth * wave.height * TAU);
        for place in &mut places {
            *place += bend * angle.y;
            angle = angle.rotate(step);
        }
    }
    places
}

fn places_start(row: usize) -> Vec2 {
    Vec2::new(0.5, row as f32 + 0.5) / RAYS as f32
}

/// Share the exact same lens, deposition order and wraparound filter
/// between background workers and single-threaded WebAssembly.
struct Lens {
    waves: Vec<Wave>,
    depth: f32,
    weights: Vec<f32>,
    whole: f32,
}

impl Lens {
    fn new(sharpness: f32) -> Self {
        // Dull light comes from nearly flat water and haze.
        let focus = 0.35 + 0.65 * sharpness;
        let radius = 5.0 * (1.0f32 / 5.0).powf(sharpness);
        let waves = waves();
        let curves = waves.iter().map(|w| {
            let curve = w.height * TAU * TAU * w.turns.length_squared();
            curve * curve * 0.5
        });
        let depth = focus / curves.sum::<f32>().sqrt();
        let reach = (radius * 3.0).ceil() as usize;
        let weight = |i: usize| (-0.5 * (i as f32 / radius).powi(2)).exp();
        let weights: Vec<f32> = (0..=reach).map(weight).collect();
        let whole = weights[0] + 2.0 * weights[1..].iter().sum::<f32>();
        Self {
            waves,
            depth,
            weights,
            whole,
        }
    }

    fn row(&self, row: usize) -> Vec<Vec2> {
        arrivals(&self.waves, self.depth, row)
    }

    /// Blur one column into a row. The second pass returns to the original orientation.
    fn blur(&self, texels: &[f32], x: usize, row: &mut [f32]) {
        let at = |x: usize, y: usize| texels[y * EDGE + x % EDGE];
        for (y, texel) in row.iter_mut().enumerate() {
            let beside = self.weights.iter().enumerate().skip(1);
            let beside = beside.map(|(i, w)| w * (at(x + i, y) + at(x + EDGE - i, y)));
            *texel = (self.weights[0] * at(x, y) + beside.sum::<f32>()) / self.whole;
        }
    }
}

fn deposit(texels: &mut [f32], row: &[Vec2]) {
    let share = (EDGE * EDGE) as f32 / (RAYS * RAYS) as f32;
    let around = |v: i32| v.rem_euclid(EDGE as i32) as usize;
    for place in row {
        let place = *place * EDGE as f32 - 0.5;
        let corner = place.floor();
        let part = place - corner;
        let (x, y) = (corner.x as i32, corner.y as i32);
        let (left, right) = (around(x), around(x + 1));
        let (above, below) = (around(y) * EDGE, around(y + 1) * EDGE);
        texels[above + left] += share * (1.0 - part.x) * (1.0 - part.y);
        texels[above + right] += share * part.x * (1.0 - part.y);
        texels[below + left] += share * (1.0 - part.x) * part.y;
        texels[below + right] += share * part.x * part.y;
    }
}

/// Light that arrives on each texel of the tile. It is one on average.
pub(super) fn net(sharpness: f32) -> Vec<f32> {
    let lens = Lens::new(sharpness);
    let mut texels = vec![0.0; EDGE * EDGE];
    // Only keep one strip of rays in memory. The old full tile cost 32 MiB.
    for first in (0..RAYS).step_by(64) {
        let rows: Vec<_> = (first..(first + 64).min(RAYS))
            .into_par_iter()
            .map(|row| lens.row(row))
            .collect();
        for row in rows {
            deposit(&mut texels, &row);
        }
    }
    let mut turned = vec![0.0; EDGE * EDGE];
    for _ in 0..2 {
        turned
            .par_chunks_exact_mut(EDGE)
            .enumerate()
            .for_each(|(x, row)| lens.blur(&texels, x, row));
        std::mem::swap(&mut turned, &mut texels);
    }
    texels
}

/// A browser has to return to the event loop to process the next input.
/// Keep just the current tile and one scratch plane between slices.
pub(super) struct Progressive {
    lens: Lens,
    texels: Vec<f32>,
    turned: Vec<f32>,
    row: usize,
}

impl Progressive {
    pub fn new(sharpness: f32) -> Result<Self, String> {
        let plane = || {
            let mut data = Vec::new();
            data.try_reserve_exact(EDGE * EDGE)
                .map_err(|e| format!("Cannot allocate a caustic texture. {e}"))?;
            data.resize(EDGE * EDGE, 0.);
            Ok::<_, String>(data)
        };
        Ok(Self {
            lens: Lens::new(sharpness),
            texels: plane()?,
            turned: plane()?,
            row: 0,
        })
    }

    pub fn advance(&mut self, mut yield_now: impl FnMut() -> bool) -> bool {
        while self.row < RAYS + 2 * EDGE {
            if self.row < RAYS {
                deposit(&mut self.texels, &self.lens.row(self.row));
            } else {
                let x = (self.row - RAYS) % EDGE;
                self.lens
                    .blur(&self.texels, x, &mut self.turned[x * EDGE..][..EDGE]);
                if x + 1 == EDGE {
                    std::mem::swap(&mut self.turned, &mut self.texels);
                }
            }
            self.row += 1;
            if yield_now() {
                break;
            }
        }
        self.row == RAYS + 2 * EDGE
    }

    pub fn finish(self) -> Vec<f32> {
        assert_eq!(self.row, RAYS + 2 * EDGE);
        self.texels
    }
}

/// The net as a texture, with smaller versions for where it is far away.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn image(sharpness: f32) -> Image {
    let mut level = net(sharpness);
    let mut edge = EDGE;
    let mut texels: Vec<u32> = Vec::with_capacity(EDGE * EDGE * 4 / 3 + 1);
    loop {
        let packed = level.par_iter().map(|v| environment::pack(Vec3::splat(*v)));
        texels.par_extend(packed);
        if edge == 1 {
            break;
        }
        let half = edge / 2;
        let average = |i: usize| {
            let at = i / half * 2 * edge + i % half * 2;
            (level[at] + level[at + 1] + level[at + edge] + level[at + edge + 1]) * 0.25
        };
        level = (0..half * half).into_par_iter().map(average).collect();
        edge = half;
    }
    let mut image = Image::new_uninit(
        Extent3d {
            width: EDGE as u32,
            height: EDGE as u32,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        TextureFormat::Rgb9e5Ufloat,
        RenderAssetUsages::RENDER_WORLD,
    );
    image.sampler = super::sampler();
    image.texture_descriptor.mip_level_count = EDGE.ilog2() + 1;
    image.data = Some(bytemuck::cast_slice(&texels).to_vec());
    image
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Share of the light that falls on the brightest twentieth, and the brightness
    /// below which half of the tile stays.
    fn shape(texels: &[f32]) -> (f32, f32) {
        let mut sorted = texels.to_vec();
        sorted.sort_by(f32::total_cmp);
        let brightest = &sorted[sorted.len() * 19 / 20..];
        let sum = brightest.iter().sum::<f32>() / texels.len() as f32;
        (sum, sorted[sorted.len() / 2])
    }

    #[test]
    fn a_single_row_per_frame_matches_the_parallel_result() {
        let mut tile = Progressive::new(0.6).unwrap();
        let mut frames = 1;
        while !tile.advance(|| true) {
            frames += 1;
        }
        assert_eq!(frames, RAYS + 2 * EDGE);
        assert!(tile.finish() == net(0.6));
    }

    #[test]
    fn the_net_is_thin_bright_lines_around_dark_cells() {
        let (sharp, dull) = (net(1.0), net(0.0));
        for net in [&sharp, &dull] {
            let mean = net.iter().sum::<f32>() / net.len() as f32;
            assert!((mean - 1.0).abs() < 1.0e-3, "{mean}");
        }
        let ((lines, cells), (soft_lines, soft_cells)) = (shape(&sharp), shape(&dull));
        assert!(lines > 0.3 && cells < 0.6, "{lines} {cells}");
        assert!(soft_lines < lines * 0.6 && soft_cells > cells);
    }

    #[test]
    fn the_net_repeats_without_a_seam() {
        let net = net(0.6);
        let step = |a: usize, b: usize| {
            let rows = (0..EDGE).map(|y| (net[y * EDGE + a] - net[y * EDGE + b]).abs());
            rows.sum::<f32>() / EDGE as f32
        };
        let inside = (100..200).map(|x| step(x, x + 1)).fold(0.0, f32::max);
        assert!(step(EDGE - 1, 0) <= inside * 1.5);
    }

    #[test]
    fn smaller_versions_end_in_the_average() {
        let image = image(0.6);
        let data = image.data.as_ref().unwrap();
        let last = u32::from_le_bytes(*data.last_chunk().unwrap());
        assert!((environment::unpack(last).x - 1.0).abs() < 0.01);
        assert_eq!(data.len(), 4 * (4 * EDGE * EDGE - 1) / 3);
    }
}
