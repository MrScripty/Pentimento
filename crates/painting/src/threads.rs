//! Splitting one large computation over the processor's cores.

use std::sync::atomic::{AtomicUsize, Ordering};

/// Threads worth starting for this many steps of `share` or more work each.
pub(crate) fn for_work(work: usize, share: usize) -> usize {
    if work < share {
        return 1;
    }
    std::thread::available_parallelism()
        .map_or(1, |n| n.get())
        .min(work / share + 1)
        .min(8)
}

/// The results of numbered jobs, in their order whatever the threads do.
pub(crate) fn in_order<T: Send>(
    threads: usize,
    jobs: usize,
    work: impl Fn(usize) -> T + Sync,
) -> Vec<T> {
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
    fn results_keep_the_order_of_their_jobs() {
        let expected: Vec<_> = (0..100).map(|i| i * i).collect();
        assert_eq!(in_order(4, 100, |i| i * i), expected);
        assert_eq!(in_order(1, 100, |i| i * i), expected);
        assert!(in_order(4, 0, |i| i).is_empty());
        assert_eq!(for_work(10, 100), 1);
    }
}
