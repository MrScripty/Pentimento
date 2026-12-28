//! Environment orientation and brightness for previews and final renders.
use bevy::prelude::*;
use pentimento_ipc::Surroundings;

mod sky;
pub(super) use sky::Sky;

#[cfg(not(target_arch = "wasm32"))]
mod preview;
#[cfg(target_arch = "wasm32")]
mod web;
#[cfg(not(target_arch = "wasm32"))]
pub(super) use preview::{Cubes, Scenery, SurroundingsPlugin, load};
#[cfg(target_arch = "wasm32")]
pub(super) use web::SurroundingsPlugin;

#[cfg(all(not(target_arch = "wasm32"), feature = "agent"))]
pub(super) use preview::read;
/// Brightness in cd/m² of the value one in a panorama. With the exposure of a new
/// project it is shown as white.
pub(crate) const WHITE: f32 = 10_000.0;

/// How far the turntable has turned the lights, in radians.
#[derive(Resource, Default, PartialEq)]
pub(super) struct Turned(pub f32);

pub(super) fn rotation(of: &Surroundings, turned: f32) -> Quat {
    Quat::from_rotation_y(of.rotation.to_radians() + turned)
}

pub(super) fn background_color(of: &Surroundings) -> Color {
    let [r, g, b] = of.background_color;
    Color::srgb(r, g, b)
}
