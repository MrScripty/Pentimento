//! Traces the view on a thread of its own.
//!
//! The editor leaves the newest scene, light and camera in an inbox and goes on. The
//! worker takes what is there, drops the picture it was at, and starts with a coarse one
//! that is ready at once. Threads of its own keep the shared ones free for the editor.
use super::mixer::{self, Lamp};
use crate::export::tracer::{Lighting, Looks, Snapshot};
use pentimento_ipc::{LightMix, TraceDevice, TracePass, TracePhase, TraceProgress};
use pentimento_renderer as render;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// The picture at the start has a pixel for so many of the last one, along each side.
const COARSE: [u32; 3] = [8, 4, 2];
/// Coarse pictures that take longer than this altogether are worth showing.
const NOTICED: Duration = Duration::from_millis(120);
/// How long a new picture may take before a newer camera replaces it. Without that time
/// a slow scene would show nothing while the camera moves.
const PATIENCE: Duration = Duration::from_millis(250);
const REST: Duration = Duration::from_millis(400);

/// One view of the scene.
#[derive(Clone)]
pub(super) struct Shot {
    /// Counts up with every other view.
    pub number: u64,
    /// `width` and `height` are those of the part that is traced.
    pub settings: render::RenderSettings,
    pub view: render::View,
    pub device: TraceDevice,
    /// The traced part, as shares of the window.
    pub place: [f32; 4],
}

impl Shot {
    /// The same view with fewer pixels.
    fn coarser(&self, factor: u32) -> Self {
        let mut shot = self.clone();
        if factor > 1
            && let Some(crop) = &mut shot.view.crop
        {
            let whole = crop.frame.map(|v| v.div_ceil(factor));
            let end = [
                crop.at[0] + self.settings.width,
                crop.at[1] + self.settings.height,
            ];
            let at = crop.at.map(|v| v / factor);
            let end = [0, 1].map(|i| end[i].div_ceil(factor).min(whole[i]));
            *crop = render::Crop { frame: whole, at };
            shot.settings.width = end[0] - at[0];
            shot.settings.height = end[1] - at[1];
            shot.settings.samples = 1;
        }
        shot.place = shot.share();
        shot
    }

    /// Where the pixels lie in the window.
    fn share(&self) -> [f32; 4] {
        let Some(render::Crop { frame, at }) = self.view.crop else {
            return self.place;
        };
        let share = |v: u32, i: usize| v as f32 / frame[i] as f32;
        [
            share(at[0], 0),
            share(at[1], 1),
            share(at[0] + self.settings.width, 0),
            share(at[1] + self.settings.height, 1),
        ]
    }

    /// Whether both show the same objects at the same places of the window.
    pub fn sees_like(&self, other: &Self) -> bool {
        let camera = |s: &Self| (s.settings.eye, s.settings.target, s.settings.vertical_fov);
        let frame = |s: &Self| s.view.crop.map(|c| c.frame);
        camera(self) == camera(other) && frame(self) == frame(other)
    }

    fn job(&self, samples: u32, device: render::RenderDevice) -> render::Job {
        let mut settings = self.settings.clone();
        settings.samples = samples;
        render::Job {
            settings,
            view: self.view,
            device,
            passes: true,
            ..Default::default()
        }
    }
}

/// A view for the Light Mixer.
pub(super) struct Capture {
    pub shot: Shot,
    /// The lights of the scene in the order of the tracer.
    pub lamps: Vec<Lamp>,
    pub mix: LightMix,
}

/// How far a capture is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Captured {
    pub share: f32,
    /// Lights can be mixed, if only in a rough picture at first.
    pub ready: bool,
}

/// A picture on its way to the screen.
pub(super) struct Picture {
    pub shot: u64,
    pub size: [u32; 2],
    pub rgba: Vec<u8>,
    pub place: [f32; 4],
}

