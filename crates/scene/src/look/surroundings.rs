//! Brings the surroundings to the renderer: the sky, or a cube of light.
//!
//! Cubes are made on another thread, and the old surroundings stay until the new ones
//! are ready to be drawn. Turning them and their brightness need no new cubes.

use super::environment::Environment;
use super::rehearsal::{self, Stage};
use super::{Panorama, SceneLook, reflections, studio};
use crate::{MainCamera, SunLight};
use bevy::ecs::system::EntityCommands;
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
        rehearsal::build(app);
        app.init_resource::<Cubes>()
            .add_systems(PostUpdate, (make_cubes, rehearsal::rehearse, show).chain());
    }
}

/// What cubes were made from.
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
        self.lights_like(other) && self.blur == other.blur
    }

    /// The blur is only for what is seen behind the scene.
    fn lights_like(&self, other: &Self) -> bool {
        self.kind == other.kind
            && self.panorama.as_ref().map(Arc::as_ptr) == other.panorama.as_ref().map(Arc::as_ptr)
    }

    /// The cubes, with those for the light only if there are none yet.
    fn cubes(&self, lit: bool) -> Option<Drawn> {
        let drawn;
        let light: &Environment = match &self.panorama {
            Some(panorama) => &panorama.light,
            None => {
                drawn = studio::studio(self.kind)?;
                &drawn
            }
        };
        Some(Drawn {
            light: (!lit).then(|| reflections::lighting(light)),
            background: light.cube(self.blur * MOST_BLUR),
        })
    }
}

/// The cubes for the light and for what is seen behind the scene.
struct Drawn {
    light: Option<reflections::Lighting>,
    background: Image,
}

struct Making {
    source: Source,
    made: Mutex<Receiver<Option<Drawn>>>,
}

#[derive(Clone)]
struct Made {
    source: Source,
    diffuse: Handle<Image>,
    specular: Handle<Image>,
    background: Handle<Image>,
}

#[derive(Resource, Default)]
pub(super) struct Cubes {
    making: Option<Making>,
    made: Option<Made>,
    /// Frames since the cubes were made. The graphics card gets them after the first.
    age: u32,
    /// The reflections that light the scene at the moment, unless it is the sky.
    lit: Option<Handle<Image>>,
    /// Whether the scene still shows other surroundings.
    waiting: bool,
}

impl Cubes {
    /// Frames after which the graphics card surely has new cubes. A camera whose cubes
    /// are missing would show neither light from around nor what is behind the scene.
    const ARRIVED: u32 = 3;

    /// Whether the scene shows its surroundings as they were asked for.
    pub fn ready(&self) -> bool {
        self.making.is_none() && !self.waiting
    }
}

