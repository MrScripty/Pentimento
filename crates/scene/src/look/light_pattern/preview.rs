//! Patterns that spot and sun lights shine through: caustics, or a picture.
//!
//! The engine can hold a texture of its own against each light, but it reads only the
//! red channel, without smaller versions for far places and without movement. Its
//! table of such textures is used here with other numbers in it, which
//! `shaders/pattern.wesl` reads. The table is there whether anything is patterned or
//! not, so the first pattern needs no new programs on the graphics card and no object
//! is left out meanwhile.

use super::{LightPatternKind, OTHER_PACE, PACE, STEPS, SWAYS, Slide, Source, caustics, rows};
use crate::look::area_shadows::Shaders;
use crate::look::{SceneLight, commands, picture};
use bevy::image::{ImageAddressMode, ImageSampler, ImageSamplerDescriptor};
use bevy::pbr::decal::clustered::{
    RenderClusteredDecals, clustered_decals_are_usable, extract_decals,
};
use bevy::prelude::*;
use bevy::render::renderer::{RenderAdapter, RenderDevice};
use bevy::render::sync_world::RenderEntity;
use bevy::render::{Extract, ExtractSchedule, RenderApp};
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

// Texture bindings of the current Bevy clustered decal layout.
const MOST_PATTERNS: usize = 8;

/// What the shader is told about a pattern.
const REPEATS: u32 = 1;
const WATER: u32 = 2;

pub(in crate::look) struct LightPatternPlugin;

impl Plugin for LightPatternPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Patterns>().add_systems(
            PostUpdate,
            (choose_bindings, make, hold, drift)
                .chain()
                .before(TransformSystems::Propagate),
        );
        if let Some(render) = app.get_sub_app_mut(RenderApp) {
            render.add_systems(ExtractSchedule, extract.after(extract_decals));
        }
    }

    fn finish(&self, app: &mut App) {
        let Some(render) = app.get_sub_app(RenderApp) else {
            return;
        };
        let card = render.world().get_resource::<RenderDevice>();
        let adapter = render.world().get_resource::<RenderAdapter>();
        let usable = match (card, adapter) {
            (Some(card), Some(adapter)) => clustered_decals_are_usable(card, adapter),
            _ => false,
        };
        app.world_mut().resource_mut::<Patterns>().usable = usable;
    }
}

impl Source {
    fn image(&self) -> Image {
        match self {
            Self::Net(step) => caustics::image(f32::from(*step) / STEPS),
            Self::Slide(slide) => slide.image(),
        }
    }
}

struct Making {
    source: Source,
    made: Mutex<Receiver<Image>>,
}

#[derive(Resource)]
pub(in crate::look) struct Patterns {
    /// Whether this graphics card can show them. Without a renderer nothing says no.
    pub usable: bool,
    pub(super) packed: bool,
    making: Option<Making>,
    made: Vec<(Source, Handle<Image>)>,
}

impl Default for Patterns {
    fn default() -> Self {
        Self {
            usable: true,
            packed: false,
            making: None,
            made: Vec::new(),
        }
    }
}

impl Patterns {
    fn find(&self, source: &Source) -> Option<&Handle<Image>> {
        let found = self.made.iter().find(|(made, _)| made == source);
        found.map(|(_, image)| image)
    }
}

/// What a light shines through at the moment. It keeps its last pattern until the
/// next one is made.
#[derive(Component)]
pub(in crate::look) struct Held {
    image: Handle<Image>,
    /// Seconds that the pattern has moved, by its own speed.
    moved: f64,
}

/// The renderer can sample many distinct projectors through one binding.
/// Count only unique active images. A disabled light still belongs to the file.
fn choose_bindings(lights: Query<&SceneLight>, mut patterns: ResMut<Patterns>) {
    if !patterns.usable {
        return;
    }
    let mut seen = Vec::new();
    for source in lights
        .iter()
        .filter(|light| light.settings.enabled)
        .filter_map(Source::of)
    {
        if !seen.contains(&source) {
            seen.push(source);
            if seen.len() > MOST_PATTERNS {
                break;
            }
        }
    }
    patterns.packed = seen.len() > MOST_PATTERNS;
}

/// Make the textures that lights need, one at a time on another thread, and drop those
/// that no light has any more.
fn make(
    lights: Query<(&SceneLight, Option<&Held>)>,
    mut patterns: ResMut<Patterns>,
    mut images: ResMut<Assets<Image>>,
) {
    if !patterns.usable || patterns.packed {
        patterns.made.clear();
        return;
    }
    if let Some(making) = &patterns.making {
        let received = making.made.lock().unwrap().try_recv();
        if matches!(received, Err(TryRecvError::Empty)) {
            return;
        }
        let source = making.source.clone();
        patterns.making = None;
        if let Ok(image) = received {
            patterns.made.push((source, images.add(image)));
        }
    }
    let needed = |source: &Source, image: &Handle<Image>| {
        lights.iter().any(|(light, held)| {
            Source::of(light).as_ref() == Some(source)
                || held.is_some_and(|held| held.image == *image)
        })
    };
    patterns
        .made
        .retain(|(source, image)| needed(source, image));
    let mut wanted = lights
        .iter()
        .filter(|(light, _)| light.settings.enabled)
        .filter_map(|(light, _)| Source::of(light));
    let Some(source) = wanted.find(|source| patterns.find(source).is_none()) else {
        return;
    };
    let (sender, receiver) = channel();
    let work = source.clone();
    let work = move || {
        // Without a receiver the editor is closing.
        let _ = sender.send(work.image());
    };
    let thread = std::thread::Builder::new().name("light pattern".into());
    if thread.spawn(work).is_ok() {
        patterns.making = Some(Making {
            source,
            made: Mutex::new(receiver),
        });
    }
}

