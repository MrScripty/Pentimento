//! Take the grain out of a picture that was traced with few paths.
//!
//! What a camera ray finds by itself has no grain: glow, haze, the surroundings and
//! canvases. The rest is divided by the colour of the surface, so textures stay as they
//! are, and averaged with what lies around it on the same surface. How much a pixel may
//! change follows from how much its own paths differ. Fog before a surface scatters light of
//! its own, which is averaged separately. After Dammertz et al. 2010,
//! "Edge-Avoiding À-Trous Wavelet Transform", and Schied et al. 2017, "Spatiotemporal
//! Variance-Guided Filtering", without its history.
use super::*;
use std::ops::Range;

/// Each pass looks twice as far as the one before it.
const PASSES: u32 = 5;
/// Pixels may differ by this many times their uncertainty and still be averaged.
const TOLERANCE: f32 = 4.;
const LEAST_COLOR: f32 = 0.01;

/// What the paths of a pixel found first, as sums.
#[derive(Clone, Copy, Default)]
pub(super) struct Guide {
    /// Light without grain.
    pub plain: Vec3,
    /// How much of the light around it a surface returns.
    pub color: Vec3,
    pub normal: Vec3,
    pub place: Vec3,
    /// Brightness of the other light, and its square.
    pub sum: f32,
    pub squares: f32,
    pub hits: f32,
    /// Brightness of the color and of the plain light, squared.
    pub tint: f32,
    pub plains: f32,
    /// How often the paths went on.
    pub turns: f32,
    /// Light that fog before the surface scattered to the eye, and how far away.
    pub fog: Vec4,
    /// Its brightness, squared.
    pub fogs: f32,
    pub samples: f32,
}

pub(super) struct Cleaner {
    guides: Vec<Guide>,
    /// Light on the surface, and how far off its brightness may be, squared.
    light: Vec<Vec4>,
    other: Vec<Vec4>,
    /// The same for fog, and nothing without it.
    fog: [Vec<Vec4>; 2],
    width: usize,
    /// Width of a pixel at a distance of one, and where that is measured from.
    pixel: f32,
    eye: Vec3,
    /// Incremental rendering converts to the editor's gamut as the final
    /// pass writes each pixel, keeping the per-advance work bound.
    pub(super) output: Option<glam::Mat3>,
    pass: u32,
    /// Pixels of this pass that are done.
    done: usize,
}

pub(super) fn brightness(light: Vec3) -> f32 {
    light.dot(Vec3::new(0.2126, 0.7152, 0.0722))
}

/// A primary surface retained until a path finishes. The native wavefront
/// and incremental CPU tracer use the same guide and sample order.
#[derive(Clone, Copy)]
pub(super) struct Surface {
    color: Vec3,
    normal: Vec3,
    place: Vec3,
}

impl Surface {
    pub(super) fn of(hit: &Hit, view: Vec3) -> Option<Self> {
        // Unlit paths already belong entirely to the plain component.
        (!hit.unlit).then(|| Self {
            color: hit.guide_color(view),
            normal: hit.normal,
            place: hit.position,
        })
    }
}

impl Guide {
    pub(super) fn path(&mut self, surface: Option<Surface>, path: &LightPath) {
        if let Some(s) = surface {
            self.color += s.color;
            self.normal += s.normal;
            self.place += s.place;
            self.hits += 1.;
            self.tint += brightness(s.color).powi(2);
        }
        self.turns += path.depth as f32;
        let fog = path.fog();
        self.samples += 1.;
        self.fog += fog;
        self.fogs += brightness(fog.truncate()).powi(2);
        self.add(path.plain, path.result().truncate() - fog.truncate());
    }

