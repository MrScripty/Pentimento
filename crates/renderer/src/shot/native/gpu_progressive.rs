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
    /// Start sampling on the GPU, which traces and shades whole paths. The scene is copied
    /// to it the first time. A scene that it cannot trace yet is refused with the reason.
    pub fn gpu_progressive(&mut self, job: &Job) -> Result<GpuProgressive, String> {
        if job.device != RenderDevice::Gpu {
            return Err("Choose the GPU for this job".into());
        }
        job.validate_sampling()?;
        let (_, lens) = job.settings.film_spec(&job.view)?;
        if self.tracer.is_none() {
            // Two copies of a large scene may not fit.
            self.device = None;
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
            frame: lens.crop.frame,
            at: lens.crop.at,
        };
        match tracer.start(&self.studio, job, camera) {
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
        let s = &self.job.settings;
        let count = u64::from(s.width) * u64::from(s.height);
        Progress {
            samples,
            next_pixel,
            target: s.samples,
            paths: count * u64::from(samples) + next_pixel as u64,
            complete: self.run.is_complete(),
        }
    }

    /// Trace for a small part of a second.
    pub fn step(&mut self) -> Result<Progress, String> {
        self.run.step()?;
        Ok(self.progress())
    }

    /// As [Progressive::cleaned_preview].
    pub fn cleaned_preview(&self) -> Result<Frame, String> {
        self.show(true)
    }

    /// As [Progressive::preview].
    pub fn preview(&self) -> Result<Frame, String> {
        self.show(false)
    }

    fn show(&self, clean: bool) -> Result<Frame, String> {
        let state = self.collect(clean, false)?;
        state.so_far(clean, state.report(self.device(), self.working))
    }

    /// As [Progressive::pass_rgba8].
    pub fn pass_rgba8(&self, pass: Pass) -> Result<Vec<u8>, String> {
        self.collect(false, true)?.pass_rgba8(pass, self.working)
    }

    /// As [Progressive::finish].
    pub fn finish(
        self,
        progress: impl FnMut(usize, usize) -> bool,
    ) -> Result<Option<Frame>, String> {
        let state = self.collect(true, true)?;
        let report = state.report(self.device(), self.working);
        state.finish(report, progress)
    }

    fn collect(&self, guides: bool, passes: bool) -> Result<Paused, String> {
        let mut state = Paused::new(&self.job, Vec::new())?;
        state.progress = self.progress();
        let collected = self.run.read(guides, passes)?;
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
    let [plain, color, normal, place] = from.guide;
    grain::Guide {
        plain: plain.truncate(),
        sum: plain.w,
        color: color.truncate(),
        squares: color.w,
        normal: normal.truncate(),
        hits: normal.w,
        place: place.truncate(),
    }
}
