//! Water or air between the camera and the objects: it takes light away with distance,
//! scatters light in, shows shafts of light and carries fine particles.
//!
//! [`pass`] draws it over opaque objects from their depth. A transparent object goes
//! through it in the shader of its own material, which finds the values in the table of
//! light patterns. The renderer needs no other programs for objects with it than
//! without it, so none is left out when it is switched on or off.

mod pass;
#[cfg(test)]
mod tests;

use super::area_shadows::Shaders;
use super::{SceneLook, light_pattern, picture, view};
use crate::{MainCamera, PaintMode};
use bevy::pbr::decal::clustered::{RenderClusteredDecals, extract_decals};
use bevy::prelude::*;
use bevy::render::extract_component::{ExtractComponent, ExtractComponentPlugin};
use bevy::render::sync_world::RenderEntity;
use bevy::render::{Extract, ExtractSchedule, RenderApp};
use pentimento_ipc::Medium;

/// Contrast below which something cannot be told from what is around it, as visibility
/// is defined for roads and ships: 2 of 100.
const UNSEEN: f32 = 3.912;
/// Marks the entry of the medium in the table of light patterns.
const TAG: u32 = 4;
/// Seconds of one round of swaying, and metres that particles drift in a second, both at
/// speed one.
const ROUND: f64 = 40.0;
const PACE: Vec3 = Vec3::new(0.021, -0.012, 0.014);

pub(super) struct MediumPlugin;

impl Plugin for MediumPlugin {
    fn build(&self, app: &mut App) {
        // Tests of the logic run without a renderer.
        if app.get_sub_app(RenderApp).is_none() {
            return;
        }
        app.init_resource::<Drifted>()
            .add_plugins((
                ExtractComponentPlugin::<Before>::default(),
                pass::PassPlugin,
            ))
            .add_systems(PostUpdate, (drift, show).chain());
        let place = extract.after(extract_decals).before(light_pattern::extract);
        app.sub_app_mut(RenderApp)
            .add_systems(ExtractSchedule, place);
    }
}

/// What a camera looks through.
#[derive(Component, Clone, PartialEq, ExtractComponent)]
#[extract_app(RenderApp)]
pub(super) struct Before {
    pub medium: Medium,
    drifted: Drifted,
}

/// Seconds that particles have drifted, by their own speed.
#[derive(Resource, Clone, Copy, Default, PartialEq)]
pub(super) struct Drifted(f64);

impl Before {
    /// What a picture of the scene is taken through.
    pub fn of(world: &World) -> Option<Self> {
        if !world.resource::<Shaders>().ready() {
            return None;
        }
        Some(Self {
            medium: world.resource::<SceneLook>().medium.clone()?,
            drifted: *world.resource::<Drifted>(),
        })
    }

    /// Particles that are drawn, some of which are too far away to be seen.
    fn specks(&self) -> u32 {
        (self.medium.specks * 24_000.0) as u32
    }
}

/// Let particles drift, unless a picture is being made, which shows one moment.
fn drift(
    time: Res<Time<Real>>,
    look: Res<SceneLook>,
    picture: Option<Res<picture::Drawing>>,
    mut drifted: ResMut<Drifted>,
) {
    let medium = look.medium.as_ref().filter(|m| m.specks > 0.0);
    if let Some(medium) = medium.filter(|m| m.drift > 0.0 && picture.is_none()) {
        drifted.0 += time.delta_secs_f64() * f64::from(medium.drift);
    }
}

/// Fill the view with what was chosen. Paint on a canvas needs exact colours.
fn show(
    mut commands: Commands,
    look: Res<SceneLook>,
    drifted: Res<Drifted>,
    shaders: Res<Shaders>,
    paint: Option<Res<PaintMode>>,
    mut cameras: Query<(Entity, Option<&mut Before>), With<MainCamera>>,
) {
    let shown = shaders.ready() && !view::exact_colors(paint.as_deref());
    let wanted = look.medium.as_ref().filter(|_| shown);
    for (entity, now) in &mut cameras {
        match (wanted, now) {
            (Some(medium), now) => {
                let next = Before {
                    medium: medium.clone(),
                    drifted: *drifted,
                };
                match now {
                    Some(mut now) => {
                        now.set_if_neq(next);
                    }
                    None => {
                        commands.entity(entity).insert(next);
                    }
                }
            }
            (None, Some(_)) => {
                commands.entity(entity).remove::<Before>();
            }
            (None, None) => {}
        }
    }
}

/// The medium in numbers of the shader, which has the same names.
#[derive(Clone, Copy, Debug, bevy::render::render_resource::ShaderType)]
struct Numbers {
    extinction: Vec3,
    start: f32,
    color: Vec3,
    soft: f32,
    scattering: f32,
    glow: f32,
    own: f32,
    shafts: f32,
}

fn linear([r, g, b]: [f32; 3]) -> Vec3 {
    let color = Color::srgb(r, g, b).to_linear();
    Vec3::new(color.red, color.green, color.blue)
}

impl Numbers {
    fn of(medium: &Medium) -> Self {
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

/// Enter the medium into the table that materials read, as its first entry. The table
/// is made anew in every frame.
fn extract(
    cameras: Extract<Query<(RenderEntity, &Before)>>,
    mut table: ResMut<RenderClusteredDecals>,
) {
    let Some((entity, before)) = cameras.iter().next().filter(|_| table.is_empty()) else {
        return;
    };
    let Numbers {
        extinction,
        start,
        color,
        soft,
        scattering,
        glow,
        own,
        shafts,
    } = Numbers::of(&before.medium);
    let numbers = Mat4::from_cols(
        extinction.extend(start),
        color.extend(soft),
        Vec4::new(scattering, glow, own, shafts),
        Vec4::ZERO,
    );
    table.insert_decal(entity, [None; 4], numbers, Vec3::ZERO, 0.0, TAG);
}

/// What the engine's shader of materials gets for transparent objects.
pub(super) fn over() -> String {
    include_str!("shaders/medium.wesl").to_owned() + include_str!("shaders/over.wesl")
}

/// What the engine's shader of lights gets.
pub(super) fn sunlight() -> String {
    include_str!("shaders/sunlight.wesl").to_owned()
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
