//! Full-image CPU sweeps. Each tile commits only after all its paths finish,
//! so a checkpoint never contains a partially evaluated path or random stream.
use super::*;

const TILE: usize = 8192;

/// Sampling progress before the final optional filtering stage.
#[derive(Debug, Copy, Clone, PartialEq, Eq, Serialize)]
pub struct Progress {
    /// Complete image sweeps. Adaptive sampling may stop before the target.
    pub samples: u32,
    pub target: u32,
    /// First unprocessed row-major pixel in the current sweep.
    pub next_pixel: usize,
    /// Actual completed camera paths, excluding skipped converged pixels.
    pub paths: u64,
    pub complete: bool,
}

/// A CPU accumulation bound to a prepared scene until dropped or finished.
/// Save checkpoints between calls to [Self::advance]. Previews do not
/// denoise or alter the accumulated statistics.
pub struct Progressive<'a> {
    renderer: &'a mut Renderer,
    state: Paused,
}

/// Worker-owned state. A session must invalidate this when replacing the
/// prepared scene, lighting, working space or material bindings.
pub(crate) struct Paused {
    pub(super) job: Job,
    pub(super) film: Film,
    pub(super) pixels: Vec<Pixel>,
    pub(super) progress: Progress,
    converged: usize,
    identity: Vec<u8>,
    /// How many samples each pixel gets, if they differ.
    plan: Option<Vec<u32>>,
}

impl Paused {
    pub(crate) fn progress(&self) -> Progress {
        self.progress
    }

    pub(crate) fn job(&self) -> &Job {
        &self.job
    }

    pub(crate) fn attach(self, renderer: &mut Renderer) -> Progressive<'_> {
        for object in &mut renderer.studio.objects {
            object.seconds = self.job().settings.seconds;
        }
        Progressive {
            renderer,
            state: self,
        }
    }
}

impl Renderer {
    /// Start CPU sampling. The caller must choose an immutable scene key
    /// covering geometry, lights, textures, shader bindings and renderer
    /// revision. The renderer cannot inspect a custom lighting provider.
    /// The key is stored in the checkpoint. A job retains statistics for
    /// every pixel so it can preview and pause anywhere in a sweep.
    ///
    /// ```
    /// # use pentimento_renderer::{Frame, Job, Renderer};
    /// fn interrupted(renderer: &mut Renderer, job: &Job, revision: &str)
    ///     -> Result<Option<Frame>, String>
    /// {
    ///     let mut first = renderer.progressive(job, revision)?;
    ///     first.advance(2, |_| true)?;
    ///     let preview = first.preview()?;
    ///     let saved = first.checkpoint()?;
    ///     drop(first);
    ///
    ///     let mut resumed = renderer.resume(job, revision, &saved)?;
    ///     while !resumed.progress().complete {
    ///         resumed.advance(4, |_| true)?;
    ///     }
    ///     resumed.finish(|_, _| true)
    /// }
    /// ```
    pub fn progressive(&mut self, job: &Job, scene_key: &str) -> Result<Progressive<'_>, String> {
        Progressive::new(self, job, scene_key, None)
    }

    /// Restore a trusted [Progressive::checkpoint] with the original job
    /// and scene key. Use the same renderer build and CPU floating-point
    /// behavior for bitwise reproducibility.
    pub fn resume(
        &mut self,
        job: &Job,
        scene_key: &str,
        checkpoint: &[u8],
    ) -> Result<Progressive<'_>, String> {
        Progressive::new(self, job, scene_key, Some(checkpoint))
    }
}

impl<'a> Progressive<'a> {
    fn new(
        renderer: &'a mut Renderer,
        job: &Job,
        scene_key: &str,
        checkpoint: Option<&[u8]>,
    ) -> Result<Self, String> {
        if job.device != RenderDevice::Cpu {
            return Err("Progressive rendering requires the CPU".into());
        }
        job.validate_sampling()?;
        if scene_key.trim().is_empty() || scene_key.len() > 4096 {
            return Err("Provide a nonempty scene key of up to 4096 bytes".into());
        }
        let mut settings = job.settings.clone();
        settings.denoise &= !job.denoise;
        let identity = serde_json::to_vec(&(
            scene_key,
            renderer.working_space(),
            job,
            env!("CARGO_PKG_VERSION"),
            std::env::consts::ARCH,
        ))
        .map_err(|e| e.to_string())?;
        if let Some(bytes) = checkpoint {
            let (count, _) = settings.film_spec(&job.view)?;
            check_header(bytes, &identity, count, settings.denoise)?;
        }
        let mut run = Paused::new(job, identity)?;
        if let Some(bytes) = checkpoint {
            run.restore(bytes)?;
        }
        Ok(run.attach(renderer))
    }

