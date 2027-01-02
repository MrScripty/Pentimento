//! Pictures that the GPU traces as a whole. The samples stay on the device and are read back
//! when a picture is shown.
use super::*;
use crate::gpu::path::{Camera, Collected, Run, Tracer};
#[cfg(test)]
mod tests;

/// A picture that grows on the GPU. It keeps what it needs of the device, so the renderer
/// is free for other work.
///
/// Its samples differ from those of the CPU, so both agree within their noise only.
pub struct GpuProgressive {
    run: Run,
    job: Job,
    working: ColorSpace,
}

impl Renderer {
    /// Whether the scene is already on the GPU, so that pictures start at once.
    pub fn is_on_gpu(&self) -> bool {
        self.tracer.is_some()
    }

    /// Start sampling on the GPU, which traces and shades whole paths. The scene is copied
    /// to it the first time. A scene that it cannot trace yet is refused with the reason.
    pub fn gpu_progressive(&mut self, job: &Job) -> Result<GpuProgressive, String> {
        self.start_on_gpu(job, None, false)
    }

    /// The same for a picture whose light is kept apart in so many parts.
    pub(super) fn gpu_recorded(
        &mut self,
        job: &Job,
        parts: usize,
    ) -> Result<GpuProgressive, String> {
        self.start_on_gpu(job, Some(parts), false)
    }

    /// The same for a picture that gets a plan before it begins. See [Run::follow].
    pub(super) fn gpu_planned(&mut self, job: &Job) -> Result<GpuProgressive, String> {
        self.start_on_gpu(job, None, true)
    }

    fn start_on_gpu(
        &mut self,
        job: &Job,
        parts: Option<usize>,
        planned: bool,
    ) -> Result<GpuProgressive, String> {
        if job.device != RenderDevice::Gpu {
            return Err("Choose the GPU for this job".into());
        }
        job.validate_sampling()?;
        let (_, lens) = job.settings.film_spec(&job.view)?;
        if self.tracer.is_none() {
            self.tracer = Some(Tracer::new(&self.studio)?);
        }
        let tracer = self.tracer.as_mut().ok_or("The GPU has no scene")?;
        let camera = Camera {
            eye: lens.eye,
            forward: lens.forward,
            right: lens.right,
            up: lens.up,
            scale: lens.scale,
            aperture: lens.aperture,
            focus: lens.focus,
            target: lens.way.map_or(Vec3::ZERO, |[start, _]| start.target),
            end: lens.way.map(|[_, end]| end),
            frame: lens.crop.frame,
            at: lens.crop.at,
        };
        match tracer.start(&self.studio, job, camera, parts, planned) {
            Ok(run) => Ok(GpuProgressive {
                run,
                job: job.clone(),
                working: self.studio.working_space,
            }),
            Err(error) => {
                self.tracer = None;
                Err(error)
            }
        }
    }
}

impl GpuProgressive {
    pub fn device(&self) -> String {
        format!("GPU {}", self.run.name())
    }

    pub fn progress(&self) -> Progress {
        let (samples, next_pixel) = self.run.done();
        Progress {
            samples,
            next_pixel,
            target: self.job.settings.samples,
            paths: self.run.paths(),
            complete: self.run.is_complete(),
        }
    }

    /// Trace for a small part of a second.
    pub fn step(&mut self) -> Result<Progress, String> {
        self.run.step()?;
        Ok(self.progress())
    }

    /// Trace everything and hand over the light of each source.
    pub(super) fn record(
        mut self,
        take: impl FnMut(crate::gpu::path::Records) -> Result<(), String>,
        mut progress: impl FnMut(usize, usize) -> bool,
    ) -> Result<Option<Frame>, String> {
        let total = self.job.settings.height as usize;
        if !self.run.record(take, |rows| progress(rows, total))? {
            return Ok(None);
        }
        self.finish(progress)
    }

    /// Trace everything.
    pub(super) fn complete(
        mut self,
        mut progress: impl FnMut(usize, usize) -> bool,
    ) -> Result<Option<Frame>, String> {
        let total = self.job.settings.height as usize;
        let target = u64::from(self.job.settings.samples);
        while !self.run.is_complete() {
            let done = u64::from(self.run.done().0) * total as u64 / target.max(1);
            if !progress(done as usize, total) {
                return Ok(None);
            }
            self.run.step()?;
        }
        self.finish(progress)
    }

    /// As [Progressive::cleaned_preview].
    pub fn cleaned_preview(&self) -> Result<Frame, String> {
        match self.run.keeps_guides() {
            true if self.job.noise_threshold.is_none() => self.cleaned(),
            true => self.cleaned_by_host(),
            false => self.preview(),
        }
    }

