//! A continuous time ruler. Snap to original f32 key times so even keys that
//! can't be entered exactly as milliseconds can be moved or deleted.
use crate::{
    egui::{self, Key, Sense, Ui, WidgetInfo, pos2, vec2},
    theme::{self, ACCENT, EDGE, MUTED, ROUND, STRONG, WELL},
    widgets::{Tip, focus_ring},
};
use pentimento_ipc::TimelineClip;

const SNAP: f32 = 7.;

fn neighbors(keys: &[f32], at: f32) -> (Option<f32>, Option<f32>) {
    let i = keys.partition_point(|&t| t < at);
    let before = i.checked_sub(1).map(|p| keys[p]);
    let after = keys.get(i + usize::from(keys.get(i) == Some(&at))).copied();
    (before, after)
}

fn snap(keys: &[f32], at: f32, tolerance: f32) -> f32 {
    let (previous, next) = neighbors(keys, at);
    if keys.get(keys.partition_point(|&t| t < at)) == Some(&at) {
        return at;
    }
    previous
        .into_iter()
        .chain(next)
        .filter(|t| (t - at).abs() <= tolerance)
        .min_by(|a, b| (a - at).abs().total_cmp(&(b - at).abs()))
        .unwrap_or(at)
}

pub(super) fn show(
    ui: &mut Ui,
    clip: &TimelineClip,
    channel: &[f32],
    seconds: f32,
    end: f32,
) -> Option<f32> {
    let end = if end > 0. { end } else { 1. };
    let (rect, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), 52.), Sense::click_and_drag());
    let track = rect.shrink2(vec2(10., 6.));
    let width = track.width().max(1.);
    let x = |t: f32| track.left() + (t / end).clamp(0., 1.) * width;
    let y = track.top() + 27.;
    let mut asked = None;
    if (response.clicked() || response.dragged())
        && let Some(pointer) = response.interact_pointer_pos()
    {
        response.request_focus();
        let t = ((pointer.x - track.left()) / width).clamp(0., 1.) * end;
        asked = Some(if ui.input(|i| i.modifiers.shift) {
            t
        } else {
            snap(&clip.keys, t, SNAP / width * end)
        });
    }
    if response.has_focus() {
        let (previous, next) = neighbors(&clip.keys, seconds);
        ui.input_mut(|i| {
            for (key, time) in [
                (Key::ArrowLeft, previous),
                (Key::ArrowRight, next),
                (Key::Home, Some(0.)),
                (Key::End, Some(end)),
            ] {
                if i.consume_key(egui::Modifiers::NONE, key) {
                    asked = time;
                }
            }
        });
    }
    let shown = asked.unwrap_or(seconds);
    response.widget_info(|| WidgetInfo::slider(true, shown.into(), "Playhead"));
    Tip::new("Playhead")
        .hint("Drag to scrub. Hold Shift to skip snapping. Arrows visit keys. Green diamonds mark the selected channel.")
        .on(&response);
    if ui.is_rect_visible(rect) {
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, ROUND, WELL);
        painter.hline(track.x_range(), y, (1., EDGE));
        for i in 0..=8 {
            let px = x((i as f32 / 8.) * end);
            painter.vline(px, y - 5. ..=y + 6., (1., EDGE));
        }
        // Paint at most one mark per horizontal pixel on each lane.
        for (keys, size, color) in [(&clip.keys[..], 3., MUTED), (channel, 5., ACCENT)] {
            let mut last = f32::NEG_INFINITY;
            for &t in keys {
                let px = x(t);
                if px - last < 1. {
                    continue;
                }
                last = px;
                let diamond = vec![
                    pos2(px - size, y),
                    pos2(px, y - size),
                    pos2(px + size, y),
                    pos2(px, y + size),
                ];
                painter.add(egui::Shape::convex_polygon(
                    diamond,
                    color,
                    egui::Stroke::NONE,
                ));
            }
        }
        let head = x(shown);
        painter.vline(head, y - 10. ..=track.bottom(), (1.5, STRONG));
        painter.add(egui::Shape::convex_polygon(
            vec![
                pos2(head - 4., y - 11.),
                pos2(head + 4., y - 11.),
                pos2(head, y - 6.),
            ],
            STRONG,
            egui::Stroke::NONE,
        ));
        painter.text(
            track.left_top(),
            egui::Align2::LEFT_TOP,
            "0 s",
            theme::font(),
            MUTED,
        );
        painter.text(
            track.right_top(),
            egui::Align2::RIGHT_TOP,
            format!("{end} s"),
            theme::font(),
            MUTED,
        );
        focus_ring(ui, &response);
    }
    asked
}

pub(super) fn adjacent(clip: &TimelineClip, seconds: f32) -> (Option<f32>, Option<f32>) {
    neighbors(&clip.keys, seconds)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn navigation_skips_only_the_current_key_and_snap_retains_fine_times() {
        let t = 1. / 24.;
        let keys = [0., t, 1.];
        assert_eq!(neighbors(&keys, t), (Some(0.), Some(1.)));
        assert_eq!(neighbors(&keys, 0.), (None, Some(t)));
        assert_eq!(neighbors(&keys, 1.), (Some(t), None));
        assert_eq!(neighbors(&keys, 0.8), (Some(t), Some(1.)));
        assert_eq!(snap(&keys, 0.045, 0.01), t);
        assert_eq!(snap(&keys, t, 1.), t);
        assert_eq!(snap(&keys, 0.6, 0.02), 0.6);
    }
}