    /// Take in what another pixel found.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn gather(&mut self, other: &Self) {
        self.plain += other.plain;
        self.color += other.color;
        self.normal += other.normal;
        self.place += other.place;
        self.sum += other.sum;
        self.squares += other.squares;
        self.hits += other.hits;
        self.tint += other.tint;
        self.plains += other.plains;
        self.turns += other.turns;
        self.fog += other.fog;
        self.fogs += other.fogs;
        self.samples += other.samples;
    }

    /// Native adaptive sampling stores sums scaled to the requested sample
    /// count. Match that scale while retaining the actual hit count and
    /// uncertainty of the traced paths.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn scale(&mut self, factor: f32) {
        self.plain *= factor;
        self.color = self.colors() * factor;
        self.sum *= factor;
        self.squares *= factor * factor;
        self.fog *= factor;
        self.fogs *= factor * factor;
    }

    /// Add the light of a path of which `plain` has no grain, without that from fog.
    pub fn add(&mut self, plain: Vec3, all: Vec3) {
        self.plain += plain;
        self.plains += brightness(plain).powi(2);
        let rest = brightness(all - plain);
        self.sum += rest;
        self.squares += rest * rest;
    }

    fn colors(&self) -> Vec3 {
        // Use a positive divisor without clipping signed scene-linear light.
        self.color.abs().max(Vec3::splat(LEAST_COLOR * self.hits))
    }

    fn uncertainty(&self) -> f32 {
        if self.hits < 2. {
            return 0.;
        }
        let differ = (self.squares - self.sum * self.sum / self.hits).max(0.) / (self.hits - 1.);
        differ * self.hits / brightness(self.colors()).powi(2)
    }

    /// Light from fog, and how far off its brightness may be, squared.
    fn fog(&self) -> Vec4 {
        let light = self.fog.truncate();
        if self.samples < 2. {
            return light.extend(0.);
        }
        let sum = brightness(light);
        let differ = (self.fogs - sum * sum / self.samples).max(0.) / (self.samples - 1.);
        light.extend(differ * self.samples)
    }
}

impl Cleaner {
    /// Bytes that it needs for each pixel.
    pub const BYTES: usize = size_of::<Guide>() + 4 * size_of::<Vec4>();

    pub fn new(count: usize, width: usize, pixel: f32, eye: Vec3) -> Result<Self, String> {
        let shortage = |e| format!("Insufficient memory to reduce grain: {e}");
        let mut guides = Vec::new();
        let (mut light, mut other) = (Vec::new(), Vec::new());
        guides.try_reserve_exact(count).map_err(shortage)?;
        light.try_reserve_exact(count).map_err(shortage)?;
        other.try_reserve_exact(count).map_err(shortage)?;
        guides.resize(count, Guide::default());
        light.resize(count, Vec4::ZERO);
        other.resize(count, Vec4::ZERO);
        Ok(Self {
            guides,
            light,
            other,
            fog: [Vec::new(), Vec::new()],
            width,
            pixel,
            eye,
            output: None,
            pass: 0,
            done: 0,
        })
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn saved_guides(&self) -> &[Guide] {
        &self.guides
    }

    pub fn guides(&mut self) -> &mut [Guide] {
        &mut self.guides
    }

    /// Go through this many more pixels, some of which are the same ones in another pass.
    /// The result is true once the picture is finished.
    pub fn advance(&mut self, pixels: &mut [Vec4], mut budget: usize) -> bool {
        while budget > 0 && self.pass < PASSES + 3 {
            let part = self.done..pixels.len().min(self.done.saturating_add(budget));
            (budget, self.done) = (budget - part.len(), part.end);
            if (self.pass, part.start) == (0, 0) && self.guides.iter().any(|g| g.fogs > 0.) {
                self.fog = [0; 2].map(|_| vec![Vec4::ZERO; pixels.len()]);
            }
            if !self.fog[0].is_empty() {
                self.clear_fog(part.clone());
            }
            match self.pass {
                0 => self.divide(part, pixels),
                1 => self.dim_spots(part),
                pass if pass < PASSES + 2 => self.smooth(part, 1 << (pass - 2)),
                _ => self.put_back(part, pixels),
            }
            if self.done == pixels.len() {
                std::mem::swap(&mut self.light, &mut self.other);
                self.fog.swap(0, 1);
                (self.pass, self.done) = (self.pass + 1, 0);
            }
        }
        self.pass == PASSES + 3
    }

    /// Everything before pixels are averaged.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn prepare(&mut self, pixels: &mut [Vec4]) {
        let left = 2usize.saturating_sub(self.pass as usize) * pixels.len() - self.done;
        self.advance(pixels, left);
    }

