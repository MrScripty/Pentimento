//! Bounded participating media, even or with a density of their own. The polyhedron and coefficients
//! are checked once per material binding and shared by CPU and GPU paths.
use super::*;
mod boundary;
mod grid;
use boundary::Boundary;
use grid::Grid;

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
    /// The way in and out.
    ends: [f64; 2],
    /// How far it is through an even medium that does the same.
    length: f64,
    medium: Medium,
    /// Which of the volumes this is.
    body: usize,
}

#[derive(Default)]
pub(crate) struct Volumes(Vec<Boundary>);

impl Volumes {
    pub(crate) fn new(studio: &Studio) -> Result<Self, String> {
        let mut volumes = Vec::new();
        let mut total = 0usize;
        for obj in &studio.objects {
            let medium = match &obj.materialx {
                Some(graph) => graph.medium(studio.working_space)?,
                None => studio.materials[obj.material]
                    .fog
                    .map(|fog| fog.medium(studio.working_space)),
            };
            let Some(mut medium) = medium else {
                continue;
            };
            if !obj.surface.later().is_empty() {
                return Err(format!("Object {}: smoke can't move in a picture", obj.id));
            }
            medium.emission *= studio.lights.unit();
            medium.validate()?;
            total += obj.surface.face_count();
            if volumes.len() >= MAX_VOLUMES || total > MAX_FACES {
                return Err(
                    "Volumes support up to 16 boundaries and 4096 boundary triangles in total"
                        .into(),
                );
            }
            let mut shape = Boundary::new(&obj.surface, medium)
                .map_err(|e| format!("Object {}: {e}", obj.id))?;
            shape.grid = obj.density.as_ref().map(|(density, [low, high])| {
                Grid::new(density.clone(), obj.world_from_local, *low, *high)
            });
            volumes.push(shape);
        }
        Ok(Self(volumes))
    }

    pub(super) fn active(&self) -> bool {
        !self.0.is_empty()
    }

    /// Bodies, their planes and their grids in the layout of fog.wgsl, without the unit of
    /// the light.
    #[cfg(feature = "gpu")]
    pub(crate) fn packed(&self, unit: f32) -> Result<Vec<u32>, String> {
        let words = self.0.iter().map(|body| {
            let grid = body.grid.as_ref().map_or(0, |grid| {
                grid.filled.len() + grid.density.values.len().div_ceil(2)
            });
            4 * (11 + body.planes.len()) + grid
        });
        let words = 1 + words.sum::<usize>();
        if words >= u32::MAX as usize {
            return Err("The smoke is too fine for the GPU".into());
        }
        painting::memory::room_for(4 * words as u64).map_err(|e| e.to_string())?;
        let planes = self.0.iter().map(|body| body.planes.len()).sum::<usize>();
        // Behind the bodies and the planes come the grids.
        let mut grids = 4 * (11 * self.0.len() + planes);
        let mut first = 0;
        let mut out = Vec::with_capacity(words);
        out.push(self.0.len() as u32);
        let mut put = |v: Vec4| out.extend(v.to_array().map(f32::to_bits));
        for body in &self.0 {
            let m = &body.medium;
            let count = body.planes.len() as u32;
            put(body.low.extend(f32::from_bits(count)));
            put(body.high.extend(m.anisotropy));
            put(body.anchor.as_vec3().extend(f32::from_bits(first)));
            put(m.absorption.extend(0.));
            put(m.scattering.extend(0.));
            put((m.emission / unit).extend(0.));
            first += count;
            let Some(grid) = &body.grid else {
                (0..5).for_each(|_| put(Vec4::ZERO));
                continue;
            };
            let rows = glam::Mat4::from(grid.cells).transpose();
            [rows.x_axis, rows.y_axis, rows.z_axis]
                .into_iter()
                .for_each(&mut put);
            let bits = |n: usize| f32::from_bits(n as u32);
            let [x, y, z] = grid.size.map(bits);
            put(Vec4::new(x, y, z, grid.density.peak()));
            let values = grids + grid.filled.len();
            put(Vec4::new(bits(grids), bits(values), 0., 0.));
            grids = values + grid.density.values.len().div_ceil(2);
        }
        for (normal, distance) in self.0.iter().flat_map(|body| &body.planes) {
            put(normal.as_vec3().extend(*distance as f32));
        }
        for grid in self.0.iter().filter_map(|body| body.grid.as_ref()) {
            out.extend(grid.filled.iter().map(|f| u32::from(*f)));
            let scale = 65_535. / grid.density.peak().max(f32::MIN_POSITIVE);
            let whole = |v: &f32| (v * scale).round() as u32;
            let pairs = grid.density.values.chunks(2);
            out.extend(pairs.map(|p| whole(&p[0]) | p.get(1).map_or(0, whole) << 16));
        }
        debug_assert_eq!(out.len(), words);
        Ok(out)
    }