#[derive(Default)]
struct Inbox {
    scene: Option<Snapshot>,
    looks: Option<Looks>,
    light: Option<(Lighting, render::RenderSettings)>,
    shot: Option<Shot>,
    /// Open the mixer with a view, or close it.
    capture: Option<Option<Capture>>,
    mix: Option<LightMix>,
    /// The pass that is shown. Changing it does not trace anew.
    pass: Option<TracePass>,
    paused: bool,
    stop: bool,
}

impl Inbox {
    /// Whether there is another picture to trace.
    fn is_empty(&self) -> bool {
        self.scene.is_none()
            && self.looks.is_none()
            && self.light.is_none()
            && self.shot.is_none()
            && self.capture.is_none()
    }
}

#[derive(Default)]
struct Outbox {
    picture: Option<Picture>,
    progress: Option<TraceProgress>,
    captured: Option<Captured>,
}

#[derive(Default)]
struct Shared {
    inbox: Mutex<Inbox>,
    wake: Condvar,
    outbox: Mutex<Outbox>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(super) struct Worker {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl Worker {
    pub fn start() -> Result<Self, String> {
        let shared = Arc::new(Shared::default());
        // The editor and the graphics driver need some processor time of their own.
        let all = std::thread::available_parallelism().map_or(1, usize::from);
        let threads = rayon::ThreadPoolBuilder::new()
            .num_threads(all.saturating_sub(2).max(1))
            .thread_name(|i| format!("traced view {i}"))
            .build()
            .map_err(|e| format!("Cannot start the traced view: {e}"))?;
        let own = shared.clone();
        let thread = std::thread::Builder::new()
            .name("traced view".into())
            .spawn(move || run(&own, &threads))
            .map_err(|e| format!("Cannot start the traced view: {e}"))?;
        Ok(Self {
            shared,
            thread: Some(thread),
        })
    }

    fn put(&self, change: impl FnOnce(&mut Inbox)) {
        change(&mut lock(&self.shared.inbox));
        self.shared.wake.notify_all();
    }

    /// Trace another scene, with the light that is in it.
    pub fn scene(&self, scene: Snapshot) {
        self.put(|inbox| {
            inbox.scene = Some(scene);
            (inbox.looks, inbox.light) = (None, None);
        });
    }

    /// Trace the same objects with other values of their materials.
    pub fn looks(&self, looks: Looks) {
        self.put(|inbox| inbox.looks = Some(looks));
    }

    pub fn light(&self, light: Lighting, settings: render::RenderSettings) {
        self.put(|inbox| inbox.light = Some((light, settings)));
    }

    pub fn shot(&self, shot: Shot) {
        self.put(|inbox| inbox.shot = Some(shot));
    }

    pub fn capture(&self, capture: Capture) {
        lock(&self.shared.outbox).captured = None;
        self.put(|inbox| (inbox.capture, inbox.mix) = (Some(Some(capture)), None));
    }

    pub fn mix(&self, mix: LightMix) {
        self.put(|inbox| inbox.mix = Some(mix));
    }

    pub fn stop_mixing(&self) {
        self.put(|inbox| inbox.capture = Some(None));
    }

    /// How far the capture is, if that is new.
    pub fn captured(&self) -> Option<Captured> {
        lock(&self.shared.outbox).captured.take()
    }

    pub fn show(&self, pass: Option<TracePass>) {
        if lock(&self.shared.inbox).pass != pass {
            self.put(|inbox| inbox.pass = pass);
        }
    }

    pub fn pause(&self, paused: bool) {
        self.put(|inbox| inbox.paused = paused);
    }

    /// Whether the last scene was taken over, so that another one would not pile up.
    pub fn is_free(&self) -> bool {
        lock(&self.shared.inbox).scene.is_none()
    }

    /// What is new since the last call.
    pub fn news(&self) -> (Option<Picture>, Option<TraceProgress>) {
        let mut outbox = lock(&self.shared.outbox);
        (outbox.picture.take(), outbox.progress.take())
    }

    pub fn is_dead(&self) -> bool {
        self.thread.as_ref().is_none_or(JoinHandle::is_finished)
    }
}

impl Drop for Worker {
    /// The thread ends by itself within a step. Waiting for it would hold up the editor.
    fn drop(&mut self) {
        self.put(|inbox| inbox.stop = true);
        drop(self.thread.take());
    }
}

/// What keeps the worker from going on with a picture.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Interruption {
    /// There is another view of the same scene.
    View,
    /// The scene or its light changed, or nobody looks any more.
    Scene,
}

impl Shared {
    fn interruption(&self) -> Option<Interruption> {
        let inbox = lock(&self.inbox);
        let other = inbox.scene.is_some()
            || inbox.looks.is_some()
            || inbox.light.is_some()
            || inbox.capture.is_some();
        if inbox.stop || other {
            return Some(Interruption::Scene);
        }
        inbox.shot.is_some().then_some(Interruption::View)
    }

