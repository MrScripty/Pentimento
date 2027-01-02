//! A clear film that is as thin as the waves of light, as on soap bubbles and oil.
//!
//! Belcour and Barla (2017), A Practical Extension to Microfacet Theory for the Modeling
//! of Varying Iridescence, with the parameters of glTF (`KHR_materials_iridescence`). glTF
//! takes Schlick's approximation for both sides of the film, which makes it far too bright
//! along the surface. Here the outer side reflects as Fresnel's equations say. What is below
//! can be metal, which they do not describe without its absorption.
use super::*;
use glam::Mat3;

const XYZ_TO_REC709: Mat3 = Mat3::from_cols_array(&[
    3.2404542, -0.969266, 0.0556434, -1.5371385, 1.8760108, -0.2040259, -0.4985314, 0.041556,
    1.0572252,
]);
/// Below this the film gives way to the bare surface, in nanometres.
const VANISHING: f32 = 0.03;
/// Cosines and shares that stand for all directions of even light.
const PLACES: [f32; 3] = [0.335_710_7, std::f32::consts::FRAC_1_SQRT_2, 0.941_965_3];
const SHARES: [f32; 3] = [5. / 18., 8. / 18., 5. / 18.];

#[derive(Clone, Copy, Debug)]
pub(crate) struct Film {
    thickness: f32,
    ior: f32,
    /// The part of the surface that it covers.
    share: f32,
    to_working: Mat3,
    /// What the energy tables take for the reflectance, at each cosine of [`PLACES`]. First
    /// for what is no metal below the film, then for metal.
    reflectance: [[Vec3; 3]; 2],
}

fn square(v: f32) -> f32 {
    v * v
}

fn contrast(a: f32, b: f32) -> f32 {
    square((a - b) / (a + b))
}

impl Film {
    /// The thickness is in nanometres. None without a film.
    pub(crate) fn new(
        thickness: f32,
        ior: f32,
        dielectric_f0: Vec3,
        metal_f0: Vec3,
        to_working: Mat3,
    ) -> Option<Self> {
        if thickness <= 0. {
            return None;
        }
        let mut film = Self {
            thickness,
            ior,
            share: 1.,
            to_working,
            reflectance: [[Vec3::ZERO; 3]; 2],
        };
        film.reflectance =
            [dielectric_f0, metal_f0].map(|f0| PLACES.map(|cosine| film.f0(f0, cosine)));
        Some(film)
    }

    /// A film with holes too small to see.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn covering(mut self, share: f32, bare: [Vec3; 2]) -> Self {
        self.share = share;
        for (places, bare) in self.reflectance.iter_mut().zip(bare) {
            for value in places {
                *value = bare.lerp(*value, share);
            }
        }
        self
    }

    /// What the eye makes of waves that are late by `path` nanometres and turned by `turn`.
    fn interference(&self, path: f32, turn: Vec3) -> Vec3 {
        let phase = TAU * path * 1e-9;
        let wave = |value: f32, place: f32, variance: f32, turn: f32| {
            value
                * (TAU * variance).sqrt()
                * (place * phase + turn).cos()
                * (-variance * phase * phase).exp()
        };
        // Each channel has its own turn, so each needs all three curves.
        let rgb = turn.to_array().map(|turn| {
            let x = wave(5.4856e-13, 1.6810e6, 4.3278e9, turn)
                + wave(9.7470e-14, 2.2399e6, 4.5282e9, turn);
            let y = wave(4.4201e-13, 1.7953e6, 9.3046e9, turn);
            let z = wave(5.2481e-13, 2.2084e6, 6.6121e9, turn);
            self.to_working * (XYZ_TO_REC709 * (Vec3::new(x, y, z) / 1.0685e-7))
        });
        Vec3::new(rgb[0].x, rgb[1].y, rgb[2].z)
    }

    /// Reflectance of the film and what is below it. The cosine is the one in air.
    pub(crate) fn reflection(&self, f0: Vec3, cosine: f32) -> Vec3 {
        let cosine = cosine.clamp(0., 1.);
        let t = (self.thickness / VANISHING).min(1.);
        let ior = 1. + (self.ior - 1.) * t * t * (3. - 2. * t);
        if cosine == 0. {
            return Vec3::ONE;
        }
        // The film is at least as dense as air, so some light always enters.
        let below = (1. - (1. - cosine * cosine) / (ior * ior)).sqrt();
        let outer = 0.5 * (contrast(cosine, ior * below) + contrast(ior * cosine, below));
        let root = f0.clamp(Vec3::ZERO, Vec3::splat(0.9999)).sqrt();
        let base_ior = (Vec3::ONE + root) / (Vec3::ONE - root);
        let inner = fresnel(base_ior.to_array().map(|b| contrast(b, ior)).into(), below);
        // A reflection from a denser material turns the wave around.
        let turn = Vec3::from(base_ior.to_array().map(|b| if b < ior { PI } else { 0. })) + PI;
        let path = 2. * ior * self.thickness * below;
        let through = 1. - outer;
        let both = (inner * outer).clamp(Vec3::splat(1e-5), Vec3::splat(0.9999));
        let loss = both.sqrt();
        let series = inner * square(through) / (Vec3::ONE - both);
        let mut light = Vec3::splat(outer) + series;
        let mut share = series - through;
        for order in [1., 2.] {
            share *= loss;
            light += share * 2. * self.interference(order * path, turn * order);
        }
        // Some colors of the spectrum lie outside of the color space.
        let light = light.clamp(Vec3::ZERO, Vec3::ONE);
        if self.share < 1. {
            return fresnel(f0, cosine).lerp(light, self.share);
        }
        light
    }

    /// The reflectance at right angles that gives this one at the cosine.
    fn f0(&self, f0: Vec3, cosine: f32) -> Vec3 {
        let rim = (1. - cosine).powi(5);
        ((self.reflection(f0, cosine) - rim) / (1. - rim)).clamp(Vec3::ZERO, Vec3::ONE)
    }

    /// For the energy tables, at a cosine or in the mean over all directions.
    fn table_f0(&self, metal: bool, cosine: Option<f32>) -> Vec3 {
        let [a, b, c] = self.reflectance[usize::from(metal)];
        let Some(cosine) = cosine else {
            return a * SHARES[0] + b * SHARES[1] + c * SHARES[2];
        };
        let part = |i: usize| ((cosine - PLACES[i]) / (PLACES[i + 1] - PLACES[i])).clamp(0., 1.);
        a.lerp(b, part(0)).lerp(c, part(1))
    }
}

