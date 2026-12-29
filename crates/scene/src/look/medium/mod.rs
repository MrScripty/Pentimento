//! Water or air between the camera and the objects: it takes light away with distance,
//! scatters light in, shows shafts of light and carries fine particles.
//!
#[cfg(test)]
mod tests;
use bevy::prelude::*;
use pentimento_ipc::Medium;

#[cfg(not(target_arch = "wasm32"))]
mod preview;
#[cfg(not(target_arch = "wasm32"))]
pub(super) use preview::{Before, MediumPlugin, over, sunlight};

/// Contrast below which something cannot be told from what is around it, as visibility
/// is defined for roads and ships: 2 of 100.
const UNSEEN: f32 = 3.912;

/// The medium in numbers of the shader, which has the same names.
#[derive(Clone, Copy, Debug, bevy::render::render_resource::ShaderType)]
pub(crate) struct Numbers {
    pub(crate) extinction: Vec3,
    pub(crate) start: f32,
    pub(crate) color: Vec3,
    pub(crate) soft: f32,
    pub(crate) scattering: f32,
    pub(crate) glow: f32,
    pub(crate) own: f32,
    pub(crate) shafts: f32,
}

fn linear([r, g, b]: [f32; 3]) -> Vec3 {
    let color = Color::srgb(r, g, b).to_linear();
    Vec3::new(color.red, color.green, color.blue)
}

impl Numbers {
    pub(crate) fn of(medium: &Medium) -> Self {
        let tint = linear(medium.tint);
        // A colour that is held back stays visible for a while, as red does under water.
        let held = tint.map(|part| 1.0 - 0.5 * part.clamp(0.02, 1.0).ln());
        // Light of lamps takes on the hue of a chosen colour, however dark that is.
        // Otherwise no shaft would be seen in dark water.
        let chosen = medium.color.map(linear);
        let own = chosen.map_or(0.0, |color| color.max_element().max(1.0e-6));
        Self {
            extinction: held / held.min_element() * UNSEEN / medium.visibility,
            start: medium.start,
            color: chosen.map_or(tint, |color| color / own),
            soft: medium.visibility * 0.1,
            scattering: medium.scattering,
            glow: medium.glow * 0.85,
            own,
            shafts: medium.shafts,
        }
    }
}

pub(super) fn validate(medium: &Medium) -> Result<(), String> {
    let unit = |v: &f32| (0.0..=1.0).contains(v);
    let parts = [medium.glow, medium.shafts, medium.specks];
    let colors = medium.tint.iter().chain(medium.color.iter().flatten());
    let valid = colors.chain(&parts).all(unit)
        && (0.05..=10_000.0).contains(&medium.visibility)
        && (0.0..=10_000.0).contains(&medium.start)
        && (0.0..=4.0).contains(&medium.scattering)
        && (0.05..=100.0).contains(&medium.speck_size)
        && (0.0..=10.0).contains(&medium.drift);
    valid
        .then_some(())
        .ok_or("These values for water or haze are not possible.".into())
}