    pub(crate) fn pause(self) -> Paused {
        self.state
    }

    pub fn progress(&self) -> Progress {
        self.state.progress()
    }

    /// Finish up to `samples` image sweeps, counting an interrupted sweep
    /// as the first. Returning false from the callback pauses sampling.
    /// Returns false if the callback asked to pause. An interrupted tile
    /// is retraced with its original seeds. Use [Self::progress] to check
    /// whether every pixel has finished sampling.
    pub fn advance(
        &mut self,
        samples: u32,
        mut progress: impl FnMut(Progress) -> bool,
    ) -> Result<bool, String> {
        let transform = self.output().filter(|_| self.state.job.passes);
        let moving = self.renderer.studio.moves();
        let state = &mut self.state;
        let stop = state
            .progress
            .samples
            .saturating_add(samples)
            .min(state.progress.target);
        while !state.progress.complete && state.progress.samples < stop {
            if !progress(state.progress) {
                return Ok(false);
            }
            let start = state.progress.next_pixel;
            let end = (start + TILE).min(state.pixels.len());
            let tile = &mut state.pixels[start..end];
            let mut rays: Vec<_> = tile
                .iter()
                .enumerate()
                .filter(|(i, p)| match &state.plan {
                    Some(plan) => p.samples < plan[start + i],
                    None => !p.converged(state.job.noise_threshold),
                })
                .map(|(index, p)| Work {
                    index,
                    path: state.film.lens.path(
                        &state.film.settings,
                        start + index,
                        p.samples,
                        moving,
                    ),
                    primary: Primary::default(),
                    surface: None,
                    finished: false,
                })
                .collect();
            // Retain finished rays in the tail until this tile can commit.
            let mut active = rays.len();
            while active > 0 {
                state
                    .film
                    .step(&self.renderer.studio, &mut rays[..active])?;
                let mut i = 0;
                while i < active {
                    if rays[i].finished {
                        active -= 1;
                        rays.swap(i, active);
                    } else {
                        i += 1;
                    }
                }
                if active > 0 && !progress(state.progress) {
                    return Ok(false);
                }
            }
            let mut staged = tile.to_vec();
            for ray in &rays {
                staged[ray.index].add(ray, transform)?;
            }
            let mut guides = state.film.cleaner.as_mut().map(|c| c.guides());
            for ray in &rays {
                let pixel = &staged[ray.index];
                state.converged += usize::from(pixel.converged(state.job.noise_threshold));
                if let Some(guides) = &mut guides {
                    guides[start + ray.index].path(ray.surface, &ray.path);
                }
            }
            tile.clone_from_slice(&staged);
            state.progress.paths += rays.len() as u64;
            state.progress.next_pixel = end;
            if end == state.pixels.len() {
                state.progress.samples += 1;
                state.progress.next_pixel = 0;
                state.progress.complete =
                    state.progress.samples == state.progress.target || state.converged == end;
            }
        }
        Ok(progress(state.progress))
    }

    fn output(&self) -> Option<Mat3> {
        self.state.output(self.renderer.working_space())
    }

    fn report(&self) -> RenderReport {
        self.state
            .report("CPU".into(), self.renderer.working_space())
    }

    /// Unfiltered beauty in the requested output space without auxiliary
    /// passes. Unsampled pixels remain transparent black.
    pub fn preview(&self) -> Result<Frame, String> {
        self.state.so_far(false, self.report())
    }

    /// As [Self::preview], but filtered like the finished picture if
    /// settings.denoise is on. The statistics of the job stay as they are.
    pub fn cleaned_preview(&self) -> Result<Frame, String> {
        self.state.so_far(true, self.report())
    }

    /// One pass of the picture so far for the screen. Pixels without a sample are
    /// transparent.
    pub fn pass_rgba8(&self, pass: Pass) -> Result<Vec<u8>, String> {
        self.state.pass_rgba8(pass, self.renderer.working_space())
    }

    /// Consume a completed accumulation, applying the ordinary render's
    /// pass generation, denoising and color conversion. Cancellation during
    /// filtering discards the result. Save a checkpoint first for retry.
    pub fn finish(
        self,
        progress: impl FnMut(usize, usize) -> bool,
    ) -> Result<Option<Frame>, String> {
        let report = self.report();
        self.state.finish(report, progress)
    }