/// Keep the cubes in step with what was chosen.
fn make_cubes(look: Res<SceneLook>, mut cubes: ResMut<Cubes>, mut images: ResMut<Assets<Image>>) {
    if cubes.made.is_some() && cubes.age < Cubes::ARRIVED {
        // Those that were just made are shown first, however fast others follow.
        cubes.age += 1;
        return;
    }
    if let Some(making) = &cubes.making {
        let received = making.made.lock().unwrap().try_recv();
        if matches!(received, Err(TryRecvError::Empty)) {
            return;
        }
        let source = making.source.clone();
        let made = received.ok().flatten().and_then(|drawn| {
            let (diffuse, specular) = match (drawn.light, &cubes.made) {
                (Some(light), _) => (images.add(light.diffuse), images.add(light.specular)),
                (None, Some(last)) => (last.diffuse.clone(), last.specular.clone()),
                (None, None) => return None,
            };
            let background = images.add(drawn.background);
            Some(Made {
                source,
                diffuse,
                specular,
                background,
            })
        });
        cubes.making = None;
        cubes.made = made;
        cubes.age = 0;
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
    let last = cubes.made.as_ref();
    let lit = last.is_some_and(|made| made.source.lights_like(&wanted));
    let (sender, receiver) = channel();
    let source = wanted.clone();
    let work = move || {
        // Without a receiver the editor is closing.
        let _ = sender.send(source.cubes(lit));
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
);

/// How far the turntable has turned the lights, in radians.
#[derive(Resource, Default, PartialEq)]
pub(super) struct Turned(pub f32);

/// Put the surroundings on the camera.
#[allow(clippy::too_many_arguments)]
fn show(
    mut commands: Commands,
    look: Res<SceneLook>,
    turned: Res<Turned>,
    mut cubes: ResMut<Cubes>,
    mut stage: ResMut<Stage>,
    mut cameras: Query<Shown, With<MainCamera>>,
    mut suns: Query<&mut Visibility, With<SunLight>>,
) {
    let of = &look.surroundings;
    let sky = of.kind == SurroundingsKind::Sky;
    if !cubes.waiting && !look.is_changed() && !cubes.is_changed() && !turned.is_changed() {
        return;
    }
    let cubes = cubes.bypass_change_detection();
    if !sky && (cubes.made.is_none() || cubes.age < Cubes::ARRIVED) {
        // The old surroundings stay until the new ones are ready.
        cubes.waiting = true;
        return;
    }
    let scenery = match cubes.made.as_ref().filter(|_| !sky) {
        Some(made) => Scenery::Cubes {
            light: EnvironmentMapLight {
                diffuse_map: made.diffuse.clone(),
                specular_map: made.specular.clone(),
                intensity: of.brightness * WHITE,
                rotation: rotation(of, turned.0),
                ..default()
            },
            background: made.background.clone(),
        },
        None => Scenery::Sky,
    };
    let lit = match &scenery {
        Scenery::Cubes { light, .. } => Some(light.specular_map.clone()),
        Scenery::Sky => None,
    };
    let switched = cameras.iter().any(|camera| camera.2 != sky);
    cubes.waiting = switched && !stage.ask(scenery.clone());
    if cubes.waiting {
        return;
    }
    let changed = cubes.lit != lit;
    cubes.lit = lit;
    for mut visibility in &mut suns {
        visibility.set_if_neq(match sky {
            true => Visibility::Inherited,
            false => Visibility::Hidden,
        });
    }
    for (entity, mut camera, has_sky, light) in &mut cameras {
        let mut entity = commands.entity(entity);
        match (&scenery, light) {
            (Scenery::Cubes { light: new, .. }, Some(mut light)) if !changed && !has_sky => {
                (light.intensity, light.rotation) = (new.intensity, new.rotation);
            }
            _ if sky && has_sky => {}
            _ => {
                scenery.put_on(&mut entity, has_sky);
                if let Some(light) = stage.sky_light() {
                    // The engine writes the light of this camera into it from now on.
                    entity.insert(light);
                }
            }
        }
        camera.clear_color = match sky || of.background {
            true => ClearColorConfig::Default,
            false => ClearColorConfig::Custom(background_color(of)),
        };
        match scenery.background() {
            Some(background) if of.background => entity.insert(background),
            _ => entity.remove::<Skybox>(),
        };
    }
    stage.leave();
}

/// What a camera needs for the light from around, and for what is behind the scene.
#[derive(Clone)]
pub(super) enum Scenery {
    Sky,
    Cubes {
        light: EnvironmentMapLight,
        background: Handle<Image>,
    },
}

impl Scenery {
    pub fn is_sky(&self) -> bool {
        matches!(self, Self::Sky)
    }

    pub fn background(&self) -> Option<Skybox> {
        match self {
            Self::Sky => None,
            Self::Cubes { light, background } => Some(Skybox {
                image: Some(background.clone()),
                brightness: light.intensity,
                rotation: light.rotation,
            }),
        }
    }

    /// Light a camera with this, which may have had the sky before.
    pub fn put_on(&self, camera: &mut EntityCommands, had_sky: bool) {
        if had_sky {
            // The engine takes its own light away with it.
            camera.remove::<(AtmosphereSettings, AtmosphereEnvironmentMapLight)>();
        }
        match self {
            Self::Sky => camera
                .remove::<(GeneratedEnvironmentMapLight, EnvironmentMapLight)>()
                .insert((
                    AtmosphereSettings::default(),
                    AtmosphereEnvironmentMapLight::default(),
                )),
            Self::Cubes { light, .. } => camera.insert(light.clone()),
        };
    }
}

pub(super) fn rotation(of: &Surroundings, turned: f32) -> Quat {
    Quat::from_rotation_y(of.rotation.to_radians() + turned)
}

pub(super) fn background_color(of: &Surroundings) -> Color {
    let [r, g, b] = of.background_color;
    Color::srgb(r, g, b)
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
