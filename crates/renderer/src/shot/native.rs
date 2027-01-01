//! Native jobs reuse the prepared acceleration structures across frames.
mod denoise;
#[cfg(feature = "gpu")]
mod gpu_progressive;
pub(crate) mod lightmap;
mod passes;
mod progressive;
use super::*;
use glam::Mat3;
#[cfg(feature = "gpu")]
pub use gpu_progressive::GpuProgressive;
pub use passes::Pass;
pub(crate) use progressive::Paused;
pub use progressive::{Progress, Progressive};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RenderDevice {
    #[default]
    Cpu,
    /// Hardware intersections with host shading. Never selects a software adapter.
    Gpu,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Job {
    /// A saved camera can request the same incremental filter as the editor.
    /// Standalone jobs preserve their original unfiltered default.
    #[serde(deserialize_with = "job_settings")]
    pub settings: RenderSettings,
    pub view: View,
    pub device: RenderDevice,
    /// Relative standard error target. None selects fixed sampling.
    pub noise_threshold: Option<f32>,
    pub passes: bool,
    /// Use the native variance-guided beauty filter. This takes precedence
    /// over settings.denoise so the two filters never run on top of each other.
    pub denoise: bool,
    /// Gamut of scene-linear film values. PNG requires Rec709.
    pub output_space: ColorSpace,
}

impl Job {
    fn validate_sampling(&self) -> Result<(), String> {
        if self.noise_threshold.is_some_and(|t| !(t > 0. && t <= 1.)) {
            return Err("Noise threshold must be greater than zero and at most one".into());
        }
        if self.noise_threshold.is_some() && self.view.sampler != Sampler::Independent {
            return Err("Adaptive sampling requires independent samples".into());
        }
        Ok(())
    }
}

impl Default for Job {
    fn default() -> Self {
        Self {
            settings: RenderSettings {
                denoise: false,
                ..Default::default()
            },
            view: View::default(),
            device: RenderDevice::Cpu,
            noise_threshold: None,
            passes: false,
            denoise: false,
            output_space: ColorSpace::Rec709,
        }
    }
}

// Decode the original JSON directly into RenderSettings so unknown or
// duplicate keys are rejected before applying the standalone default.
fn job_settings<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<RenderSettings, D::Error> {
    use serde::de::Error;
    #[derive(Deserialize)]
    struct Requested {
        #[serde(default)]
        denoise: bool,
    }
    let raw = Box::<serde_json::value::RawValue>::deserialize(deserializer)?;
    let mut settings: RenderSettings = serde_json::from_str(raw.get()).map_err(D::Error::custom)?;
    let requested: Requested = serde_json::from_str(raw.get()).map_err(D::Error::custom)?;
    settings.denoise = requested.denoise;
    Ok(settings)
}

#[derive(Debug, Serialize)]
pub struct RenderReport {
    pub device: String,
    pub size: [u32; 2],
    pub paths: u64,
    pub working_space: ColorSpace,
    pub output_space: ColorSpace,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutputFormat {
    Png,
    Exr,
}

/// An owned frame. Keeping the pixels alive does not retain the scene or device.
pub struct Frame {
    pub report: RenderReport,
    film: Film,
    passes: Option<Vec<Passes>>,
}

impl Frame {
    /// Top-to-bottom, row-major, scene-linear, premultiplied RGBA.
    pub fn pixels(&self) -> impl ExactSizeIterator<Item = [f32; 4]> + '_ {
        let n = self.film.settings.samples as f32;
        self.film.pixels.iter().map(move |p| (*p / n).to_array())
    }

    /// Straight-alpha sRGB bytes for the screen, after exposure and tone curve.
    pub fn rgba8(&self) -> Result<Vec<u8>, String> {
        if self.film.space != ColorSpace::Rec709 {
            return Err("The screen requires Rec.709 output".into());
        }
        self.film.rgba()
    }

    /// One pass as a picture for the screen, if the job asked for passes.
    pub fn pass_rgba8(&self, pass: Pass) -> Result<Vec<u8>, String> {
        if self.film.space != ColorSpace::Rec709 {
            return Err("The screen requires Rec.709 output".into());
        }
        let passes = self.passes.as_ref().ok_or("The job has no passes")?;
        let passes = passes.par_iter().map(|p| Some(*p));
        Ok(passes::rgba8(&self.film, passes, None, pass))
    }

    pub fn encode(&self, format: OutputFormat) -> Result<Vec<u8>, String> {
        match format {
            OutputFormat::Png if self.passes.is_some() || self.film.space != ColorSpace::Rec709 => {
                Err("PNG requires Rec.709 output and no extra passes".into())
            }
            OutputFormat::Png => self.film.png(),
            OutputFormat::Exr => match &self.passes {
                Some(passes) => self.film.multichannel(passes),
                None => self.film.exr(),
            },
        }
    }
}

/// A reusable prepared scene. Changing camera, sample count, device, or
/// output color does not rebuild meshes, spatial indices or material graphs.
pub struct Renderer {
    pub(crate) studio: Studio,
    originals: materialx::Originals,
    #[cfg(feature = "gpu")]
    device: Option<gpu::Intersector>,
    #[cfg(feature = "gpu")]
    diffuse_lights: Result<Lights, &'static str>,
    #[cfg(feature = "gpu")]
    tracer: Option<gpu::path::Tracer>,
}

impl Renderer {
    pub fn new(scene: Scene, lights: impl Lighting + 'static) -> Result<Self, String> {
        Self::with_space(scene, lights, ColorSpace::Rec709)
    }

    pub fn with_space(
        scene: Scene,
        lights: impl Lighting + 'static,
        working_space: ColorSpace,
    ) -> Result<Self, String> {
        #[cfg(feature = "gpu")]
        let diffuse_lights = gpu::resident::lights(&lights);
        let mut studio = Studio::prepare(scene, lights, working_space)?;
        studio.prepare_lights()?;
        Ok(Self {
            studio,
            originals: Default::default(),
            #[cfg(feature = "gpu")]
            device: None,
            #[cfg(feature = "gpu")]
            diffuse_lights,
            #[cfg(feature = "gpu")]
            tracer: None,
        })
    }

    /// The same scene for a single picture that is traced step by step on the CPU.
    pub fn offline(
        self,
        settings: RenderSettings,
        view: View,
    ) -> Result<super::OfflineRender, String> {
        super::OfflineRender::of(self.studio, settings, view)
    }

    /// Trace opaque Lambertian materials entirely on the selected hardware
    /// GPU. This explicit integrator uses base color as diffuse reflectance
    /// without the hybrid renderer's grazing dielectric reflection.
    ///
    /// Requires built-in [Lights], [RenderDevice::Gpu], zero dielectric F0,
    /// fixed sampling, at most 32 analytic lights and 16 bounces. Opaque UV0
    /// base textures are supported. Other maps,
    /// MaterialX, vertex colors, non-diffuse lobes, emission, extra passes
    /// and saved settings.denoise are unsupported. Job.denoise runs on the
    /// same device. No other integrator is selected on error.
    /// Returning false from progress discards the unfinished frame.
    pub fn render_diffuse_gpu(
        &mut self,
        options: &Job,
        progress: impl FnMut(usize, usize) -> bool,
    ) -> Result<Option<Frame>, String> {
        self.render_resident(options, progress, false)
    }

    /// Trace diffuse, isotropic GGX and smooth or rough transmissive dielectric
    /// surfaces on the GPU. Unsupported material features and lighting are
    /// rejected before dispatch.
    pub fn render_ggx_gpu(
        &mut self,
        options: &Job,
        progress: impl FnMut(usize, usize) -> bool,
    ) -> Result<Option<Frame>, String> {
        self.render_resident(options, progress, true)
    }

    fn render_resident(
        &mut self,
        options: &Job,
        progress: impl FnMut(usize, usize) -> bool,
        ggx: bool,
    ) -> Result<Option<Frame>, String> {
        if options.device != RenderDevice::Gpu {
            return Err("Resident tracing requires device gpu".into());
        }
        #[cfg(not(feature = "gpu"))]
        {
            let _ = (progress, ggx);
            Err("GPU support is disabled in this build".into())
        }
        #[cfg(feature = "gpu")]
        {
            let mut progress = progress;
            let lights = self.diffuse_lights.as_ref().map_err(|e| e.to_string())?;
            let model = if ggx {
                gpu::resident::Model::Ggx
            } else {
                gpu::resident::Model::Lambertian
            };
            gpu::resident::validate(&self.studio, options, model)?;
            let mut film = Film::new(options.settings.clone(), options.view, options.output_space)?;
            if !progress(0, film.height()) {
                return Ok(None);
            }
            if self.device.is_none() {
                self.device = Some(gpu::Intersector::new(&self.studio)?);
            }
            let device = self.device.as_mut().ok_or("GPU initialization failed")?;
            let lens = &film.lens;
            let camera = gpu::resident::Camera {
                model,
                eye: lens.eye,
                forward: lens.forward,
                right: lens.right,
                up: lens.up,
                scale: lens.scale,
                aperture: lens.aperture,
                focus: lens.focus,
                corner: Vec2::from(lens.crop.at.map(|v| v as f32))
                    - 0.5 * Vec2::from(lens.crop.frame.map(|v| v as f32)),
            };
            let size = [film.settings.width, film.settings.height];
            let report = RenderReport {
                device: format!("GPU (resident {}) {}", model.label(), device.name()),
                working_space: self.studio.working_space,
                output_space: options.output_space,
                size,
                paths: film.pixels.len() as u64 * u64::from(film.settings.samples),
            };
            match device.resident_frame(
                &self.studio,
                lights,
                options,
                camera,
                &mut film.pixels,
                &mut progress,
            ) {
                Ok(false) => return Ok(None),
                Err(error) => {
                    self.device = None;
                    return Err(error);
                }
                Ok(true) => {}
            }
            film.first = film.pixels.len();
            Ok(Some(Frame {
                report,
                film,
                passes: None,
            }))
        }
    }

    /// Light the same objects differently. Meshes, materials and their spatial
    /// index stay as they are.
    pub fn set_lights(&mut self, lights: impl Lighting + 'static) -> Result<(), String> {
        lights.validate()?;
        #[cfg(feature = "gpu")]
        let diffuse_lights = gpu::resident::lights(&lights);
        self.studio.environment = environment::EnvironmentSampler::new(&lights);
        self.studio.lights = Box::new(lights);
        if self.studio.volumes.active() {
            // Their own light has its unit.
            self.studio.volumes = volume::Volumes::new(&self.studio)?;
        }
        #[cfg(feature = "gpu")]
        {
            self.diffuse_lights = diffuse_lights;
            if let Some(tracer) = &mut self.tracer {
                tracer.forget_lights();
            }
        }
        Ok(())
    }

    /// The color space used for light transport in the prepared scene.
    pub fn working_space(&self) -> ColorSpace {
        self.studio.working_space
    }

    pub(crate) fn has_displacement(&self) -> bool {
        self.originals.active()
    }

    /// Replace all overrides as one operation. A failure keeps the previous set.
    /// Static displacement runs on the original triangle corners at bind time.
    /// Supply a sufficiently tessellated mesh and regenerate atlas layouts
    /// after displacement changes to preserve the requested texel density.
    pub fn set_materials(&mut self, mut materials: BTreeMap<u64, MaterialX>) -> Result<(), String> {
        let mut next = Vec::with_capacity(self.studio.objects.len());
        for object in &self.studio.objects {
            let graph = materials.remove(&object.id);
            if graph.as_ref().is_some_and(MaterialX::requires_uv)
                && object.surface.face_uvs(0).is_none()
            {
                return Err(format!("MaterialX needs UVs on object {}", object.id));
            }
            next.push(graph);
        }
        if let Some(id) = materials.keys().next() {
            return Err(format!("No visible renderable object with project ID {id}"));
        }
        #[cfg(feature = "gpu")]
        {
            self.tracer = None;
        }
        if self.originals.bind(&mut self.studio, next)? {
            // Re-upload the new hierarchy lazily on the next GPU job.
            #[cfg(feature = "gpu")]
            {
                self.device = None;
            }
        }
        Ok(())
    }

    /// Return false from progress to cancel between waves. No files are opened.
    pub fn render(
        &mut self,
        options: &Job,
        progress: impl FnMut(usize, usize) -> bool,
    ) -> Result<Option<Frame>, String> {
        self.render_recorded(options, progress, None)
    }

    fn render_recorded(
        &mut self,
        options: &Job,
        mut progress: impl FnMut(usize, usize) -> bool,
        mut capture: Option<&mut lightmap::Capture>,
    ) -> Result<Option<Frame>, String> {
        options.validate_sampling()?;
        let mut settings = options.settings.clone();
        settings.denoise &= !options.denoise;
        let mut job = Film::new(settings, options.view, options.output_space)?;
        let total = job.height();
        if !progress(0, total) {
            return Ok(None);
        }
        let device_name = match options.device {
            RenderDevice::Cpu => "CPU".to_owned(),
            #[cfg(feature = "gpu")]
            RenderDevice::Gpu => {
                if self.device.is_none() {
                    self.device = Some(gpu::Intersector::new(&self.studio)?);
                }
                let gpu = self.device.as_ref().ok_or("GPU initialization failed")?;
                if options.denoise {
                    gpu.check_denoise([job.settings.width, job.settings.height])?;
                }
                format!("GPU (hybrid) {}", gpu.name())
            }
            #[cfg(not(feature = "gpu"))]
            RenderDevice::Gpu => return Err("GPU support is disabled in this build".into()),
        };
        for obj in &mut self.studio.objects {
            obj.seconds = job.settings.seconds;
        }
        let mut report = RenderReport {
            device: device_name,
            working_space: self.studio.working_space,
            output_space: options.output_space,
            size: [job.settings.width, job.settings.height],
            paths: 0,
        };
        let output = (self.working_space() != options.output_space)
            .then(|| self.working_space().transform_to(options.output_space));
        let variance_transform = output.filter(|_| options.passes);
        let mut passes = job.allocate_passes(options)?;
        while job.first < job.pixels.len() {
            let count = MAX_RAYS.min(job.pixels.len() - job.first);
            let mut tile = vec![Pixel::default(); count];
            for sample in 0..job.settings.samples {
                let mut rays: Vec<_> = tile
                    .iter()
                    .enumerate()
                    .filter(|(_, p)| !p.converged(options.noise_threshold))
                    .map(|(index, _)| Work {
                        index,
                        path: {
                            let mut path = job.lens.path(&job.settings, job.first + index, sample);
                            path.recording = capture.as_ref().map(|c| c.start());
                            path
                        },
                        primary: Primary::default(),
                        surface: None,
                        finished: false,
                    })
                    .collect();
                if rays.is_empty() {
                    break;
                }
                report.paths += rays.len() as u64;
                // A small picture is a single tile, so its samples count, too.
                let part = count as u64 * u64::from(sample) / u64::from(job.settings.samples);
                let rows = (job.first + part as usize) / job.settings.width as usize;
                while !rays.is_empty() {
                    if !progress(rows, total) {
                        return Ok(None);
                    }
                    let step = job.step(
                        &self.studio,
                        &mut rays,
                        #[cfg(feature = "gpu")]
                        if options.device == RenderDevice::Gpu {
                            self.device.as_mut()
                        } else {
                            None
                        },
                    );
                    #[cfg(feature = "gpu")]
                    if step.is_err() {
                        self.device = None;
                    }
                    step?;
                    for ray in rays.iter().filter(|r| r.finished) {
                        tile[ray.index].add(ray, variance_transform)?;
                        if let (Some(frame), Some(rec)) = (&mut capture, &ray.path.recording) {
                            frame.add(job.first + ray.index, rec)?;
                        }
                        if let Some(cleaner) = &mut job.cleaner {
                            cleaner.guides()[job.first + ray.index].path(ray.surface, &ray.path);
                        }
                    }
                    rays.retain(|r| !r.finished);
                }
            }
            for pixel in tile {
                job.store(pixel, passes.as_mut(), variance_transform.is_some());
            }
        }
        let result = finish_frame(
            options,
            job,
            passes,
            report,
            progress,
            #[cfg(feature = "gpu")]
            match options.device {
                RenderDevice::Gpu => self.device.as_mut(),
                RenderDevice::Cpu => None,
            },
        );
        #[cfg(feature = "gpu")]
        if options.device == RenderDevice::Gpu && result.is_err() {
            self.device = None;
        }
        result
    }
}

/// Filter and convert a completed film. The graphics card filters only if there is one.
fn finish_frame(
    options: &Job,
    mut job: Film,
    passes: Option<Vec<Passes>>,
    report: RenderReport,
    mut progress: impl FnMut(usize, usize) -> bool,
    #[cfg(feature = "gpu")] device: Option<&mut gpu::Intersector>,
) -> Result<Option<Frame>, String> {
    let total = job.height();
    let mut passes = passes.unwrap_or_default();
    let output = (report.working_space != options.output_space)
        .then(|| report.working_space.transform_to(options.output_space));
    while job.cleaner.is_some() {
        if !progress(job.rows(), total) {
            return Ok(None);
        }
        job.clean(MAX_RAYS);
    }
    if job.settings.denoise && job.pixels.iter().any(|p| !p.is_finite()) {
        return Err("Denoising produced non-finite radiance".into());
    }
    if !progress(total, total) {
        return Ok(None);
    }

    if options.denoise {
        #[cfg(feature = "gpu")]
        let result = match device {
            Some(device) => denoise::filter_gpu(&mut job, &passes, &mut progress, device),
            None => denoise::filter(&mut job, &passes, &mut progress),
        };
        #[cfg(not(feature = "gpu"))]
        let result = denoise::filter(&mut job, &passes, &mut progress);
        if !result? {
            return Ok(None);
        }
    }

    // Only transform the completed film. Stopping and denoising always
    // see the same working-space values, regardless of output primaries.
    if let Some(matrix) = output {
        for pixel in &mut job.pixels {
            *pixel = (matrix * pixel.truncate()).extend(pixel.w);
            if !pixel.is_finite() {
                return Err("Color conversion overflowed the film".into());
            }
        }
        if options.passes {
            for pass in &mut passes {
                pass.albedo = matrix * pass.albedo;
                pass.first = matrix * pass.first;
                pass.indirect = matrix * pass.indirect;
            }
        }
    }
    Ok(Some(Frame {
        report,
        film: job,
        passes: options.passes.then_some(passes),
    }))
}

struct Work {
    index: usize,
    path: LightPath,
    primary: Primary,
    surface: Option<grain::Surface>,
    finished: bool,
}

impl Film {
    fn allocate_passes(&self, options: &Job) -> Result<Option<Vec<Passes>>, String> {
        if !options.passes && !options.denoise {
            return Ok(None);
        }
        let count = self.pixels.len();
        // Multichannel output needs room for all encoded channels.
        // The filter checks its own scratch buffers when it runs.
        let encoding = if options.passes { 128 } else { 0 };
        let bytes = count
            .checked_mul(size_of::<Passes>() + encoding)
            .ok_or("Render workspace overflow")?;
        painting::memory::room_for(bytes as u64).map_err(|e| e.to_string())?;
        let mut passes = Vec::new();
        passes
            .try_reserve_exact(count)
            .map_err(|e| format!("Cannot allocate render passes: {e}"))?;
        Ok(Some(passes))
    }

    /// Scale adaptive pixel sums for the fixed sample count used by film
    /// encoders. Keep the actual sample count and variance in the passes.
    fn store(&mut self, pixel: Pixel, passes: Option<&mut Vec<Passes>>, separate_variance: bool) {
        let scale = self.settings.samples as f32 / pixel.samples as f32;
        self.pixels[self.first] = pixel.scaled_sum(self.settings.samples as f32);
        if scale != 1.
            && let Some(cleaner) = &mut self.cleaner
        {
            cleaner.guides()[self.first].scale(scale);
        }
        if let Some(passes) = passes {
            passes.push(pixel.passes(separate_variance));
        }
        self.first += 1;
    }

    fn step(
        &self,
        studio: &Studio,
        rays: &mut [Work],
        #[cfg(feature = "gpu")] gpu: Option<&mut gpu::Intersector>,
    ) -> Result<(), String> {
        let finish = |ray: &mut Work, hit: Option<Hit>, direct: Option<Vec3>| {
            let path = &mut ray.path;
            path.glass.check(hit.as_ref())?;
            let primary = path.depth == 0;
            if primary && let Some(hit) = &hit {
                if self.settings.denoise {
                    ray.surface = grain::Surface::of(hit, -path.dir);
                }
                ray.primary.albedo = hit.color;
                ray.primary.normal = hit.normal;
                ray.primary.distance = hit.position.distance(path.origin);
                ray.primary.coverage = 1.;
            }
            ray.finished = !path.bounce(studio, &self.settings, hit.as_ref(), direct);
            if primary {
                ray.primary.first = path.radiance;
            }
            Ok(())
        };
        #[cfg(feature = "gpu")]
        if let Some(device) = gpu {
            let mut paths: Vec<_> = rays.iter_mut().map(|r| &mut r.path).collect();
            let hits = device.wave(studio, &mut paths)?;
            return rays
                .par_iter_mut()
                .zip(hits)
                .try_for_each(|(ray, (hit, direct))| finish(ray, hit, Some(direct)));
        }
        rays.par_iter_mut().try_for_each(|ray| {
            let path = &mut ray.path;
            let hit = studio.visible(path.origin, path.dir, &mut path.random);
            finish(ray, hit, None)
        })
    }
}

#[derive(Clone, Copy, Default)]
struct Primary {
    albedo: Vec3,
    normal: Vec3,
    first: Vec3,
    distance: f32,
    coverage: f32,
}

#[derive(Clone, Default)]
struct Pixel {
    sum: Vec4,
    m2: Vec4,
    output_m2: Vec3,
    primary: Primary,
    samples: u32,
}

/// How many samples a pixel has whenever its error is looked at: 16, 24, 32, 48, 64 and so on.
/// Looking after each sample ends most pixels at a moment that happens to seem calm, which is
/// before they meet their rare bright paths, and darkens the picture. The smaller the error
/// may be, the later is the first look, as in Cycles.
fn is_judged(samples: u32, threshold: f32) -> bool {
    let odd = samples >> samples.trailing_zeros().min(31);
    samples >= least_samples(threshold) && (odd == 1 || odd == 3)
}

pub(crate) fn least_samples(threshold: f32) -> u32 {
    (16. / threshold.powf(0.3)).ceil() as u32
}

impl Pixel {
    fn scaled_sum(&self, target: f32) -> Vec4 {
        // Scaling an opaque sum by 48/21 and dividing by 48 can exceed
        // one in f32. Normalize coverage before multiplying by the target.
        let actual = self.samples.max(1) as f32;
        let rgb = self.sum.truncate() * (target / actual);
        rgb.extend((self.sum.w / actual).clamp(0., 1.) * target)
    }

    fn add(&mut self, ray: &Work, output: Option<Mat3>) -> Result<(), String> {
        let value = ray.path.result();
        let old_mean = self.sum / self.samples.max(1) as f32;
        self.samples += 1;
        self.sum += value;
        let before = value - old_mean;
        let after = value - self.sum / self.samples as f32;
        self.m2 += before * after;
        // Variance is not an RGB color. Transform each deviation before
        // multiplying so correlated channels contribute the cross terms.
        if let Some(matrix) = output {
            self.output_m2 += (matrix * before.truncate()) * (matrix * after.truncate());
        }
        self.primary.albedo += ray.primary.albedo;
        self.primary.normal += ray.primary.normal;
        self.primary.first += ray.primary.first;
        self.primary.distance += ray.primary.distance;
        self.primary.coverage += ray.primary.coverage;
        if !self.sum.is_finite()
            || !self.m2.is_finite()
            || !self.output_m2.is_finite()
            || !self.primary.distance.is_finite()
        {
            return Err("Non-finite path sample. Check material and lighting ranges.".into());
        }
        Ok(())
    }

    /// Whether the error is a small enough part of the light.
    fn converged(&self, threshold: Option<f32>) -> bool {
        let Some(t) = threshold else { return false };
        if !is_judged(self.samples, t) {
            return false;
        }
        let n = self.samples as f32;
        let tolerance = (self.sum / n).abs().max(Vec4::splat(0.01)) * t;
        self.m2.cmple(tolerance * tolerance * (n * (n - 1.))).all()
    }

    fn passes(&self, separate_variance: bool) -> Passes {
        let n = self.samples as f32;
        let hits = self.primary.coverage.max(1.);
        let m2 = if separate_variance {
            self.output_m2
        } else {
            self.m2.truncate()
        };
        let divisor = (n - 1.).max(1.);
        Passes {
            albedo: self.primary.albedo / hits,
            normal: self.primary.normal.normalize_or_zero(),
            first: self.primary.first / n,
            indirect: (self.sum.truncate() - self.primary.first) / n,
            distance: self.primary.distance / hits,
            variance: m2.max(Vec3::ZERO) / divisor,
            guide_variance: self.m2.truncate().max_element().max(0.) / divisor,
            samples: self.samples,
            coverage: self.primary.coverage / n,
        }
    }
}

#[derive(Clone, Copy, Default)]
#[cfg_attr(test, derive(Debug, PartialEq))]
struct Passes {
    indirect: Vec3,
    albedo: Vec3,
    normal: Vec3,
    first: Vec3,
    distance: f32,
    variance: Vec3,
    guide_variance: f32,
    samples: u32,
    coverage: f32,
}

impl Film {
    fn multichannel(&self, passes: &[Passes]) -> Result<Vec<u8>, String> {
        use exr::prelude::{Encoding, Image, SpecificChannels, Vec2 as Position, WritableImage};
        let size = (self.settings.width as usize, self.height());
        let channels = SpecificChannels::build()
            .with_channel("R")
            .with_channel("G")
            .with_channel("B")
            .with_channel("A")
            .with_channel("albedo.R")
            .with_channel("albedo.G")
            .with_channel("albedo.B")
            .with_channel("normal.X")
            .with_channel("normal.Y")
            .with_channel("normal.Z")
            .with_channel("Z")
            .with_channel("coverage")
            .with_channel("samples")
            .with_channel("first.R")
            .with_channel("first.G")
            .with_channel("first.B")
            .with_channel("indirect.R")
            .with_channel("indirect.G")
            .with_channel("indirect.B")
            .with_channel("variance.R")
            .with_channel("variance.G")
            .with_channel("variance.B")
            .with_pixel_fn(|pos: Position<usize>| {
                let i = pos.1 * size.0 + pos.0;
                let beauty = self.pixels[i] / self.settings.samples as f32;
                let p = &passes[i];
                let indirect = p.indirect;
                (
                    beauty.x,
                    beauty.y,
                    beauty.z,
                    beauty.w,
                    p.albedo.x,
                    p.albedo.y,
                    p.albedo.z,
                    p.normal.x,
                    p.normal.y,
                    p.normal.z,
                    p.distance,
                    p.coverage,
                    p.samples,
                    p.first.x,
                    p.first.y,
                    p.first.z,
                    indirect.x,
                    indirect.y,
                    indirect.z,
                    p.variance.x,
                    p.variance.y,
                    p.variance.z,
                )
            });
        let mut light = Image::from_encoded_channels(size, Encoding::SMALL_LOSSLESS, channels);
        light.attributes.chromaticities = Some(self.space.chromaticities());
        let mut bytes = std::io::Cursor::new(Vec::new());
        light
            .write()
            .to_buffered(&mut bytes)
            .map_err(|e| format!("Cannot write EXR passes: {e}"))?;
        Ok(bytes.into_inner())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn standalone_settings_are_strict_and_keep_the_original_unfiltered_default() {
        assert!(
            serde_json::from_str::<RenderSettings>("{}")
                .unwrap()
                .denoise
        );
        assert!(!Job::default().settings.denoise);
        let parse = serde_json::from_str::<Job>;
        assert!(!parse("{}").unwrap().settings.denoise);
        assert!(
            !parse(r#"{"settings":{"samples":3}}"#)
                .unwrap()
                .settings
                .denoise
        );
        assert!(
            parse(r#"{"settings":{"denoise":true}}"#)
                .unwrap()
                .settings
                .denoise
        );
        assert!(parse(r#"{"settings":{"denoise":false,"denoise":true}}"#).is_err());
        assert!(parse(r#"{"settings":{"unknown":false}}"#).is_err());
    }

    #[test]
    fn saved_filter_matches_incremental_rendering_and_preserves_raw_passes() {
        let scene = Scene {
            meshes: vec![Mesh {
                id: 1,
                positions: vec![[-1., -1., 0.], [1., -1., 0.], [0., 1., 0.]],
                indices: vec![0, 1, 2],
                ..Mesh::default()
            }],
            materials: vec![Material::default()],
            ..Scene::default()
        };
        let settings = RenderSettings {
            width: 9,
            height: 8,
            samples: 4,
            eye: [0., 0., 2.],
            transparent: true,
            ..RenderSettings::default()
        };
        for space in [ColorSpace::Rec709, ColorSpace::AcesCg] {
            let mut incremental = OfflineRender::with_space(
                scene.clone(),
                Lights::default(),
                settings.clone(),
                View::default(),
                space,
            )
            .unwrap();
            assert!(!incremental.advance(17));
            assert!(!incremental.advance(9 * 8 * 4 - 17));
            assert_eq!(incremental.rows(), 7);
            assert!(incremental.png().is_err());
            while !incremental.advance(53) {}
            assert_eq!(incremental.rows(), 8);
            let mut renderer =
                Renderer::with_space(scene.clone(), Lights::default(), space).unwrap();
            let mut render = |denoise, saved| {
                let job = Job {
                    settings: RenderSettings {
                        denoise: saved,
                        ..settings.clone()
                    },
                    passes: true,
                    denoise,
                    ..Job::default()
                };
                renderer.render(&job, |_, _| true).unwrap().unwrap()
            };
            let filtered = render(false, true);
            let raw = render(false, false);
            assert_eq!(filtered.film.pixels, incremental.sums());
            assert_ne!(filtered.film.pixels, raw.film.pixels);
            assert_eq!(filtered.passes, raw.passes);
            assert!(
                filtered
                    .pixels()
                    .zip(raw.pixels())
                    .all(|(a, b)| a[3] == b[3])
            );
            assert_eq!(
                render(true, true).film.pixels,
                render(true, false).film.pixels
            );
        }
    }
    #[test]
    fn adaptive_alpha_is_bounded_when_rescaling_an_opaque_pixel() {
        let pixel = Pixel {
            samples: 21,
            sum: Vec4::new(-42., 63., 21., 21.),
            ..Pixel::default()
        };
        let value = pixel.scaled_sum(48.) / 48.;
        assert_eq!(value.w, 1.);
        assert!(value.truncate().abs_diff_eq(Vec3::new(-2., 3., 1.), 1e-6));
    }
}
