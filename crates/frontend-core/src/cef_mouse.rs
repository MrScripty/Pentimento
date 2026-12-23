//! CEF mouse conversion without requiring a CEF runtime for its tests.

use pentimento_ipc::MouseButton;
use std::time::{Duration, Instant};

/// Longest pause between the presses of a double click, and how far apart they
/// may land. Winit reports neither, and off-screen CEF counts nothing itself.
const REPEAT_TIME: Duration = Duration::from_millis(500);
const REPEAT_DISTANCE: f32 = 4.0;

/// Button state CEF expects its host to supply with every mouse event: how many
/// clicks a press continues, and which buttons are held while moving. Without
/// them, text cannot be selected by double click or by dragging.
#[derive(Default)]
pub struct CefMouseButtons {
    held: u32,
    clicks: i32,
    last: Option<(MouseButton, f32, f32, Instant)>,
}

impl CefMouseButtons {
    /// CEF event flags of the held buttons.
    pub fn modifiers(&self) -> u32 {
        self.held
    }

    /// Record a press and return its click count: 1, 2 for a double click, or 3.
    pub fn press(&mut self, button: MouseButton, x: f32, y: f32, now: Instant) -> i32 {
        let repeated = self.last.is_some_and(|(previous, px, py, at)| {
            previous == button
                && now.saturating_duration_since(at) <= REPEAT_TIME
                && (x - px).abs().max((y - py).abs()) <= REPEAT_DISTANCE
        });
        self.clicks = if repeated { self.clicks % 3 + 1 } else { 1 };
        self.last = Some((button, x, y, now));
        self.held |= flag(button);
        self.clicks
    }

    /// Record a release and return the click count of its press.
    pub fn release(&mut self, button: MouseButton) -> i32 {
        self.held &= !flag(button);
        self.clicks.max(1)
    }
}

/// `cef_event_flags_t` bits of a mouse button.
fn flag(button: MouseButton) -> u32 {
    match button {
        MouseButton::Left => 1 << 4,
        MouseButton::Middle => 1 << 5,
        MouseButton::Right => 1 << 6,
    }
}

/// Convert Pentimento's routed wheel pixels to CEF's native wheel convention.
/// The input router preserves native horizontal direction but negates vertical
/// motion for DOM-style deltaY (positive means down). CEF expects positive up.
/// See the official cefclient Linux OSR `ScrollEvent` implementation:
/// https://github.com/chromiumembedded/cef/blob/master/tests/cefclient/browser/browser_window_osr_gtk.cc
pub fn wheel_deltas(delta_x: f32, delta_y: f32) -> (i32, i32) {
    (delta_x as i32, (-delta_y) as i32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quick_presses_in_one_place_count_up_and_others_start_over() {
        let mut mouse = CefMouseButtons::default();
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let left = MouseButton::Left;
        assert_eq!(mouse.press(left, 10., 10., at(0)), 1);
        assert_eq!(mouse.release(left), 1);
        assert_eq!(mouse.press(left, 11., 10., at(200)), 2);
        assert_eq!(mouse.release(left), 2);
        assert_eq!(mouse.press(left, 10., 11., at(400)), 3);
        assert_eq!(
            mouse.press(left, 10., 10., at(600)),
            1,
            "a fourth starts over"
        );
        assert_eq!(mouse.press(left, 10., 10., at(1200)), 1, "too late");
        assert_eq!(mouse.press(left, 30., 10., at(1300)), 1, "elsewhere");
        assert_eq!(mouse.press(MouseButton::Right, 30., 10., at(1400)), 1);
    }

    #[test]
    fn moves_report_exactly_the_held_buttons() {
        let mut mouse = CefMouseButtons::default();
        let now = Instant::now();
        assert_eq!(mouse.modifiers(), 0);
        mouse.press(MouseButton::Left, 0., 0., now);
        mouse.press(MouseButton::Right, 0., 0., now);
        assert_eq!(mouse.modifiers(), 16 | 64);
        mouse.release(MouseButton::Left);
        assert_eq!(mouse.modifiers(), 64);
        mouse.release(MouseButton::Right);
        assert_eq!(mouse.modifiers(), 0);
    }

    #[test]
    fn vertical_wheel_matches_cef_linux_osr_directions() {
        // X11 button 5 is Winit y=-1; the router scales by 40 and negates.
        assert_eq!(wheel_deltas(0.0, 40.0), (0, -40)); // down
        assert_eq!(wheel_deltas(0.0, -40.0), (0, 40)); // up
    }

    #[test]
    fn horizontal_direction_and_pixel_magnitude_are_preserved() {
        assert_eq!(wheel_deltas(40.0, 0.0), (40, 0)); // left
        assert_eq!(wheel_deltas(-40.0, 0.0), (-40, 0)); // right
        assert_eq!(wheel_deltas(7.0, 13.0), (7, -13));
        assert_eq!(wheel_deltas(-7.0, -13.0), (-7, 13));
        assert_eq!(wheel_deltas(12.5, -12.5), (12, 12));
        assert_eq!(wheel_deltas(-12.5, 12.5), (-12, -12));
        assert_eq!(wheel_deltas(0.0, 0.0), (0, 0));
    }

    #[test]
    fn extreme_vertical_delta_is_negated_before_the_saturating_cast() {
        assert_eq!(wheel_deltas(0.0, i32::MIN as f32), (0, i32::MAX));
    }
}