    /// Go on with so many samples for each pixel altogether.
    pub(super) fn follow(&mut self, plan: Vec<u32>) {
        let progress = &mut self.state.progress;
        progress.target = plan.iter().copied().max().unwrap_or(0);
        progress.complete = progress.samples >= progress.target;
        self.state.plan = Some(plan);
    }

    /// The completed samples.
    pub(super) fn taken(self) -> (Paused, RenderReport) {
        let report = self.report();
        (self.state, report)
    }
}

/// What every progressive session does with its samples, wherever they were traced.
impl Paused {
    pub(super) fn new(job: &Job, identity: Vec<u8>) -> Result<Self, String> {
        let mut settings = job.settings.clone();
        settings.denoise &= !job.denoise;
        let film = Film::new(settings, job.view, job.output_space)?;
        let count = film.pixels.len();
        let bytes = count
            .checked_mul(size_of::<Pixel>())
            .and_then(|b| b.checked_add(count.min(TILE) * (size_of::<Work>() + size_of::<Pixel>())))
            .ok_or("Progressive workspace overflow")?;
        painting::memory::room_for(bytes as u64).map_err(|e| e.to_string())?;
        let mut pixels = Vec::new();
        pixels.try_reserve_exact(count).map_err(|e| e.to_string())?;
        pixels.resize(count, Pixel::default());
        Ok(Self {
            job: job.clone(),
            film,
            pixels,
            identity,
            converged: 0,
            plan: None,
            progress: Progress {
                samples: 0,
                next_pixel: 0,
                target: job.settings.samples,
                paths: 0,
                complete: false,
            },
        })
    }

    fn output(&self, working: ColorSpace) -> Option<Mat3> {
        (working != self.job.output_space).then(|| working.transform_to(self.job.output_space))
    }

    pub(super) fn report(&self, device: String, working_space: ColorSpace) -> RenderReport {
        RenderReport {
            device,
            size: [self.job.settings.width, self.job.settings.height],
            paths: self.progress.paths,
            working_space,
            output_space: self.job.output_space,
        }
    }

    pub(super) fn pass_rgba8(&self, pass: Pass, working: ColorSpace) -> Result<Vec<u8>, String> {
        if self.job.output_space != ColorSpace::Rec709 {
            return Err("The screen requires Rec.709 output".into());
        }
        let passes = self.pixels.par_iter();
        let passes = passes.map(|p| (p.samples > 0).then(|| p.passes(false)));
        Ok(passes::rgba8(
            &self.film,
            passes,
            self.output(working),
            pass,
        ))
    }

    /// Filtered only if the job asks for it.
    pub(super) fn so_far(&self, clean: bool, report: RenderReport) -> Result<Frame, String> {
        let clean = clean && self.film.cleaner.is_some();
        let mut settings = self.job.settings.clone();
        settings.denoise = clean;
        settings.samples = if self.progress.complete {
            self.progress.target
        } else {
            self.progress.samples.max(1)
        };
        let spp = settings.samples as f32;
        let mut film = Film::new(settings, self.job.view, self.job.output_space)?;
        let transform = self.output(report.working_space);
        // The filter works in the space of the light and converts at its end.
        let direct = transform.filter(|_| !clean);
        film.pixels
            .par_iter_mut()
            .zip(&self.pixels)
            .for_each(|(dst, pixel)| {
                let value = pixel.scaled_sum(spp);
                *dst = direct.map_or(value, |m| (m * value.truncate()).extend(value.w));
            });
        film.first = film.pixels.len();
        if let (Some(cleaner), Some(from)) = (&mut film.cleaner, &self.film.cleaner) {
            cleaner.output = transform;
            cleaner
                .guides()
                .par_iter_mut()
                .zip(from.saved_guides())
                .zip(&self.pixels)
                .for_each(|((guide, source), pixel)| {
                    *guide = *source;
                    if pixel.samples > 0 {
                        guide.scale(spp / pixel.samples as f32);
                    }
                });
            film.clean(usize::MAX);
        }
        if film.pixels.par_iter().any(|p| !p.is_finite()) {
            return Err("Color conversion overflowed the preview".into());
        }
        Ok(Frame {
            report,
            film,
            passes: None,
        })
    }

    pub(super) fn finish(
        mut self,
        report: RenderReport,
        progress: impl FnMut(usize, usize) -> bool,
    ) -> Result<Option<Frame>, String> {
        let separate = self.output(report.working_space).is_some() && self.job.passes;
        if !self.progress.complete {
            return Err("Progressive sampling is incomplete".into());
        }
        let mut passes = self.film.allocate_passes(&self.job)?;
        for pixel in self.pixels {
            self.film.store(pixel, passes.as_mut(), separate);
        }
        finish_frame(&self.job, self.film, passes, report, progress)
    }
}

