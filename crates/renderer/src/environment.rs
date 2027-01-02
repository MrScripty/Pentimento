//! Sample the lighting environment in world space. Only the proposal uses
//! coarse probes. The actual radiance comes from the full surroundings.
use super::{Hit, Lighting, Random, Studio, TAU, Vec2, Vec3, emitter::mis};

// Equal steps in azimuth and height give each cell the same solid angle.
// Limit preparation to 8192 lookups even for full-resolution HDR panoramas.
const WIDTH: usize = 128;
const HEIGHT: usize = 64;
const CELLS: usize = WIDTH * HEIGHT;
const CELL_ANGLE: f32 = 2. * TAU / CELLS as f32;
const LUMINANCE: Vec3 = Vec3::new(0.2126, 0.7152, 0.0722);

fn direction(cell: usize, jitter: Vec2) -> Vec3 {
    let y = ((cell / WIDTH) as f32 + jitter.y) * (2. / HEIGHT as f32) - 1.;
    let phi = ((cell % WIDTH) as f32 + jitter.x) * (TAU / WIDTH as f32);
    let (s, c) = phi.sin_cos();
    let radius = (1. - y * y).max(0.).sqrt();
    Vec3::new(radius * c, y, radius * s)
}

fn cell_for(dir: Vec3) -> usize {
    let azimuth = (dir.z.atan2(dir.x) / TAU).rem_euclid(1.);
    let column = (azimuth * WIDTH as f32) as usize % WIDTH;
    let row = ((dir.y + 1.) * (0.5 * HEIGHT as f32)) as usize;
    row.min(HEIGHT - 1) * WIDTH + column
}

#[derive(Default)]
pub(super) struct EnvironmentSampler {
    cumulative: Vec<f64>,
}

impl EnvironmentSampler {
    pub(super) fn new(lights: &dyn Lighting) -> Self {
        Self::build(|dir| lights.environment(dir, false, Vec2::ZERO))
    }

    fn build(radiance: impl Fn(Vec3) -> Vec3) -> Self {
        let mut cumulative = Vec::with_capacity(CELLS + 1);
        cumulative.push(0.);
        let mut sum = 0.;
        for cell in 0..CELLS {
            let color = radiance(direction(cell, Vec2::splat(0.5)));
            sum += f64::from(color.dot(LUMINANCE).max(0.));
            cumulative.push(sum);
        }
        // A narrow feature may fall entirely between probes. Reserve a
        // uniform fraction so every direction remains reachable, even when
        // the whole table missed the source.
        const UNIFORM: f64 = 0.02;
        for (i, total) in cumulative.iter_mut().enumerate() {
            let uniform = i as f64 / CELLS as f64;
            *total = if sum > 0. {
                (1. - UNIFORM) * *total / sum + UNIFORM * uniform
            } else {
                uniform
            };
        }
        Self { cumulative }
    }

    fn density(&self, cell: usize) -> f32 {
        (self.cumulative[cell + 1] - self.cumulative[cell]) as f32 / CELL_ANGLE
    }

    /// Upper bound and density of each cell for the GPU. Its random numbers are multiples
    /// of 2^-24, so the bounds are, too, and the densities are those of the rounded cells.
    #[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
    pub(super) fn cells(&self) -> impl Iterator<Item = [f32; 2]> + '_ {
        const STEPS: f64 = 16_777_216.;
        let bound = |i: usize| (self.cumulative[i] * STEPS).round() / STEPS;
        (0..CELLS).map(move |i| {
            let part = (bound(i + 1) - bound(i)) as f32;
            [bound(i + 1) as f32, part / CELL_ANGLE]
        })
    }

    pub(super) fn sample(&self, random: &mut Random) -> (Vec3, f32) {
        let target = f64::from(random.next());
        let cell = self.cumulative[1..].partition_point(|&bound| bound <= target);
        (direction(cell, random.pair()), self.density(cell))
    }

    pub(super) fn weight(&self, dir: Vec3, reflection_pdf: f32) -> f32 {
        if reflection_pdf == 0. || self.cumulative.is_empty() {
            return 1.;
        }
        mis(reflection_pdf, self.density(cell_for(dir)))
    }
}

