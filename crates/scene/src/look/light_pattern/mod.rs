//! Patterns that spot and sun lights shine through: caustics, or a picture.
//!
mod caustics;
pub(super) mod hooks;
pub(super) mod packed;
#[cfg(feature = "atmosphere")]
pub(super) mod sampling;
mod slide;

use super::SceneLight;
use bevy::math::Affine3A;
use bevy::prelude::*;
use pentimento_ipc::{LightKind, LightPattern, LightPatternKind, LightSettings};
pub(super) use slide::Slide;
use std::sync::Arc;

#[cfg(not(target_arch = "wasm32"))]
mod preview;
#[cfg(not(target_arch = "wasm32"))]
pub(super) use preview::{LightPatternPlugin, Patterns, extract, load, ready_for_picture, shader};

#[cfg(not(target_arch = "wasm32"))]
use preview::sampler;

/// Nets are made for this many steps of sharpness, which are hard to tell apart.
const STEPS: f32 = 20.0;
/// How far the two layers of a net drift at speed one, in repetitions for each second,
/// and how often the water sways in one.
const PACE: Vec2 = Vec2::new(0.022, 0.009);
const OTHER_PACE: Vec2 = Vec2::new(-0.012, 0.019);
const SWAYS: f32 = 0.07;

/// What a texture is made from.
#[derive(Clone, Debug)]
enum Source {
    /// A step of sharpness.
    Net(u8),
    Slide(Arc<Slide>),
}

impl PartialEq for Source {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Net(a), Self::Net(b)) => a == b,
            (Self::Slide(a), Self::Slide(b)) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }
}

impl Source {
    fn of(light: &SceneLight) -> Option<Self> {
        let pattern = light.settings.pattern.as_ref()?;
        match pattern.kind {
            LightPatternKind::Caustics => {
                Some(Self::Net((pattern.sharpness * STEPS).round() as u8))
            }
            LightPatternKind::Picture => light.slide.clone().map(Self::Slide),
        }
    }
}

/// Rows that turn a place in the world into one on the pattern: across, down, and by
/// how much both are divided. The last row is left for how far the pattern has moved.
fn rows(settings: &LightSettings, pattern: &LightPattern, place: Affine3A, aspect: f32) -> Mat4 {
    let own = Mat4::from(place.inverse());
    // Seen from the light, a picture is upright.
    let (right, down, behind) = (own.row(0), -own.row(1), own.row(2));
    let (scale, depth) = match settings.kind {
        LightKind::Spot => {
            let edge = (settings.cone * 0.5).to_radians().tan();
            (0.5 / (edge * pattern.size), -behind)
        }
        _ => (1.0 / pattern.size, Vec4::W),
    };
    let (sin, cos) = pattern.turn.to_radians().sin_cos();
    let across = (right * cos + down * sin) * scale;
    let below = (down * cos - right * sin) * scale * aspect;
    Mat4::from_cols(across, below, depth, Vec4::ZERO)
}

pub(super) fn validate(settings: &LightSettings) -> Result<(), String> {
    let Some(pattern) = &settings.pattern else {
        return Ok(());
    };
    if !matches!(settings.kind, LightKind::Spot | LightKind::Directional) {
        return Err("Only spot and directional lights shine through a pattern.".into());
    }
    let unit = |v: f32| (0.0..=1.0).contains(&v);
    let valid = (0.01..=1000.0).contains(&pattern.size)
        && unit(pattern.strength)
        && unit(pattern.sharpness)
        && (-360.0..=360.0).contains(&pattern.turn)
        && (0.0..=20.0).contains(&pattern.drift);
    valid
        .then_some(())
        .ok_or("These values of the light's pattern are not possible.".into())
}

/// A project carries its own slides. The number of texture slots in a
/// particular preview renderer has no bearing on whether this is editable.
pub(super) fn check_slide(settings: &LightSettings, attached: bool) -> Result<(), String> {
    if !attached
        && settings
            .pattern
            .as_ref()
            .is_some_and(|p| p.kind == LightPatternKind::Picture)
    {
        return Err("Choose a picture for the light first.".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Where a place in the world lies on the pattern, as the shader finds it.
    fn on_pattern(rows: Mat4, at: Vec3) -> Vec2 {
        let whole = at.extend(1.0);
        let across = Vec2::new(rows.x_axis.dot(whole), rows.y_axis.dot(whole));
        across / rows.z_axis.dot(whole) + 0.5
    }

    fn pattern(size: f32, turn: f32) -> LightPattern {
        LightPattern {
            size,
            turn,
            ..LightPattern::new(LightPatternKind::Picture, LightKind::Spot)
        }
    }

    #[test]
    fn a_picture_fills_the_cone_and_is_upright() {
        // It looks along -Z from one metre away.
        let place = Affine3A::from_translation(Vec3::Z);
        let light = LightSettings {
            cone: 90.0,
            ..LightSettings::new(LightKind::Spot)
        };
        let rows = |pattern| rows(&light, &pattern, place, 1.0);
        let near = |a: Vec2, b: Vec2| assert!(a.distance(b) < 1.0e-5, "{a} {b}");
        near(
            on_pattern(rows(pattern(1.0, 0.0)), Vec3::ZERO),
            Vec2::splat(0.5),
        );
        let corner = Vec3::new(-1.0, 1.0, 0.0);
        near(on_pattern(rows(pattern(1.0, 0.0)), corner), Vec2::ZERO);
        near(
            on_pattern(rows(pattern(2.0, 0.0)), corner),
            Vec2::splat(0.25),
        );
        near(
            on_pattern(rows(pattern(1.0, 90.0)), corner),
            Vec2::new(0.0, 1.0),
        );
    }

    #[test]
    fn a_sun_repeats_its_pattern_every_so_many_metres() {
        let place = Transform::from_xyz(4.0, 9.0, 1.0).looking_to(Vec3::NEG_Y, Vec3::NEG_Z);
        let light = LightSettings::new(LightKind::Directional);
        let rows = rows(&light, &pattern(3.0, 0.0), place.compute_affine(), 1.0);
        let at = |x: f32, y: f32| on_pattern(rows, Vec3::new(x, y, 2.0));
        assert!((at(7.0, 0.0).x - at(4.0, 0.0).x - 1.0).abs() < 1.0e-5);
        assert!(at(4.0, 0.0).distance(at(4.0, -50.0)) < 1.0e-5);
    }

    #[test]
    fn a_picture_must_be_attached_before_projecting_it() {
        let mut settings = LightSettings::new(LightKind::Spot);
        settings.pattern = Some(pattern(1., 0.));
        assert!(check_slide(&settings, false).is_err());
        check_slide(&settings, true).unwrap();
        settings.pattern = None;
        check_slide(&settings, false).unwrap();
    }
}
