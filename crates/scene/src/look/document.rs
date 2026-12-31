//! Lights and look in a project file.

use super::light_pattern::{self, Slide};
use super::{Panorama, SceneLight, SceneLook, commands, history, lights, medium};
use bevy::prelude::*;
use pentimento_ipc::{LightSettings, Medium, Surroundings, SurroundingsKind, ViewSettings};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// Everything that differs from a new scene. Older projects have none of it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub(crate) struct LookDocument {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    lights: Vec<LightDocument>,
    /// What lights shine through, each picture once.
    #[serde(with = "slides", skip_serializing_if = "Vec::is_empty")]
    pictures: Vec<Arc<Slide>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    surroundings: Option<Surroundings>,
    #[serde(with = "shared", skip_serializing_if = "Option::is_none")]
    panorama: Option<Arc<Panorama>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    view: Option<ViewSettings>,
    #[serde(skip_serializing_if = "Option::is_none")]
    render: Option<pentimento_ipc::RenderProfile>,
    #[serde(skip_serializing_if = "Option::is_none")]
    bounce: Option<pentimento_ipc::BounceSettings>,
    #[serde(skip_serializing_if = "Option::is_none")]
    medium: Option<Medium>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    cameras: Vec<pentimento_ipc::SavedCamera>,
}

/// A panorama is large, so saving shares it with the scene.
mod shared {
    use super::*;
    use serde::{Deserializer, Serializer};

    pub fn serialize<S: Serializer>(of: &Option<Arc<Panorama>>, to: S) -> Result<S::Ok, S::Error> {
        of.as_deref().serialize(to)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        from: D,
    ) -> Result<Option<Arc<Panorama>>, D::Error> {
        Ok(Option::<Panorama>::deserialize(from)?.map(Arc::new))
    }
}

/// The same for the pictures of lights.
mod slides {
    use super::*;
    use serde::{Deserializer, Serializer};

