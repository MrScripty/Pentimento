//! Traces the view on a thread of its own.
//!
//! The editor leaves the newest scene, light and camera in an inbox and goes on. The
//! worker takes what is there, drops the picture it was at, and starts with a coarse one
//! that is ready at once. Threads of its own keep the shared ones free for the editor.
use crate::export::tracer::{Lighting, Snapshot};
use pentimento_ipc::{TraceDevice, TracePhase, TraceProgress};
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

    fn job(&self, samples: u32, device: render::RenderDevice) -> render::Job {
        let mut settings = self.settings.clone();
        settings.samples = samples;
        render::Job {
            settings,
            view: self.view,
            device,
            ..Default::default()
        }
    }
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
    light: Option<(Lighting, render::RenderSettings)>,
    shot: Option<Shot>,
    paused: bool,
    stop: bool,
}

#[derive(Default)]
struct Outbox {
    picture: Option<Picture>,
    progress: Option<TraceProgress>,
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
            inbox.light = None;
        });
    }

    pub fn light(&self, light: Lighting, settings: render::RenderSettings) {
        self.put(|inbox| inbox.light = Some((light, settings)));
    }

    pub fn shot(&self, shot: Shot) {
        self.put(|inbox| inbox.shot = Some(shot));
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
        if inbox.stop || inbox.scene.is_some() || inbox.light.is_some() {
            return Some(Interruption::Scene);
        }
        inbox.shot.is_some().then_some(Interruption::View)
    }

    fn is_paused(&self) -> bool {
        lock(&self.inbox).paused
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

fn run(shared: &Shared, threads: &rayon::ThreadPool) {
    let mut renderer: Option<render::Renderer> = None;
    let mut shot: Option<Shot> = None;
    loop {
        let (scene, light, next) = {
            let mut inbox = lock(&shared.inbox);
            loop {
                if inbox.stop {
                    return;
                }
                if inbox.scene.is_some() || inbox.light.is_some() || inbox.shot.is_some() {
                    break;
                }
                inbox = shared
                    .wake
                    .wait(inbox)
                    .unwrap_or_else(PoisonError::into_inner);
            }
            (inbox.scene.take(), inbox.light.take(), inbox.shot.take())
        };
        if let Some(scene) = scene {
            // Two large scenes at a time may not fit into memory.
            drop(renderer.take());
            shared.report(TraceProgress {
                phase: TracePhase::Preparing,
                ..Default::default()
            });
            match threads.install(|| scene.renderer()) {
                Ok(ready) => renderer = Some(ready),
                Err(message) => shared.report(failed(message)),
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
        shot = next.or(shot);
        if let (Some(renderer), Some(shot)) = (&mut renderer, &shot)
            && let Err(message) = threads.install(|| trace(shared, renderer, shot))
        {
            shared.report(failed(message));
        }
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
        let device = device(shot.device);
        let Some(frame) = renderer.render(&coarse.job(1, device), |_, _| !interrupted())? else {
            return Ok(());
        };
        clock.device = frame.report.device.clone();
        let picture = Picture {
            shot: shot.number,
            size: frame.report.size,
            rgba: frame.rgba8()?,
            place: coarse.place,
        };
        last = Some((picture.size, picture.rgba.clone(), picture.place));
        shared.show(picture, clock.progress(TracePhase::Tracing, 0));
        shown.set(true);
        if started.elapsed() * factor * factor < NOTICED {
            break;
        }
    }
    match shot.device {
        TraceDevice::Cpu => refine(shared, renderer, shot, &mut clock, last, &interrupted),
        TraceDevice::Gpu => repeat(shared, renderer, shot, &mut clock, &interrupted),
    }
}

fn device(of: TraceDevice) -> render::RenderDevice {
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
    let job = shot.job(shot.settings.samples, render::RenderDevice::Cpu);
    let mut picture = renderer.progressive(&job, "traced view")?;
    let mut rest = REST;
    loop {
        let shown = Instant::now();
        let mut tile = None;
        let whole = picture.progress().samples;
        picture.advance(u32::MAX, |now| {
            // A tile that is given up is traced again, so stop between two of them.
            let between = tile.replace(now.next_pixel) != Some(now.next_pixel);
            let due = shown.elapsed() > rest || now.samples > whole && now.samples <= 4;
            !(interrupted() || between && (due || shared.is_paused()))
        })?;
        if interrupted() {
            return Ok(());
        }
        let now = picture.progress();
        let started = Instant::now();
        let frame = picture.cleaned_preview()?;
        let mut rgba = frame.rgba8()?;
        if now.samples == 0
            && let Some(coarse) = &coarse
        {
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
        if now.complete {
            return Ok(());
        }
        if phase == TracePhase::Paused && !wait(shared, clock) {
            return Ok(());
        }
    }
}

/// The graphics card renders whole pictures so far. Each has twice the samples of the
/// one before, so all of them together take twice the time of the last.
fn repeat(
    shared: &Shared,
    renderer: &mut render::Renderer,
    shot: &Shot,
    clock: &mut Clock,
    interrupted: &dyn Fn() -> bool,
) -> Result<(), String> {
    let mut samples = 1;
    loop {
        let job = shot.job(samples, render::RenderDevice::Gpu);
        let Some(frame) = renderer.render(&job, |_, _| !interrupted())? else {
            return Ok(());
        };
        clock.device = frame.report.device.clone();
        let complete = samples == shot.settings.samples;
        let phase = match (complete, shared.is_paused()) {
            (true, _) => TracePhase::Done,
            (_, true) => TracePhase::Paused,
            _ => TracePhase::Tracing,
        };
        shared.show(
            Picture {
                shot: shot.number,
                size: clock.size,
                rgba: frame.rgba8()?,
                place: shot.share(),
            },
            clock.progress(phase, samples),
        );
        if complete || phase == TracePhase::Paused && !wait(shared, clock) {
            return Ok(());
        }
        samples = samples.saturating_mul(2).min(shot.settings.samples);
    }
}

/// Rest until the picture goes on. False if there is something else to do first.
fn wait(shared: &Shared, clock: &mut Clock) -> bool {
    clock.spent += clock.since.elapsed();
    let mut inbox = lock(&shared.inbox);
    while inbox.paused {
        if inbox.stop || inbox.scene.is_some() || inbox.light.is_some() || inbox.shot.is_some() {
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
    for (i, pixel) in rgba.chunks_exact_mut(4).enumerate().skip(from) {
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
}
