//! Lights and look together, to come back to them.
use super::history::{self, Change, Subject};
use super::{LookSettings, SceneLight};
use bevy::ecs::entity_disabling::Disabled;
use bevy::prelude::*;

#[derive(Clone)]
struct Placed {
    entity: Entity,
    light: SceneLight,
    name: Name,
    place: Transform,
}

/// All lights as they are placed and set, with surroundings, camera values and haze.
#[derive(Clone)]
pub(crate) struct Arrangement {
    settings: LookSettings,
    lights: Vec<Placed>,
}

impl Arrangement {
    pub fn of(world: &mut World) -> Self {
        // A deleted light is kept, too, because undo can bring it back.
        let mut lights = world.query::<(Entity, &SceneLight, &Name, &Transform, Has<Disabled>)>();
        let lights = lights
            .iter(world)
            .map(|(entity, light, name, place, _)| Placed {
                entity,
                light: light.clone(),
                name: name.clone(),
                place: *place,
            })
            .collect();
        Self {
            settings: LookSettings::of(world),
            lights,
        }
    }

    /// Change lights and look in one step.
    pub fn change(world: &mut World, change: impl FnOnce(&mut World)) {
        let before = Self::of(world);
        history::record(world, Subject::Once, Change::Arrangement(Box::new(before)));
        change(world);
    }

    /// Set up the lights and the look as one step that can be undone. The lens, saved
    /// cameras and the size of pictures are no part of the look, so they stay.
    pub fn bring_back(mut self, world: &mut World) {
        let before = Self::of(world);
        let now = &before.settings;
        self.settings.cameras.clone_from(&now.cameras);
        self.settings.render = now.render;
        self.settings.view = pentimento_ipc::ViewSettings {
            exposure: self.settings.view.exposure,
            tone: self.settings.view.tone,
            bloom: self.settings.view.bloom,
            ..now.view.clone()
        };
        Self::change(world, |world| self.restore(world));
    }

    /// Set up everything as it was. Lights that came later are switched off. Lights that
    /// were deleted stay so.
    pub fn restore(self, world: &mut World) {
        let mut later = world.query::<(Entity, &mut SceneLight)>();
        for (entity, mut light) in later.iter_mut(world) {
            if light.settings.enabled && !self.lights.iter().any(|l| l.entity == entity) {
                light.settings.enabled = false;
            }
        }
        for light in self.lights {
            let Ok(mut entity) = world.get_entity_mut(light.entity) else {
                continue;
            };
            if entity.get::<SceneLight>() != Some(&light.light) {
                entity.insert(light.light);
            }
            entity.insert((light.name, light.place));
        }
        self.settings.restore(world);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::look::SceneLook;
    use pentimento_ipc::{LightKind, LightSettings};

    #[test]
    fn a_look_comes_back_in_one_step_and_leaves_the_lens_alone() {
        let mut world = World::new();
        world.init_resource::<SceneLook>();
        let light = |id| {
            let settings = LightSettings::new(LightKind::Spot);
            let slide = None;
            let light = SceneLight {
                id,
                settings,
                slide,
            };
            (light, Name::new("Lamp"), Transform::from_xyz(1., 2., 3.))
        };
        let first = world.spawn(light(1)).id();
        let kept = Arrangement::of(&mut world);
        world
            .get_mut::<SceneLight>(first)
            .unwrap()
            .settings
            .intensity = 5.;
        world.get_mut::<Transform>(first).unwrap().translation = Vec3::ZERO;
        let later = world.spawn(light(2)).id();
        let mut look = world.resource_mut::<SceneLook>();
        (look.view.exposure, look.view.field_of_view) = (3., 20.);
        kept.bring_back(&mut world);
        let on = |world: &World, of| world.get::<SceneLight>(of).unwrap().settings.enabled;
        let at = |world: &World| world.get::<Transform>(first).unwrap().translation;
        assert!(on(&world, first) && !on(&world, later));
        assert_eq!(at(&world), Vec3::new(1., 2., 3.));
        let view = &world.resource::<SceneLook>().view;
        assert_eq!(
            view.exposure,
            pentimento_ipc::ViewSettings::default().exposure
        );
        assert_eq!(view.field_of_view, 20.);
        assert!(history::undo(&mut world));
        assert!(on(&world, later));
        assert_eq!(at(&world), Vec3::ZERO);
        assert_eq!(world.resource::<SceneLook>().view.exposure, 3.);
    }
}
