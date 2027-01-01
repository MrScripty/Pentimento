//! How thin films and glass part the waves of light.
use bevy::prelude::*;
use pentimento_ipc::Optics;

/// What a [`StandardMaterial`] has no place for, because only the path tracer shows it.
#[derive(Component, Clone, Copy, Debug, PartialEq)]
pub(crate) struct Waves {
    /// Thickness of a clear film in nanometres, and its index of refraction.
    pub film: f32,
    pub film_ior: f32,
    pub dispersion: f32,
}

impl Default for Waves {
    fn default() -> Self {
        Self::of(&Optics::default())
    }
}

impl Waves {
    pub fn of(optics: &Optics) -> Self {
        Self {
            film: optics.film,
            film_ior: optics.film_ior,
            dispersion: optics.dispersion,
        }
    }

    /// Give them to an object. An ordinary one goes without.
    pub fn give(self, object: &mut EntityWorldMut) {
        if self == Self::default() {
            object.remove::<Self>();
        } else if object.get::<Self>() != Some(&self) {
            object.insert(self);
        }
    }

    /// Tells materials apart.
    pub fn key(self) -> [u32; 3] {
        [self.film, self.film_ior, self.dispersion].map(f32::to_bits)
    }

    pub fn of_object(world: &World, entity: Entity) -> Self {
        world.get(entity).copied().unwrap_or_default()
    }
}
