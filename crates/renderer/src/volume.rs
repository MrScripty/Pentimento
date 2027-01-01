//! Homogeneous, bounded participating media. The polyhedron and coefficients
//! are checked once per material binding and shared by CPU and hybrid paths.
use super::*;
mod boundary;
use boundary::Boundary;

const MAX_VOLUMES: usize = 16;
const MAX_FACES: usize = 4096;

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Medium {
    pub(crate) absorption: Vec3,
    pub(crate) scattering: Vec3,
    pub(crate) emission: Vec3,
    pub(crate) anisotropy: f32,
}

impl Medium {
    pub(crate) fn validate(self) -> Result<(), String> {
        let extinction = self.absorption + self.scattering;
        if [self.absorption, self.scattering, self.emission, extinction]
            .into_iter()
            .any(|v| !v.is_finite() || v.min_element() < 0.)
        {
            return Err("Volume coefficients must be finite and nonnegative".into());
        }
        if !self.anisotropy.is_finite() || self.anisotropy.abs() >= 1. {
            return Err("Volume anisotropy must lie strictly between -1 and 1".into());
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Default)]
struct Span {
    start: f64,
    length: f64,
    medium: Medium,
}

#[derive(Default)]
pub(crate) struct Volumes(Vec<Boundary>);

impl Volumes {
    pub(crate) fn new(studio: &Studio) -> Result<Self, String> {
        let mut volumes = Vec::new();
        let mut total = 0usize;
        for obj in &studio.objects {
            let Some(graph) = &obj.materialx else {
                continue;
            };
            let Some(mut medium) = graph.medium(studio.working_space)? else {
                continue;
            };
            medium.emission *= studio.lights.unit();
            medium.validate()?;
            total += obj.surface.face_count();
            if volumes.len() >= MAX_VOLUMES || total > MAX_FACES {
                return Err(
                    "Volumes support up to 16 boundaries and 4096 boundary triangles in total"
                        .into(),
                );
            }
            let shape = Boundary::new(&obj.surface, medium)
                .map_err(|e| format!("Object {}: {e}", obj.id))?;
            if volumes.iter().any(|v| shape.overlaps(v)) {
                return Err(format!(
                    "Object {}: overlapping volume bounds are unsupported",
                    obj.id
                ));
            }
            volumes.push(shape);
        }
        Ok(Self(volumes))
    }

    pub(super) fn active(&self) -> bool {
        !self.0.is_empty()
    }

    /// Bodies and their planes in the layout of fog.wgsl, without the unit of the light.
    #[cfg(feature = "gpu")]
    pub(crate) fn packed(&self, unit: f32) -> Vec<u32> {
        let mut vectors = Vec::new();
        let mut planes = 0;
        for body in &self.0 {
            let m = &body.medium;
            let count = body.planes.len() as u32;
            vectors.extend([
                body.low.extend(f32::from_bits(count)),
                body.high.extend(m.anisotropy),
                body.anchor.as_vec3().extend(f32::from_bits(planes)),
                m.absorption.extend(0.),
                m.scattering.extend(0.),
                (m.emission / unit).extend(0.),
            ]);
            planes += count;
        }
        for (normal, distance) in self.0.iter().flat_map(|body| &body.planes) {
            vectors.push(normal.as_vec3().extend(*distance as f32));
        }
        let mut out = vec![self.0.len() as u32];
        out.extend(vectors.iter().flat_map(|v| v.to_array().map(f32::to_bits)));
        out
    }

    fn segments(
        &self,
        origin: Vec3,
        dir: Vec3,
        distance: f32,
        spans: &mut [Span; MAX_VOLUMES],
    ) -> usize {
        let mut count = 0;
        for shape in &self.0 {
            if let Some(span) = shape.segment(origin, dir, distance) {
                spans[count] = span;
                count += 1;
            }
        }
        spans[..count].sort_unstable_by(|a, b| a.start.total_cmp(&b.start));
        count
    }
}

impl Span {
    fn extinction(self) -> glam::DVec3 {
        self.medium.absorption.as_dvec3() + self.medium.scattering.as_dvec3()
    }

    fn pass(self) -> Vec3 {
        (-self.extinction() * self.length).exp().as_vec3()
    }

    fn emitted(self) -> Vec3 {
        let sigma = self.extinction();
        let mut integral = glam::DVec3::ZERO;
        for c in 0..3 {
            integral[c] = if sigma[c] > 0. {
                -(-sigma[c] * self.length).exp_m1() / sigma[c]
            } else {
                self.length
            };
        }
        (self.medium.emission.as_dvec3() * integral).as_vec3()
    }
}

impl Studio {
    pub(super) fn volume_pass(&self, origin: Vec3, dir: Vec3, distance: f32) -> Vec3 {
        let mut pass = Vec3::ONE;
        for shape in &self.volumes.0 {
            if let Some(span) = shape.segment(origin, dir, distance) {
                pass *= span.pass();
            }
        }
        pass
    }
}

impl Geometry {
    pub(super) fn volume_only(&self) -> bool {
        self.materialx.as_ref().is_some_and(MaterialX::volume_only)
    }
}

impl Studio {
    /// Straight, unscattered radiance along a ray to a surface or the sky.
    /// A phase sample includes light emitted inside the medium on its way.
    pub(super) fn unscattered_volume(
        &self,
        origin: Vec3,
        dir: Vec3,
        distance: f32,
    ) -> (Vec3, Vec3) {
        let mut spans = [Span::default(); MAX_VOLUMES];
        let count = self.volumes.segments(origin, dir, distance, &mut spans);
        let mut pass = Vec3::ONE;
        let mut emission = Vec3::ZERO;
        for &span in &spans[..count] {
            emission += pass * span.emitted();
            pass *= span.pass();
        }
        (pass, emission)
    }
}

impl LightPath {
    /// Integrate the unscattered beam analytically. Sample one location
    /// on each scattering segment with a separate random stream, independent
    /// of the hybrid device's advance sampling of surface light connections.
    pub(super) fn medium_segment(&mut self, studio: &Studio, distance: f32) -> Vec3 {
        let mut spans = [Span::default(); MAX_VOLUMES];
        let count = studio
            .volumes
            .segments(self.origin, self.dir, distance, &mut spans);
        let mut keep = Vec3::ONE;
        let mut random = Random::seeded(Random::mix(
            self.medium_seed ^ self.depth as u64 ^ 0xfa3f_56db_6182_a471,
        ));
        for &span in &spans[..count] {
            let emitted = self.throughput * span.emitted();
            self.radiance += emitted;
            if let Some(rec) = &mut self.recording {
                rec.emission(self.depth, emitted);
            }
            if span.medium.scattering.max_element() > 0. {
                self.single_scatter(studio, span, &mut random);
            }
            let k = span.pass();
            keep *= k;
            self.throughput *= k;
        }
        keep
    }

