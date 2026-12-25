//! Splitting one large computation over the processor's cores.

use std::cell::Cell;
use std::sync::atomic::{AtomicUsize, Ordering};

/// The most threads for work that nobody waits for.
const CALM: usize = 8;

thread_local! {
    static CALMLY: Cell<bool> = const { Cell::new(false) };
}

/// Threads worth starting for this many steps of `share` or more work each.
pub fn for_work(work: usize, share: usize) -> usize {
    if work < share {
        return 1;
    }
    std::thread::available_parallelism()
        .map_or(1, |n| n.get())
        .min(work / share + 1)
        .min(8)
}

/// Threads for a whole layer that someone waits for, away from the main thread. What
/// draws the interface keeps a few cores, and most of them after [`calmly`].
pub fn for_layers(work: usize, share: usize) -> usize {
    if work < share {
        return 1;
    }
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
    let most = if CALMLY.get() { CALM } else { 24 };
    (cores.saturating_sub(4))
        .clamp(cores.min(8), 24)
        .min(most)
        .min(work / share + 1)
}

/// From now on, layers worked out by this thread take fewer cores: nobody waits for
/// them, and the next frame should.
pub fn calmly() {
    CALMLY.set(true);
}

/// Fill long rows of values band by band, several bands at a time. Every band gets
/// its number and `size` values, the last one what is left.
pub fn in_bands<T: Send>(
    threads: usize,
    values: &mut [T],
    size: usize,
    fill: impl Fn(usize, &mut [T]) + Sync,
) {
    let bands: Vec<_> = values
        .chunks_mut(size.max(1))
        .map(std::sync::Mutex::new)
        .collect();
    in_order(threads, bands.len(), |i| {
        // Each band belongs to the one thread that took its number.
        fill(i, &mut bands[i].lock().unwrap_or_else(|e| e.into_inner()));
    });
}

/// The results of numbered jobs, in their order whatever the threads do.
pub fn in_order<T: Send>(threads: usize, jobs: usize, work: impl Fn(usize) -> T + Sync) -> Vec<T> {
    if threads <= 1 || jobs <= 1 {
        return (0..jobs).map(work).collect();
    }
    let next = AtomicUsize::new(0);
    let mut done: Vec<(usize, T)> = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..threads.min(jobs))
            .map(|_| {
                scope.spawn(|| {
                    let mut done = Vec::new();
                    loop {
                        let job = next.fetch_add(1, Ordering::Relaxed);
                        if job >= jobs {
                            break done;
                        }
                        done.push((job, work(job)));
                    }
                })
            })
            .collect();
        workers
            .into_iter()
            .flat_map(|w| w.join().expect("painting worker panicked"))
            .collect()
    });
    done.sort_unstable_by_key(|(job, _)| *job);
    done.into_iter().map(|(_, result)| result).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calm_work_leaves_cores_to_others_and_only_on_its_own_thread() {
        let count = || for_layers(1 << 30, 1);
        let before = count();
        let calm = std::thread::spawn(move || {
            calmly();
            for_layers(1 << 30, 1)
        });
        assert_eq!(calm.join().unwrap(), before.min(CALM));
        assert_eq!(count(), before);
    }

    #[test]
    fn results_keep_the_order_of_their_jobs() {
        let expected: Vec<_> = (0..100).map(|i| i * i).collect();
        assert_eq!(in_order(4, 100, |i| i * i), expected);
        assert_eq!(in_order(1, 100, |i| i * i), expected);
        assert!(in_order(4, 0, |i| i).is_empty());
        assert_eq!(for_work(10, 100), 1);
    }
}
