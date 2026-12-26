//! Patterns that spot and sun lights shine through: caustics, or a picture.
//!
//! The engine can hold a texture of its own against each light, but it reads only the
//! red channel, without smaller versions for far places and without movement. Its
//! table of such textures is used here with other numbers in it, which
//! `shaders/pattern.wesl` reads. The table is there whether anything is patterned or
//! not, so the first pattern needs no new programs on the graphics card and no object
//! is left out meanwhile.

mod caustics;
mod slide;

use super::area_shadows::Shaders;
use super::{SceneLight, commands, picture};
use bevy::image::{ImageAddressMode, ImageSampler, ImageSamplerDescriptor};
use bevy::math::Affine3A;
use bevy::pbr::decal::clustered::{
    RenderClusteredDecals, clustered_decals_are_usable, extract_decals,
};
use bevy::prelude::*;
use bevy::render::renderer::{RenderAdapter, RenderDevice};
use bevy::render::sync_world::RenderEntity;
use bevy::render::{Extract, ExtractSchedule, RenderApp};
use pentimento_ipc::{LightKind, LightPattern, LightPatternKind, LightSettings};
pub(super) use slide::Slide;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::sync::{Arc, Mutex};

/// Different patterns that lights can have at once. The engine reads no more textures.
pub(super) const MOST_PATTERNS: usize = 8;
/// Nets are made for this many steps of sharpness, which are hard to tell apart.
const STEPS: f32 = 20.0;
/// How far the two layers of a net drift at speed one, in repetitions for each second,
/// and how often the water sways in one.
const PACE: Vec2 = Vec2::new(0.022, 0.009);
const OTHER_PACE: Vec2 = Vec2::new(-0.012, 0.019);
const SWAYS: f32 = 0.07;
/// What the shader is told about a pattern.
const REPEATS: u32 = 1;
const WATER: u32 = 2;

pub(super) struct LightPatternPlugin;

impl Plugin for LightPatternPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Patterns>()
            .add_systems(PostUpdate, (make, hold, drift).chain());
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
pub(super) struct Patterns {
    /// Whether this graphics card can show them. Without a renderer nothing says no.
    pub usable: bool,
    making: Option<Making>,
    made: Vec<(Source, Handle<Image>)>,
}

impl Default for Patterns {
    fn default() -> Self {
        Self {
            usable: true,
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
pub(super) struct Held {
    image: Handle<Image>,
    /// Seconds that the pattern has moved, by its own speed.
    moved: f64,
}

/// Make the textures that lights need, one at a time on another thread, and drop those
/// that no light has any more.
fn make(
    lights: Query<(&SceneLight, Option<&Held>)>,
    mut patterns: ResMut<Patterns>,
    mut images: ResMut<Assets<Image>>,
) {
    if !patterns.usable {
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
    let mut wanted = lights.iter().filter_map(|(light, _)| Source::of(light));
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
        let Some(source) = Source::of(light) else {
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
pub(super) fn ready_for_picture(world: &mut World) -> bool {
    if !world.resource::<Patterns>().usable {
        return true;
    }
    let mut lights = world.query::<(&SceneLight, Option<&Held>)>();
    let patterns = world.resource::<Patterns>();
    lights.iter(world).all(|(light, held)| {
        Source::of(light).is_none_or(|source| {
            let image = patterns.find(&source);
            image.is_some() && image == held.map(|held| &held.image)
        })
    })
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

type Lit<'a> = (
    RenderEntity,
    &'a SceneLight,
    &'a Held,
    &'a GlobalTransform,
    &'a ViewVisibility,
);

/// Enter patterns into the engine's table for lights with a texture. The engine tells
/// each light its entry afterwards.
pub(super) fn extract(
    lights: Extract<Query<Lit>>,
    shaders: Extract<Option<Res<Shaders>>>,
    mut table: ResMut<RenderClusteredDecals>,
) {
    if !shaders.as_ref().is_some_and(|shaders| shaders.ready()) {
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
fn sampler() -> ImageSampler {
    ImageSampler::Descriptor(ImageSamplerDescriptor {
        address_mode_u: ImageAddressMode::Repeat,
        address_mode_v: ImageAddressMode::Repeat,
        ..ImageSamplerDescriptor::linear()
    })
}

/// Functions for the engine's shader of lights.
pub(super) fn shader() -> String {
    include_str!("shaders/pattern.wesl").to_owned()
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

/// Whether lights could all be shown together, and none lacks its picture.
pub(super) fn validate_all<'a>(
    lights: impl IntoIterator<Item = &'a SceneLight>,
) -> Result<(), String> {
    let mut sources: Vec<Source> = Vec::new();
    for light in lights {
        match Source::of(light) {
            Some(source) if !sources.contains(&source) => sources.push(source),
            None if light.settings.pattern.is_some() => {
                return Err("Choose a picture for the light first.".into());
            }
            _ => {}
        }
    }
    if sources.len() > MOST_PATTERNS {
        return Err(format!(
            "Lights can have at most {MOST_PATTERNS} different patterns. Nets of the same \
             sharpness, and the same picture, count once."
        ));
    }
    Ok(())
}

/// Read a picture in the background and let a light shine through it.
pub(super) fn load(world: &mut World, id: u32, path: &str) {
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
    fn lights_have_a_limited_number_of_different_patterns() {
        let light = |sharpness: f32| SceneLight {
            id: 1,
            settings: LightSettings {
                pattern: Some(LightPattern {
                    sharpness,
                    ..LightPattern::new(LightPatternKind::Caustics, LightKind::Spot)
                }),
                ..LightSettings::new(LightKind::Spot)
            },
            slide: None,
        };
        let lights = |count: usize| (0..count).map(|i| light(i as f32 / STEPS));
        let most: Vec<_> = lights(MOST_PATTERNS).chain(lights(MOST_PATTERNS)).collect();
        validate_all(&most).unwrap();
        let more: Vec<_> = lights(MOST_PATTERNS + 1).collect();
        assert!(validate_all(&more).unwrap_err().contains("at most 8"));
        let mut missing = light(0.0);
        missing.settings.pattern.as_mut().unwrap().kind = LightPatternKind::Picture;
        assert!(validate_all([&missing]).is_err());
    }
}
