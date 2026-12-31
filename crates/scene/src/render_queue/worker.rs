//! The thread of the job that runs.
use pentimento_ipc::QueuedPhase;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError, mpsc};
use std::time::{Duration, Instant};

/// Tells how much is done of how much. False if the work is to end.
pub(crate) type Progress<'a> = &'a mut dyn FnMut(usize, usize) -> bool;

/// Gives what was saved, or nothing if it was given up.
type Output = Result<Option<String>, String>;
pub(crate) type Work = Box<dyn FnOnce(Progress) -> Output + Send>;

#[derive(Default)]
struct Shared {
    done: AtomicUsize,
    all: AtomicUsize,
    cancelled: AtomicBool,
    pause: Mutex<Pause>,
    wake: Condvar,
}

#[derive(Default)]
struct Pause {
    paused: bool,
    since: Option<Instant>,
    /// Time that earlier pauses took.
    spent: Duration,
}

impl Shared {
    fn pause(&self) -> std::sync::MutexGuard<'_, Pause> {
        self.pause.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn progress(&self, done: usize, all: usize) -> bool {
        self.done.store(done, Ordering::Relaxed);
        self.all.store(all, Ordering::Relaxed);
        let cancelled = || self.cancelled.load(Ordering::Relaxed);
        let mut pause = self.pause();
        while pause.paused && !cancelled() {
            pause = self
                .wake
                .wait(pause)
                .unwrap_or_else(PoisonError::into_inner);
        }
        !cancelled()
    }
}

pub(super) struct Running {
    shared: Arc<Shared>,
    output: Mutex<mpsc::Receiver<Output>>,
    since: Instant,
}

impl Running {
    pub fn begin(work: Work) -> Result<Self, String> {
        // The other half is for the editor.
        let cores = std::thread::available_parallelism().map_or(2, usize::from);
        let threads = rayon::ThreadPoolBuilder::new()
            .num_threads((cores / 2).max(1))
            .thread_name(|i| format!("queue {i}"))
            .build()
            .map_err(|e| format!("The queue cannot start: {e}"))?;
        let shared = Arc::new(Shared::default());
        let (sender, output) = mpsc::channel();
        let told = shared.clone();
        std::thread::Builder::new()
            .name("render queue".into())
            .spawn(move || {
                let result = threads.install(|| work(&mut |done, all| told.progress(done, all)));
                // The editor may have ended.
                let _ = sender.send(result);
            })
            .map_err(|e| format!("The queue cannot start: {e}"))?;
        Ok(Self {
            shared,
            output: Mutex::new(output),
            since: Instant::now(),
        })
    }

    pub fn pause(&self, paused: bool) {
        let mut pause = self.shared.pause();
        if paused != pause.paused {
            pause.paused = paused;
            if paused {
                pause.since = Some(Instant::now());
            } else if let Some(since) = pause.since.take() {
                pause.spent += since.elapsed();
            }
        }
        self.shared.wake.notify_all();
    }

    pub fn cancel(&self) {
        // Under the lock, so that work that is about to rest does not miss it.
        let _pause = self.shared.pause();
        self.shared.cancelled.store(true, Ordering::Relaxed);
        self.shared.wake.notify_all();
    }

    /// The end of the work, once it is there.
    pub fn result(&self) -> Option<Output> {
        match self
            .output
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .try_recv()
        {
            Ok(output) => Some(output),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => {
                Some(Err("The job ended unexpectedly.".into()))
            }
        }
    }

    pub fn phase(&self) -> QueuedPhase {
        let pause = self.shared.pause();
        let rested = pause.spent + pause.since.map_or(Duration::ZERO, |since| since.elapsed());
        let seconds = self.since.elapsed().saturating_sub(rested).as_secs_f32();
        let all = self.shared.all.load(Ordering::Relaxed);
        let done = self.shared.done.load(Ordering::Relaxed);
        let share = (done as f32 / all.max(1) as f32).min(1.);
        // Whole numbers, so that the interface is not told of every frame.
        let share = (share * 1000.).floor() / 1000.;
        QueuedPhase::Running {
            share,
            seconds: seconds.floor(),
            left: (share > 0.02).then(|| (seconds * (1. - share) / share).ceil()),
        }
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.cancel();
    }
}
