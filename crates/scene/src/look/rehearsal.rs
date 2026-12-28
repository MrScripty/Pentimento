//! Draws other surroundings out of sight before the scene gets them.
//!
//! Objects have other programs on the graphics card with the sky than without it. The
//! engine makes them when a camera first needs them, and leaves the objects out for
//! the seconds that this takes. So a tiny camera needs them first, soon after the
//! start and before each change, and the scene keeps its old surroundings meanwhile.

use super::picture::{Drawing, Prepared};
use super::surroundings::Scenery;
use crate::MainCamera;
use bevy::camera::{Exposure, Hdr, RenderTarget};
use bevy::core_pipeline::tonemapping::{DebandDither, Tonemapping};
use bevy::light::EnvironmentMapLight;
use bevy::pbr::{AtmosphereSettings, ScreenSpaceAmbientOcclusion};
use bevy::prelude::*;
use bevy::render::RenderApp;
use bevy::render::render_resource::TextureFormat;
use web_time::{Duration, Instant};

/// Frames without anything left to make before a camera is taken to be ready. What a
/// frame asks for is known only some frames later.
const READY_FRAMES: u32 = 6;
/// The same before the first rehearsal, so that it does not delay the start.
const REST_FRAMES: u32 = 30;
/// Other work can keep the engine making programs. The change is not held up for ever.
const LONGEST_WAIT: Duration = Duration::from_secs(20);

pub(super) fn build(app: &mut App) {
    let drawn = app.get_sub_app(RenderApp).is_some();
    app.insert_resource(Stage { drawn, ..default() });
}

#[derive(Component)]
pub(super) struct OnStage;

/// What is being tried out.
struct Play {
    scenery: Scenery,
    /// The camera, and since when it is there.
    camera: Option<(Entity, Instant)>,
    /// Frames since the engine made the light of the sky. The graphics card gets it
    /// after the first, and without it the camera would need programs of a third kind.
    lit: u32,
}

#[derive(Resource, Default)]
pub(super) struct Stage {
    /// Whether there is a renderer at all.
    drawn: bool,
    play: Option<Play>,
    /// Whether the scene waits for it.
    awaited: bool,
    quiet: u32,
    ready: bool,
    /// Whether the other kind of surroundings was tried out since the start.
    practised: bool,
    /// The light that the engine makes from the sky for the camera on the stage.
    light: Option<EnvironmentMapLight>,
}

impl Stage {
    /// Change the surroundings at once, as the engine alone would.
    #[cfg(test)]
    pub fn close(&mut self) {
        self.drawn = false;
    }

    /// Whether the other surroundings were tried out since the start.
    #[cfg(test)]
    pub fn practised(&self) -> bool {
        self.practised && self.play.is_none()
    }

    /// Try this out, and tell whether it can be shown.
    pub fn ask(&mut self, scenery: Scenery) -> bool {
        if !self.drawn {
            return true;
        }
        self.awaited = true;
        match &mut self.play {
            Some(play) if play.scenery.is_sky() == scenery.is_sky() => {
                // The light can be another by now, which needs no other programs.
                play.scenery = scenery;
            }
            // The camera of another play is taken away before the next one.
            Some(_) => self.ready = false,
            None => {
                self.play = Some(Play {
                    scenery,
                    camera: None,
                    lit: 0,
                });
                (self.quiet, self.ready) = (0, false);
            }
        }
        self.ready
    }

    /// The scene does not wait any more, whether it has changed or not.
    pub fn leave(&mut self) {
        self.awaited = false;
    }

    /// The light of the sky, if it was tried out. It takes frames to make another.
    pub fn sky_light(&self) -> Option<EnvironmentMapLight> {
        let play = self.play.as_ref()?;
        self.light.clone().filter(|_| play.scenery.is_sky())
    }
}

type Seen<'a> = (
    &'a Camera,
    &'a Transform,
    &'a Projection,
    &'a Msaa,
    Option<&'a Exposure>,
    Option<&'a ScreenSpaceAmbientOcclusion>,
    Has<AtmosphereSettings>,
    Option<&'a EnvironmentMapLight>,
);

