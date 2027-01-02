//! Give most samples to the pixels that would flicker.
//!
//! The pictures before tell how much the samples of a surface differ, wherever it is now.
//! The samples of a picture itself must not: a pixel whose first few missed a lamp would
//! look certain, get no more and stay too dark. So the first picture is tried out before it
//! is traced. The filter for single pictures tells how uncertain the light will be behind
//! it. What it can't change comes on top: edges of objects and smoke, whose pixels differ by
//! where their rays go. Both count as far as a screen shows them.
use super::*;
use std::sync::Arc;

/// Every pixel gets one of so many samples, and so many at least.
const SHARE: u32 = 4;
const LEAST: u32 = 4;
/// No pixel gets more than this many times the average.
const MOST: u32 = 16;
/// How much more noise of surfaces counts behind the filter. It has become spots that are
/// larger than a pixel, and seen more easily.
const SPOTS: f32 = 3.;
/// A path takes so long before its first turn, in turns. Each pixel is also asked about.
const BEGIN: f32 = 1.;
/// Errors that nobody sees on a screen that goes from zero to one.
const UNSEEN: f32 = 0.0003;
/// What is known counts like so many samples at most.
const KNOWN: f32 = 256.;

/// How much single samples of a pixel differ on a screen, squared, how long they take, and
/// how many told so.
pub(super) type Noise = [f32; 3];

/// Which pixels get most of the samples of a picture.
#[derive(Clone, Debug, Default)]
pub enum Spread {
    /// All get the same.
    Even,
    /// Those whose own samples differ most, whatever the filter does with them.
    Noise,
    /// Those that would flicker most behind the filter.
    #[default]
    Flicker,
    /// By how far a single sample of each pixel is off on a screen, from someone who knows.
    Known(Arc<Vec<f32>>),
}

pub(super) fn trace(
    steady: &mut Steady,
    renderer: &mut Renderer,
    job: &Job,
    mut progress: impl FnMut(usize, usize) -> bool,
) -> Result<bool, String> {
    let s = &job.settings;
    if job.passes || job.denoise || !s.denoise {
        return Err(
            "Steady pictures need the noise reduction of the settings and no passes".into(),
        );
    }
    let size = |job: &Job| [job.settings.width, job.settings.height];
    if steady
        .taken
        .back()
        .is_some_and(|last| size(&last.options) != size(job))
    {
        return Err("The pictures of an animation have one size".into());
    }
    let count = s.width as usize * s.height as usize;
    let before = steady.last.take();
    let sight = Sight::new(
        &renderer.studio,
        job,
        before.as_ref().map(|(sight, _)| &**sight),
    )?;
    let old = before.map(|(before, noise)| {
        // Hair is hardly ever found again, but what was around it is as uncertain.
        let places = sight.within(&before).zip(sight.around(&before));
        let old = places.map(|(near, around)| expected(&noise, near.or(around)));
        old.collect::<Vec<Noise>>()
    });

    let rows = s.height as usize;
    let uneven = !matches!(steady.spread, Spread::Even) && job.noise_threshold.is_none();
    let goals = match (&steady.spread, old.as_ref().filter(|_| uneven)) {
        (Spread::Known(flicker), known) => {
            if flicker.len() != count || flicker.iter().any(|v| !v.is_finite() || *v < 0.) {
                return Err("Tell for each pixel how far its samples are off".into());
            }
            let costs = match known {
                Some(known) => known.iter().map(|[_, cost, _]| cost.max(BEGIN)).collect(),
                None => vec![1.; count],
            };
            share(flicker, &costs, s.samples)
        }
        (_, None) if !uneven => vec![s.samples; count],
        (_, Some(noise)) => plan(noise, s),
        (_, None) => {
            let mut trial = job.clone();
            trial.settings.samples = (s.samples / SHARE).max(LEAST);
            // Another picture, as its samples decide about this one.
            trial.settings.seed ^= 0x5bd1_e995;
            let Some((state, _)) = shoot(renderer, &trial, None, |_| progress(0, rows))? else {
                return Ok(false);
            };
            plan(&noise(&state, &steady.spread)?, s)
        }
    };
    let all: u64 = goals.iter().map(|goal| u64::from(*goal)).sum();
    let go_on = |now: Progress| {
        let done = now.paths as f64 / all as f64;
        progress(((done * rows as f64) as usize).min(rows), rows)
    };
    let even = job.noise_threshold.is_some() || !uneven;
    let Some((state, report)) = shoot(renderer, job, (!even).then_some(&goals), go_on)? else {
        return Ok(false);
    };
    let mut known = Vec::new();
    if uneven {
        known = noise(&state, &steady.spread)?;
        for ([value, cost, weight], [was, long, sure]) in
            known.iter_mut().zip(old.into_iter().flatten())
        {
            let all = (*weight + sure).max(1.);
            *value = (*value * *weight + was * sure) / all;
            *cost = (*cost * *weight + long * sure) / all;
            *weight = (*weight + sure).min(KNOWN);
        }
    }
    let sight = Arc::new(sight);
    steady
        .taken
        .push_back(Taken::new(state, report, sight.clone())?);
    steady.samples = goals;
    steady.last = Some((sight, known));
    Ok(true)
}

