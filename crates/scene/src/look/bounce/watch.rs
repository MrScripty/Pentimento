//! Invalidate only when a source of indirect light changes. Neither camera
//! motion nor the last bake's texture is part of the integrator input.
use super::{live::Preview, *};
use crate::look::watch::{Changes, Seen};

#[derive(Debug, PartialEq, Eq, Default)]
pub(super) enum Change {
    #[default]
    None,
    Strength,
    Rebuild,
}

#[derive(Default, PartialEq)]
pub(super) struct Inputs {
    pub(super) settings: BounceSettings,
    seen: Seen,
}

impl Inputs {
    fn difference(&mut self, next: &Inputs, assets_changed: bool) -> Change {
        let strength = self.settings.strength;
        // The previous inputs are scratch storage after the swap below.
        self.settings.strength = next.settings.strength;
        if assets_changed || self != next {
            Change::Rebuild
        } else if strength != next.settings.strength {
            Change::Strength
        } else {
            Change::None
        }
    }
}

pub(super) fn observe(mut changes: Changes, mut preview: ResMut<Preview>, mut next: Local<Inputs>) {
    if !changes.look.bounce.enabled {
        preview.change = Change::None;
        if preview.inputs.settings.enabled {
            preview.change = Change::Rebuild;
            preview.inputs = Inputs::default();
            *next = Inputs::default();
        }
        return;
    }
    next.settings = changes.look.bounce;
    let altered = changes.collect(&mut next.seen);
    let assets_changed = altered.lights || altered.objects || altered.looks;
    preview.change = preview.inputs.difference(&next, assets_changed);
    std::mem::swap(&mut preview.inputs, &mut next);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reuse_requires_identical_sources_and_sampling() {
        let mut inputs = Inputs::default();
        let mut next = Inputs::default();
        assert_eq!(inputs.difference(&next, false), Change::None);
        next.settings.strength = 0.5;
        assert_eq!(inputs.difference(&next, false), Change::Strength);
        next.settings.strength = 0.;
        assert_eq!(inputs.difference(&next, true), Change::Rebuild);
        next.settings.strength = 3.;
        next.settings.seed ^= 1;
        assert_eq!(inputs.difference(&next, false), Change::Rebuild);
        next.settings.seed ^= 1;
        next.settings.resolution += 2;
        assert_eq!(inputs.difference(&next, false), Change::Rebuild);
    }
}