    fn segments(
        &self,
        origin: Vec3,
        dir: Vec3,
        distance: f32,
        spans: &mut [Span; MAX_VOLUMES],
    ) -> usize {
        let mut count = 0;
        for (body, shape) in self.0.iter().enumerate() {
            if let Some(span) = shape.segment(origin, dir, distance) {
                spans[count] = Span { body, ..span };
                count += 1;
            }
        }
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
        match &self.materialx {
            Some(graph) => graph.volume_only(),
            None => self.fog,
        }
    }
}

impl Volumes {
    /// What the others leave of light that comes from a place in one of the spans.
    fn others(&self, spans: &[Span], own: usize, origin: Vec3, dir: Vec3, at: f64) -> Vec3 {
        let mut pass = Vec3::ONE;
        for (i, span) in spans.iter().enumerate() {
            if i == own || span.ends[0] >= at {
                continue;
            }
            let length = if span.ends[1] <= at {
                span.length
            } else {
                self.0[span.body].amount(origin, dir, [span.ends[0], at])
            };
            pass *= Span { length, ..*span }.pass();
        }
        pass
    }

    /// The light that one of the spans gives off, as far as the others let it through.
    fn emitted(
        &self,
        spans: &[Span],
        own: usize,
        origin: Vec3,
        dir: Vec3,
        random: &mut Random,
    ) -> Vec3 {
        let span = spans[own];
        if span.medium.emission == Vec3::ZERO {
            return Vec3::ZERO;
        }
        let meets = |other: &Span| other.ends[0] < span.ends[1] && span.ends[0] < other.ends[1];
        let alone = (0..spans.len()).all(|i| i == own || !meets(&spans[i]));
        if alone {
            return span.emitted() * self.others(spans, own, origin, dir, span.ends[0]);
        }
        // The light of one place stands for all.
        let amount = span.length * f64::from(random.next());
        let at = self.0[span.body].place(origin, dir, span, amount);
        let before = Span {
            length: amount,
            ..span
        };
        let light = span.medium.emission * span.length as f32 * before.pass();
        light * self.others(spans, own, origin, dir, at)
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
        random: &mut Random,
    ) -> (Vec3, Vec3) {
        let mut spans = [Span::default(); MAX_VOLUMES];
        let count = self.volumes.segments(origin, dir, distance, &mut spans);
        let spans = &spans[..count];
        let emitted = |i| self.volumes.emitted(spans, i, origin, dir, random);
        let emission = (0..count).map(emitted).sum();
        (spans.iter().map(|span| span.pass()).product(), emission)
    }
}

/// A path that waits in the fog while the other part of its light goes straight on.
pub(super) struct Fork {
    origin: Vec3,
    dir: Vec3,
    throughput: Vec3,
    density: f32,
}

impl LightPath {
    /// Integrate the unscattered beam analytically. Choose one place on each scattering
    /// segment with a separate random stream, and light it. Returns what is left of the
    /// light behind, or nothing if the path goes on from a place in the fog.
    ///
    /// The eye follows both the light that goes straight on and the scattered light, so
    /// thin fog adds no grain to what is behind it. Later the path takes one of them.
    pub(super) fn medium_segment(
        &mut self,
        studio: &Studio,
        settings: &RenderSettings,
        distance: f32,
    ) -> Option<Vec3> {
        let mut spans = [Span::default(); MAX_VOLUMES];
        let count = studio
            .volumes
            .segments(self.origin, self.dir, distance, &mut spans);
        let spans = &spans[..count];
        let mut random = Random::seeded(Random::mix(
            self.medium_seed
                ^ u64::from(self.depth)
                ^ u64::from(self.scatterings) << 32
                ^ 0xfa3f_56db_6182_a471,
        ));
        let (mut chosen, mut all) = (None, 0.);
        let before = self.radiance;
        for (i, span) in spans.iter().enumerate() {
            let volumes = &studio.volumes;
            let light = volumes.emitted(spans, i, self.origin, self.dir, &mut random);
            let emitted = self.throughput * light;
            self.radiance += emitted;
            if let Some(rec) = &mut self.recording {
                rec.emission(self.depth, emitted);
            }
            if span.medium.scattering.max_element() <= 0. || span.length <= 0. {
                continue;
            }
            if let Some(fork) = self.scatter(studio, settings, spans, i, &mut random) {
                // One place stands for those in all of the volumes.
                let light = fork.throughput.element_sum();
                all += light;
                if random.next() * all < light {
                    chosen = Some((fork, light));
                }
            }
        }
        let keep: Vec3 = spans.iter().map(|span| span.pass()).product();
        if self.depth == 0 {
            let far = chosen
                .as_ref()
                .map(|(fork, _)| fork.origin.distance(self.origin));
            self.fog = (self.radiance - before).extend(far.unwrap_or_default());
        }
        if let Some((mut fork, light)) = chosen {
            fork.throughput *= all / light;
            if self.depth == 0 {
                self.fork = Some(Box::new(fork));
            } else {
                let chance = all / (all + (self.throughput * keep).element_sum());
                if random.next() < chance {
                    fork.throughput /= chance;
                    self.enter(fork);
                    return None;
                }
                self.throughput /= 1. - chance;
            }
        }
        self.throughput *= keep;
        Some(keep)
    }

