//! Light that enters a surface, spreads below it and comes out elsewhere.
//!
//! Objects that scatter are drawn once more before the scene, with the same materials,
//! lights and shadows, but as the light that enters them. While the scene is drawn, their
//! materials gather that light around each point, by how far it travels in the material.
//! The side that is turned away is drawn too if light shines through thin parts.

mod engine;
mod pass;
#[cfg(test)]
mod tests;

use crate::surface_shading::{Abilities, scatters};
use bevy::asset::UntypedAssetId;
use bevy::pbr::{ScreenSpaceTransmission, ScreenSpaceTransmissionQuality};
use bevy::platform::collections::HashMap;
use bevy::prelude::*;
use bevy::render::RenderApp;
use bevy::render::extract_resource::ExtractResource;
use bevy::render::renderer::RenderDevice;

/// Materials read about two dozen textures at most, with those of lights. Simple cards
/// allow 16, and there surfaces do without.
const TEXTURES: u32 = 32;

pub(crate) struct ScatteringPlugin;

impl Plugin for ScatteringPlugin {
    fn build(&self, app: &mut App) {
        // Tests of the logic run without a renderer.
        if app.get_sub_app(RenderApp).is_none() {
            return;
        }
        app.init_resource::<engine::Shaders>()
            .init_resource::<Scattering>()
            .add_plugins(pass::PassPlugin)
            .add_systems(
                Last,
                (
                    engine::change_shaders.after(super::area_shadows::engine::change_shaders),
                    follow_materials::<StandardMaterial>,
                ),
            );
        #[cfg(feature = "sculpting")]
        app.add_systems(
            Last,
            follow_materials::<crate::sculpt_mode::SculptMaterial>
                .run_if(resource_exists::<Assets<crate::sculpt_mode::SculptMaterial>>),
        );
    }

    fn finish(&self, app: &mut App) {
        let Some(device) = app
            .get_sub_app(RenderApp)
            .and_then(|render| render.world().get_resource::<RenderDevice>())
        else {
            return;
        };
        let limits = device.limits();
        if limits.max_sampled_textures_per_shader_stage < TEXTURES {
            return;
        }
        app.insert_resource(Limits(limits.max_texture_dimension_2d))
            .add_systems(PreUpdate, allow.run_if(resource_exists::<Limits>))
            .add_systems(PostUpdate, prepare_cameras);
    }
}

/// Most texels along the side of a texture, as long as nobody was told.
#[derive(Resource)]
struct Limits(u32);

/// Let objects show how they scatter once the shaders can read it.
/// The engine's own shaders would take the numbers for steps of a search, millions of them
/// for each pixel, and the card would be lost.
fn allow(
    mut commands: Commands,
    limits: Res<Limits>,
    shaders: Res<engine::Shaders>,
    abilities: Option<ResMut<Abilities>>,
) {
    if let Some(mut abilities) = abilities
        && shaders.ready()
    {
        *abilities = Abilities {
            scatters: true,
            largest: limits.0,
        };
        commands.remove_resource::<Limits>();
    }
}

/// The renderer has a place for the light in cameras that could show what is behind
/// glass. Every camera is one from the start, as all its materials are prepared anew
/// when that changes. Without steps nothing is drawn for it.
fn prepare_cameras(
    mut commands: Commands,
    cameras: Query<Entity, (With<Camera3d>, Without<ScreenSpaceTransmission>)>,
) {
    for camera in &cameras {
        commands.entity(camera).insert(ScreenSpaceTransmission {
            steps: 0,
            ..default()
        });
    }
}

/// Look for light at more places around each point, for a picture that is drawn once.
/// `scale` is how many times larger it is drawn, which smooths grain by itself. Without
/// anything that scatters the camera keeps the programs that the viewport has.
pub(super) fn sharpen(world: &mut World, camera: Entity, scale: u32) {
    let some = world.get_resource::<Scattering>();
    if some.is_none_or(|scattering| scattering.0.is_empty()) {
        return;
    }
    world.entity_mut(camera).insert(ScreenSpaceTransmission {
        steps: 0,
        quality: match scale {
            1 => ScreenSpaceTransmissionQuality::Ultra,
            _ => ScreenSpaceTransmissionQuality::High,
        },
    });
}

/// Materials that scatter, and whether light shines through their thin parts.
#[derive(Resource, Clone, Default, ExtractResource)]
#[extract_app(bevy::render::RenderApp)]
struct Scattering(HashMap<UntypedAssetId, bool>);

/// A material with the fields that carry the shading.
trait Shaded: Asset {
    fn shaded(&self) -> &StandardMaterial;
}
impl Shaded for StandardMaterial {
    fn shaded(&self) -> &StandardMaterial {
        self
    }
}
#[cfg(feature = "sculpting")]
impl Shaded for crate::sculpt_mode::SculptMaterial {
    fn shaded(&self) -> &StandardMaterial {
        &self.base
    }
}

fn follow_materials<M: Shaded>(
    mut events: MessageReader<AssetEvent<M>>,
    materials: Option<Res<Assets<M>>>,
    mut scattering: ResMut<Scattering>,
) {
    let Some(materials) = materials else { return };
    for event in events.read() {
        let (AssetEvent::Added { id } | AssetEvent::Modified { id } | AssetEvent::Removed { id }) =
            event
        else {
            continue;
        };
        let now = materials.get(*id).and_then(|m| scatters(m.shaded()));
        let id = id.untyped();
        if scattering.0.get(&id).copied() == now {
            continue;
        }
        match now {
            Some(glows) => scattering.0.insert(id, glows),
            None => scattering.0.remove(&id),
        };
    }
}
