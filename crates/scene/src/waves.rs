//! How thin films and glass part the waves of light, smoke that fills an object and hair
//! that grows on it.
use bevy::prelude::*;
use pentimento_ipc::{Hair, Optics, Smoke};

/// What a [`StandardMaterial`] has no place for, because only the path tracer shows it.
#[derive(Component, Clone, Copy, Debug, PartialEq)]
pub(crate) struct Waves {
    /// Thickness of a clear film in nanometres, and its index of refraction.
    pub film: f32,
    pub film_ior: f32,
    pub dispersion: f32,
    pub smoke: Option<Smoke>,
    pub hair: Option<Hair>,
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
            smoke: optics.smoke,
            hair: optics.hair,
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
    pub fn key(self) -> ([u32; 3], Option<[u32; 7]>, Option<[u32; 9]>) {
        let smoke = self.smoke.map(|s| {
            let numbers = [s.thickness, s.forward, s.uneven, s.size, s.softness];
            let [a, b, c, d, e] = numbers.map(f32::to_bits);
            [a, b, c, d, e, s.detail, s.seed]
        });
        let hair = self.hair.map(|h| {
            let numbers = [
                h.length,
                h.thickness,
                h.droop,
                h.curl,
                h.clump,
                h.uneven,
                h.roughness,
            ];
            let [a, b, c, d, e, f, g] = numbers.map(f32::to_bits);
            [a, b, c, d, e, f, g, h.count, h.seed]
        });
        let waves = [self.film, self.film_ior, self.dispersion];
        (waves.map(f32::to_bits), smoke, hair)
    }

    pub fn of_object(world: &World, entity: Entity) -> Self {
        world.get(entity).copied().unwrap_or_default()
    }
}
