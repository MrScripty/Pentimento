//! Daylight shared by the browser, diffuse probes and camera shots. The
//! directional light owns the disk. Sampling the sky never counts it twice.
use super::WHITE;
use bevy::prelude::*;
use pentimento_ipc::LightingSettings;
use std::f32::consts::PI;

pub(in crate::look) struct Sky {
    pub sun: Transform,
    /// Direct normal illuminance in lux after atmospheric attenuation.
    pub beam: Vec3,
    ground: Vec3,
    night: Vec3,
    day: f32,
    horizon: Vec3,
    zenith: Vec3,
}

impl Sky {
    pub fn new(settings: &LightingSettings) -> Self {
        let sun = crate::lighting::daylight(settings);
        let height = sun.back().y;
        let air = height.max(0.04).recip();
        let optical_depth = Vec3::new(0.082, 0.157, 0.34);
        let beam = (-optical_depth * air).exp()
            * crate::lighting::incident_sun(settings)
            * (height * 16.).clamp(0., 1.);
        let ground = beam * (0.3 * height.max(0.) / PI / WHITE);
        let day = (height * 4. + 0.1).clamp(0., 1.);
        let night = Vec3::new(0.002, 0.004, 0.009) * (0.1 + settings.moon_phase);
        let haze = (0.45 * settings.pollution + 0.7 * settings.cloudiness).min(1.);
        let horizon = Vec3::new(1.0, 1.2, 1.55);
        let zenith = Vec3::new(0.1, 0.22, 0.62).lerp(horizon, haze);
        Self {
            sun,
            beam,
            ground,
            night,
            day,
            horizon,
            zenith,
        }
    }

    /// Linear radiance, in the same units as a studio panorama.
    pub fn at(&self, dir: Vec3) -> Vec3 {
        if dir.y <= 0. {
            return self.ground + self.night * (1. - self.day);
        }
        let glow = dir.dot(*self.sun.back()).max(0.).powi(32);
        let above = self.horizon.lerp(self.zenith, dir.y * (2. - dir.y)) + 0.5 * glow;
        self.night.lerp(above, self.day)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn direct_sun_at_noon_dusk_and_with_a_manual_source() {
        let mut settings = LightingSettings::default();
        let noon = Sky::new(&settings);
        assert!(noon.beam.min_element() > 70000.);
        settings.time_of_day = 0.;
        assert_eq!(Sky::new(&settings).beam, Vec3::ZERO);
        settings.use_time_of_day = false;
        settings.sun_direction = [0., 1., 0.];
        settings.sun_color = [0., 1., 0.];
        settings.sun_intensity = 500.;
        let manual = Sky::new(&settings);
        assert!(manual.beam.y > 400. && manual.beam.y < 500.);
        assert_eq!(manual.beam.x + manual.beam.z, 0.);
    }
}