// Fixed little-endian records. Never serialize Rust layout, padding, camera
// rays or device state. The caller supplies the job again when resuming.
const MAGIC: &[u8; 8] = b"PENCPU\0\x02";
const PIXEL_BYTES: usize = (1 + 4 + 4 + 3 + 3 + 3 + 3 + 2) * 4;
const GUIDE_BYTES: usize = (3 * 4 + 3 + 5) * 4;
const CURSOR_BYTES: usize = 4 + 8;
const PREFIX: usize = MAGIC.len() + 4;

fn size(identity: &[u8], count: usize, guide: bool) -> Result<usize, String> {
    let stride = PIXEL_BYTES + if guide { GUIDE_BYTES } else { 0 };
    count
        .checked_mul(stride)
        .and_then(|n| n.checked_add(PREFIX + identity.len() + CURSOR_BYTES + 4))
        .ok_or_else(|| "Checkpoint size overflow".into())
}

// Adler-32 detects accidental storage errors. A checkpoint is trusted data.
fn checksum(bytes: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    for block in bytes.chunks(5552) {
        for &v in block {
            a += u32::from(v);
            b += a;
        }
        a %= 65521;
        b %= 65521;
    }
    b << 16 | a
}

fn check_header(bytes: &[u8], identity: &[u8], count: usize, guide: bool) -> Result<(), String> {
    if bytes.len() != size(identity, count, guide)?
        || !bytes.starts_with(MAGIC)
        || bytes[MAGIC.len()..PREFIX] != (identity.len() as u32).to_le_bytes()
        || &bytes[PREFIX..PREFIX + identity.len()] != identity
    {
        return Err("Checkpoint format, scene key or job mismatch".into());
    }
    let (body, check) = bytes.split_at(bytes.len() - 4);
    if checksum(body).to_le_bytes() != check {
        return Err("Checkpoint checksum mismatch".into());
    }
    Ok(())
}

impl Progressive<'_> {
    /// Save exact sample sums, variances, guides and sampling cursor. Store
    /// these bytes atomically and restore with [Renderer::resume]. The checksum
    /// detects accidental damage. Only resume checkpoints from trusted storage.
    pub fn checkpoint(&self) -> Result<Vec<u8>, String> {
        let state = &self.state;
        let guides = state.film.cleaner.as_ref().map(|c| c.saved_guides());
        let len = size(&state.identity, state.pixels.len(), guides.is_some())?;
        painting::memory::room_for(len as u64).map_err(|e| e.to_string())?;
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(len).map_err(|e| e.to_string())?;
        bytes.extend_from_slice(MAGIC);
        bytes.extend_from_slice(&(state.identity.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&state.identity);
        bytes.extend_from_slice(&state.progress.samples.to_le_bytes());
        bytes.extend_from_slice(&(state.progress.next_pixel as u64).to_le_bytes());
        for (i, p) in state.pixels.iter().enumerate() {
            bytes.extend_from_slice(&p.samples.to_le_bytes());
            let h = p.primary;
            let mut values = |vs: &[f32]| {
                for &v in vs {
                    bytes.extend_from_slice(&v.to_le_bytes());
                }
            };
            values(&p.sum.to_array());
            values(&p.m2.to_array());
            values(&p.output_m2.to_array());
            values(&h.albedo.to_array());
            values(&h.normal.to_array());
            values(&h.first.to_array());
            values(&[h.distance, h.coverage]);
            if let Some(guides) = guides {
                let g = guides[i];
                values(&g.plain.to_array());
                values(&g.color.to_array());
                values(&g.normal.to_array());
                values(&g.place.to_array());
                values(&[g.sum, g.squares, g.hits]);
                values(&g.fog.to_array());
                values(&[g.fogs]);
            }
        }
        bytes.extend_from_slice(&checksum(&bytes).to_le_bytes());
        debug_assert_eq!(bytes.len(), len);
        Ok(bytes)
    }
}

