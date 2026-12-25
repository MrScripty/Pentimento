//! A value that its owner may lend to other threads and still change at any time.
//!
//! Layers are too large to copy for every look at them. A reader gets a [`Loan`] and
//! looks at the value in short glances. When the owner is about to change it, all
//! loans end: the owner waits for the glances of that moment, never longer.

use std::ops::{Deref, DerefMut};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Weak};

pub struct Lent<T> {
    value: Arc<T>,
    over: Arc<AtomicBool>,
}

pub struct Loan<T> {
    value: Weak<T>,
    over: Arc<AtomicBool>,
}

impl<T> Clone for Loan<T> {
    fn clone(&self) -> Self {
        Self {
            value: self.value.clone(),
            over: self.over.clone(),
        }
    }
}

impl<T> Lent<T> {
    pub fn new(value: T) -> Self {
        Self {
            value: Arc::new(value),
            over: Arc::default(),
        }
    }
    pub fn lend(&self) -> Loan<T> {
        Loan {
            value: Arc::downgrade(&self.value),
            over: self.over.clone(),
        }
    }
}

impl<T> Deref for Lent<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.value
    }
}

/// Ends all loans. Work that changes a lot takes one reference and keeps it.
impl<T: Clone> DerefMut for Lent<T> {
    fn deref_mut(&mut self) -> &mut T {
        if Arc::weak_count(&self.value) > 0 || Arc::strong_count(&self.value) > 1 {
            self.over.store(true, Ordering::SeqCst);
            while Arc::strong_count(&self.value) > 1 {
                std::thread::yield_now();
            }
            self.over = Arc::default();
        }
        // With all loans over, this copies nothing.
        Arc::make_mut(&mut self.value)
    }
}

impl<T> Loan<T> {
    /// Look at the value for a moment. `None` once it has changed.
    pub fn glance<R>(&self, look: impl FnOnce(&T) -> R) -> Option<R> {
        let value = self.value.upgrade()?;
        // Whoever comes after this flag must not keep the owner waiting.
        (!self.over.load(Ordering::SeqCst)).then(|| look(&value))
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