    fn is_paused(&self) -> bool {
        lock(&self.inbox).paused
    }

    fn pass(&self) -> Option<TracePass> {
        lock(&self.inbox).pass
    }

    fn report(&self, progress: TraceProgress) {
        lock(&self.outbox).progress = Some(progress);
    }

    fn show(&self, picture: Picture, progress: TraceProgress) {
        let mut outbox = lock(&self.outbox);
        outbox.picture = Some(picture);
        outbox.progress = Some(progress);
    }
}

/// How the present picture is doing.
struct Clock {
    size: [u32; 2],
    device: String,
    spent: Duration,
    since: Instant,
}

impl Clock {
    fn progress(&self, phase: TracePhase, samples: u32) -> TraceProgress {
        TraceProgress {
            phase,
            samples,
            seconds: (self.spent + self.since.elapsed()).as_secs_f32(),
            size: self.size,
            device: self.device.clone(),
            message: None,
        }
    }
}

fn failed(message: String) -> TraceProgress {
    TraceProgress {
        phase: TracePhase::Failed,
        message: Some(message),
        ..Default::default()
    }
}

/// A captured view that is mixed.
struct Mixed {
    map: render::FrameLightmap,
    lamps: Vec<Lamp>,
    shot: Shot,
    progress: TraceProgress,
}

fn run(shared: &Shared, threads: &rayon::ThreadPool) {
    let mut renderer: Option<render::Renderer> = None;
    let mut shot: Option<Shot> = None;
    let mut mixed: Option<Mixed> = None;
    loop {
        let (scene, looks, light, next, capture, mix) = {
            let mut inbox = lock(&shared.inbox);
            loop {
                if inbox.stop {
                    return;
                }
                if !inbox.is_empty() || (inbox.mix.is_some() && mixed.is_some()) {
                    break;
                }
                inbox = shared
                    .wake
                    .wait(inbox)
                    .unwrap_or_else(PoisonError::into_inner);
            }
            (
                inbox.scene.take(),
                inbox.looks.take(),
                inbox.light.take(),
                inbox.shot.take(),
                inbox.capture.take(),
                inbox.mix.take(),
            )
        };
        if let Some(scene) = scene {
            // Two large scenes at a time may not fit into memory.
            drop(renderer.take());
            shared.report(TraceProgress {
                phase: TracePhase::Preparing,
                ..Default::default()
            });
            match threads.install(|| scene.live()) {
                Ok(ready) => renderer = Some(ready),
                Err(message) => shared.report(failed(message)),
            }
        }
        if let Some(looks) = looks
            && let Some(renderer) = &mut renderer
        {
            let looks = looks.over(renderer.looks());
            if let Err(message) = threads.install(|| renderer.set_looks(looks)) {
                shared.report(failed(message));
                continue;
            }
        }
        if let Some((light, settings)) = light
            && let Some(renderer) = &mut renderer
        {
            let lights = light.prepare(&settings, true);
            if let Err(message) = threads.install(|| renderer.set_lights(lights)) {
                shared.report(failed(message));
                continue;
            }
        }
        if let Some(capture) = capture {
            // Captured light takes much memory, so the last one goes first.
            mixed = None;
            if let (Some(renderer), Some(capture)) = (&mut renderer, capture) {
                shot = None;
                match threads.install(|| capture_lights(shared, renderer, capture)) {
                    Ok(done) => mixed = done,
                    Err(message) => shared.report(failed(message)),
                }
                continue;
            }
        }
        if let (Some(mixed), Some(mix)) = (&mixed, mix) {
            threads.install(|| balance(shared, mixed, &mix));
            continue;
        }
        shot = next.or(shot);
        if mixed.is_none()
            && let (Some(renderer), Some(shot)) = (&mut renderer, &shot)
            && let Err(message) = threads.install(|| trace(shared, renderer, shot))
        {
            shared.report(failed(message));
        }
    }
}

/// Samples of the rough capture, as a share of all of them.
const ROUGH: u32 = 8;

/// Capture a view roughly, so that lights are soon mixed, and then with all samples.
/// None if it was given up.
fn capture_lights(
    shared: &Shared,
    renderer: &mut render::Renderer,
    capture: Capture,
) -> Result<Option<Mixed>, String> {
    let mut mix = capture.mix.clone();
    let samples = capture.shot.settings.samples;
    let mut rough = None;
    if samples >= 2 * ROUGH {
        let tell = |share: f32| {
            let share = share / (ROUGH + 1) as f32;
            tell_capture(shared, share, false);
        };
        rough = record(shared, renderer, &capture, samples / ROUGH, tell)?;
        let Some(rough) = &rough else { return Ok(None) };
        balance(shared, rough, &mix);
        tell_capture(shared, 1. / (ROUGH + 1) as f32, true);
    }
    let whole = |share: f32| {
        // The rough picture follows the sliders meanwhile.
        if let Some(rough) = &rough {
            let next = lock(&shared.inbox).mix.take();
            if let Some(next) = next {
                balance(shared, rough, &next);
                mix = next;
            }
        }
        let share = match rough {
            Some(_) => (1. + share * ROUGH as f32) / (ROUGH + 1) as f32,
            None => share,
        };
        tell_capture(shared, share.min(0.999), rough.is_some());
    };
    let done = record(shared, renderer, &capture, samples, whole)?;
    if let Some(done) = &done {
        tell_capture(shared, 1., true);
        balance(shared, done, &mix);
    }
    Ok(done)
}

fn tell_capture(shared: &Shared, share: f32, ready: bool) {
    lock(&shared.outbox).captured = Some(Captured { share, ready });
}

/// Trace a view with the light of each source apart. Between rows it tells the share
/// that is done. None if it was given up.
fn record(
    shared: &Shared,
    renderer: &mut render::Renderer,
    capture: &Capture,
    samples: u32,
    mut tell: impl FnMut(f32),
) -> Result<Option<Mixed>, String> {
    let shot = &capture.shot;
    let since = Instant::now();
    let mut told = Instant::now();
    let map = renderer.lightmap(&shot.job(samples, device(shot.device)), |done, all| {
        if told.elapsed() > PATIENCE {
            tell(done as f32 / all.max(1) as f32);
            told = Instant::now();
        }
        shared.interruption().is_none()
    })?;
    Ok(map.map(|map| Mixed {
        progress: TraceProgress {
            phase: TracePhase::Done,
            samples,
            seconds: since.elapsed().as_secs_f32(),
            size: map.report.size,
            device: map.report.device.clone(),
            message: None,
        },
        map,
        lamps: capture.lamps.clone(),
        shot: shot.clone(),
    }))
}

/// Show another balance at once, and without its noise as soon as nothing newer waits.
fn balance(shared: &Shared, mixed: &Mixed, mix: &LightMix) {
    let map = &mixed.map;
    let gains = mixer::gains(
        mix,
        &mixed.lamps,
        map.sources().len(),
        map.report.working_space,
    );
    for clean in [false, true] {
        if clean && (!mixed.shot.settings.denoise || !waits(shared)) {
            return;
        }
        let rgba = match map.rgba8(&gains, clean) {
            Ok(rgba) => rgba,
            Err(message) => return shared.report(failed(message)),
        };
        let picture = Picture {
            shot: mixed.shot.number,
            size: mixed.progress.size,
            rgba,
            place: mixed.shot.share(),
        };
        shared.show(picture, mixed.progress.clone());
    }
}

/// Whether the worker has nothing else to do.
fn waits(shared: &Shared) -> bool {
    let inbox = lock(&shared.inbox);
    !inbox.stop && inbox.is_empty() && inbox.mix.is_none()
}

fn pass(of: TracePass) -> render::Pass {
    match of {
        TracePass::Albedo => render::Pass::Albedo,
        TracePass::Normal => render::Pass::Normal,
        TracePass::Depth => render::Pass::Depth,
        TracePass::Direct => render::Pass::Direct,
        TracePass::Indirect => render::Pass::Indirect,
        TracePass::Noise => render::Pass::Noise,
    }
}

fn seen(frame: &render::Frame, of: Option<TracePass>) -> Result<Vec<u8>, String> {
    match of {
        Some(of) => frame.pass_rgba8(pass(of)),
        None => frame.rgba8(),
    }
}

/// Trace one view until it is finished or something newer is there.
fn trace(shared: &Shared, renderer: &mut render::Renderer, shot: &Shot) -> Result<(), String> {
    let begun = Instant::now();
    let mut clock = Clock {
        size: [shot.settings.width, shot.settings.height],
        device: "CPU".into(),
        spent: Duration::ZERO,
        since: begun,
    };
    if shot.device == TraceDevice::Gpu && !renderer.is_on_gpu() {
        shared.report(TraceProgress {
            phase: TracePhase::Preparing,
            ..Default::default()
        });
    }
    let mut last = None;
    // The first picture gets some time even if the camera moves on.
    let shown = std::cell::Cell::new(false);
    let interrupted = || match shared.interruption() {
        Some(Interruption::View) => shown.get() || begun.elapsed() > PATIENCE,
        other => other.is_some(),
    };
    for factor in COARSE {
        if [shot.settings.width, shot.settings.height]
            .iter()
            .any(|side| *side < 24 * factor)
        {
            continue;
        }
        let coarse = shot.coarser(factor);
        let started = Instant::now();
        let job = coarse.job(1, device(shot.device));
        let Some(frame) = at_once(renderer, &job, &interrupted)? else {
            return Ok(());
        };
        clock.device = frame.report.device.clone();
        let picture = Picture {
            shot: shot.number,
            size: frame.report.size,
            rgba: seen(&frame, shared.pass())?,
            place: coarse.place,
        };
        last = Some((picture.size, picture.rgba.clone(), picture.place));
        shared.show(picture, clock.progress(TracePhase::Tracing, 0));
        shown.set(true);
        if started.elapsed() * factor * factor < NOTICED {
            break;
        }
    }
    refine(shared, renderer, shot, &mut clock, last, &interrupted)
}

/// A whole picture, or none if it was given up.
fn at_once(
    renderer: &mut render::Renderer,
    job: &render::Job,
    interrupted: &dyn Fn() -> bool,
) -> Result<Option<render::Frame>, String> {
    if job.device == render::RenderDevice::Cpu {
        return renderer.render(job, |_, _| !interrupted());
    }
    let mut picture = renderer.gpu_progressive(job)?;
    while !interrupted() {
        if picture.step()?.complete {
            return picture.finish(|_, _| !interrupted());
        }
    }
    Ok(None)
}

/// A picture that grows, wherever it is traced.
enum Growing<'a> {
    Cpu(Box<render::Progressive<'a>>),
    Gpu(Box<render::GpuProgressive>),
}

impl<'a> Growing<'a> {
    fn new(renderer: &'a mut render::Renderer, job: &render::Job) -> Result<Self, String> {
        Ok(match job.device {
            render::RenderDevice::Cpu => {
                Self::Cpu(Box::new(renderer.progressive(job, "traced view")?))
            }
            render::RenderDevice::Gpu => Self::Gpu(Box::new(renderer.gpu_progressive(job)?)),
        })
    }