    /// As [Progressive::preview].
    pub fn preview(&self) -> Result<Frame, String> {
        let state = self.collect(false, false)?;
        state.so_far(false, state.report(self.device(), self.working))
    }

    /// The filter of the host gives the same picture, but later.
    fn cleaned(&self) -> Result<Frame, String> {
        let job = &self.job;
        let mut settings = job.settings.clone();
        settings.denoise = false;
        settings.samples = self.progress().samples.max(1);
        let output =
            (self.working != job.output_space).then(|| self.working.transform_to(job.output_space));
        let light = self.run.clean(settings.samples)?;
        let mut film = Film::new(settings, job.view, job.output_space)?;
        film.pixels
            .par_iter_mut()
            .zip(&light)
            .for_each(|(pixel, from)| {
                let from = Vec4::from(*from);
                *pixel = output.map_or(from, |m| (m * from.truncate()).extend(from.w));
            });
        if film.pixels.par_iter().any(|p| !p.is_finite()) {
            return Err("Color conversion overflowed the picture".into());
        }
        film.first = film.pixels.len();
        let report = RenderReport {
            device: self.device(),
            size: [job.settings.width, job.settings.height],
            paths: self.run.paths(),
            working_space: self.working,
            output_space: job.output_space,
        };
        Ok(Frame {
            report,
            film,
            passes: None,
        })
    }

    /// The same with the filter of the host, which takes pixels with any number of samples.
    fn cleaned_by_host(&self) -> Result<Frame, String> {
        let state = self.collect(true, false)?;
        state.so_far(true, state.report(self.device(), self.working))
    }

    /// As [Progressive::pass_rgba8].
    pub fn pass_rgba8(&self, pass: Pass) -> Result<Vec<u8>, String> {
        self.collect(false, true)?.pass_rgba8(pass, self.working)
    }

    /// As [Progressive::finish].
    pub fn finish(
        self,
        mut progress: impl FnMut(usize, usize) -> bool,
    ) -> Result<Option<Frame>, String> {
        let even = self.job.noise_threshold.is_none();
        if self.run.keeps_guides() && !self.job.passes && even && self.run.is_complete() {
            let rows = self.job.settings.height as usize;
            return match progress(rows, rows) {
                true => self.cleaned().map(Some),
                false => Ok(None),
            };
        }
        let state = self.collect(true, true)?;
        let report = state.report(self.device(), self.working);
        state.finish(report, progress)
    }

    /// As [Progressive::taken].
    pub(super) fn taken(self) -> Result<(Paused, RenderReport), String> {
        let state = self.collect(true, false)?;
        let report = state.report(self.device(), self.working);
        Ok((state, report))
    }

    pub(super) fn follow(&mut self, plan: Vec<u32>) -> Result<(), String> {
        self.run.follow(plan)
    }

    fn collect(&self, guides: bool, passes: bool) -> Result<Paused, String> {
        let mut state = Paused::new(&self.job, Vec::new())?;
        state.progress = self.progress();
        let collected = self.run.read(guides, passes)?;
        if self.job.noise_threshold.is_some() {
            state.progress.paths = collected.iter().map(|p| u64::from(p.samples)).sum();
        }
        state
            .pixels
            .par_iter_mut()
            .zip(&collected)
            .for_each(|(pixel, from)| *pixel = own(from));
        if let Some(cleaner) = &mut state.film.cleaner {
            let guides = cleaner.guides().par_iter_mut();
            guides
                .zip(&collected)
                .for_each(|(guide, from)| *guide = guide_of(from));
        }
        Ok(state)
    }
}

fn own(from: &Collected) -> Pixel {
    let [albedo, first, normal, m2, output_m2] = from.passes;
    Pixel {
        sum: from.sum,
        m2,
        output_m2: output_m2.truncate(),
        primary: Primary {
            albedo: albedo.truncate(),
            coverage: albedo.w,
            first: first.truncate(),
            distance: first.w,
            normal: normal.truncate(),
        },
        samples: from.samples,
    }
}

fn guide_of(from: &Collected) -> grain::Guide {
    let [plain, color, normal, place, squares, fog] = from.guide;
    grain::Guide {
        plain: plain.truncate(),
        sum: plain.w,
        color: color.truncate(),
        squares: color.w,
        normal: normal.truncate(),
        hits: normal.w,
        place: place.truncate(),
        tint: squares.x,
        plains: squares.y,
        turns: squares.z,
        fog,
        fogs: squares.w,
        samples: from.samples as f32,
    }
}