    /// Go on from a place in the fog.
    fn enter(&mut self, fork: Fork) {
        self.origin = fork.origin;
        self.dir = fork.dir;
        self.throughput = fork.throughput;
        self.reflection_pdf = fork.density;
        self.sharp = false;
        if self.depth == 0
            && let Some(rec) = &mut self.recording
        {
            rec.first_in_fog();
        }
        self.depth += 1;
        self.scatterings += 1;
    }

    /// Follow the light that was scattered towards the eye, once the other has ended.
    pub(super) fn resume(&mut self) -> bool {
        let Some(fork) = self.fork.take() else {
            return false;
        };
        (self.depth, self.scatterings) = (0, 0);
        self.glass = bsdf::Glass::default();
        self.entry = None;
        self.resumed = Some(self.radiance);
        self.enter(*fork);
        true
    }

    fn scattered(&mut self, source: usize, value: Vec3) {
        self.radiance += value;
        if let Some(rec) = &mut self.recording {
            rec.volume(source, self.depth, value);
        }
    }

    /// Light one place of a segment, and turn there.
    fn scatter(
        &mut self,
        studio: &Studio,
        settings: &RenderSettings,
        spans: &[Span],
        own: usize,
        random: &mut Random,
    ) -> Option<Fork> {
        let (span, volumes) = (spans[own], &studio.volumes);
        let picks = [random.next(), random.next()];
        let (amount, weight) = span.sample(self.throughput, picks)?;
        let t = volumes.0[span.body].place(self.origin, self.dir, span, amount);
        let weight = weight * volumes.others(spans, own, self.origin, self.dir, t);
        let point = (self.origin.as_dvec3() + self.dir.as_dvec3() * t).as_vec3();
        let scatter = self.throughput * weight;
        let g = span.medium.anisotropy;
        for lamp in 0..studio.lights.light_count() {
            let Some(light) = studio.lights.sample(lamp, point, random.pair()) else {
                continue;
            };
            let pass = if light.shadows {
                studio.transmission(point, light.direction, light.distance, self.moment)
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
        if settings.bounces > 0 {
            // The path finds the same light on its way, and both share it.
            if let Some((to, light)) = studio.sky_sample(point, self.moment, random) {
                let other = phase(self.dir.dot(to), g);
                let share = other * emitter::mis(light.w, other) / light.w;
                self.scattered(0, scatter * light.truncate() * share);
            }
            if let Some((to, light)) =
                studio.emitter_sample(point, self.moment, random, |_| Some(0.))
            {
                let other = phase(self.dir.dot(to), g);
                let share = other * emitter::mis(light.w, other) / light.w;
                self.scattered(1, scatter * light.truncate() * share);
            }
            return Some(Fork {
                origin: point,
                dir,
                throughput: scatter,
                density: phase(self.dir.dot(dir), g),
            });
        }
        let hit = studio.visible(point, dir, self.moment, random);
        let distance = hit
            .as_ref()
            .map_or(f32::INFINITY, |h| h.position.distance(point));
        let (pass, emission) = studio.unscattered_volume(point, dir, distance, random);
        self.scattered(1, scatter * emission);
        match hit {
            Some(source) => self.scattered(1, scatter * pass * source.emission),
            None => self.scattered(0, scatter * pass * studio.sky(dir, false, random.pair())),
        }
        None
    }
}

impl Span {
    /// How much lies before the place, and what the light there counts. Nothing if no light
    /// that is left can be scattered.
    ///
    /// Each color chooses by its own law, as often as its light is scattered here. The sum
    /// of the colors is then the same wherever the place is, so that no path grows however
    /// often it turns. Exponentials are taken relative to the color that gets farthest.
    fn sample(self, left: Vec3, [pick, u]: [f32; 2]) -> Option<(f64, Vec3)> {
        let sigma = self.extinction();
        let scatter = self.medium.scattering.as_dvec3();
        let light = left.as_dvec3() * scatter;
        let mut mass = glam::DVec3::ZERO;
        let (mut rate, mut all) = (f64::INFINITY, 0.);
        for c in 0..3 {
            if light[c] > 0. {
                mass[c] = -(-sigma[c] * self.length).exp_m1();
                rate = rate.min(sigma[c]);
                all += light[c] * mass[c] / sigma[c];
            }
        }
        if all <= 0. {
            return None;
        }
        let (mut color, mut before) = (0, f64::from(pick) * all);
        for c in (0..3).filter(|&c| light[c] > 0.) {
            color = c;
            before -= light[c] * mass[c] / sigma[c];
            if before < 0. {
                break;
            }
        }
        let t = -(-mass[color] * f64::from(u)).ln_1p() / sigma[color];
        let t = t.min(self.length);
        let residual = (sigma - glam::DVec3::splat(rate)).max(glam::DVec3::ZERO);
        let keep = (-t * residual).exp();
        Some((t, (scatter * keep * all / light.dot(keep)).as_vec3()))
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