    /// How uncertain each pixel will still be when neighbors have been averaged, as a sum of
    /// all its samples and squared.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn foresee(mut self, pixels: &mut [Vec4]) -> Vec<f32> {
        // It is asked about a picture of half the size, in which each pass looks twice as far.
        let all = (PASSES as usize + 1) * pixels.len();
        self.advance(pixels, all);
        let light = self.light.par_iter().zip(&self.guides);
        let left = |(light, guide): (&Vec4, &Guide)| match guide.hits > 0. {
            true => light.w * brightness(guide.colors()).powi(2),
            false => 0.,
        };
        let mut left: Vec<f32> = light.map(left).collect();
        for (left, fog) in left.iter_mut().zip(&self.fog[0]) {
            *left += fog.w;
        }
        left
    }

    /// Light on the surface of each pixel with its uncertainty, which is negative where
    /// there is no surface.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn prepared(&self) -> Vec<Vec4> {
        let light = self.light.par_iter().zip(&self.guides);
        let own = |(light, guide): (&Vec4, &Guide)| match guide.hits > 0. {
            true => *light,
            false => Vec4::new(0., 0., 0., -1.),
        };
        light.map(own).collect()
    }

    /// The same for fog. Nothing without it.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn prepared_fog(&self) -> Vec<Vec4> {
        self.fog[0].clone()
    }

    /// Go on with light that is known better.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn replace(&mut self, light: Vec<Vec4>, fog: Vec<Vec4>) {
        self.light = light;
        self.fog[0] = fog;
        for light in &mut self.light {
            light.w = light.w.max(0.);
        }
    }

    fn divide(&mut self, part: Range<usize>, pixels: &[Vec4]) {
        let guides = self.guides[part.clone()].par_iter();
        self.other[part.clone()]
            .par_iter_mut()
            .zip(pixels[part].par_iter().zip(guides))
            .filter(|(_, (_, guide))| guide.hits > 0.)
            .for_each(|(out, (pixel, guide))| {
                let rest = pixel.truncate() - guide.plain - guide.fog.truncate();
                *out = (rest / guide.colors()).extend(guide.uncertainty());
            });
    }

    fn put_back(&self, part: Range<usize>, pixels: &mut [Vec4]) {
        let light = self.light[part.clone()].par_iter().enumerate();
        let (start, fog) = (part.start, &self.fog[0]);
        pixels[part.clone()]
            .par_iter_mut()
            .zip(light.zip(&self.guides[part]))
            .for_each(|(pixel, ((i, light), guide))| {
                let mut lit = pixel.truncate();
                let old = guide.fog.truncate();
                if guide.hits > 0. {
                    lit = light.truncate() * guide.colors() + guide.plain + old;
                }
                if let Some(fog) = fog.get(start + i) {
                    lit += fog.truncate() - old;
                }
                if let Some(matrix) = self.output {
                    lit = matrix * lit;
                }
                *pixel = lit.extend(pixel.w);
            });
    }

    /// One path that found a rare bright light would leave a spot.
    fn dim_spots(&mut self, part: Range<usize>) {
        let (guides, first, width) = (&self.guides, &self.light, self.width);
        let out = self.other[part.clone()].par_iter_mut().enumerate();
        out.for_each(|(i, out)| {
            let i = part.start + i;
            *out = first[i];
            let guide = &guides[i];
            if guide.hits == 0. {
                return;
            }
            let own = brightness(out.truncate());
            let (mut most, mut sum, mut squares, mut count) = (0f32, 0., 0., 0f32);
            for (j, _) in around(i, width, first.len(), 1, 2) {
                if guides[j].hits > 0. && guide.normal.dot(guides[j].normal) > 0. {
                    let value = brightness(first[j].truncate());
                    (sum, squares, count) = (sum + value, squares + value * value, count + 1.);
                    if j != i {
                        most = most.max(value);
                    }
                }
            }
            // Without a compatible neighbour an isolated surface provides
            // no evidence that its own radiance is a noisy outlier.
            if count < 2. {
                return;
            }
            // Few paths say little about how much they differ. Neighbours know more.
            if guide.hits < 8. {
                let mean = sum / count;
                out.w = out.w.max(squares / count - mean * mean);
            }
            dim(out, own, most);
        });
    }

    fn smooth(&mut self, part: Range<usize>, step: usize) {
        const SPREAD: [f32; 3] = [0.375, 0.25, 0.0625];
        let (guides, light) = (&self.guides, &self.light);
        let (width, count) = (self.width, light.len());
        let same_side = |a: &Guide, b: &Guide| {
            let (a, b) = (a.normal.normalize_or_zero(), b.normal.normalize_or_zero());
            a.dot(b).max(0.).powi(64)
        };
        let out = self.other[part.clone()].par_iter_mut().enumerate();
        out.for_each(|(i, out)| {
            let i = part.start + i;
            let (guide, own) = (&guides[i], light[i]);
            *out = own;
            if guide.hits == 0. {
                return;
            }
            // How uncertain a pixel is is itself uncertain.
            let (mut unsure, mut weights) = (0., 0.);
            for (j, [dx, dy]) in around(i, width, count, 1, 1) {
                if guides[j].hits > 0. {
                    let weight = SPREAD[dx] * SPREAD[dy];
                    unsure += light[j].w * weight;
                    weights += weight;
                }
            }
            let bright = brightness(own.truncate());
            let tolerance = TOLERANCE * (unsure / weights).sqrt() + 1e-4 * bright.abs() + 1e-12;
            let (normal, place) = (guide.normal.normalize_or_zero(), guide.place / guide.hits);
            let depth = self.pixel * place.distance(self.eye) * step as f32 + 1e-9;
            let (mut sum, mut variance, mut all) = (Vec3::ZERO, 0., 0.);
            for (j, [dx, dy]) in around(i, width, count, step, 2) {
                let near = &guides[j];
                if near.hits == 0. {
                    continue;
                }
                let value = light[j];
                let mut weight = SPREAD[dx] * SPREAD[dy];
                if j != i {
                    let apart = normal.dot(near.place / near.hits - place).abs() / depth;
                    let differ = (brightness(value.truncate()) - bright).abs() / tolerance;
                    weight *= same_side(guide, near) * (-apart - differ).exp();
                }
                sum += value.truncate() * weight;
                variance += value.w * weight * weight;
                all += weight;
            }
            *out = (sum / all).extend(variance / (all * all));
        });
    }
}