/// What was known about a place. Nothing is known about what was outside of the picture.
fn expected(noise: &[Noise], near: Option<Near>) -> Noise {
    let mut all = 0.;
    let mut sum = [0.; 3];
    for (i, weight) in near.into_iter().flatten() {
        if let Some(there) = noise.get(i) {
            sum = std::array::from_fn(|k| sum[k] + there[k] * weight);
            all += weight;
        }
    }
    match all > 0. {
        // Light and shadow may have changed since.
        true => [sum[0] / all, sum[1] / all, 0.5 * sum[2] / all],
        false => [0.; 3],
    }
}

fn shoot(
    renderer: &mut Renderer,
    job: &Job,
    goals: Option<&Vec<u32>>,
    mut go_on: impl FnMut(Progress) -> bool,
) -> Result<Option<(Paused, RenderReport)>, String> {
    #[cfg(feature = "gpu")]
    if job.device == RenderDevice::Gpu {
        let mut picture = match goals {
            Some(goals) => {
                let mut picture = renderer.gpu_planned(job)?;
                picture.follow(goals.clone())?;
                picture
            }
            None => renderer.gpu_progressive(job)?,
        };
        while !picture.progress().complete {
            let now = picture.step()?;
            if !go_on(now) {
                return Ok(None);
            }
        }
        return picture.taken().map(Some);
    }
    let mut picture = renderer.progressive(job, "a picture of an animation")?;
    if let Some(goals) = goals {
        picture.follow(goals.clone());
    }
    match picture.advance(u32::MAX, go_on)? {
        true => Ok(Some(picture.taken())),
        false => Ok(None),
    }
}

/// How much the samples of a picture differ where the filter doesn't help.
fn noise(state: &Paused, spread: &Spread) -> Result<Vec<Noise>, String> {
    let film = &state.film;
    let width = state.job.settings.width as usize;
    let count = state.pixels.len();
    let guides = film.cleaner.as_ref().map(|c| c.saved_guides());
    let guides = guides.ok_or("The picture has nothing to filter by")?;
    let light = match spread {
        Spread::Noise => Vec::new(),
        _ => foresee(state, guides)?,
    };
    let one = |i: usize| {
        let pixel = &state.pixels[i];
        let n = pixel.samples as f32;
        let own = match spread {
            _ if light.is_empty() => guides[i].grain(n),
            _ => SPOTS * light[i / width / 2 * width.div_ceil(2) + i % width / 2],
        };
        let differ = (own + guides[i].stray(n)).sqrt();
        let cost = BEGIN + guides[i].turns / n;
        [film.seen(pixel.sum / n, differ).powi(2), cost, n]
    };
    Ok((0..count).into_par_iter().map(one).collect())
}

