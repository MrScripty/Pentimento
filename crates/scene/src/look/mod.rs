//! Lights, surroundings, the camera's look and undo in object mode.
//!
//! What the user sets is kept in [`SceneLook`] and in [`SceneLight`] components, which
//! the project saves. Systems bring the renderer up to date when they change.

mod area_shadows;
mod commands;
mod copies;
mod document;
pub(crate) mod environment;
pub(crate) mod history;
mod keys;
mod light_pattern;
mod lights;
mod medium;
mod picture;
mod reflections;
mod rehearsal;
#[cfg(feature = "mesh_painting")]
mod scattering;
mod studio;
mod surroundings;
#[cfg(test)]
mod tests;
mod turntable;
mod view;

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
pub(crate) use commands::{dispatch, set_shading, set_sky};
pub use copies::duplicate as duplicate_objects;
pub(crate) use document::{LookDocument, capture, install};
#[cfg(all(feature = "mesh_painting", feature = "sculpting"))]
pub(crate) use history::bake_is_next;
#[cfg(feature = "mesh_painting")]
pub(crate) use history::{Change, Subject, record};
#[cfg(feature = "sculpting")]
pub(crate) use history::{redo, undo};
pub(crate) use lights::{SceneLight, pick as pick_light};
#[cfg(all(test, feature = "mesh_painting", feature = "selection"))]
pub(crate) use scattering::ScatteringPlugin;

pub(crate) struct LookPlugin;

impl Plugin for LookPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<SceneLook>()
            .init_resource::<history::SceneHistory>()
            .add_plugins((
                area_shadows::AreaShadowsPlugin,
                commands::StatePlugin,
                keys::KeysPlugin,
                light_pattern::LightPatternPlugin,
                lights::LightsPlugin,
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

/// The look of the scene apart from its objects and lights.
#[derive(Resource, Clone, Default)]
pub(crate) struct SceneLook {
    pub surroundings: Surroundings,
    pub panorama: Option<Arc<Panorama>>,
    pub view: ViewSettings,
    /// Water or air between the camera and the objects.
    pub medium: Option<Medium>,
    /// The next click sets the distance that is in focus.
    pub picking_focus: bool,
    pub turntable: Option<Turntable>,
}

/// Everything that one step of undo can change at once.
#[derive(Clone)]
pub(crate) struct LookSettings {
    surroundings: Surroundings,
    panorama: Option<Arc<Panorama>>,
    view: ViewSettings,
    medium: Option<Medium>,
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
            medium: look.medium.clone(),
            sky: sky.map(|s| s.settings.clone()).unwrap_or_default(),
            shading: shading.map(|s| s.settings.clone()).unwrap_or_default(),
        }
    }

    fn restore(self, world: &mut World) {
        let mut look = world.resource_mut::<SceneLook>();
        look.surroundings = self.surroundings;
        look.panorama = self.panorama;
        look.view = self.view;
        look.medium = self.medium;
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