impl Hit {
    /// What the energy tables take for the reflectance at this cosine, or for the mean.
    pub(super) fn table_f0(&self, metal: bool, cosine: Option<f32>) -> Vec3 {
        let f0 = if metal {
            self.color
        } else {
            self.dielectric_f0
        };
        match &self.film {
            None => f0,
            Some(film) => film.table_f0(metal, cosine),
        }
    }

    pub(super) fn reflected(&self, metal: bool, cosine: f32) -> Vec3 {
        let f0 = if metal {
            self.color
        } else {
            self.dielectric_f0
        };
        match &self.film {
            None => fresnel(f0, cosine),
            Some(film) => film.reflection(f0, cosine),
        }
    }
}

/// How the colors of a wave, from red at 0 to violet at 1, add up to white.
pub(crate) fn hue(wave: f32) -> Vec3 {
    let x = 2. * wave;
    Vec3::new(
        4. * (1. - x).max(0.),
        2. * (1. - (x - 1.).abs()),
        4. * (x - 1.).max(0.),
    )
}

/// The index of refraction of glass for a wave, relative to that of the middle one.
/// Colors then have the mean indices of `KHR_materials_dispersion` in glTF.
pub(crate) fn spread(ior: f32, dispersion: f32, wave: f32) -> f32 {
    1. + (ior - 1.) / ior * 0.0375 * dispersion * (2. * wave - 1.)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_vanishing_film_leaves_the_bare_surface() {
        for f0 in [Vec3::splat(0.04), Vec3::new(0.9, 0.6, 0.2)] {
            for cosine in [0.2, 0.5, 1.] {
                let film = Film::new(1e-4, 1.3, f0, f0, Mat3::IDENTITY).unwrap();
                let (a, b) = (film.reflection(f0, cosine), fresnel(f0, cosine));
                assert!(a.abs_diff_eq(b, 0.06), "{a} {b}");
            }
        }
        assert!(Film::new(0., 1.3, Vec3::ONE, Vec3::ONE, Mat3::IDENTITY).is_none());
    }

    #[test]
    fn waves_add_up_to_white_with_the_indices_of_gltf() {
        let count = 3000;
        let waves = (0..count).map(|i| (i as f32 + 0.5) / count as f32);
        let mut sum = Vec3::ZERO;
        let mut iors = Vec3::ZERO;
        for wave in waves {
            sum += hue(wave) / count as f32;
            iors += hue(wave) * (1.5 * spread(1.5, 1., wave)) / count as f32;
        }
        assert!(sum.abs_diff_eq(Vec3::ONE, 1e-3), "{sum}");
        let half = 0.5 * 0.025;
        let expected = Vec3::new(1.5 - half, 1.5, 1.5 + half);
        assert!(iors.abs_diff_eq(expected, 2e-3), "{iors}");
    }
}
