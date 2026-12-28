//! Pointer capture for controls with a drag gesture. The document supplies
//! the actual hit rectangle in window coordinates, including scrolling.
use dioxus::prelude::*;
use std::{cell::Cell, rc::Rc};

#[derive(Clone, Copy)]
pub(crate) struct Bounds {
    pub left: f64,
    pub top: f64,
    pub width: f64,
    pub height: f64,
}

impl Bounds {
    pub fn at(self, [x, y]: [f32; 2]) -> [f32; 2] {
        [
            ((x as f64 - self.left) / self.width.max(1.)) as f32,
            ((y as f64 - self.top) / self.height.max(1.)) as f32,
        ]
        .map(|v| v.clamp(0., 1.))
    }
}
#[derive(Clone, Default)]
pub(crate) struct PressedBox(pub Rc<Cell<Option<Bounds>>>);

#[derive(Clone, Copy)]
pub(crate) struct Motion {
    pub point: [f32; 2],
    pub release: bool,
}

#[derive(Clone, Copy)]
struct Target {
    owner: ScopeId,
    changed: EventHandler<Motion>,
}
#[derive(Clone, Copy)]
pub(crate) struct Capture(Signal<Option<Target>>);

impl Capture {
    pub(crate) fn new() -> Self {
        Self(Signal::new(None))
    }
    pub(crate) fn pointer(mut self, point: [f32; 2], release: bool) {
        let target = *self.0.peek();
        if let Some(target) = target {
            if release {
                self.0.set(None);
            }
            target.changed.call(Motion { point, release });
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct Drag {
    capture: Capture,
    target: Target,
}
impl Drag {
    pub fn start(mut self) {
        self.capture.0.set(Some(self.target));
    }
    pub fn cancel(mut self) {
        if self
            .capture
            .0
            .try_peek()
            .is_ok_and(|active| active.is_some_and(|t| t.owner == self.target.owner))
        {
            self.capture.0.set(None);
        }
    }
}

pub(super) fn use_drag(change: impl FnMut(Motion) + 'static) -> Drag {
    let drag = Drag {
        capture: use_context(),
        target: Target {
            owner: dioxus_core::current_scope_id(),
            changed: use_callback(change),
        },
    };
    use_drop(move || drag.cancel());
    drag
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_scrolled_control_measures_the_pointer_in_its_own_bounds() {
        let bounds = Bounds {
            left: 103.,
            top: 60.,
            width: 134.,
            height: 96.,
        };
        assert_eq!(bounds.at([170., 84.]), [0.5, 0.25]);
        assert_eq!(bounds.at([12., 680.]), [0., 1.]);
    }
}