impl Studio {
    /// A direction where the surroundings are bright, with their light that arrives from
    /// there and its density.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn sky_sample(
        &self,
        origin: Vec3,
        moment: f32,
        random: &mut Random,
    ) -> Option<(Vec3, glam::Vec4)> {
        if self.environment.cumulative.is_empty() {
            return None;
        }
        let (dir, density) = self.environment.sample(random);
        let pass = self.mesh_visibility(origin, dir, f32::INFINITY, moment);
        if pass <= 0. {
            return None;
        }
        let light = self.sky(dir, false, Vec2::ZERO) * pass;
        let light = light * self.volume_pass(origin, dir, f32::INFINITY);
        Some((dir, light.extend(density)))
    }

    pub(super) fn sample_environment(
        &self,
        hit: &Hit,
        origin: Vec3,
        view: Vec3,
        random: &mut Random,
        continues: bool,
    ) -> (Vec3, Vec3) {
        if self.environment.cumulative.is_empty() {
            return (Vec3::ZERO, Vec3::ZERO);
        }
        let incoming = |dir: Vec3| {
            let origin = origin + dir * hit.clearance(dir);
            let pass = self.mesh_visibility(origin, dir, f32::INFINITY, hit.moment);
            self.sky(dir, false, Vec2::ZERO) * pass * self.volume_pass(origin, dir, f32::INFINITY)
        };
        let (dir, density) = self.environment.sample(random);
        let cosine = hit.facing(dir);
        let mut light = Vec3::ZERO;
        let mut diffuse = Vec3::ZERO;
        if hit.reflects(dir) {
            let weight = mis(density, hit.reflection_pdf(view, dir));
            let flux = incoming(dir);
            let (all, body) = hit.light_response(view, dir, continues);
            light += flux * all * (cosine * weight / density);
            diffuse += flux * body * (cosine * weight / density);
        }
        // Normally the path's continuation supplies the second MIS sample.
        // At the depth limit use a direct visibility ray only. This still
        // resolves sharp reflections without shading another surface.
        if !continues
            && let Some((dir, throughput, _, body)) = hit.scatter_event(view, random)
            && hit.reflects(dir)
        {
            let weight = self.environment.weight(dir, hit.reflection_pdf(view, dir));
            let value = incoming(dir) * throughput * weight;
            light += value;
            if body {
                diffuse += value;
            }
        }
        (light * hit.occlusion, diffuse * hit.occlusion)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_equal_area_cells_round_trip_including_seam_and_poles() {
        for index in 0..CELLS {
            let dir = direction(index, Vec2::splat(0.5));
            assert_eq!(cell_for(dir), index);
            assert!((dir.length_squared() - 1.).abs() < 1e-6);
        }
        assert_eq!(cell_for(Vec3::Y) / WIDTH, HEIGHT - 1);
        assert_eq!(cell_for(Vec3::NEG_Y) / WIDTH, 0);
        assert_eq!(cell_for(Vec3::X) % WIDTH, 0);
        assert_eq!(cell_for(Vec3::new(1., 0., -0.001)) % WIDTH, WIDTH - 1);
    }

    #[test]
    fn black_probes_preserve_support_and_primary_rays_keep_full_background() {
        let sampler = EnvironmentSampler::build(|_| Vec3::ZERO);
        let uniform = 1. / (2. * TAU);
        for dir in [Vec3::X, Vec3::NEG_Y, Vec3::Z] {
            assert_eq!(sampler.weight(dir, 0.), 1.);
            assert!((sampler.weight(dir, uniform) - 0.5).abs() < 1e-6);
        }
    }

    #[test]
    fn bright_cap_draws_more_samples_and_preserves_integrated_flux() {
        let cap = |dir: Vec3| if dir.y > 0.75 { 9. } else { 1. };
        let sampler = EnvironmentSampler::build(|dir| Vec3::splat(cap(dir)));
        let mut random = Random::seeded(1023);
        let mut bright = 0;
        let mut flux = 0f64;
        let count = 40_000;
        for _ in 0..count {
            let (dir, density) = sampler.sample(&mut random);
            bright += usize::from(dir.y > 0.75);
            flux += f64::from(cap(dir) / density);
            assert!((sampler.weight(dir, density) - 0.5).abs() < 1e-5);
        }
        // The cap occupies 1/8 of the sphere and contributes 9/16 of flux.
        let fraction = bright as f32 / count as f32;
        assert!((fraction - (0.98 * 9. / 16. + 0.02 / 8.)).abs() < 0.01);
        assert!((flux / count as f64 - 8. * std::f64::consts::PI).abs() < 0.05);
    }
}
