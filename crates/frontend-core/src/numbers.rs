//! Numbers on a bar: how far a value has travelled, and how it is written.

/// What a slider offers. A power above 1 gives small values more of the bar.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Range {
    pub min: f32,
    pub max: f32,
    pub step: f32,
    pub power: f32,
}

impl Range {
    pub fn new(min: f32, max: f32, step: f32) -> Self {
        Self {
            min,
            max,
            step,
            power: 1.0,
        }
    }
    pub fn power(self, power: f32) -> Self {
        Self { power, ..self }
    }

    /// Part of the bar that a value fills.
    pub fn travel(&self, value: f32) -> f32 {
        if self.max <= self.min {
            return 0.0;
        }
        let share = (value - self.min) / (self.max - self.min);
        share.clamp(0.0, 1.0).powf(1.0 / self.power)
    }
    /// The value at a part of the bar, on a step.
    pub fn at(&self, travel: f32) -> f32 {
        let share = travel.clamp(0.0, 1.0).powf(self.power);
        self.snap(self.min + (self.max - self.min) * share)
    }

    /// Digits after the point that the steps need.
    pub fn places(&self) -> usize {
        let step = self.step.to_string();
        step.split_once('.').map_or(0, |(_, digits)| digits.len())
    }
    /// The closest value on a step and within the limits.
    pub fn snap(&self, value: f32) -> f32 {
        // The step as it was written; its closest `f32` would add up errors.
        let step: f64 = self.step.to_string().parse().unwrap_or(1.0);
        let on_step = (f64::from(value) / step).round() * step;
        let kept = on_step.clamp(self.min.into(), self.max.into());
        // Limits may lie between two steps, hence one digit more.
        let scale = 10f64.powi(self.places() as i32 + 1);
        ((kept * scale).round() / scale) as f32
    }
    /// The value some steps further. On a stretched bar one step at the small end is
    /// finer than one step of travel, so a step grows with the value there.
    pub fn nudge(&self, value: f32, steps: f32) -> f32 {
        let by = if self.power == 1.0 {
            steps * self.step
        } else {
            steps.signum() * self.step.max(value * 0.02 * steps.abs())
        };
        self.snap(value + by)
    }

    /// The number as shown: no more digits than the steps need, and no idle zeros.
    pub fn text(&self, value: f32) -> String {
        plain(value, self.places())
    }
    /// A typed number within the limits. A decimal comma is understood.
    pub fn typed(&self, text: &str) -> Option<f32> {
        let value: f32 = text.trim().replace(',', ".").parse().ok()?;
        value.is_finite().then(|| value.clamp(self.min, self.max))
    }
}

/// A number with at most this many digits after the point and no idle zeros.
pub fn plain(value: f32, places: usize) -> String {
    let text = format!("{value:.places$}");
    let text = if text.contains('.') {
        text.trim_end_matches('0').trim_end_matches('.')
    } else {
        &text
    };
    if text == "-0" { "0" } else { text }.into()
}

/// A count with commas between its thousands.
pub fn grouped(count: u64) -> String {
    let digits = count.to_string();
    let mut text = String::with_capacity(digits.len() * 4 / 3);
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            text.push(',');
        }
        text.push(digit);
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stretched_bar_gives_small_values_more_room_and_reaches_both_ends() {
        let size = Range::new(1.0, 512.0, 0.1).power(2.5);
        assert_eq!(size.at(0.0), 1.0);
        assert_eq!(size.at(1.0), 512.0);
        assert!(size.at(0.5) < 100.0);
        for value in [1.0, 7.3, 90.0, 512.0] {
            assert_eq!(size.at(size.travel(value)), value);
        }
        let straight = Range::new(0.0, 100.0, 1.0);
        assert_eq!(straight.at(0.254), 25.0);
        assert_eq!(straight.travel(400.0), 1.0, "outside stays on the bar");
        assert_eq!(Range::new(3.0, 3.0, 1.0).travel(3.0), 0.0);
    }

    #[test]
    fn values_land_on_steps_and_are_written_with_the_digits_these_need() {
        let fine = Range::new(0.0, 10.0, 0.01);
        assert_eq!(fine.snap(0.123_456), 0.12);
        assert_eq!(fine.text(0.3), "0.3");
        assert_eq!(fine.text(2.0), "2");
        assert_eq!(Range::new(-5.0, 5.0, 0.001).snap(1.234_56), 1.235);
        assert_eq!(Range::new(0.0, 100_000.0, 1.0).text(5_012.0), "5012");
        let quarter = Range::new(0.0, 4.0, 0.25);
        assert_eq!(quarter.snap(1.3), 1.25);
        assert_eq!(quarter.text(1.25), "1.25");
        assert_eq!(plain(-0.001, 2), "0");
        assert_eq!(plain(100.0, 0), "100");
    }

    #[test]
    fn keys_move_by_steps_that_grow_on_a_stretched_bar() {
        let straight = Range::new(0.0, 1.0, 0.01);
        assert_eq!(straight.nudge(0.5, 1.0), 0.51);
        assert_eq!(straight.nudge(0.5, -10.0), 0.4);
        assert_eq!(straight.nudge(1.0, 1.0), 1.0);
        let stretched = Range::new(0.0, 1000.0, 1.0).power(4.0);
        assert_eq!(stretched.nudge(5.0, 1.0), 6.0);
        assert_eq!(stretched.nudge(500.0, 1.0), 510.0);
    }

    #[test]
    fn typed_numbers_stay_within_the_limits_and_nonsense_is_refused() {
        let range = Range::new(0.0, 10.0, 0.1);
        assert_eq!(range.typed(" 2,5 "), Some(2.5));
        assert_eq!(range.typed("400"), Some(10.0));
        assert_eq!(range.typed("NaN"), None);
        assert_eq!(range.typed("wide"), None);
    }

    #[test]
    fn long_counts_are_grouped() {
        assert_eq!(grouped(5), "5");
        assert_eq!(grouped(123), "123");
        assert_eq!(grouped(5_012_480), "5,012,480");
    }
}
