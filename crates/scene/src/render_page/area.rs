//! Which part of the window is traced.
use super::RenderPage;
use crate::picking::clicks::SceneClick;
use crate::{EditModeState, FrontendInputBlockState, FrontendScenePointerInput};
use bevy::prelude::*;
use bevy::window::{PrimaryWindow, WindowEvent};
use pentimento_ipc::{EditMode, LayoutRegion, RenderTool};

/// Shorter drags in pixels are clicks, which take the region away.
const SHORTEST: f32 = 6.0;

/// The part of the window that no panel covers, as shares of the window. Panels reach
/// from one edge of what is left to the other. Menus and cards do not, and the picture
/// goes on below them.
pub(super) fn free(regions: &[LayoutRegion], window: Vec2) -> [f32; 4] {
    if window.min_element() <= 0. {
        return [0., 0., 1., 1.];
    }
    let mut left = Rect::from_corners(Vec2::ZERO, window);
    // A panel may only fit between others that come later in the list.
    for _ in 0..regions.len() {
        let before = left;
        for region in regions {
            let panel = Rect::new(
                region.x,
                region.y,
                region.x + region.width,
                region.y + region.height,
            );
            let near = 1.0;
            let wide = panel.min.x <= left.min.x + near && panel.max.x >= left.max.x - near;
            let high = panel.min.y <= left.min.y + near && panel.max.y >= left.max.y - near;
            // Dialogs cover everything for a while. The picture goes on behind them.
            if wide && high {
                continue;
            }
            if wide && panel.min.y <= left.min.y + near {
                left.min.y = left.min.y.max(panel.max.y);
            } else if wide && panel.max.y >= left.max.y - near {
                left.max.y = left.max.y.min(panel.min.y);
            } else if high && panel.min.x <= left.min.x + near {
                left.min.x = left.min.x.max(panel.max.x);
            } else if high && panel.max.x >= left.max.x - near {
                left.max.x = left.max.x.min(panel.min.x);
            }
        }
        if left == before {
            break;
        }
    }
    if left.width() < 1. || left.height() < 1. {
        return [0., 0., 1., 1.];
    }
    let (min, max) = (left.min / window, left.max / window);
    [min.x, min.y, max.x, max.y]
}

/// What two parts of the window have in common.
pub(super) fn both(a: [f32; 4], b: Option<[f32; 4]>) -> Option<[f32; 4]> {
    let Some(b) = b else { return Some(a) };
    let common = [
        a[0].max(b[0]),
        a[1].max(b[1]),
        a[2].min(b[2]),
        a[3].min(b[3]),
    ];
    (common[0] < common[2] && common[1] < common[3]).then_some(common)
}

/// Two corners as shares of the window.
fn region(from: Vec2, to: Vec2, window: Vec2) -> [f32; 4] {
    let share = |v: Vec2| (v / window).clamp(Vec2::ZERO, Vec2::ONE);
    let (a, b) = (share(from.min(to)), share(from.max(to)));
    [a.x, a.y, b.x, b.y]
}

/// Drag the traced region with the left button. A click traces the whole view again, and
/// Escape gives the drag up.
pub(super) fn drag_region(
    mut raw: MessageReader<WindowEvent>,
    admitted: Option<Res<FrontendScenePointerInput>>,
    blocks: Option<Res<FrontendInputBlockState>>,
    keys: Option<Res<ButtonInput<KeyCode>>>,
    windows: Query<(Entity, &Window), With<PrimaryWindow>>,
    mode: Res<EditModeState>,
    mut clicks: ResMut<Messages<SceneClick>>,
    mut page: ResMut<RenderPage>,
    mut from: Local<Option<Vec2>>,
    mut cursor: Local<Option<Vec2>>,
) {
    if mode.mode != EditMode::Render || page.tool != RenderTool::Region {
        raw.clear();
        *from = None;
        return;
    }
    clicks.clear();
    let Ok((id, window)) = windows.single() else {
        return;
    };
    let size = window.size();
    let escaped = keys.is_some_and(|keys| keys.just_pressed(KeyCode::Escape));
    if escaped && from.take().is_some() {
        page.dragged = None;
    }
    let events: Vec<WindowEvent> = match admitted.as_deref() {
        Some(frame) => {
            raw.clear();
            frame.events(id).unwrap_or_default().to_vec()
        }
        None if from.is_none() && blocks.is_some_and(|b| b.blocks_pointer()) => {
            raw.clear();
            return;
        }
        None => raw.read().cloned().collect(),
    };
    if cursor.is_none() {
        *cursor = window.cursor_position();
    }
    for event in events {
        match event {
            WindowEvent::CursorMoved(moved) if moved.window == id => {
                *cursor = Some(moved.position);
                if let Some(from) = *from {
                    page.dragged = Some(region(from, moved.position, size));
                }
            }
            WindowEvent::MouseButtonInput(button)
                if button.window == id && button.button == MouseButton::Left =>
            {
                if button.state.is_pressed() {
                    *from = cursor.or(window.cursor_position());
                } else if let (Some(start), Some(end)) = (from.take(), *cursor) {
                    page.dragged = None;
                    let drawn = (end - start).abs();
                    page.view.region =
                        (drawn.min_element() >= SHORTEST).then(|| region(start, end, size));
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn panel(x: f32, y: f32, width: f32, height: f32) -> LayoutRegion {
        LayoutRegion {
            id: String::new(),
            x,
            y,
            width,
            height,
            z_index: 0,
            accepts_keyboard: false,
        }
    }

    #[test]
    fn panels_leave_the_middle_and_menus_leave_everything() {
        let window = Vec2::new(1000., 500.);
        let bar = panel(0., 0., 1000., 50.);
        let strip = panel(0., 100., 40., 400.);
        let options = panel(0., 50., 1000., 50.);
        let dock = panel(700., 100., 300., 400.);
        let menu = panel(20., 40., 200., 300.);
        let shares = [0.04, 0.2, 0.7, 1.];
        for order in [
            vec![bar.clone(), options.clone(), strip.clone(), dock.clone()],
            vec![dock, menu, strip, options, bar],
        ] {
            let found = free(&order, window);
            for (a, b) in found.into_iter().zip(shares) {
                assert!((a - b).abs() < 1e-5, "{found:?}");
            }
        }
        let dialog = panel(0., 0., 1000., 500.);
        assert_eq!(free(&[dialog], window), [0., 0., 1., 1.]);
        assert_eq!(free(&[], window), [0., 0., 1., 1.]);
    }

    #[test]
    fn a_region_is_traced_as_far_as_it_is_seen() {
        let free = [0.1, 0.1, 0.7, 1.];
        assert_eq!(both(free, None), Some(free));
        assert_eq!(
            both(free, Some([0., 0.5, 0.5, 0.8])),
            Some([0.1, 0.5, 0.5, 0.8])
        );
        assert_eq!(both(free, Some([0.8, 0.5, 0.9, 0.8])), None);
        let window = Vec2::new(200., 100.);
        let drawn = region(Vec2::new(150., 20.), Vec2::new(50., 140.), window);
        assert_eq!(drawn, [0.25, 0.2, 0.75, 1.]);
    }
}
