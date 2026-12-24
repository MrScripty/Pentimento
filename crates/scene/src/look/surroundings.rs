//! Brings the surroundings to the renderer: the sky, or a cube of light.
//!
//! Cubes are made on another thread, and the old surroundings stay until the new ones
//! are ready. The renderer then works out the soft light and the blurred reflections.

use super::environment::Environment;
use super::{Panorama, SceneLook, studio};
use crate::{MainCamera, SunLight};
use bevy::light::{
    AtmosphereEnvironmentMapLight, EnvironmentMapLight, GeneratedEnvironmentMapLight, Skybox,
};
use bevy::pbr::AtmosphereSettings;
use bevy::prelude::*;
use pentimento_ipc::{Surroundings, SurroundingsKind};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::sync::{Arc, Mutex};

/// Brightness in cd/m² of the value one in a panorama. With the exposure of a new
/// project it is shown as white.
const WHITE: f32 = 10_000.0;
/// Blur of the background in radians at the most.
const MOST_BLUR: f32 = 0.35;
/// Largest panorama file that is read.
const MOST_BYTES: u64 = 1 << 30;

pub(super) struct SurroundingsPlugin;

impl Plugin for SurroundingsPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Cubes>()
            .add_systems(PostUpdate, (make_cubes, show, settle).chain());
    }
}

/// What a pair of cubes was made from.
#[derive(Clone, PartialEq)]
struct Source {
    kind: SurroundingsKind,
    panorama: Option<Arc<Panorama>>,
    blur: f32,
}

impl Source {
    fn of(look: &SceneLook) -> Option<Self> {
        let kind = look.surroundings.kind;
        let image = kind == SurroundingsKind::Image;
        (kind != SurroundingsKind::Sky).then(|| Self {
            kind,
            panorama: look.panorama.clone().filter(|_| image),
            blur: look.surroundings.blur,
        })
    }

    fn is(&self, other: &Self) -> bool {
        self.kind == other.kind
            && self.blur == other.blur
            && self.panorama.as_ref().map(Arc::as_ptr) == other.panorama.as_ref().map(Arc::as_ptr)
    }

    fn cubes(&self) -> Option<Pair> {
        let drawn;
        let light: &Environment = match &self.panorama {
            Some(panorama) => &panorama.light,
            None => {
                drawn = studio::studio(self.kind)?;
                &drawn
            }
        };
        let blurred = (self.blur > 0.0).then(|| light.cube(self.blur * MOST_BLUR));
        Some((light.cube(0.0), blurred))
    }
}

/// The cube of light, and that of the background if it differs.
type Pair = (Image, Option<Image>);

struct Making {
    source: Source,
    made: Mutex<Receiver<Option<Pair>>>,
}

#[derive(Clone)]
struct Made {
    source: Source,
    light: Handle<Image>,
    background: Handle<Image>,
}

#[derive(Resource, Default)]
pub(super) struct Cubes {
    making: Option<Making>,
    made: Option<Made>,
    /// The cube that lights the scene at the moment.
    lit: Option<Handle<Image>>,
    /// Since when, until the renderer has surely worked it out.
    since: Option<(std::time::Instant, u32)>,
}

impl Cubes {
    /// Whether no cube is being made, with or without a renderer.
    #[cfg(test)]
    pub fn made(&self) -> bool {
        self.making.is_none()
    }

    /// Whether the scene shows its surroundings as they were asked for.
    pub fn ready(&self) -> bool {
        self.making.is_none() && self.since.is_none()
    }
}

/// Keep the cubes in step with what was chosen.
fn make_cubes(look: Res<SceneLook>, mut cubes: ResMut<Cubes>, mut images: ResMut<Assets<Image>>) {
    if let Some(making) = &cubes.making {
        let received = making.made.lock().unwrap().try_recv();
        if matches!(received, Err(TryRecvError::Empty)) {
            return;
        }
        let source = making.source.clone();
        let made = received.ok().flatten().map(|(light, blurred)| {
            let light = images.add(light);
            Made {
                background: blurred.map_or_else(|| light.clone(), |image| images.add(image)),
                light,
                source,
            }
        });
        cubes.making = None;
        cubes.made = made;
    }
    let Some(wanted) = Source::of(&look) else {
        if cubes.made.is_some() {
            cubes.made = None;
        }
        return;
    };
    if cubes
        .made
        .as_ref()
        .is_some_and(|made| made.source.is(&wanted))
    {
        return;
    }
    let (sender, receiver) = channel();
    let source = wanted.clone();
    let work = move || {
        // Without a receiver the editor is closing.
        let _ = sender.send(source.cubes());
    };
    let thread = std::thread::Builder::new().name("surroundings".into());
    if thread.spawn(work).is_ok() {
        cubes.making = Some(Making {
            source: wanted,
            made: Mutex::new(receiver),
        });
    }
}

type Shown<'a> = (
    Entity,
    &'a mut Camera,
    Has<AtmosphereSettings>,
    Option<&'a mut EnvironmentMapLight>,
    Option<&'a mut GeneratedEnvironmentMapLight>,
);