    fn progress(&self) -> render::Progress {
        match self {
            Self::Cpu(picture) => picture.progress(),
            Self::Gpu(picture) => picture.progress(),
        }
    }

    /// Trace until it is complete or `rests` says so, which also learns whether this is
    /// between two parts of the picture. What is given up within one is traced again.
    fn go_on(
        &mut self,
        mut rests: impl FnMut(render::Progress, bool) -> bool,
    ) -> Result<(), String> {
        match self {
            Self::Cpu(picture) => {
                let mut tile = None;
                picture.advance(u32::MAX, |now| {
                    let between = tile.replace(now.next_pixel) != Some(now.next_pixel);
                    !rests(now, between)
                })?;
            }
            Self::Gpu(picture) => {
                while !picture.progress().complete && !rests(picture.step()?, true) {}
            }
        }
        Ok(())
    }

    fn seen(&self, of: Option<TracePass>) -> Result<Vec<u8>, String> {
        match (self, of) {
            (Self::Cpu(picture), Some(of)) => picture.pass_rgba8(pass(of)),
            (Self::Cpu(picture), None) => picture.cleaned_preview()?.rgba8(),
            (Self::Gpu(picture), Some(of)) => picture.pass_rgba8(pass(of)),
            (Self::Gpu(picture), None) => picture.cleaned_preview()?.rgba8(),
        }
    }
}

pub(super) fn device(of: TraceDevice) -> render::RenderDevice {
    match of {
        TraceDevice::Cpu => render::RenderDevice::Cpu,
        TraceDevice::Gpu => render::RenderDevice::Gpu,
    }
}

type Coarse = ([u32; 2], Vec<u8>, [f32; 4]);

/// Add samples to one picture, and show it from time to time.
fn refine(
    shared: &Shared,
    renderer: &mut render::Renderer,
    shot: &Shot,
    clock: &mut Clock,
    coarse: Option<Coarse>,
    interrupted: &dyn Fn() -> bool,
) -> Result<(), String> {
    let job = shot.job(shot.settings.samples, device(shot.device));
    let mut picture = Growing::new(renderer, &job)?;
    if let Growing::Gpu(picture) = &picture {
        clock.device = picture.device();
    }
    let mut rest = REST;
    // The coarse pictures may show another pass by now.
    let mut coarse = coarse.map(|coarse| (coarse, shared.pass()));
    loop {
        let shown = Instant::now();
        let whole = picture.progress().samples;
        let pass_shown = shared.pass();
        picture.go_on(|now, between| {
            let due = shown.elapsed() > rest || now.samples > whole && now.samples <= 4;
            let other = shared.pass() != pass_shown;
            interrupted() || between && (due || other || shared.is_paused())
        })?;
        if interrupted() {
            return Ok(());
        }
        let now = picture.progress();
        let started = Instant::now();
        let of = shared.pass();
        let mut rgba = picture.seen(of)?;
        coarse = coarse.filter(|(_, pass)| *pass == of && now.samples == 0);
        if let Some((coarse, _)) = &coarse {
            fill(&mut rgba, clock.size, now.next_pixel, shot.share(), coarse);
        }
        // Showing takes at most a fifth of the time.
        rest = REST.max(started.elapsed() * 5);
        let phase = match (now.complete, shared.is_paused()) {
            (true, _) => TracePhase::Done,
            (_, true) => TracePhase::Paused,
            _ => TracePhase::Tracing,
        };
        let progress = clock.progress(phase, now.samples);
        shared.show(
            Picture {
                shot: shot.number,
                size: clock.size,
                rgba,
                place: shot.share(),
            },
            progress,
        );
        let rests = now.complete || phase == TracePhase::Paused;
        if rests && !wait(shared, clock, of, now.complete) {
            return Ok(());
        }
    }
}

/// Rest until the picture goes on or another pass is asked for. A complete picture does
/// not go on. False if there is something else to do first.
fn wait(shared: &Shared, clock: &mut Clock, shown: Option<TracePass>, complete: bool) -> bool {
    clock.spent += clock.since.elapsed();
    let mut inbox = lock(&shared.inbox);
    while (inbox.paused || complete) && inbox.pass == shown {
        if inbox.stop || !inbox.is_empty() {
            return false;
        }
        inbox = shared
            .wake
            .wait(inbox)
            .unwrap_or_else(PoisonError::into_inner);
    }
    clock.since = Instant::now();
    true
}

/// Show the coarse picture where the first sample of a pixel is still missing.
fn fill(rgba: &mut [u8], size: [u32; 2], from: usize, place: [f32; 4], coarse: &Coarse) {
    let (small, pixels, around) = coarse;
    let width = size[0] as usize;
    let along = |v: usize, i: usize| {
        let share = (v as f32 + 0.5) / size[i] as f32;
        let window = place[i] + share * (place[i + 2] - place[i]);
        let inside = (window - around[i]) / (around[i + 2] - around[i]);
        ((inside * small[i] as f32).max(0.) as usize).min(small[i] as usize - 1)
    };
    let columns: Vec<_> = (0..width).map(|x| along(x, 0)).collect();
    for (i, pixel) in rgba
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .enumerate()
        .skip(from)
    {
        let at = (along(i / width, 1) * small[0] as usize + columns[i % width]) * 4;
        pixel.copy_from_slice(&pixels[at..at + 4]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shot() -> Shot {
        Shot {
            number: 1,
            settings: render::RenderSettings {
                width: 203,
                height: 97,
                samples: 64,
                ..Default::default()
            },
            view: render::View {
                crop: Some(render::Crop {
                    frame: [401, 299],
                    at: [101, 53],
                }),
                ..Default::default()
            },
            device: TraceDevice::Cpu,
            place: [0., 0., 1., 1.],
        }
    }

    #[test]
    fn coarse_pictures_cover_the_same_part_of_the_window() {
        let fine = shot();
        let whole = fine.share();
        for factor in COARSE {
            let coarse = fine.coarser(factor);
            let crop = coarse.view.crop.unwrap();
            assert!(crop.at[0] + coarse.settings.width <= crop.frame[0]);
            assert!(crop.at[1] + coarse.settings.height <= crop.frame[1]);
            let pixel = [0, 1].map(|i| 1.01 / crop.frame[i] as f32);
            for (i, (a, b)) in coarse.place.into_iter().zip(whole).enumerate() {
                assert!((a - b).abs() <= pixel[i % 2], "{factor}: {a} {b}");
            }
            assert_eq!(coarse.settings.samples, 1);
        }
        assert_eq!(fine.coarser(1).settings, fine.settings);
    }

    #[test]
    fn missing_pixels_show_the_coarse_picture() {
        // Two columns, red and green, below a picture of six by two pixels.
        let coarse = (
            [2, 1],
            vec![255, 0, 0, 255, 0, 255, 0, 255],
            [0., 0., 1., 1.],
        );
        let mut rgba = vec![7; 6 * 2 * 4];
        fill(&mut rgba, [6, 2], 7, [0., 0., 1., 1.], &coarse);
        assert!(rgba[..28].iter().all(|v| *v == 7), "what is traced stays");
        assert_eq!(rgba[28..32], [255, 0, 0, 255]);
        assert_eq!(rgba[32..36], [255, 0, 0, 255]);
        assert_eq!(rgba[36..40], [0, 255, 0, 255]);
    }

    fn lit(power: f32) -> render::Renderer {
        let wall = render::Mesh {
            id: 1,
            positions: vec![[-6., -6., 0.], [6., -6., 0.], [0., 6., 0.]],
            indices: vec![0, 1, 2],
            ..Default::default()
        };
        let scene = render::Scene {
            meshes: vec![wall],
            materials: vec![render::Material::default()],
            ..Default::default()
        };
        let lights = render::Lights {
            environment: [0.05; 3],
            sources: vec![render::Light::Point {
                position: [0., 0., 1.],
                color: [1., 0.8, 0.6],
                intensity: power,
                shadows: true,
            }],
        };
        render::Renderer::with_space(scene, lights, render::ColorSpace::AcesCg).unwrap()
    }

    fn near() -> Shot {
        let mut shot = Shot {
            view: render::View::default(),
            ..shot()
        };
        let settings = &mut shot.settings;
        (settings.width, settings.height, settings.samples) = (12, 8, 4);
        (settings.eye, settings.target) = ([0., 0., 2.], [0.; 3]);
        shot
    }

    #[test]
    fn a_mix_is_shown_like_the_scene_with_other_lights() {
        let shared = Shared::default();
        let mut mix = LightMix::default();
        let capture = Capture {
            shot: near(),
            lamps: vec![Lamp::new(7, bevy::prelude::Vec3::new(1., 0.8, 0.6))],
            mix: mix.clone(),
        };
        let mixed = record(&shared, &mut lit(1.), &capture, 4, |_| {})
            .unwrap()
            .unwrap();
        let shown = || lock(&shared.outbox).picture.take().unwrap().rgba;
        balance(&shared, &mixed, &mix);
        let before = shown();
        let gain = pentimento_ipc::LightGain {
            strength: 3.,
            ..Default::default()
        };
        mix.set_light(7, gain);
        // Another change waits, so that the noise is not taken out of this one.
        lock(&shared.inbox).mix = Some(LightMix::default());
        balance(&shared, &mixed, &mix);
        let after = shown();
        assert!(after.iter().zip(&before).any(|(a, b)| a > b));
        let mut job = near().job(4, render::RenderDevice::Cpu);
        job.settings.denoise = false;
        let frame = lit(3.).render(&job, |_, _| true).unwrap().unwrap();
        let same = after.iter().zip(frame.rgba8().unwrap());
        assert!(same.into_iter().all(|(a, b)| a.abs_diff(b) <= 1));
        // A scene that waits comes before the capture.
        lock(&shared.inbox).capture = Some(None);
        let capture = Capture {
            shot: near(),
            lamps: Vec::new(),
            mix,
        };
        let given_up = capture_lights(&shared, &mut lit(1.), capture);
        assert!(given_up.unwrap().is_none());
    }

    #[test]
    fn a_rough_capture_is_followed_by_all_samples() {
        let shared = Shared::default();
        let mut shot = near();
        shot.settings.samples = 2 * ROUGH;
        let capture = Capture {
            shot,
            lamps: vec![Lamp::new(7, bevy::prelude::Vec3::ONE)],
            mix: LightMix::default(),
        };
        let mut renderer = lit(1.);
        let done = capture_lights(&shared, &mut renderer, capture).unwrap();
        assert_eq!(done.unwrap().progress.samples, 16);
        let outbox = lock(&shared.outbox);
        let ready = Captured {
            share: 1.,
            ready: true,
        };
        assert_eq!(outbox.captured, Some(ready));
        assert_eq!(outbox.progress.as_ref().unwrap().samples, 16);
    }

    #[test]
    fn a_picture_at_rest_wakes_for_another_pass() {
        let shared = Shared::default();
        let mut clock = Clock {
            size: [1, 1],
            device: String::new(),
            spent: Duration::ZERO,
            since: Instant::now(),
        };
        lock(&shared.inbox).pass = Some(TracePass::Depth);
        assert!(wait(&shared, &mut clock, None, true));
        lock(&shared.inbox).shot = Some(near());
        assert!(!wait(&shared, &mut clock, Some(TracePass::Depth), true));
    }
}
