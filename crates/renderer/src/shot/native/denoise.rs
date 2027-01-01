//! Edge-avoiding à trous filtering (Dammertz et al., 2010). Filter straight
//! scene-linear color, then premultiply by the original alpha. The raw passes
//! and pixel sums stay intact until every scale and cancellation check succeeds.
use super::{Film, Passes, Vec3, Vec4};
use rayon::prelude::*;

// Three dilations of the cubic B-spline kernel reach a radius of 14 pixels.
// Normalizing per pixel accounts for rejected taps and truncated image edges.
const KERNEL: [f32; 5] = [1., 4., 6., 4., 1.];
const STEPS: [u32; 3] = [1, 2, 4];
const BATCH: usize = 32 * 1024;

pub(super) fn filter(
    job: &mut Film,
    passes: &[Passes],
    progress: &mut impl FnMut(usize, usize) -> bool,
) -> Result<bool, String> {
    let width = job.settings.width as usize;
    let height = job.height();
    let count = job.pixels.len();
    if passes.len() != count {
        return Err("Denoising requires one set of guides per pixel".into());
    }
    if !progress(height, height) {
        return Ok(false);
    }
    let bytes = count
        .checked_mul(2 * size_of::<Vec4>())
        .ok_or("Denoising workspace overflow")?;
    painting::memory::room_for(bytes as u64).map_err(|e| e.to_string())?;
    let mut input = Vec::new();
    let mut output = Vec::new();
    for buffer in [&mut input, &mut output] {
        buffer
            .try_reserve_exact(count)
            .map_err(|e| format!("Cannot allocate denoising workspace: {e}"))?;
    }
    let samples = job.settings.samples as f32;
    for (&sum, pass) in job.pixels.iter().zip(passes) {
        input.push(estimate(sum, pass, samples)?);
    }
    output.resize(count, Vec4::ZERO);
    for step in STEPS {
        for (batch, pixels) in output.chunks_mut(BATCH).enumerate() {
            if !progress(height, height) {
                return Ok(false);
            }
            pixels
                .par_iter_mut()
                .enumerate()
                .for_each(|(offset, pixel)| {
                    let i = batch * BATCH + offset;
                    *pixel = smooth(&input, passes, width, i, step as isize);
                });
        }
        std::mem::swap(&mut input, &mut output);
    }
    finish(job, passes, input, progress)
}

fn finish(
    job: &mut Film,
    passes: &[Passes],
    mut input: Vec<Vec4>,
    progress: &mut impl FnMut(usize, usize) -> bool,
) -> Result<bool, String> {
    let height = job.height();
    for ((filtered, &sum), pass) in input.iter_mut().zip(&job.pixels).zip(passes) {
        if pass.coverage == 0. || sum.w == 0. {
            *filtered = sum;
        } else {
            *filtered = (filtered.truncate() * sum.w).extend(sum.w);
        }
        if !filtered.is_finite() {
            return Err("Denoising produced non-finite radiance".into());
        }
    }
    if !progress(height, height) {
        return Ok(false);
    }
    job.pixels = input;
    Ok(true)
}

// RGB carries straight radiance. W stores the uncertainty of its noisiest
// channel. Variance is per sample, while sums have already been rescaled to
// the requested sample count, including when adaptive sampling ended early.
fn estimate(sum: Vec4, pass: &Passes, samples: f32) -> Result<Vec4, String> {
    if !sum.is_finite()
        || sum.w < 0.
        || !pass.normal.is_finite()
        || !pass.albedo.is_finite()
        || !pass.distance.is_finite()
        || pass.distance < 0.
        || !pass.guide_variance.is_finite()
        || pass.guide_variance < 0.
        || !(0. ..=1.).contains(&pass.coverage)
        || pass.samples == 0
    {
        return Err("Invalid radiance or guides for denoising".into());
    }
    if sum.w == 0. || pass.coverage == 0. {
        return Ok(Vec4::ZERO);
    }
    let color = sum.truncate() / sum.w;
    let stderr = (pass.guide_variance / pass.samples as f32).sqrt() / (sum.w / samples);
    // A single path cannot estimate variance. Use relative contrast there
    // and keep a much smaller floor for coincident multi-sample results.
    let floor = if pass.samples == 1 { 0.2 } else { 0.02 };
    let uncertainty = stderr.max(floor * color.abs().max_element().max(0.01));
    let value = color.extend(uncertainty);
    if !value.is_finite() {
        return Err("Non-finite denoising estimate".into());
    }
    Ok(value)
}

// Gaussian widths in linear albedo, unit normal chord, relative camera
// distance and fractional primary coverage. Radiance uses two standard
// errors to separate path noise from high-contrast lighting boundaries.
fn similarity(a: &Passes, b: &Passes, center: Vec4, other: Vec4) -> f32 {
    let depth = a.distance.max(b.distance).max(1e-6);
    let guide_distance = a.albedo.distance_squared(b.albedo) / 0.12f32.powi(2)
        + a.normal.distance_squared(b.normal) / 0.25f32.powi(2)
        + ((a.distance - b.distance) / (0.02 * depth)).powi(2)
        + ((a.coverage - b.coverage) / 0.12).powi(2);
    let contrast = (center.truncate() - other.truncate()).abs().max_element();
    let noise_distance = (contrast / (2. * center.w.hypot(other.w))).powi(2);
    (-0.5 * (guide_distance + noise_distance)).exp()
}