impl Paused {
    // The exact size and metadata have been checked before allocation.
    fn restore(&mut self, bytes: &[u8]) -> Result<(), String> {
        let cursor = PREFIX + self.identity.len();
        let body = &bytes[cursor..bytes.len() - 4];
        let samples = u32::from_le_bytes(body[..4].try_into().unwrap());
        let next_pixel = usize::try_from(u64::from_le_bytes(
            body[4..CURSOR_BYTES].try_into().unwrap(),
        ))
        .map_err(|_| "Checkpoint cursor overflow")?;
        if samples > self.progress.target
            || next_pixel >= self.pixels.len()
            || !next_pixel.is_multiple_of(TILE)
            || (samples == self.progress.target && next_pixel != 0)
        {
            return Err("Invalid checkpoint cursor".into());
        }
        let mut guides = self.film.cleaner.as_mut().map(|c| c.guides());
        let stride = PIXEL_BYTES + if guides.is_some() { GUIDE_BYTES } else { 0 };
        for (i, row) in body[CURSOR_BYTES..].chunks_exact(stride).enumerate() {
            let words = row.as_chunks::<4>().0;
            let n = u32::from_le_bytes(words[0]);
            let mut v = [0.; (PIXEL_BYTES + GUIDE_BYTES) / 4 - 1];
            for (value, &word) in v.iter_mut().zip(&words[1..]) {
                *value = f32::from_le_bytes(word);
                if !value.is_finite() || (n == 0 && *value != 0.) {
                    return Err("Invalid checkpoint value".into());
                }
            }
            let p = Pixel {
                samples: n,
                sum: Vec4::from_slice(&v[0..4]),
                m2: Vec4::from_slice(&v[4..8]),
                output_m2: Vec3::from_slice(&v[8..11]),
                primary: Primary {
                    albedo: Vec3::from_slice(&v[11..14]),
                    normal: Vec3::from_slice(&v[14..17]),
                    first: Vec3::from_slice(&v[17..20]),
                    distance: v[20],
                    coverage: v[21],
                },
            };
            let expected = samples + u32::from(i < next_pixel);
            let done = p.converged(self.job.noise_threshold);
            if n > expected
                || (n < expected && !done)
                || p.primary.distance < 0.
                || !(0. ..=n as f32).contains(&p.primary.coverage)
            {
                return Err("Invalid checkpoint sample statistics".into());
            }
            if let Some(guides) = &mut guides {
                if !(0. ..=p.primary.coverage).contains(&v[36]) {
                    return Err("Invalid checkpoint guide".into());
                }
                guides[i] = grain::Guide {
                    plain: Vec3::from_slice(&v[22..25]),
                    color: Vec3::from_slice(&v[25..28]),
                    normal: Vec3::from_slice(&v[28..31]),
                    place: Vec3::from_slice(&v[31..34]),
                    // Checkpoints go without it, as nothing but a plan needs it.
                    tint: 0.,
                    plains: 0.,
                    turns: 0.,
                    sum: v[34],
                    squares: v[35],
                    hits: v[36],
                    fog: Vec4::from_slice(&v[37..41]),
                    fogs: v[41],
                    samples: n as f32,
                };
            }
            self.pixels[i] = p;
            self.progress.paths += u64::from(n);
            self.converged += usize::from(done);
        }
        self.progress.samples = samples;
        self.progress.next_pixel = next_pixel;
        self.progress.complete = next_pixel == 0
            && (samples == self.progress.target || self.converged == self.pixels.len());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paused_worker_restores_material_time_after_an_unrelated_frame() {
        let scene = Scene {
            materials: vec![Material::default()],
            meshes: vec![Mesh {
                id: 7,
                positions: vec![[-5., -5., 0.], [5., -5., 0.], [0., 5., 0.]],
                indices: vec![0, 1, 2],
                ..Mesh::default()
            }],
            ..Scene::default()
        };
        let mut renderer = Renderer::new(scene, Lights::default()).unwrap();
        let graph = MaterialX::parse(
            r#"<materialx version="1.38">
            <time name="clock" type="float"/>
            <surface_unlit name="screen" type="surfaceshader">
              <input name="emission" type="float" nodename="clock"/>
              <input name="emission_color" type="color3" value="1,1,1"/>
            </surface_unlit>
        </materialx>"#,
            None,
        )
        .unwrap();
        renderer.set_materials([(7, graph)].into()).unwrap();
        let mut job = Job {
            settings: RenderSettings {
                width: 4,
                height: 4,
                eye: [0., 0., 1.],
                seconds: 2.,
                samples: 2,
                ..Job::default().settings
            },
            ..Job::default()
        };
        let mut run = renderer.progressive(&job, "clock").unwrap();
        run.advance(1, |_| true).unwrap();
        let state = run.pause();
        job.settings.seconds = 0.;
        let dark = renderer.render(&job, |_, _| true).unwrap().unwrap();
        assert!(dark.pixels().all(|p| p == [0., 0., 0., 1.]));
        let mut task = state.attach(&mut renderer);
        task.advance(1, |_| true).unwrap();
        let frame = task.finish(|_, _| true).unwrap().unwrap();
        assert!(frame.pixels().all(|p| p == [2., 2., 2., 1.]));
    }
}