/// Go on with a rehearsal, or begin the first one when the start is over.
#[allow(clippy::too_many_arguments)]
pub(super) fn rehearse(
    mut commands: Commands,
    mut stage: ResMut<Stage>,
    prepared: Res<Prepared>,
    picture: Option<Res<Drawing>>,
    mut images: ResMut<Assets<Image>>,
    main: Query<Seen, With<MainCamera>>,
    mut on_stage: Query<
        (&mut Camera, Option<&EnvironmentMapLight>),
        (With<OnStage>, Without<MainCamera>),
    >,
) {
    if !stage.drawn || stage.practised && stage.play.is_none() {
        return;
    }
    let Ok((seen, place, projection, smooth, exposure, shading, has_sky, light)) = main.single()
    else {
        return;
    };
    let stage = &mut *stage;
    stage.quiet = if prepared.now() { stage.quiet + 1 } else { 0 };
    let Some(play) = &mut stage.play else {
        if stage.quiet >= REST_FRAMES
            && picture.is_none()
            && let Some(light) = light
        {
            let scenery = match has_sky {
                true => Scenery::Cubes {
                    light: light.clone(),
                    background: light.specular_map.clone(),
                },
                false => Scenery::Sky,
            };
            stage.ask(scenery);
            stage.leave();
        }
        return;
    };
    if stage.ready && !stage.awaited || play.scenery.is_sky() == has_sky {
        if let Some((camera, _)) = play.camera {
            commands.entity(camera).despawn();
        }
        (stage.play, stage.light, stage.practised) = (None, None, true);
        return;
    }
    let sky = play.scenery.is_sky();
    let Some((camera, since)) = play.camera else {
        // As wide as the view, so that it sees the same objects.
        let size = seen.physical_viewport_size().unwrap_or(UVec2::splat(512));
        let size = (size / 8).clamp(UVec2::splat(32), UVec2::splat(512));
        let format = TextureFormat::Rgba8UnormSrgb;
        let target = images.add(Image::new_target_texture(size.x, size.y, format, None));
        let mut camera = commands.spawn((
            OnStage,
            Camera3d::default(),
            Camera {
                order: -3,
                is_active: !sky,
                ..default()
            },
            RenderTarget::Image(target.into()),
            Hdr,
            // Nobody sees its colors.
            (Tonemapping::None, DebandDither::Disabled),
            *smooth,
            *place,
            projection.clone(),
            exposure.copied().unwrap_or_default(),
        ));
        if let Some(shading) = shading {
            camera.insert(shading.clone());
        }
        play.scenery.put_on(&mut camera, false);
        play.camera = Some((camera.id(), Instant::now()));
        stage.quiet = 0;
        return;
    };
    let Ok((mut own, light)) = on_stage.get_mut(camera) else {
        return;
    };
    if sky {
        stage.light = light.cloned();
        play.lit += u32::from(light.is_some());
        if play.lit <= READY_FRAMES {
            own.is_active = play.lit == READY_FRAMES;
            stage.quiet = 0;
        }
    }
    let mut camera = commands.entity(camera);
    camera.insert(*place);
    if let Some(background) = play.scenery.background() {
        camera.insert(background);
    }
    stage.ready = stage.quiet >= READY_FRAMES || since.elapsed() > LONGEST_WAIT;
}

/// The first irradiance volume changes the shaders of all visible materials.
/// Try it behind the eye, seen by a second camera a little further back.
pub(super) fn practise_volume(world: &mut World) -> Option<(Entity, Transform)> {
    let (seen, place, projection, smooth, exposure, shading, _, light) = world
        .query_filtered::<Seen, With<MainCamera>>()
        .single(world)
        .ok()?;
    let size = seen.physical_viewport_size().unwrap_or(UVec2::splat(512));
    let size = (size / 8).clamp(UVec2::splat(32), UVec2::splat(512));
    let volume = Transform::from_translation(place.translation + place.back() * 0.5)
        .with_scale(Vec3::splat(0.05));
    let mut place = *place;
    place.translation += place.back() * 1.;
    let settings = (
        *smooth,
        place,
        projection.clone(),
        exposure.copied().unwrap_or_default(),
    );
    let shading = shading.cloned();
    let light = light.cloned();
    let target = world
        .resource_mut::<Assets<Image>>()
        .add(Image::new_target_texture(
            size.x,
            size.y,
            TextureFormat::Rgba8UnormSrgb,
            None,
        ));
    let mut camera = world.spawn((
        OnStage,
        Camera3d::default(),
        Camera {
            order: -4,
            ..default()
        },
        RenderTarget::Image(target.into()),
        Hdr,
        Tonemapping::None,
        DebandDither::Disabled,
        settings,
    ));
    if let Some(shading) = shading {
        camera.insert(shading);
    }
    if let Some(light) = light {
        camera.insert(light);
    }
    Some((camera.id(), volume))
}