/// How much single samples will still differ behind the filter, squared, for each square of
/// four pixels. The filter takes a quarter of its time for them.
fn foresee(state: &Paused, guides: &[grain::Guide]) -> Result<Vec<f32>, String> {
    let lens = &state.film.lens;
    let s = &state.job.settings;
    let (width, height) = (s.width as usize, s.height as usize);
    let (half, rows) = (width.div_ceil(2), height.div_ceil(2));
    let mut cleaner = grain::Cleaner::new(half * rows, half, 2. * lens.scale, lens.eye)?;
    let mut sums = vec![(Vec4::ZERO, 0.); half * rows];
    let squares = cleaner.guides().par_iter_mut().zip(&mut sums).enumerate();
    squares.for_each(|(i, (guide, (sum, samples)))| {
        for (x, y) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
            let (x, y) = (2 * (i % half) + x, 2 * (i / half) + y);
            if x < width && y < height {
                let j = y * width + x;
                guide.gather(&guides[j]);
                *sum += state.pixels[j].sum;
                *samples += state.pixels[j].samples as f32;
            }
        }
    });
    let (mut light, samples): (Vec<Vec4>, Vec<f32>) = sums.into_iter().unzip();
    // The sum of all samples has differed by so much. One of them differs by its share.
    let left = cleaner.foresee(&mut light);
    Ok(left
        .iter()
        .zip(&samples)
        .map(|(v, n)| v / n.max(1.))
        .collect())
}

/// How many samples each pixel gets.
fn plan(noise: &[Noise], s: &RenderSettings) -> Vec<u32> {
    let (width, count) = (s.width as usize, noise.len());
    let known = noise.par_iter().filter(|[_, _, sure]| *sure > 0.);
    let sums = known.map(|[v, cost, _]| [f64::from(*v), f64::from(*cost), 1.]);
    let sums = sums.reduce(|| [0.; 3], |a, b| std::array::from_fn(|k| a[k] + b[k]));
    let usual = [0, 1].map(|k| (sums[k] / sums[2].max(1.)) as f32);
    // A few samples know little. Neighbors know more.
    let (flicker, costs): (Vec<f32>, Vec<f32>) = (0..count)
        .into_par_iter()
        .map(|i| {
            let (mut sum, mut all) = ([0.; 2], 0.);
            for (j, [x, y]) in grain::around(i, width, count, 1, 1) {
                let weight = [2., 1.][x] * [2., 1.][y];
                let [value, cost, sure] = noise[j];
                let there = if sure > 0. { [value, cost] } else { usual };
                sum = std::array::from_fn(|k| sum[k] + there[k] * weight);
                all += weight;
            }
            ((sum[0] / all).sqrt(), (sum[1] / all).max(BEGIN))
        })
        .unzip();
    share(&flicker, &costs, s.samples)
}

/// Split the samples so that the squares of all errors have the smallest sum, in the time
/// that the average number of samples takes for each pixel.
fn share(flicker: &[f32], costs: &[f32], average: u32) -> Vec<u32> {
    let least = (average / SHARE).max(LEAST).min(average);
    let steps = 2 * (average.saturating_mul(MOST) / least).ilog2() as usize;
    // Pixels with the same number are traced together. Two steps double it.
    let goals: Vec<u32> = (0..=steps)
        .map(|step| (least as f32 * (0.5 * step as f32).exp2()).round() as u32)
        .collect();
    let begin = (least as f32).log2();
    // What takes longer has to be worth it.
    let pixels: Vec<[f32; 3]> = flicker
        .par_iter()
        .zip(costs)
        .map(|(differ, cost)| {
            let differ = differ.max(1e-9).log2();
            let enough = 2. * (differ - UNSEEN.log2()) - begin;
            [differ - 0.5 * cost.log2() - begin, enough, *cost]
        })
        .collect();
    let goal = |[worth, enough, _]: &[f32; 3], scale: f32| {
        let step = 2. * (worth + scale).min(*enough);
        goals[(step.max(0.) as usize).min(steps)]
    };
    let budget = f64::from(average) * costs.par_iter().map(|c| f64::from(*c)).sum::<f64>();
    let all = |scale: f32| -> f64 {
        let of = |pixel: &[f32; 3]| f64::from(goal(pixel, scale)) * f64::from(pixel[2]);
        pixels.par_iter().map(of).sum()
    };
    // The largest scale for which the time suffices.
    let (mut low, mut high) = (-64., 64.);
    for _ in 0..14 {
        let middle = 0.5 * (low + high);
        match all(middle) <= budget {
            true => low = middle,
            false => high = middle,
        }
    }
    pixels.par_iter().map(|pixel| goal(pixel, low)).collect()
}

