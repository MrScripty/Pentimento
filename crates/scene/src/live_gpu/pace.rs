//! How much the card is given at a time.
//!
//! Small pieces leave room for the pictures of the screen, large ones are done sooner. How
//! long a piece takes can also depend on others who keep the card busy. Then a smaller
//! piece takes as long as a large one, and only the number of pieces grows.

use std::time::Duration;

/// Time that a piece may take before the next ones get smaller.
const LONG: Duration = Duration::from_millis(6);
/// A piece twice as large counts as free if it takes no more than so many times as long.
const FREE: f32 = 1.4;
/// Pieces of a size after which the sizes next to it are tried again.
const DOUBT: u32 = 8;
/// Weight of the last piece in the time that is remembered.
const FRESH: f32 = 0.3;

/// The size of the next piece, and how long those of each size took.
pub(super) struct Size {
    least: usize,
    most: usize,
    step: usize,
    /// Seconds, for the smallest size and each one twice as large.
    took: Vec<Option<f32>>,
    /// Pieces that took long since the size last changed.
    stayed: u32,
}

impl Size {
    pub(super) fn new(first: usize, most: usize) -> Self {
        let first = first.min(most);
        let least = (first / 16).max(64).next_multiple_of(64).min(most);
        let mut size = Self {
            least,
            most,
            step: 0,
            took: vec![None],
            stayed: 0,
        };
        while size.of(size.took.len() - 1) < most {
            size.took.push(None);
        }
        while size.now() < first {
            size.step += 1;
        }
        size
    }
    fn of(&self, step: usize) -> usize {
        (self.least << step).min(self.most)
    }
    pub(super) fn now(&self) -> usize {
        self.of(self.step)
    }

    /// Learn from a finished piece.
    pub(super) fn learn(&mut self, amount: usize, took: Duration) {
        // The last piece of all can have any size.
        let Some(step) = (0..self.took.len()).find(|step| self.of(*step) == amount) else {
            return;
        };
        let took = took.as_secs_f32();
        let known = self.took[step].get_or_insert(took);
        *known += (took - *known) * FRESH;
        // Those that were on their way when the size changed say nothing about this one.
        if step == self.step {
            self.step = self.next();
            self.stayed = match self.step == step {
                true => self.stayed + 1,
                false => 0,
            };
            if self.stayed >= DOUBT {
                self.stayed = 0;
                // What was learned about them may be over.
                let next_to = step.saturating_sub(1)..(step + 2).min(self.took.len());
                next_to.for_each(|i| self.took[i] = self.took[i].filter(|_| i == step));
            }
        }
    }

    fn next(&self) -> usize {
        let (step, last) = (self.step, self.took.len() - 1);
        let now = self.took[step].unwrap_or_default();
        let long = LONG.as_secs_f32();
        if now < long / 3.0 {
            return (step + 1).min(last);
        }
        if now <= long {
            return step;
        }
        let smaller = step.checked_sub(1);
        let below = smaller.and_then(|smaller| self.took[smaller]);
        // Others make it long if a piece of half the size takes hardly less.
        let is_others = smaller.is_none() || below.is_some_and(|below| now <= below * FREE);
        let above = self.took.get(step + 1).copied();
        match (is_others, above) {
            (true, Some(above)) if above.is_none_or(|above| above <= now * FREE) => step + 1,
            (true, _) => step,
            (false, _) => step - 1,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Sizes after many pieces that take `wait`, and `work` for each 65536 texels.
    fn settled(size: &mut Size, wait: f32, work: f32) -> [usize; 2] {
        let mut seen = [usize::MAX, 0];
        for i in 0..200 {
            let amount = size.now();
            let took = wait + work * amount as f32 / 65536.0;
            size.learn(amount, Duration::from_secs_f32(took / 1000.0));
            if i > 100 {
                seen = [seen[0].min(size.now()), seen[1].max(size.now())];
            }
        }
        seen
    }

    #[test]
    fn a_piece_takes_a_few_milliseconds_on_an_idle_card() {
        let mut size = Size::new(1 << 16, 1 << 19);
        assert_eq!(size.now(), 1 << 16);
        assert_eq!(settled(&mut size, 0.0, 0.1), [1 << 19; 2]);
        let [least, most] = settled(&mut size, 0.0, 40.0);
        assert!(least >= 4096 && most <= 16384, "{least} to {most}");
    }

    #[test]
    fn pieces_do_not_shrink_for_others_who_keep_the_card_busy() {
        let mut size = Size::new(1 << 16, 1 << 19);
        let [least, _] = settled(&mut size, 40.0, 4.0);
        assert!(least >= 1 << 17, "{least}");
        // They are small again as soon as that helps.
        let [_, most] = settled(&mut size, 0.0, 20.0);
        assert!(most <= 1 << 15, "{most}");
    }

    #[test]
    fn odd_sizes_and_small_limits_are_kept() {
        let mut size = Size::new(1 << 16, 100);
        assert_eq!(size.now(), 100);
        size.learn(37, Duration::from_secs(1));
        assert_eq!(size.now(), 100, "a rest of another size says nothing");
        size.learn(100, Duration::from_secs(1));
        assert_eq!(size.now(), 64);
        let mut size = Size::new(1 << 16, 200_000);
        assert_eq!(settled(&mut size, 0.0, 0.1), [200_000; 2]);
    }
}
