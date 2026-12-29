//! Inputs for the WebGL camera pass. The camera owns focus and projection.
//! Lighting and paint remain part of the ordinary shared scene.
use super::DepthEffects;
use crate::look::{MediumNumbers, SceneLook, WHITE, exact_colors};
use crate::{MainCamera, PaintMode, SceneAmbientOcclusion};
use bevy::camera::Exposure;
use bevy::post_process::dof::{DepthOfField, calculate_focal_length};
use bevy::prelude::*;

type Lens<'a> = (
    &'a Projection,
    &'a GlobalTransform,
    &'a Exposure,
    Option<&'a DepthOfField>,
);

pub(super) fn camera_effects(
    look: Option<Res<SceneLook>>,
    ao: Option<Res<SceneAmbientOcclusion>>,
    paint: Option<Res<PaintMode>>,
    cameras: Query<Lens, With<MainCamera>>,
    lights: Query<(&DirectionalLight, &GlobalTransform, &Visibility)>,
    time: Res<Time>,
    mut effects: ResMut<DepthEffects>,
) {
    let mut next = DepthEffects::default();
    let Ok((Projection::Perspective(projection), camera, exposure, lens)) = cameras.single() else {
        effects.set_if_neq(next);
        return;
    };
    if exact_colors(paint.as_deref()) {
        effects.set_if_neq(next);
        return;
    }
    next.camera.x = projection.near;
    next.camera.y = (0.5 * projection.fov).tan() * 2.;
    if let Some(ao) = ao.filter(|ao| ao.settings.enabled) {
        next.camera.z = 2. + 2. * f32::from(ao.settings.quality_level.min(3));
        next.camera.w = ao.settings.constant_object_thickness;
    }
    if let Some(lens) = lens {
        let focal = calculate_focal_length(lens.sensor_height, projection.fov);
        // Thin lens circle of confusion as a fraction of the picture height.
        let radius = 0.5 * focal * focal
            / (lens.aperture_f_stops
                * lens.sensor_height
                * (lens.focal_distance - focal).abs().max(0.001));
        next.lens = Vec4::new(
            lens.focal_distance,
            radius,
            lens.max_circle_of_confusion_diameter * 0.5,
            0.,
        );
    }
    if let Some(look) = look
        && let Some(medium) = &look.medium
    {
        let air = MediumNumbers::of(medium);
        next.extinction = air.extinction.extend(air.start);
        let strength = if air.own > 0. { air.own } else { 1. };
        let ambient = WHITE * look.surroundings.brightness * exposure.exposure();
        next.haze = (air.color * (strength * ambient * air.scattering)).extend(air.shafts);
        // Screen-space shafts follow the strongest visible directional light.
        let mut brightest = 0.;
        for (light, place, visibility) in &lights {
            if *visibility == Visibility::Hidden || light.illuminance <= brightest {
                continue;
            }
            brightest = light.illuminance;
            let toward = camera.rotation().inverse() * *place.back();
            next.toward = toward.extend(air.glow);
            let light_color = Vec3::from_array(light.color.to_linear().to_f32_array_no_alpha());
            next.beam = (light_color
                * (brightest * exposure.exposure() * air.scattering / (4. * std::f32::consts::PI)))
                .extend(0.);
        }
        next.dust = Vec4::new(
            medium.specks,
            medium.speck_size,
            (time.elapsed_secs_f64() * f64::from(medium.drift)) as f32,
            air.soft,
        );
    }
    effects.set_if_neq(next);
}
