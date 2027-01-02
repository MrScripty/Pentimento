//! Lights, surroundings, the camera's look and undo in object mode.
//!
//! What the user sets is kept in [`SceneLook`] and in [`SceneLight`] components, which
//! the project saves. Systems bring the renderer up to date when they change.

#[cfg(not(target_arch = "wasm32"))]
mod area_shadows;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod arrangement;
mod bounce;
pub(crate) mod cameras;
mod commands;
mod copies;
mod document;
mod encoding;
pub(crate) mod environment;
pub(crate) mod history;
pub(crate) mod illumination;
mod keys;
mod light_pattern;
mod lights;
mod medium;
mod picture;
pub use picture::PictureRender;
mod shaders;
pub(crate) use encoding::{exr_file, png_file};
mod reflections;
#[cfg(not(target_arch = "wasm32"))]
mod rehearsal;
#[cfg(feature = "mesh_painting")]
mod scattering;
mod studio;
mod surroundings;
#[cfg(test)]
mod tests;
mod turntable;
mod view;
pub(crate) mod watch;

#[cfg(target_arch = "wasm32")]
pub(crate) use {medium::Numbers as MediumNumbers, surroundings::WHITE, view::exact_colors};

use crate::Ground;
use bevy::prelude::*;
use environment::Environment;
use pentimento_ipc::{
    AmbientOcclusionSettings, BevyToUi, LightingSettings, Medium, Surroundings, Turntable,
    ViewSettings,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

pub use commands::remove_objects;
pub(crate) use commands::{dispatch, set_render, set_shading, set_sky};

/// Embed a panorama supplied by the caller. No file-system access is needed.
pub fn use_panorama_bytes(world: &mut World, name: &str, bytes: &[u8]) -> Result<(), String> {
    let light = Environment::read(bytes)?;
    commands::use_panorama(
        world,
        Panorama {
            name: name.to_owned(),
            light,
        },
    );
    Ok(())
}

/// Replace the image projected by a spot or directional light.
pub fn use_slide_bytes(world: &mut World, id: u32, name: &str, bytes: &[u8]) -> Result<(), String> {
    let slide = light_pattern::Slide::decode(name.to_owned(), bytes)?;
    commands::use_slide(world, id, slide)
}
pub use copies::duplicate as duplicate_objects;
pub(crate) use document::{LookDocument, capture, install};
#[cfg(all(feature = "mesh_painting", feature = "sculpting"))]
pub(crate) use history::bake_is_next;
#[cfg(feature = "mesh_painting")]
pub(crate) use history::{Change, Subject, record};
#[cfg(feature = "sculpting")]
pub(crate) use history::{redo, undo};
#[cfg(feature = "sculpting")]
pub(crate) use keys::object_key;
pub(crate) use lights::{SceneLight, pick as pick_light};
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use lights::{color as light_color, validate as validate_light};
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn validate_look(look: &SceneLook) -> Result<(), String> {
    commands::validate_surroundings(&look.surroundings)?;
    commands::validate_view(&look.view)
}
#[cfg(all(test, feature = "mesh_painting", feature = "selection"))]
pub(crate) use scattering::ScatteringPlugin;

pub(crate) struct LookPlugin;

impl Plugin for LookPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<SceneLook>()
            .init_resource::<history::SceneHistory>()
            .add_plugins((
                #[cfg(not(target_arch = "wasm32"))]
                area_shadows::AreaShadowsPlugin,
                bounce::BouncePlugin,
                commands::StatePlugin,
                crate::animation::timeline::TimelinePlugin,
                keys::KeysPlugin,
                #[cfg(not(target_arch = "wasm32"))]
                light_pattern::LightPatternPlugin,
                light_pattern::packed::PackedPlugin,
                lights::LightsPlugin,
                #[cfg(not(target_arch = "wasm32"))]
                medium::MediumPlugin,
                picture::PicturePlugin,
                surroundings::SurroundingsPlugin,
                turntable::TurntablePlugin,
                view::ViewPlugin,
            ))
            .add_systems(
                PostUpdate,
                history::record_moves
                    .run_if(resource_exists::<crate::GizmoState>)
                    .before(TransformSystems::Propagate),
            );
        #[cfg(feature = "mesh_painting")]
        app.add_plugins(scattering::ScatteringPlugin);
    }
}

/// Surroundings from a file, which the project carries along.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Panorama {
    pub name: String,
    pub light: Environment,
}

/// A picture of four colors that a lamp can throw.
#[cfg(test)]
pub(crate) fn example_slide() -> Arc<light_pattern::Slide> {
    Arc::new(light_pattern::Slide::example())
}

/// The look of the scene apart from its objects and lights.
#[derive(Resource, Clone, Default)]
pub(crate) struct SceneLook {
    pub surroundings: Surroundings,
    pub panorama: Option<Arc<Panorama>>,
    pub view: ViewSettings,
    pub render: pentimento_ipc::RenderProfile,
    pub bounce: pentimento_ipc::BounceSettings,
    /// Water or air between the camera and the objects.
    pub medium: Option<Medium>,
    /// The next click sets the distance that is in focus.
    pub picking_focus: bool,
    pub turntable: Option<Turntable>,
    pub cameras: Vec<pentimento_ipc::SavedCamera>,
}

/// Everything that one step of undo can change at once.
#[derive(Clone)]
pub(crate) struct LookSettings {
    surroundings: Surroundings,
    panorama: Option<Arc<Panorama>>,
    view: ViewSettings,
    render: pentimento_ipc::RenderProfile,
    bounce: pentimento_ipc::BounceSettings,
    medium: Option<Medium>,
    cameras: Vec<pentimento_ipc::SavedCamera>,
    sky: LightingSettings,
    shading: AmbientOcclusionSettings,
}

impl LookSettings {
    fn of(world: &World) -> Self {
        let look = world.resource::<SceneLook>();
        let sky = world.get_resource::<crate::SceneLighting>();
        let shading = world.get_resource::<crate::SceneAmbientOcclusion>();
        Self {
            surroundings: look.surroundings.clone(),
            panorama: look.panorama.clone(),
            view: look.view.clone(),
            render: look.render,
            bounce: look.bounce,
            medium: look.medium.clone(),
            cameras: look.cameras.clone(),
            sky: sky.map(|s| s.settings.clone()).unwrap_or_default(),
            shading: shading.map(|s| s.settings.clone()).unwrap_or_default(),
        }
    }

    fn restore(self, world: &mut World) {
        let mut look = world.resource_mut::<SceneLook>();
        look.surroundings = self.surroundings;
        look.panorama = self.panorama;
        look.view = self.view;
        look.render = self.render;
        look.bounce = self.bounce;
        look.medium = self.medium;
        look.cameras = self.cameras;
        if let Some(mut sky) = world.get_resource_mut::<crate::SceneLighting>()
            && sky.settings != self.sky
        {
            sky.settings = self.sky;
        }
        if let Some(mut shading) = world.get_resource_mut::<crate::SceneAmbientOcclusion>()
            && shading.settings != self.shading
        {
            shading.update(self.shading);
        }
    }
}

/// Tell the user why something was not done.
fn tell(world: &mut World, message: String) {
    if let Some(mut outbound) = world.get_resource_mut::<crate::OutboundUiMessages>() {
        outbound.send(BevyToUi::Error {
            code: "look_rejected".into(),
            message,
        });
    }
}

/// Whether nothing but object mode is active, where lights and handles are shown.
fn object_mode(gizmo: Option<Res<crate::GizmoState>>) -> bool {
    gizmo.is_some_and(|gizmo| gizmo.always_visible)
}
