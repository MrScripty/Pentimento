//! Water or air between the camera and the objects: it takes light away with distance,
//! scatters light in, shows shafts of light and carries fine particles.
//!
//! [`pass`] draws it over opaque objects from their depth. A transparent object goes
//! through it in the shader of its own material, which finds the values in the table of
//! light patterns. The renderer needs no other programs for objects with it than
//! without it, so none is left out when it is switched on or off.

#[path = "pass.rs"]
mod pass;
use super::Numbers;
use crate::look::area_shadows::Shaders;
use crate::look::{SceneLook, light_pattern, picture, view};
use crate::{MainCamera, PaintMode};
use bevy::pbr::decal::clustered::{RenderClusteredDecals, extract_decals};
use bevy::prelude::*;
use bevy::render::extract_component::{ExtractComponent, ExtractComponentPlugin};
use bevy::render::sync_world::RenderEntity;
use bevy::render::{Extract, ExtractSchedule, RenderApp};
use pentimento_ipc::Medium;

/// Marks the entry of the medium in the table of light patterns.
const TAG: u32 = 4;
/// Seconds of one round of swaying, and metres that particles drift in a second, both at
/// speed one.
const ROUND: f64 = 40.0;
const PACE: Vec3 = Vec3::new(0.021, -0.012, 0.014);

pub(in crate::look) struct MediumPlugin;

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
pub(in crate::look) struct Before {
    pub medium: Medium,
    drifted: Drifted,
}

/// Seconds that particles have drifted, by their own speed.
#[derive(Resource, Clone, Copy, Default, PartialEq)]
pub(in crate::look) struct Drifted(f64);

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

/// Enter the medium into the table that materials read, as its first entry. The table
/// is made anew in every frame.
fn extract(
    patterns: Extract<Res<light_pattern::Patterns>>,
    cameras: Extract<Query<(RenderEntity, &Before)>>,
    mut table: ResMut<RenderClusteredDecals>,
) {
    // The single-texture backend has no clustered storage for the medium.
    // Reserve its indices for the light records in its material atlas.
    if !patterns.usable {
        return;
    }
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
pub(in crate::look) fn over() -> String {
    include_str!("shaders/medium.wesl").to_owned() + include_str!("shaders/over.wesl")
}

/// What the engine's shader of lights gets.
pub(in crate::look) fn sunlight() -> String {
    include_str!("shaders/sunlight.wesl").to_owned()
}