/// How far the turntable has turned the lights, in radians.
#[derive(Resource, Default, PartialEq)]
pub(super) struct Turned(pub f32);

/// Put the surroundings on the camera.
fn show(
    mut commands: Commands,
    look: Res<SceneLook>,
    turned: Res<Turned>,
    mut cubes: ResMut<Cubes>,
    mut cameras: Query<Shown, With<MainCamera>>,
    mut suns: Query<&mut Visibility, With<SunLight>>,
) {
    if !look.is_changed() && !cubes.is_changed() && !turned.is_changed() {
        return;
    }
    let sky = look.surroundings.kind == SurroundingsKind::Sky;
    let made = cubes.made.clone();
    if !sky && made.is_none() {
        // The old surroundings stay until the new ones are ready.
        return;
    }
    for mut visibility in &mut suns {
        visibility.set_if_neq(match sky {
            true => Visibility::Inherited,
            false => Visibility::Hidden,
        });
    }
    let light = made.as_ref().map(|made| made.light.clone());
    let changed = cubes.bypass_change_detection().lit != light;
    if changed {
        cubes.since = light.is_some().then(|| (std::time::Instant::now(), 0));
        cubes.lit = light;
    }
    let of = &look.surroundings;
    let (intensity, rotation) = (of.brightness * WHITE, rotation(of, turned.0));
    for (entity, mut camera, has_sky, light, source) in &mut cameras {
        let clear = background_color(of);
        let mut entity = commands.entity(entity);
        let Some(made) = &made else {
            camera.clear_color = ClearColorConfig::Default;
            if !has_sky {
                entity
                    .remove::<(GeneratedEnvironmentMapLight, EnvironmentMapLight, Skybox)>()
                    .insert((
                        AtmosphereSettings::default(),
                        AtmosphereEnvironmentMapLight::default(),
                    ));
            }
            continue;
        };
        if has_sky {
            entity.remove::<(AtmosphereSettings, AtmosphereEnvironmentMapLight)>();
        }
        if changed {
            entity
                .remove::<(GeneratedEnvironmentMapLight, EnvironmentMapLight)>()
                .insert(GeneratedEnvironmentMapLight {
                    environment_map: made.light.clone(),
                    intensity,
                    rotation,
                    ..default()
                });
        } else {
            if let Some(mut light) = light {
                (light.intensity, light.rotation) = (intensity, rotation);
            }
            if let Some(mut source) = source {
                (source.intensity, source.rotation) = (intensity, rotation);
            }
        }
        if of.background {
            camera.clear_color = ClearColorConfig::Default;
            entity.insert(Skybox {
                image: Some(made.background.clone()),
                brightness: intensity,
                rotation,
            });
        } else {
            camera.clear_color = ClearColorConfig::Custom(clear);
            entity.remove::<Skybox>();
        }
    }
}

pub(super) fn rotation(of: &Surroundings, turned: f32) -> Quat {
    Quat::from_rotation_y(of.rotation.to_radians() + turned)
}

pub(super) fn background_color(of: &Surroundings) -> Color {
    let [r, g, b] = of.background_color;
    Color::srgb(r, g, b)
}

/// The renderer works the light out again on every frame as long as it has the cube.
/// It does not change, so once is enough.
fn settle(
    mut commands: Commands,
    mut cubes: ResMut<Cubes>,
    cameras: Query<
        Entity,
        (
            With<GeneratedEnvironmentMapLight>,
            With<EnvironmentMapLight>,
        ),
    >,
) {
    const FRAMES: u32 = 60;
    const TIME: std::time::Duration = std::time::Duration::from_secs(2);
    let Some((since, frames)) = cubes.bypass_change_detection().since.as_mut() else {
        return;
    };
    *frames += 1;
    if *frames < FRAMES || since.elapsed() < TIME {
        return;
    }
    cubes.bypass_change_detection().since = None;
    for camera in &cameras {
        commands
            .entity(camera)
            .remove::<GeneratedEnvironmentMapLight>();
    }
}

fn read(path: &Path) -> Result<Panorama, String> {
    if !path.is_absolute() {
        return Err("Enter the full path of the file, starting with /.".into());
    }
    let mut file = crate::project_file::open_regular(path)?;
    let length = file.metadata().map_err(|e| e.to_string())?.len();
    if length > MOST_BYTES {
        return Err("This panorama is larger than 1 GiB. Use a smaller version of it.".into());
    }
    let mut bytes = Vec::with_capacity(length as usize);
    (&mut file)
        .take(MOST_BYTES)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("Cannot read the panorama: {e}"))?;
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    Ok(Panorama {
        name: name.into_owned(),
        light: Environment::read(&bytes)?,
    })
}

/// Read a panorama in the background and light the scene with it.
pub(super) fn load(world: &mut World, path: &str) {
    let path = PathBuf::from(path.trim());
    crate::project::run_file_work(world, "Surroundings", "Reading the panorama.", move || {
        let panorama = read(&path)?;
        Ok(Box::new(move |world: &mut World| {
            let message = format!("The scene is lit by {}.", panorama.name);
            super::commands::use_panorama(world, panorama);
            Ok(message)
        }))
    });
}