    pub fn serialize<S: Serializer>(of: &[Arc<Slide>], to: S) -> Result<S::Ok, S::Error> {
        to.collect_seq(of.iter().map(|slide| &**slide))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(from: D) -> Result<Vec<Arc<Slide>>, D::Error> {
        let slides = Vec::<Slide>::deserialize(from)?;
        Ok(slides.into_iter().map(Arc::new).collect())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct LightDocument {
    id: u32,
    name: String,
    translation: [f32; 3],
    rotation: [f32; 4],
    light: LightSettings,
    /// Which of the pictures was chosen for it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    picture: Option<usize>,
}

impl LightDocument {
    fn light(&self, pictures: &[Arc<Slide>]) -> SceneLight {
        SceneLight {
            id: self.id,
            settings: self.light.clone(),
            slide: self.picture.and_then(|i| pictures.get(i)).cloned(),
        }
    }
}

#[cfg(all(feature = "agent", not(target_arch = "wasm32")))]
#[path = "agent.rs"]
mod agent;

impl LookDocument {
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn profile(&self) -> pentimento_ipc::RenderProfile {
        self.render.unwrap_or_default()
    }

    /// Memory that the panorama and the pictures of lights take.
    pub fn byte_count(&self) -> usize {
        let pictures = self.pictures.iter().map(|slide| slide.bytes());
        let panorama = self.panorama.as_ref().map_or(0, |p| p.light.bytes());
        panorama + pictures.sum::<usize>()
    }

    pub fn validate(&self) -> Result<(), String> {
        let damaged = || "The project's lights are damaged.".to_string();
        self.pictures
            .iter()
            .try_for_each(|slide| slide.validate())?;
        let mut ids = std::collections::HashSet::new();
        for light in &self.lights {
            if light.picture.is_some_and(|i| i >= self.pictures.len()) {
                return Err(damaged());
            }
            lights::validate(&light.light)?;
            light_pattern::check_slide(&light.light, light.picture.is_some())?;
            let rotation = Quat::from_array(light.rotation);
            let placed = Vec3::from_array(light.translation).is_finite()
                && rotation.is_finite()
                && (rotation.length_squared() - 1.0).abs() < 1.0e-3;
            if !placed || light.name.len() > commands::LONGEST_NAME {
                return Err(damaged());
            }
            if light.id == 0 || light.id == u32::MAX || !ids.insert(light.id) {
                return Err(damaged());
            }
        }
        if let Some(panorama) = &self.panorama {
            panorama.light.validate()?;
        }
        if let Some(surroundings) = &self.surroundings {
            commands::validate_surroundings(surroundings)?;
            if surroundings.kind == SurroundingsKind::Image && self.panorama.is_none() {
                return Err("The project's surroundings are missing.".into());
            }
        }
        super::cameras::validate(&self.cameras)?;
        if let Some(settings) = &self.bounce {
            settings.validate()?;
        }
        if let Some(profile) = &self.render {
            profile.validate()?;
        }
        self.medium.as_ref().map_or(Ok(()), medium::validate)?;
        self.view.as_ref().map_or(Ok(()), commands::validate_view)
    }
}

/// The look of the scene, or none if it is that of a new one.
pub(crate) fn capture(world: &mut World) -> Option<LookDocument> {
    let look = world.get_resource::<SceneLook>()?.clone();
    let mut query = world.query::<(&SceneLight, &Name, &Transform)>();
    let mut lights: Vec<_> = query.iter(world).collect();
    lights.sort_by_key(|(light, ..)| light.id);
    let mut pictures: Vec<Arc<Slide>> = Vec::new();
    let mut number = |slide: &Arc<Slide>| {
        let known = pictures.iter().position(|p| Arc::ptr_eq(p, slide));
        known.unwrap_or_else(|| {
            pictures.push(slide.clone());
            pictures.len() - 1
        })
    };
    let lights = lights
        .into_iter()
        .map(|(light, name, place)| LightDocument {
            id: light.id,
            name: name.to_string(),
            translation: place.translation.to_array(),
            rotation: place.rotation.normalize().to_array(),
            light: light.settings.clone(),
            picture: light.slide.as_ref().map(&mut number),
        })
        .collect();
    let document = LookDocument {
        lights,
        pictures,
        surroundings: Some(look.surroundings).filter(|s| *s != Surroundings::default()),
        panorama: look.panorama,
        view: Some(look.view).filter(|v| *v != ViewSettings::default()),
        medium: look.medium,
        cameras: look.cameras,
        bounce: Some(look.bounce).filter(|s| *s != pentimento_ipc::BounceSettings::default()),
        render: Some(look.render).filter(|s| *s != pentimento_ipc::RenderProfile::default()),
    };
    (document != LookDocument::default()).then_some(document)
}

/// Replace lights and look with those of a checked document.
pub(crate) fn install(world: &mut World, document: Option<LookDocument>) {
    history::clear(world);
    if !world.contains_resource::<SceneLook>() && document.is_none() {
        return;
    }
    let mut old = world.query_filtered::<Entity, With<SceneLight>>();
    let old: Vec<Entity> = old.iter(world).collect();
    for entity in old {
        world.despawn(entity);
    }
    let document = document.unwrap_or_default();
    for light in document.lights {
        let own = light.light(&document.pictures);
        let place = Transform {
            translation: Vec3::from_array(light.translation),
            rotation: Quat::from_array(light.rotation).normalize(),
            scale: Vec3::ONE,
        };
        let entity = world.spawn((own, Name::new(light.name), place)).id();
        let selectable = SceneLight::selection_id(light.id);
        crate::selection::register(world, entity, selectable, false);
    }
    world.insert_resource(SceneLook {
        surroundings: document.surroundings.unwrap_or_default(),
        panorama: document.panorama,
        view: document.view.unwrap_or_default(),
        medium: document.medium,
        cameras: document.cameras,
        render: document.render.unwrap_or_default(),
        bounce: document.bounce.unwrap_or_default(),
        ..default()
    });
}
