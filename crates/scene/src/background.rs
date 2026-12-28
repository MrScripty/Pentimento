//! Run independent work on a native thread, or locally in a single-threaded browser.

use std::sync::Mutex;
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use web_time::Instant;

/// Start work that can send its result without waiting for another thread.
/// The non-threaded WebAssembly host polls the same result on its next frame.
/// Do not use this for bounded queues or jobs that wait for the caller.
pub(crate) fn start(
    name: &'static str,
    work: impl FnOnce() + Send + 'static,
) -> std::io::Result<()> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        std::thread::Builder::new()
            .name(name.into())
            .spawn(work)
            .map(drop)
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = name;
        work();
        Ok(())
    }
}

/// Work in the background and the way its result comes back. Dropping it means that
/// nobody waits for the result any more.
pub(crate) struct Job<T> {
    /// What the user reads, such as "Subdividing".
    pub title: &'static str,
    started: Instant,
    result: Mutex<Receiver<T>>,
}

impl<T: Send + 'static> Job<T> {
    pub fn start(title: &'static str, work: impl FnOnce() -> T + Send + 'static) -> Self {
        let (sender, result) = channel();
        let work = move || {
            let _ = sender.send(work());
        };
        if let Err(error) = start("large object", work) {
            // The closed channel tells whoever waits that there is no result.
            bevy::log::error!("Cannot start a thread: {error}");
        }
        Self {
            title,
            started: Instant::now(),
            result: Mutex::new(result),
        }
    }

    /// The result, if it is there. `Err` if the work ended without one.
    pub fn poll(&self) -> Result<Option<T>, Stopped> {
        let result = self.result.lock().expect("only this thread receives");
        match result.try_recv() {
            Ok(result) => Ok(Some(result)),
            Err(TryRecvError::Empty) => Ok(None),
            Err(TryRecvError::Disconnected) => Err(Stopped),
        }
    }
    /// Stand still until the result is there.
    pub fn wait(&self) -> Result<T, Stopped> {
        let result = self.result.lock().expect("only this thread receives");
        result.recv().map_err(|_| Stopped)
    }
    pub fn seconds(&self) -> f32 {
        self.started.elapsed().as_secs_f32()
    }
    /// One line about it. Quick work is not worth one.
    pub fn describe(&self) -> Option<String> {
        let seconds = self.seconds();
        (seconds > 0.4).then(|| match seconds as u32 {
            0 => format!("{}...", self.title),
            seconds => format!("{}... {seconds} s", self.title),
        })
    }
}

/// A thread ended without a result, which only a mistake in this program does.
#[derive(Debug)]
pub(crate) struct Stopped;

impl std::fmt::Display for Stopped {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("This operation stopped unexpectedly. The object is unchanged.")
    }
}

/// Free something large without making the frame wait.
pub(crate) fn discard<T: Send + 'static>(value: T) {
    let _ = start("discard", move || drop(value));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn results_arrive_and_a_panic_is_no_deadlock() {
        assert_eq!(Job::start("Counting", || 1 + 1).wait().unwrap(), 2);
        let broken: Job<u32> = Job::start("Failing", || panic!("on purpose"));
        assert!(broken.wait().is_err());
        let (release, wait) = channel::<()>();
        let slow = Job::start("Waiting", move || wait.recv().is_ok());
        assert!(slow.poll().unwrap().is_none());
        assert!(slow.describe().is_none());
        release.send(()).unwrap();
        assert!(slow.wait().unwrap());
    }
}
