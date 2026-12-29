//! Edit the same light documents the desktop saves. The agent validates the
//! whole batch before publishing it, so a file error cannot change the scene.
use super::*;
use crate::agent::{Light, Lighting, PlacedLight};
use std::path::Path;

impl LookDocument {
    /// A picture with a familiar name may have been replaced. Track the
    /// actual immutable image without comparing all its pixels on every edit.
    pub(crate) fn light_states(&self) -> impl Iterator<Item = (u32, impl PartialEq + '_)> {
        self.lights.iter().map(|light| {
            let picture = light
                .picture
                .and_then(|i| self.pictures.get(i))
                .map(Arc::as_ptr);
            (light.id, (light, picture))
        })
    }

    pub(crate) fn lighting(&self) -> Lighting {
        Lighting {
            sources: self
                .lights
                .iter()
                .map(|source| Light {
                    id: source.id,
                    light: PlacedLight {
                        name: source.name.clone(),
                        position: source.translation,
                        rotation_xyzw: source.rotation,
                        settings: source.light.clone(),
                    },
                    picture: source
                        .picture
                        .and_then(|i| self.pictures.get(i))
                        .map(|image| image.name.clone()),
                })
                .collect(),
            surroundings: self.surroundings.clone().unwrap_or_default(),
            panorama: self.panorama.as_ref().map(|p| p.name.clone()),
            medium: self.medium.clone(),
            view: self.view.clone().unwrap_or_default(),
        }
    }

    pub(crate) fn next_id(&self) -> u32 {
        self.lights
            .iter()
            .map(|l| l.id)
            .max()
            .unwrap_or(0)
            .saturating_add(1)
    }

    pub(crate) fn put_light(
        &mut self,
        next: &mut u32,
        id: Option<u32>,
        light: PlacedLight,
        picture: Option<&Path>,
    ) -> Result<(), String> {
        let previous = id.map(|id| self.index_of(id)).transpose()?;
        let id = if let Some(index) = previous {
            self.lights[index].id
        } else {
            let id = *next;
            *next = next.checked_add(1).ok_or("No light identifier available")?;
            id
        };
        let rotation = Quat::from_array(light.rotation_xyzw);
        if !rotation.is_finite()
            || (rotation.length_squared() - 1.).abs() >= 1e-3
            || !Vec3::from(light.position).is_finite()
        {
            return Err(
                "Supply a finite world position and a unit XYZW quaternion for the light".into(),
            );
        }
        if light.name.trim().is_empty() || light.name.len() > commands::LONGEST_NAME {
            return Err(format!(
                "Use a nonempty light name of at most {} bytes",
                commands::LONGEST_NAME
            ));
        }
        lights::validate(&light.settings)?;
        let picture = if let Some(path) = picture {
            let slide = Slide::read(path)?;
            let known = self.pictures.iter().position(|p| **p == slide);
            Some(known.unwrap_or_else(|| {
                self.pictures.push(Arc::new(slide));
                self.pictures.len() - 1
            }))
        } else {
            previous.and_then(|index| self.lights[index].picture)
        };
        let entry = LightDocument {
            id,
            name: light.name,
            translation: light.position,
            rotation: rotation.normalize().to_array(),
            light: light.settings,
            picture,
        };
        match previous {
            Some(index) => {
                self.lights[index] = entry;
                self.prune_pictures();
            }
            None => self.lights.push(entry),
        }
        Ok(())
    }

    fn index_of(&self, id: u32) -> Result<usize, String> {
        self.lights
            .iter()
            .position(|l| l.id == id)
            .ok_or_else(|| format!("Unknown light {id}. Inspect lighting.sources for current IDs"))
    }

    pub(crate) fn remove_light(&mut self, id: u32) -> Result<(), String> {
        let index = self.index_of(id)?;
        self.lights.remove(index);
        self.prune_pictures();
        Ok(())
    }

    fn prune_pictures(&mut self) {
        if self.pictures.is_empty() {
            return;
        }
        let mut slots = vec![None; self.pictures.len()];
        let mut keep = Vec::new();
        for light in &mut self.lights {
            if let Some(index) = light.picture {
                light.picture = Some(*slots[index].get_or_insert_with(|| {
                    keep.push(self.pictures[index].clone());
                    keep.len() - 1
                }));
            }
        }
        self.pictures = keep;
    }

    pub(crate) fn set_surroundings(
        &mut self,
        settings: Surroundings,
        panorama: Option<&Path>,
    ) -> Result<(), String> {
        commands::validate_surroundings(&settings)?;
        if let Some(path) = panorama {
            self.panorama = Some(Arc::new(super::super::surroundings::read(path)?));
        }
        self.surroundings = Some(settings);
        Ok(())
    }

    pub(crate) fn bounce(&self) -> pentimento_ipc::BounceSettings {
        self.bounce.unwrap_or_default()
    }

    pub(crate) fn set_bounce(
        &mut self,
        settings: pentimento_ipc::BounceSettings,
    ) -> Result<(), String> {
        settings.validate()?;
        self.bounce = Some(settings);
        Ok(())
    }

    pub(crate) fn set_profile(
        &mut self,
        profile: pentimento_ipc::RenderProfile,
    ) -> Result<(), String> {
        profile.validate()?;
        self.render = Some(profile);
        Ok(())
    }

    pub(crate) fn set_view(&mut self, settings: ViewSettings) -> Result<(), String> {
        commands::validate_view(&settings)?;
        self.view = Some(settings);
        Ok(())
    }

    pub(crate) fn set_medium(&mut self, settings: Option<Medium>) -> Result<(), String> {
        if let Some(m) = &settings {
            medium::validate(m)?;
        }
        self.medium = settings;
        Ok(())
    }
}
