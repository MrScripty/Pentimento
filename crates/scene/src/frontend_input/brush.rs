//! Ordered samples for a single brush. The first contact owns a gesture
//! through lift or cancellation. A second finger or a synthetic mouse move
//! cannot change its position or turn a light dab into a full-pressure one.

use bevy::input::touch::TouchPhase;
use bevy::prelude::*;
use bevy::window::WindowEvent;

#[derive(Default)]
pub(crate) struct BrushPointer {
    pub cursor: Option<Vec2>,
    contact: Option<u64>,
    mouse: bool,
}

pub(crate) enum Sample {
    Move(Vec2, f32),
    Press(Option<Vec2>, f32),
    Release,
    Cancel,
    FocusLost,
}

impl BrushPointer {
    pub fn contact(&self) -> bool {
        self.contact.is_some()
    }

    pub fn read(&mut self, event: &WindowEvent, window: Entity) -> Option<Sample> {
        match event {
            WindowEvent::CursorMoved(e) if e.window == window && !self.contact() => {
                self.cursor = e.position.is_finite().then_some(e.position);
                Some(Sample::Move(self.cursor?, 1.0))
            }
            WindowEvent::MouseButtonInput(e)
                if e.window == window && e.button == MouseButton::Left && !self.contact() =>
            {
                self.mouse = e.state.is_pressed();
                Some(if self.mouse {
                    Sample::Press(self.cursor, 1.0)
                } else {
                    Sample::Release
                })
            }
            WindowEvent::TouchInput(e) if e.window == window && !self.mouse => {
                let started = e.phase == TouchPhase::Started && !self.contact();
                if !started && self.contact != Some(e.id) {
                    return None;
                }
                if e.phase == TouchPhase::Canceled {
                    *self = Self::default();
                    return Some(Sample::Cancel);
                }
                let Some(pressure) =
                    super::touch_pressure(e.force).filter(|_| e.position.is_finite())
                else {
                    if started {
                        return None;
                    }
                    *self = Self::default();
                    return Some(Sample::Cancel);
                };
                if e.phase == TouchPhase::Ended {
                    *self = Self::default();
                    return Some(Sample::Release);
                }
                self.contact = Some(e.id);
                self.cursor = Some(e.position);
                Some(if started {
                    Sample::Press(self.cursor, pressure)
                } else {
                    Sample::Move(e.position, pressure)
                })
            }
            WindowEvent::WindowFocused(e) if e.window == window && !e.focused => {
                *self = Self::default();
                Some(Sample::FocusLost)
            }
            WindowEvent::KeyboardFocusLost(_) => {
                *self = Self::default();
                Some(Sample::FocusLost)
            }
            _ => None,
        }
    }
}
