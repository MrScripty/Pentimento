//! Splitting one large computation over the processor's cores.

use std::cell::Cell;
use std::ops::Range;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

/// The most threads for work that nobody waits for.
const CALM: usize = 8;

thread_local! {
    static CALMLY: Cell<bool> = const { Cell::new(false) };
}

/// Threads worth starting for this many steps of `share` or more work each.
pub fn for_work(work: usize, share: usize) -> usize {
    if cfg!(target_arch = "wasm32") || work < share {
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
    if cfg!(target_arch = "wasm32") || work < share {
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
    if cfg!(target_arch = "wasm32") || threads <= 1 || jobs <= 1 {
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

/// What `work` makes of each part of the numbers below `count`, in their order. `share`
/// numbers are worth a thread.
pub(crate) fn parts<T: Send>(
    count: usize,
    share: usize,
    work: impl Fn(Range<u32>) -> T + Sync,
) -> Vec<T> {
    in_order(for_work(count, share), count.div_ceil(share), |part| {
        let range = part * share..((part + 1) * share).min(count);
        work(range.start as u32..range.end as u32)
    })
}

/// A value for each number below `count`. Threads write them where they stay, so that
/// each also takes the memory for its own.
pub(crate) fn each<T: Copy + Default + Send>(
    count: usize,
    work: impl Fn(u32) -> T + Sync,
) -> Vec<T> {
    const SHARE: usize = 1 << 16;
    let mut all = vec![T::default(); count];
    let fill = |(part, values): (usize, &mut [T])| {
        for (i, value) in (part * SHARE..).zip(values) {
            *value = work(i as u32);
        }
    };
    let jobs = all.chunks_mut(SHARE).enumerate();
    let threads = for_work(count, SHARE);
    if threads == 1 {
        jobs.for_each(fill);
        return all;
    }
    let jobs = Mutex::new(jobs);
    let next = || {
        jobs.lock()
            .expect("nothing panics while it is locked")
            .next()
    };
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                while let Some(job) = next() {
                    fill(job);
                }
            });
        }
    });
    all
}

/// All parts in one list. Threads copy them, and take the memory for it.
pub(crate) fn joined<T, P>(parts: &[P]) -> Vec<T>
where
    T: Copy + Default + Send + Sync,
    P: AsRef<[T]> + Sync,
{
    let count = parts.iter().map(|part| part.as_ref().len()).sum();
    let mut all = vec![T::default(); count];
    let threads = for_work(count, 1 << 18);
    std::thread::scope(|scope| {
        let mut rest = &mut all[..];
        for parts in parts.chunks(parts.len().div_ceil(threads).max(1)) {
            let (own, others) =
                rest.split_at_mut(parts.iter().map(|part| part.as_ref().len()).sum());
            rest = others;
            let copy = move || {
                let mut rest = own;
                for part in parts.iter().map(AsRef::as_ref) {
                    let (own, others) = rest.split_at_mut(part.len());
                    own.copy_from_slice(part);
                    rest = others;
                }
            };
            match threads {
                1 => copy(),
                _ => drop(scope.spawn(copy)),
            }
        }
    });
    all
}

/// Whether all numbers below `count` pass.
pub(crate) fn all(count: usize, test: impl Fn(u32) -> bool + Sync) -> bool {
    let parts = parts(count, 1 << 18, |mut range| range.all(&test));
    parts.into_iter().all(|passed| passed)
}

/// Sort numbers. Each thread takes those between two of them.
pub(crate) fn sort(mut numbers: Vec<u64>) -> Vec<u64> {
    const SHARE: usize = 1 << 17;
    let threads = for_work(numbers.len(), SHARE);
    if threads == 1 {
        numbers.sort_unstable();
        return numbers;
    }
    // Every so-many-th number shows how they are spread.
    let step = numbers.len() / (threads * 64);
    let mut sample: Vec<u64> = numbers.iter().step_by(step).copied().collect();
    sample.sort_unstable();
    let limit = |part: usize| sample[part * sample.len() / threads];
    let sorted = in_order(threads, threads, |part| {
        let low = if part == 0 { 0 } else { limit(part) };
        let high = (part + 1 < threads).then(|| limit(part + 1));
        let own = numbers.iter().copied();
        let own = own.filter(|n| *n >= low && high.is_none_or(|high| *n < high));
        let mut own: Vec<u64> = own.collect();
        own.sort_unstable();
        own
    });
    sorted.concat()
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
        assert_eq!(each(100, |i| i as usize * i as usize), expected);
        assert_eq!(parts(10, 4, |range| range.len()), [4, 4, 2]);
        let many = parts(1_000_000, 70_000, |range| range.collect::<Vec<u32>>());
        assert!(joined(&many).into_iter().eq(0..1_000_000));
        assert_eq!(joined(&[vec![1], vec![], vec![2, 3]]), [1, 2, 3]);
        assert!(joined::<u8, Vec<u8>>(&[]).is_empty());
        assert!(all(1 << 19, |i| i < 1 << 19) && !all(1 << 19, |i| i != 400_000));
    }

    #[test]
    fn threads_sort_like_one() {
        let mix = |i: u64| i.wrapping_mul(0x9E37_79B9_7F4A_7C15);
        for wrap in [u64::MAX, 3] {
            let numbers: Vec<u64> = (0..600_000).map(|i| mix(i) % wrap).collect();
            let mut expected = numbers.clone();
            expected.sort_unstable();
            assert!(sort(numbers) == expected);
        }
    }
}