impl grain::Guide {
    /// How much single samples differ in the light on the surfaces, squared.
    fn grain(&self, samples: f32) -> f32 {
        let mean = self.sum / samples;
        (self.squares / samples - mean * mean).max(0.)
    }

    /// How much single samples differ by what no filter takes out, squared: the color and
    /// the side of an edge on which they are, and smoke before the background.
    fn stray(&self, samples: f32) -> f32 {
        let plain = grain::brightness(self.plain) / samples;
        // Fog before a surface.
        let fog = (self.plains / samples - plain * plain).max(0.);
        if self.hits < 1. {
            return self.grain(samples) + fog;
        }
        let color = grain::brightness(self.color) / self.hits;
        let differ = (self.tint / self.hits - color * color).max(0.);
        let part = self.hits / samples;
        let light = self.sum / self.hits;
        let colors = part * differ * (light / color.max(1e-3)).powi(2);
        if part >= 1. {
            return colors + fog;
        }
        let sides = part * (1. - part) * (light - plain / (1. - part)).powi(2);
        colors + sides.max(fog)
    }
}

impl Film {
    /// How far a screen is off if the light is off by so much.
    fn seen(&self, pixel: Vec4, error: f32) -> f32 {
        let shown = |error: f32| {
            let light = (pixel.truncate() + error).max(Vec3::ZERO) * self.settings.exposure;
            tone::display(light, self.tone).map(encoded)
        };
        let differ = 0.5 * (shown(error) - shown(-error)).abs().max_element();
        if differ.is_finite() { differ } else { 0. }
    }
}

/// As bytes of a picture, but not rounded.
fn encoded(light: f32) -> f32 {
    if light <= 0.003_130_8 {
        return 12.92 * light;
    }
    1.055 * light.min(1.).powf(1. / 2.4) - 0.055
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn samples_go_where_they_are_seen() {
        let flicker = [0., 0.0001, 0.05, 0.1, 10.];
        let goals = share(&flicker, &[1.; 5], 16);
        assert_eq!(goals[..2], [4, 4], "nobody sees more there");
        assert!(goals.iter().sum::<u32>() <= 80 && goals.iter().sum::<u32>() > 60);
        assert!(goals[4] > goals[3] && goals[3] >= goals[2], "{goals:?}");
        let slow = share(&[0.1; 4], &[1., 1., 16., 16.], 64);
        assert!(slow[0] > 2 * slow[2], "{slow:?}");
        let calm = share(&[0.002; 8], &[1.; 8], 64);
        assert!(
            calm.iter().all(|g| *g == 32),
            "then the rest is saved: {calm:?}"
        );
    }

    #[test]
    fn an_edge_strays_and_an_even_surface_does_not() {
        let of = |hits: f32, tint: f32, plain: f32| grain::Guide {
            plain: Vec3::splat(plain),
            plains: plain * plain / 16.,
            color: Vec3::splat(0.5 * hits),
            sum: 0.5 * hits,
            squares: 0.3 * hits,
            tint: tint * hits,
            hits,
            ..Default::default()
        };
        assert!(of(16., 0.25, 0.).stray(16.) < 1e-6);
        assert!((of(16., 0.35, 0.).stray(16.) - 0.1).abs() < 1e-4);
        // Half of the pixel shows a bright sky.
        assert!((of(8., 0.25, 16.).stray(16.) - 0.25 * 2.25).abs() < 1e-4);
        let smoke = of(0., 0., 0.);
        assert_eq!(smoke.stray(16.), 0.);
    }
}