    fn scattered(&mut self, source: usize, value: Vec3) {
        self.radiance += value;
        if let Some(rec) = &mut self.recording {
            rec.volume(source, self.depth, value);
        }
    }

    fn single_scatter(&mut self, studio: &Studio, span: Span, random: &mut Random) {
        let (t, weight) = span.sample(random.next());
        let point = (self.origin.as_dvec3() + self.dir.as_dvec3() * t).as_vec3();
        let scatter = self.throughput * weight;
        let g = span.medium.anisotropy;
        for lamp in 0..studio.lights.light_count() {
            let Some(light) = studio.lights.sample(lamp, point, random.pair()) else {
                continue;
            };
            let pass = if light.shadows {
                studio.transmission(point, light.direction, light.distance)
            } else {
                studio.volume_pass(point, light.direction, light.distance)
            };
            let direct = studio.working_space.from_rec709() * light.irradiance;
            self.scattered(
                2 + lamp,
                scatter * direct * pass * phase(self.dir.dot(light.direction), g),
            );
        }
        // Sample the phase function itself for all non-analytic sources.
        // This cancels phase/pdf exactly, including for a strongly forward lobe.
        let dir = sample_phase(self.dir, g, random.pair());
        let hit = studio.visible(point, dir, random);
        let distance = hit
            .as_ref()
            .map_or(f32::INFINITY, |h| h.position.distance(point));
        let (pass, emission) = studio.unscattered_volume(point, dir, distance);
        self.scattered(1, scatter * emission);
        match hit {
            Some(source) => self.scattered(1, scatter * pass * source.emission),
            None => self.scattered(0, scatter * pass * studio.sky(dir, false, random.pair())),
        }
    }
}

impl Span {
    /// A truncated exponential at the slowest decaying scattering channel.
    /// Integrate the ratio of beam transmittance to this density in f64
    /// without dividing two tiny exponentials in dense media.
    fn sample(self, u: f32) -> (f64, Vec3) {
        let sigma = self.extinction();
        let scatter = self.medium.scattering.as_dvec3();
        let rate = (0..3)
            .filter(|&c| scatter[c] > 0.)
            .map(|c| sigma[c])
            .fold(f64::INFINITY, f64::min);
        let mass = -(-rate * self.length).exp_m1();
        let t = -(-mass * f64::from(u)).ln_1p() / rate;
        let residual = (sigma - glam::DVec3::splat(rate)).max(glam::DVec3::ZERO);
        let weight = scatter * (mass / rate) * (-t * residual).exp();
        (self.start + t, weight.as_vec3())
    }
}

fn phase(cosine: f32, g: f32) -> f32 {
    let g = f64::from(g);
    let c = f64::from(cosine.clamp(-1., 1.));
    let d = 1. + g * g - 2. * g * c;
    ((1. - g * g) / (4. * std::f64::consts::PI * d * d.sqrt())) as f32
}

fn sample_phase(dir: Vec3, g: f32, u: Vec2) -> Vec3 {
    let g = f64::from(g);
    let x = 2. * f64::from(u.x) - 1.;
    let cosine = if g.abs() < 1e-8 {
        x
    } else {
        let k = (1. - g * g) / (1. + g * x);
        (1. + g * g - k * k) / (2. * g)
    }
    .clamp(-1., 1.) as f32;
    let (s, c) = (TAU * u.y).sin_cos();
    let (a, b) = dir.any_orthonormal_pair();
    (dir * cosine + (a * c + b * s) * (1. - cosine * cosine).sqrt()).normalize()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phase_sampler_recovers_henyey_greenstein_moments() {
        let axis = Vec3::new(1., -2., 3.).normalize();
        const STEPS: usize = 8192;
        for g in [-0.96, -0.5, -1e-6, 0., 1e-6, 0.5, 0.96] {
            let mut first = 0.;
            let mut second = 0.;
            for i in 0..STEPS {
                // Midpoint quadrature integrates the inverse phase CDF.
                let u = (i as f32 + 0.5) / STEPS as f32;
                let dir = sample_phase(axis, g, Vec2::new(u, 0.25));
                let cosine = f64::from(axis.dot(dir));
                first += cosine;
                second += cosine * cosine;
            }
            let g = f64::from(g);
            assert!((first / STEPS as f64 - g).abs() < 1e-5);
            assert!((second / STEPS as f64 - (1. + 2. * g * g) / 3.).abs() < 1e-5);
        }
    }
}
