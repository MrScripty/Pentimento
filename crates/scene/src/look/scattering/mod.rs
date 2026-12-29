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
use bevy::render::extract_component::{ExtractComponent, ExtractComponentPlugin};
use bevy::render::extract_resource::ExtractResource;
use bevy::render::renderer::RenderDevice;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

/// The WebGL mesh pipeline omits the texture arrays used for native
/// lighting. Surface maps use the material's existing depth slot.
const TEXTURES: u32 = if cfg!(target_arch = "wasm32") { 16 } else { 32 };

pub(crate) struct ScatteringPlugin;

impl Plugin for ScatteringPlugin {
    fn build(&self, app: &mut App) {
        // Tests of the logic run without a renderer.
        if app.get_sub_app(RenderApp).is_none() {
            return;
        }
        #[cfg(not(target_arch = "wasm32"))]
        let change = engine::change_shaders.after(super::area_shadows::engine::change_shaders);
        #[cfg(target_arch = "wasm32")]
        let change = engine::change_shaders;
        app.init_resource::<engine::Shaders>()
            .init_resource::<Scattering>()
            .add_plugins((
                ExtractComponentPlugin::<PicturePlanes>::default(),
                pass::PassPlugin,
            ))
            .add_systems(Last, (change, follow_materials::<StandardMaterial>));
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

/// The view binding is present from the first frame so newly assigned
/// surfaces don't need to specialize every other material. The engine
/// copies scene color only for visible glass.
fn prepare_cameras(
    mut commands: Commands,
    cameras: Query<Entity, (With<Camera3d>, Without<ScreenSpaceTransmission>)>,
) {
    for camera in &cameras {
        commands.entity(camera).insert(ScreenSpaceTransmission {
            steps: 2,
            ..default()
        });
    }
}

/// The render world alone knows which surfaces are visible in this
/// picture. Keep its answer with the camera so a cancelled picture or
/// another view cannot invalidate a later capture.
#[derive(Component, Clone, Default, ExtractComponent)]
#[extract_app(RenderApp)]
struct PicturePlanes(Arc<AtomicBool>);

pub(super) fn missing_planes(world: &World, camera: Entity) -> bool {
    world
        .get::<PicturePlanes>(camera)
        .is_some_and(|report| report.0.load(Ordering::Relaxed))
}

/// Look for light at more places around each point, for a picture that is drawn once.
/// `scale` is how many times larger it is drawn, which smooths grain by itself. Without
/// anything that scatters the camera keeps the programs that the viewport has.
pub(super) fn sharpen(world: &mut World, camera: Entity, scale: u32) {
    world.entity_mut(camera).insert(PicturePlanes::default());
    let some = world.get_resource::<Scattering>();
    if some.is_none_or(|scattering| scattering.0.is_empty()) {
        return;
    }
    world.entity_mut(camera).insert(ScreenSpaceTransmission {
        steps: 2,
        quality: match scale {
            1 => ScreenSpaceTransmissionQuality::Ultra,
            _ => ScreenSpaceTransmissionQuality::High,
        },
    });
}

/// Skin needs front illumination and sometimes back illumination. Glass
/// needs the opposing face's depth even when it doesn't scatter light.
#[derive(Clone, Copy, PartialEq)]
struct Sides {
    front: bool,
    back: bool,
}

impl Sides {
    fn of(material: &StandardMaterial) -> Option<Self> {
        let scatter = scatters(material);
        let glass = material.specular_transmission > 0.
            && matches!(
                material.parallax_mapping_method,
                bevy::pbr::ParallaxMappingMethod::Relief { .. }
            );
        (glass || scatter.is_some()).then_some(Self {
            front: scatter.is_some(),
            back: glass || scatter == Some(true),
        })
    }
}

#[derive(Resource, Clone, Default, ExtractResource)]
#[extract_app(bevy::render::RenderApp)]
struct Scattering(HashMap<UntypedAssetId, Sides>);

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
        let now = materials.get(*id).and_then(|m| Sides::of(m.shaded()));
        let id = id.untyped();
        if scattering.0.get(&id).copied() == now {
            continue;
        }
        match now {
            Some(sides) => scattering.0.insert(id, sides),
            None => scattering.0.remove(&id),
        };
    }
}
