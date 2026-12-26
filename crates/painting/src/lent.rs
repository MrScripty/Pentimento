//! A value that its owner may lend to other threads and still change at any time.
//!
//! Layers are too large to copy for every look at them. A reader gets a [`Loan`] and
//! looks at the value in short glances. When the owner is about to change it, all
//! loans end: the owner waits for the glances of that moment, never longer.

use std::ops::{Deref, DerefMut};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Weak};

/// All loans between two changes of the value.
#[derive(Default)]
struct Loans {
    over: AtomicBool,
    glances: AtomicUsize,
}

/// Counted before anything is looked at, so that the owner knows when all are done.
struct Glance<'a>(&'a AtomicUsize);
impl<'a> Glance<'a> {
    fn new(glances: &'a AtomicUsize) -> Self {
        glances.fetch_add(1, Ordering::SeqCst);
        Self(glances)
    }
}
impl Drop for Glance<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

pub struct Lent<T> {
    value: Arc<T>,
    loans: Arc<Loans>,
    changes: u64,
}

pub struct Loan<T> {
    value: Weak<T>,
    loans: Arc<Loans>,
}

impl<T> Clone for Loan<T> {
    fn clone(&self) -> Self {
        Self {
            value: self.value.clone(),
            loans: self.loans.clone(),
        }
    }
}

impl<T> Lent<T> {
    pub fn new(value: T) -> Self {
        Self {
            value: Arc::new(value),
            loans: Arc::default(),
            changes: 0,
        }
    }
    /// Grows with every change that anybody could see.
    pub fn changes(&self) -> u64 {
        self.changes
    }
    pub fn lend(&self) -> Loan<T> {
        Loan {
            value: Arc::downgrade(&self.value),
            loans: self.loans.clone(),
        }
    }
}

impl<T> Deref for Lent<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.value
    }
}

impl<T: Clone> Lent<T> {
    /// The value for work that nobody can see. This ends all loans, too.
    pub fn quietly(&mut self) -> &mut T {
        if Arc::weak_count(&self.value) > 0 {
            self.loans.over.store(true, Ordering::SeqCst);
            while self.loans.glances.load(Ordering::SeqCst) > 0 {
                std::thread::yield_now();
            }
            self.loans = Arc::default();
        }
        // A glance that begins now finds its loan over before it touches the value.
        // So this is the only reference, and nothing is copied.
        Arc::make_mut(&mut self.value)
    }
}

/// Ends all loans. Work that changes a lot takes one reference and keeps it.
impl<T: Clone> DerefMut for Lent<T> {
    fn deref_mut(&mut self) -> &mut T {
        self.changes += 1;
        self.quietly()
    }
}

impl<T> Loan<T> {
    /// Look at the value for a moment. `None` once it has changed.
    pub fn glance<R>(&self, look: impl FnOnce(&T) -> R) -> Option<R> {
        let over = || self.loans.over.load(Ordering::SeqCst);
        // Whoever comes after the end must not keep the owner waiting.
        if over() {
            return None;
        }
        let _glance = Glance::new(&self.loans.glances);
        // Without this second look, the owner could have counted before.
        if over() {
            return None;
        }
        let value = self.value.upgrade()?;
        let seen = look(&value);
        drop(value);
        Some(seen)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn a_loan_ends_with_the_first_change_and_nothing_is_copied() {
        let mut own = Lent::new(vec![1, 2, 3]);
        let place = own.as_ptr();
        let loan = own.lend();
        assert_eq!(loan.glance(Vec::len), Some(3));
        own.push(4);
        own[0] = 7;
        assert_eq!(loan.glance(Vec::len), None);
        assert_eq!(own.lend().glance(|v| v.clone()), Some(vec![7, 2, 3, 4]));
        // Growing may move the numbers; changing them in place does not.
        let mut own = Lent::new(vec![1, 2, 3]);
        assert_ne!(own.as_ptr(), place);
        let (place, _loan) = (own.as_ptr(), own.lend());
        own[1] = 5;
        assert_eq!(own.as_ptr(), place);
        assert_eq!(own.changes(), 1);
        let loan = own.lend();
        own.quietly().shrink_to_fit();
        assert_eq!((own.changes(), loan.glance(Vec::len)), (1, None));
    }

    /// A value that must stay where it is.
    struct Single(usize);
    impl Clone for Single {
        fn clone(&self) -> Self {
            panic!("the value was copied");
        }
    }

    #[test]
    fn readers_that_keep_asking_never_make_the_owner_copy() {
        let mut own = Lent::new(Single(0));
        let newest = std::sync::Mutex::new(own.lend());
        let finished = AtomicBool::new(false);
        std::thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| {
                    let mut last = 0;
                    while !finished.load(Ordering::Relaxed) {
                        let loan = newest.lock().unwrap().clone();
                        for _ in 0..50 {
                            if let Some(seen) = loan.glance(|v| v.0) {
                                assert!(seen >= last);
                                last = seen;
                            }
                        }
                    }
                });
            }
            let ended = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                for turn in 1..20_000 {
                    own.0 = turn;
                    *newest.lock().unwrap() = own.lend();
                }
            }));
            finished.store(true, Ordering::Relaxed);
            assert!(ended.is_ok());
        });
        assert_eq!(own.0, 19_999);
    }

    #[test]
    fn the_owner_waits_for_a_glance_in_progress() {
        let mut own = Lent::new(vec![1; 1000]);
        let loan = own.lend();
        let (sender, begun) = std::sync::mpsc::channel();
        std::thread::scope(|scope| {
            let reader = scope.spawn(move || {
                loan.glance(|v| {
                    sender.send(()).unwrap();
                    std::thread::sleep(Duration::from_millis(20));
                    v.iter().sum::<i32>()
                })
            });
            begun.recv().unwrap();
            own.fill(2);
            assert_eq!(reader.join().unwrap(), Some(1000));
        });
        assert_eq!(own.iter().sum::<i32>(), 2000);
    }
}