/// Give each light its pattern once it is made.
fn hold(
    mut commands: Commands,
    patterns: Res<Patterns>,
    mut lights: Query<(Entity, &SceneLight, Option<&mut Held>)>,
) {
    for (entity, light, held) in &mut lights {
        let Some(source) = Source::of(light)
            .filter(|_| light.settings.enabled && patterns.usable && !patterns.packed)
        else {
            if held.is_some() {
                commands.entity(entity).remove::<Held>();
            }
            continue;
        };
        let Some(image) = patterns.find(&source) else {
            continue;
        };
        match held {
            Some(mut held) if held.image != *image => held.image = image.clone(),
            Some(_) => {}
            None => {
                commands.entity(entity).insert(Held {
                    image: image.clone(),
                    moved: 0.0,
                });
            }
        }
    }
}

/// Move patterns, unless a picture is being made, which shows one moment.
fn drift(
    time: Res<Time<Real>>,
    picture: Option<Res<picture::Drawing>>,
    mut lights: Query<(&SceneLight, &mut Held)>,
) {
    if picture.is_some() {
        return;
    }
    for (light, mut held) in &mut lights {
        if let Some(pattern) = light.settings.pattern.as_ref().filter(|p| p.drift > 0.0) {
            held.moved += time.delta_secs_f64() * f64::from(pattern.drift);
        }
    }
}

/// Whether every light has the pattern that was asked for.
pub(in crate::look) fn ready_for_picture(world: &mut World) -> bool {
    let active = world.resource::<Patterns>();
    if !active.usable || active.packed {
        return super::packed::ready_for_picture(world);
    }
    let mut lights = world.query::<(&SceneLight, Option<&Held>)>();
    let patterns = world.resource::<Patterns>();
    lights
        .iter(world)
        .filter(|(light, _)| light.settings.enabled)
        .all(|(light, held)| {
            Source::of(light).is_none_or(|source| {
                let image = patterns.find(&source);
                image.is_some() && image == held.map(|held| &held.image)
            })
        })
}

type Lit<'a> = (
    RenderEntity,
    &'a SceneLight,
    &'a Held,
    &'a GlobalTransform,
    &'a ViewVisibility,
);

/// Enter patterns into the engine's table for lights with a texture. The engine tells
/// each light its entry afterwards.
pub(in crate::look) fn extract(
    lights: Extract<Query<Lit>>,
    shaders: Extract<Option<Res<Shaders>>>,
    patterns: Extract<Res<Patterns>>,
    mut table: ResMut<RenderClusteredDecals>,
) {
    if !patterns.usable
        || patterns.packed
        || !shaders.as_ref().is_some_and(|shaders| shaders.ready())
    {
        // The engine's own shader would take these numbers for something else.
        return;
    }
    for (entity, light, held, place, visible) in &lights {
        let Some(pattern) = light.settings.pattern.as_ref().filter(|_| visible.get()) else {
            continue;
        };
        let image = held.image.id();
        let known = &table.binding_index_to_textures;
        if known.len() >= MOST_PATTERNS && !known.contains(&image) {
            // Some light still holds an old one, until its next one is made.
            continue;
        }
        let water = pattern.kind == LightPatternKind::Caustics;
        let (size, tag) = match (&light.slide, water) {
            (Some(slide), false) => {
                let size = Vec2::new(slide.width as f32, slide.height as f32);
                (size, if pattern.repeat { REPEATS } else { 0 })
            }
            _ => (Vec2::splat(caustics::EDGE as f32), REPEATS | WATER),
        };
        let part = |speed: f32| (held.moved * f64::from(speed)).rem_euclid(1.0) as f32;
        let mut rows = rows(&light.settings, pattern, place.affine(), size.x / size.y);
        rows.w_axis = Vec4::new(
            part(PACE.x),
            part(PACE.y),
            part(OTHER_PACE.x),
            part(OTHER_PACE.y),
        );
        table.insert_decal(
            entity,
            [Some(image), None, None, None],
            rows.transpose(),
            Vec3::new(pattern.strength, part(SWAYS), size.x),
            size.y,
            tag,
        );
    }
}

/// How textures are read. The engine reads all of them as the first one asks for, so
/// it is the same for nets and pictures.
pub(in crate::look) fn sampler() -> ImageSampler {
    ImageSampler::Descriptor(ImageSamplerDescriptor {
        address_mode_u: ImageAddressMode::Repeat,
        address_mode_v: ImageAddressMode::Repeat,
        ..ImageSamplerDescriptor::linear()
    })
}

/// Functions for the engine's shader of lights.
pub(in crate::look) fn shader() -> String {
    include_str!("shaders/net.wesl").to_owned()
        + "@if(LIGHT_TEXTURES)\n"
        + include_str!("shaders/pixel.wesl")
        + &super::packed::array()
        + include_str!("shaders/pattern.wesl")
}

/// Read a picture in the background and let a light shine through it.
pub(in crate::look) fn load(world: &mut World, id: u32, path: &str) {
    let path = PathBuf::from(path.trim());
    crate::project::run_file_work(world, "LightPicture", "Reading the picture.", move || {
        let slide = Slide::read(&path)?;
        Ok(Box::new(move |world: &mut World| {
            let message = format!("The light shines through {}.", slide.name);
            commands::use_slide(world, id, slide)?;
            Ok(message)
        }))
    });
}
