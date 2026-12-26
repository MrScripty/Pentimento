//! Works live layers out on the graphics card.
//!
//! The processor's evaluator in `painting` decides what a material looks like. This
//! one does the same sums many texels at a time, so that a change shows at once; the
//! other follows when the settings rest. Without a suitable card, or after any
//! trouble with it, only the processor works.

mod card;
mod pace;
mod rays;
#[cfg(all(test, feature = "selection"))]
mod tests;

use bevy::prelude::*;
use bevy::render::renderer::{RenderDevice, RenderQueue};
pub(crate) use card::Card;
use std::sync::Arc;

/// The card that live layers may use.
#[derive(Resource, Default)]
pub(crate) struct LiveCard {
    card: Option<Arc<Card>>,
    /// The device that was looked at, whether or not it is of use.
    known: Option<wgpu::Device>,
    /// Leave everything to the processor.
    pub(crate) off: bool,
}

impl LiveCard {
    /// The card of the renderer as it is now, which may have been replaced.
    pub(crate) fn of(&mut self, device: &RenderDevice, queue: &RenderQueue) -> Option<Arc<Card>> {
        let device = device.wgpu_device();
        if self.known.as_ref() != Some(device) {
            self.known = Some(device.clone());
            let card = Card::new(device.clone(), (**queue).clone());
            if let Some(card) = &card {
                card.warm_up();
            }
            self.card = card;
        }
        self.card.clone().filter(|card| card.works() && !self.off)
    }

    /// Give back the memory of what no live layer needs any more.
    pub(crate) fn rest(&self) {
        if let Some(card) = &self.card {
            card.forget();
        }
    }
}