impl Cleaner {
    /// The steps before the last for the light of fog. It has no sides, and no color to
    /// divide by.
    fn clear_fog(&mut self, part: Range<usize>) {
        const SPREAD: [f32; 3] = [0.375, 0.25, 0.0625];
        let pass = self.pass;
        if pass >= PASSES + 2 {
            return;
        }
        let [light, other] = &mut self.fog;
        let (light, guides) = (&*light, &self.guides);
        let (width, count) = (self.width, light.len());
        let out = other[part.clone()].par_iter_mut().enumerate();
        out.for_each(|(i, out)| {
            let i = part.start + i;
            if pass == 0 {
                *out = guides[i].fog();
                return;
            }
            let own = light[i];
            *out = own;
            let bright = brightness(own.truncate());
            if pass == 1 {
                let (mut most, mut sum, mut squares, mut found) = (0f32, 0., 0., 0f32);
                for (j, _) in around(i, width, count, 1, 2) {
                    let value = brightness(light[j].truncate());
                    (sum, squares, found) = (sum + value, squares + value * value, found + 1.);
                    if j != i {
                        most = most.max(value);
                    }
                }
                if found >= 2. {
                    if guides[i].samples < 8. {
                        let mean = sum / found;
                        out.w = out.w.max(squares / found - mean * mean);
                    }
                    dim(out, bright, most);
                }
                return;
            }
            let (mut unsure, mut weights) = (0., 0.);
            for (j, [dx, dy]) in around(i, width, count, 1, 1) {
                let weight = SPREAD[dx] * SPREAD[dy];
                unsure += light[j].w * weight;
                weights += weight;
            }
            let tolerance = TOLERANCE * (unsure / weights).sqrt() + 1e-4 * bright.abs() + 1e-12;
            let (mut sum, mut variance, mut all) = (Vec3::ZERO, 0., 0.);
            for (j, [dx, dy]) in around(i, width, count, 1 << (pass - 2), 2) {
                let value = light[j];
                let differ = (brightness(value.truncate()) - bright).abs() / tolerance;
                let weight = SPREAD[dx] * SPREAD[dy] * (-differ).exp();
                sum += value.truncate() * weight;
                variance += value.w * weight * weight;
                all += weight;
            }
            *out = (sum / all).extend(variance / (all * all));
        });
    }
}

