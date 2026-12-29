//! Exposure, tone mapping and lens of the camera.

use super::SceneLook;
use crate::{MainCamera, OrbitCamera, PaintMode};
use bevy::camera::Exposure;
use bevy::core_pipeline::tonemapping::Tonemapping;
use bevy::post_process::bloom::Bloom;
use bevy::post_process::dof::{DepthOfField, DepthOfFieldMode};
use bevy::prelude::*;
use pentimento_ipc::{ToneMapping, ViewSettings};

/// Height of a 35 mm film picture in metres, which focal lengths usually refer to.
const FILM_HEIGHT: f32 = 0.024;

pub(super) struct ViewPlugin;

impl Plugin for ViewPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(PostUpdate, (show_view, follow_focus, show_tones).chain());
    }
}

pub(super) fn tones(view: &ViewSettings) -> Tonemapping {
    match view.tone {
        ToneMapping::Aces => Tonemapping::AcesFitted,
        ToneMapping::AgX => Tonemapping::AgX,
        ToneMapping::Neutral => Tonemapping::KhronosPbrNeutral,
        ToneMapping::Filmic => Tonemapping::BlenderFilmic,
        ToneMapping::Reinhard => Tonemapping::ReinhardLuminance,
        ToneMapping::None => Tonemapping::None,
    }
}

pub(super) fn bloom(view: &ViewSettings) -> Option<Bloom> {
    (view.bloom > 0.0).then_some(Bloom {
        intensity: view.bloom * 0.6,
        ..Bloom::NATURAL
    })
}

/// The lens for a picture of this height, with what the camera turns around in focus
/// unless another distance was chosen.
pub(super) fn lens(view: &ViewSettings, around: f32, height: f32) -> Option<DepthOfField> {
    view.depth_of_field.then(|| DepthOfField {
        mode: DepthOfFieldMode::Bokeh,
        focal_distance: view.focus.unwrap_or(around).max(0.01),
        sensor_height: FILM_HEIGHT,
        aperture_f_stops: view.aperture,
        max_circle_of_confusion_diameter: (height / 12.0).clamp(16.0, 256.0),
        ..default()
    })
}

/// Give the settings to the camera when they change.
fn show_view(
    mut commands: Commands,
    look: Res<SceneLook>,
    mut cameras: Query<(Entity, &Camera, &OrbitCamera, &mut Projection), With<MainCamera>>,
) {
    if !look.is_changed() {
        return;
    }
    let view = &look.view;
    for (entity, camera, orbit, mut projection) in &mut cameras {
        let angle = view.field_of_view.to_radians();
        let changed = matches!(&*projection, Projection::Perspective(p) if p.fov != angle);
        if changed && let Projection::Perspective(perspective) = &mut *projection {
            perspective.fov = angle;
        }
        let height = camera.physical_viewport_size().map_or(1080, |s| s.y) as f32;
        let mut entity = commands.entity(entity);
        entity.insert(Exposure {
            ev100: view.exposure,
        });
        match bloom(view) {
            Some(bloom) => entity.insert(bloom),
            None => entity.remove::<Bloom>(),
        };
        match lens(view, orbit.distance, height) {
            Some(lens) => entity.insert(lens),
            None => entity.remove::<DepthOfField>(),
        };
    }
}

/// Keep what the camera turns around in focus while it comes closer or goes away.
fn follow_focus(
    look: Res<SceneLook>,
    mut cameras: Query<(&OrbitCamera, &mut DepthOfField), Changed<OrbitCamera>>,
) {
    if look.view.focus.is_some() {
        return;
    }
    for (orbit, mut lens) in &mut cameras {
        lens.focal_distance = orbit.distance.max(0.01);
    }
}

/// Whether a canvas is painted, on which paint has to match its swatch.
pub(crate) fn exact_colors(paint: Option<&PaintMode>) -> bool {
    paint.is_some_and(|paint| paint.active && paint.target == pentimento_ipc::PaintTarget::Canvas)
}

/// Film-like tone mapping darkens and desaturates, so paint would not match its
/// swatch. It is off while painting on a canvas, which shows colours unlit.
fn show_tones(
    look: Res<SceneLook>,
    paint: Option<Res<PaintMode>>,
    mut cameras: Query<&mut Tonemapping, With<MainCamera>>,
) {
    let wanted = match exact_colors(paint.as_deref()) {
        true => Tonemapping::None,
        false => tones(&look.view),
    };
    for mut tones in &mut cameras {
        tones.set_if_neq(wanted);
    }
}