fn smooth(input: &[Vec4], passes: &[Passes], width: usize, i: usize, step: isize) -> Vec4 {
    let center = input[i];
    if center.w == 0. {
        return center;
    }
    let mut sum = Vec3::ZERO;
    let mut total = 0.;
    let height = input.len() / width;
    for (y, wy) in KERNEL.into_iter().enumerate() {
        let row = (i / width).wrapping_add_signed((y as isize - 2) * step);
        if row >= height {
            continue;
        }
        for (x, wx) in KERNEL.into_iter().enumerate() {
            let column = (i % width).wrapping_add_signed((x as isize - 2) * step);
            if column >= width {
                continue;
            }
            let j = row * width + column;
            let other = input[j];
            if other.w == 0. {
                continue;
            }
            let weight = wx * wy * similarity(&passes[i], &passes[j], center, other);
            sum += other.truncate() * weight;
            total += weight;
        }
    }
    // Halve the uncertainty at each scale to narrow the color window as
    // the noise is reduced. The center always contributes positive weight.
    (sum / total).extend(center.w * 0.5)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ColorSpace, RenderSettings, View};
    fn fixture(width: u32) -> (Film, Vec<Passes>) {
        image(width, 1)
    }

    fn image(width: u32, height: u32) -> (Film, Vec<Passes>) {
        let mut job = Film::new(
            RenderSettings {
                width,
                height,
                samples: 8,
                denoise: false,
                ..Default::default()
            },
            View::default(),
            ColorSpace::Rec709,
        )
        .unwrap();
        job.first = job.pixels.len();
        let guides = (0..job.first)
            .map(|_| Passes {
                albedo: Vec3::ONE,
                normal: Vec3::Z,
                distance: 1.,
                coverage: 1.,
                first: Vec3::ZERO,
                indirect: Vec3::ZERO,
                variance: Vec3::ONE,
                guide_variance: 1.,
                samples: 4,
            })
            .collect();
        (job, guides)
    }

    #[test]
    fn reduces_flat_noise_while_preserving_partial_coverage_and_background() {
        let (mut job, mut guides) = fixture(24);
        for (i, (pixel, guide)) in job.pixels.iter_mut().zip(&mut guides).enumerate() {
            guide.coverage = 0.5;
            *pixel = Vec3::splat(if i % 2 == 0 { 3. } else { 5. }).extend(4.);
        }
        job.pixels[0] = Vec4::ZERO;
        job.pixels[23] = Vec4::splat(8.);
        guides[0].coverage = 0.;
        guides[23].coverage = 0.;
        assert!(filter(&mut job, &guides, &mut |_, _| true).unwrap());
        assert_eq!(job.pixels[0], Vec4::ZERO);
        assert_eq!(job.pixels[23], Vec4::splat(8.));
        for pixel in &job.pixels[1..23] {
            assert_eq!(pixel.w, 4.);
            assert!(
                pixel.truncate().abs_diff_eq(Vec3::splat(4.), 0.35),
                "{pixel}"
            );
        }
    }

    #[test]
    fn guides_stop_bleeding_across_a_surface_boundary() {
        let (mut job, guides) = fixture(2);
        let white = Vec4::splat(8.);
        let black = Vec4::W * 8.;
        for edge in 0..4 {
            let mut guides = [Passes { ..guides[0] }, Passes { ..guides[1] }];
            match edge {
                0 => guides[1].albedo = Vec3::ZERO,
                1 => guides[1].normal = Vec3::NEG_Z,
                2 => guides[1].distance = 2.,
                _ => guides[1].coverage = 0.25,
            }
            job.pixels.copy_from_slice(&[white, black]);
            assert!(filter(&mut job, &guides, &mut |_, _| true).unwrap());
            assert!(job.pixels[0].abs_diff_eq(white, 1e-5));
            assert!(job.pixels[1].abs_diff_eq(black, 1e-5));
        }
    }

    #[test]
    fn cancellation_and_invalid_guides_never_replace_raw_pixels() {
        let (mut job, mut guides) = fixture(3);
        job.pixels[1] = Vec4::splat(8.);
        let raw = job.pixels.clone();
        let mut calls = 0;
        assert!(
            !filter(&mut job, &guides, &mut |_, _| {
                calls += 1;
                calls < 3
            })
            .unwrap()
        );
        assert_eq!(calls, 3);
        assert_eq!(job.pixels, raw);
        guides[1].guide_variance = f32::NAN;
        assert_eq!(
            filter(&mut job, &guides, &mut |_, _| true).unwrap_err(),
            "Invalid radiance or guides for denoising"
        );
        assert_eq!(job.pixels, raw);
    }
}