/// Make a spot no brighter than the brightest pixel around it.
fn dim(light: &mut Vec4, own: f32, most: f32) {
    if own > most && light.w.sqrt() > 0.25 * own {
        let share = most / own;
        *light = (light.truncate() * share).extend(light.w * share * share);
    }
}

/// Pixels in a square of `reach` steps to each side, with their distance in steps.
pub(super) fn around(
    i: usize,
    width: usize,
    count: usize,
    step: usize,
    reach: usize,
) -> impl Iterator<Item = (usize, [usize; 2])> {
    let (x, y) = ((i % width) as isize, (i / width) as isize);
    let height = (count / width) as isize;
    let (step, reach) = (step as isize, reach as isize);
    (-reach..=reach).flat_map(move |dy| {
        (-reach..=reach).filter_map(move |dx| {
            let (x, y) = (x + dx * step, y + dy * step);
            let inside = x >= 0 && y >= 0 && x < width as isize && y < height;
            inside.then(|| {
                let at = y as usize * width + x as usize;
                (at, [dx.unsigned_abs(), dy.unsigned_abs()])
            })
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn isolated_surface_keeps_signed_light_and_hdr() {
        let mut cleaner = Cleaner::new(1, 1, 0.01, Vec3::Z).unwrap();
        let guide = &mut cleaner.guides()[0];
        let plain = Vec3::splat(0.25);
        let lit = Vec3::new(-2., 16., 0.5);
        guide.hits = 2.;
        guide.color = Vec3::splat(2.);
        guide.normal = Vec3::Z;
        guide.add(plain, lit);
        guide.add(plain, plain);
        let original = (lit + plain).extend(2.);
        let mut pixels = [original];
        assert!(cleaner.advance(&mut pixels, usize::MAX));
        assert_eq!(pixels[0], original);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn adaptive_sample_scaling_preserves_the_filter_estimate_and_uncertainty() {
        let mut guide = Guide {
            color: Vec3::new(0., 1., 2.),
            hits: 2.,
            ..Guide::default()
        };
        let plain = Vec3::splat(0.5);
        guide.add(plain, Vec3::splat(3.));
        guide.add(plain, Vec3::ONE);
        let estimate = |g: Guide, sum: Vec3| (sum - g.plain) / g.colors();
        let before = estimate(guide, Vec3::splat(4.));
        let variance = guide.uncertainty();
        assert!(variance > 0.);
        guide.scale(4.);
        assert_eq!(estimate(guide, Vec3::splat(16.)), before);
        assert_eq!(guide.uncertainty(), variance);
        assert_eq!(guide.hits, 2.);
    }

    /// A wall with stripes of paint, a step in its light, a corner and an empty part.
    #[test]
    fn grain_goes_while_paint_shadows_corners_and_edges_stay() {
        let (width, height, samples) = (96usize, 64usize, 8);
        let mut cleaner = Cleaner::new(width * height, width, 0.01, Vec3::ZERO).unwrap();
        let mut pixels = vec![Vec4::ZERO; width * height];
        let mut random = Random::seeded(5);
        let of = |x: usize, y: usize| {
            let color = if x % 6 < 3 { 0.9 } else { 0.1 };
            let light = if y < 20 { 4. } else { 1. };
            let light = light * if x < 48 { 1. } else { 0.5 };
            (Vec3::new(color, color, 0.5), light)
        };
        for (i, pixel) in pixels.iter_mut().enumerate() {
            let (x, y) = (i % width, i / width);
            if x >= 90 {
                continue;
            }
            let (color, light) = of(x, y);
            for _ in 0..samples {
                let guide = &mut cleaner.guides()[i];
                // One in four paths finds four times the light.
                let found = if random.next() < 0.25 { 4. * light } else { 0. };
                let plain = Vec3::splat(0.2);
                let all = plain + color * found;
                *pixel += all.extend(1.);
                guide.add(plain, all);
                guide.color += color;
                guide.normal += if x < 48 { Vec3::Z } else { Vec3::X };
                guide.place += Vec3::new(x as f32, y as f32, 0.) * 0.01 + Vec3::NEG_Z;
                guide.hits += 1.;
            }
        }
        let before = pixels.clone();
        while !cleaner.advance(&mut pixels, 1000) {}
        let error = |pixels: &[Vec4], wanted: &dyn Fn(usize, usize) -> bool| {
            let (mut sum, mut count) = (0., 0.);
            for (i, pixel) in pixels.iter().enumerate() {
                let (x, y) = (i % width, i / width);
                if x < 90 && wanted(x, y) {
                    let (color, light) = of(x, y);
                    let right = Vec3::splat(0.2) + color * light;
                    sum += (pixel.truncate() / samples as f32 - right).length_squared()
                        / right.length_squared();
                    count += 1.;
                }
            }
            (sum / count as f32).sqrt()
        };
        let all = |_, _| true;
        let (old, new) = (error(&before, &all), error(&pixels, &all));
        assert!(new < old / 4., "{old} {new}");
        let corner = |x: usize, _| (46..50).contains(&x);
        assert!(error(&pixels, &corner) < 0.2, "{}", error(&pixels, &corner));
        assert!(
            pixels[95] == Vec4::ZERO,
            "nothing appears where nothing was"
        );
        assert!(pixels.iter().all(|p| p.w == 0. || p.w == samples as f32));
    }

    /// A picture without grain comes out as it was, however strange it is.
    #[test]
    fn certain_light_is_left_alone() {
        let width = 32;
        let mut cleaner = Cleaner::new(width * width, width, 0.01, Vec3::ZERO).unwrap();
        let mut pixels = vec![Vec4::ZERO; width * width];
        for (i, pixel) in pixels.iter_mut().enumerate() {
            let light = Vec3::splat((i * 7919 % 13) as f32);
            for _ in 0..16 {
                let guide = &mut cleaner.guides()[i];
                *pixel += light.extend(1.);
                guide.add(Vec3::ZERO, light);
                (guide.color, guide.normal) = (guide.color + 0.5, guide.normal + Vec3::Z);
                guide.place += Vec3::NEG_Z;
                guide.hits += 1.;
            }
        }
        let before = pixels.clone();
        assert!(cleaner.advance(&mut pixels, usize::MAX));
        for (a, b) in before.iter().zip(&pixels) {
            assert!((a.x - b.x).abs() < 0.01 * a.x.max(1.), "{a} {b}");
        }
    }
}
