//! Saves a picture of the view at a size of its own.
//!
//! Another camera looks from the same place into an image. The picture is taken once
//! the renderer has everything ready, and is written on another thread. It is drawn
//! at twice its size where that is possible, which smooths edges, also against a
//! transparent background.
//!
//! A .png file holds the picture as it is seen. An .exr file holds the light itself in
//! 16-bit floating point, before the tone curve and without a limit at white, which is
//! what a grade in another program starts from.

use super::{Ground, SceneLook, area_shadows, light_pattern, medium, surroundings, tell, view};
use crate::{MainCamera, OrbitCamera};
use bevy::asset::RenderAssetUsages;
use bevy::camera::{Exposure, RenderTarget};
use bevy::core_pipeline::tonemapping::{DebandDither, Tonemapping};
use bevy::light::{EnvironmentMapLight, Skybox};
use bevy::pbr::{AtmosphereSettings, ScreenSpaceAmbientOcclusion};
use bevy::prelude::*;
use bevy::render::render_resource::{
    Extent3d, PipelineCache, PollType, TextureDimension, TextureFormat, TextureUsages,
};
use bevy::render::renderer::RenderDevice;
use bevy::render::view::screenshot::{Screenshot, ScreenshotCaptured};
use bevy::render::{Render, RenderApp};
use exr::meta::attribute::Chromaticities;
use exr::prelude::{Encoding, Image as Light, SpecificChannels, Vec2 as Place, WritableImage, f16};
use pentimento_ipc::{BevyToUi, PictureRequest, SurroundingsKind};
use rayon::prelude::*;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const OPERATION: &str = "Render";
/// Widest and highest picture that is drawn. Every graphics card can do this.
const MOST_EDGE: u32 = 8192;
/// Frames during which nothing was left to prepare before the picture is taken.
const READY_FRAMES: u32 = 6;
const LONGEST_WAIT: Duration = Duration::from_secs(60);

pub(super) struct PicturePlugin;

impl Plugin for PicturePlugin {
    fn build(&self, app: &mut App) {
        let prepared = Prepared::default();
        app.insert_resource(prepared.clone())
            .add_systems(First, advance.run_if(resource_exists::<Task>));
        if let Some(render) = app.get_sub_app_mut(RenderApp) {
            render.insert_resource(prepared).add_systems(Render, report);
        }
    }
}

/// What the file holds, by the ending of its name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// The picture as it is seen, in 8 bits.
    Png,
    /// Linear light with Rec. 709 primaries, in half floats.
    Exr,
}

impl Kind {
    fn of(path: &Path) -> Option<Self> {
        let ending = path.extension()?.to_str()?.to_ascii_lowercase();
        match ending.as_str() {
            "png" => Some(Self::Png),
            "exr" => Some(Self::Exr),
            _ => None,
        }
    }

    fn format(self) -> TextureFormat {
        match self {
            Self::Png => TextureFormat::Rgba8UnormSrgb,
            Self::Exr => TextureFormat::Rgba16Float,
        }
    }
}

/// Whether the renderer has all of its programs. It leaves out what it cannot draw
/// yet, which a picture must not.
#[derive(Resource, Clone, Default)]
pub(super) struct Prepared(Arc<AtomicBool>);

impl Prepared {
    pub fn now(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

fn report(prepared: Res<Prepared>, pipelines: Option<Res<PipelineCache>>) {
    let ready = pipelines.is_some_and(|p| p.waiting_pipelines().next().is_none());
    prepared.0.store(ready, Ordering::Relaxed);
}

/// Whether a picture is being made, for what is finer there than in the viewport.
#[derive(Resource)]
pub(super) struct Drawing;

/// The picture being made.
#[derive(Resource)]
struct Task {
    request: PictureRequest,
    path: PathBuf,
    kind: Kind,
    /// How many times larger it is drawn.
    scale: u32,
    camera: Entity,
    target: Handle<Image>,
    since: Instant,
    /// Whether the camera has the surroundings, which may still be on their way.
    lit: bool,
    ready: u32,
    taken: bool,
    /// Grounds that are left out of a transparent picture.
    hidden: Vec<(Entity, Visibility)>,
    /// Whether the depth of field had to be left out.
    sharpened: bool,
    /// Whether lines such as handles were drawn before.
    lines: bool,
}

pub(super) fn busy(world: &World) -> bool {
    world.contains_resource::<Task>()
}

fn check(request: &PictureRequest) -> Result<(PathBuf, Kind), String> {
    let path = PathBuf::from(request.path.trim());
    if !path.is_absolute() {
        return Err("Enter the full path of the new file, starting with /.".into());
    }
    let kind = Kind::of(&path).ok_or("Choose a name ending in .png or .exr.")?;
    if !path.parent().is_some_and(Path::is_dir) {
        return Err("The folder for the new file does not exist.".into());
    }
    if path.exists() && !request.replace {
        return Err("There is a file of this name already. Choose another name.".into());
    }
    let fits = |edge: u32| (16..=MOST_EDGE).contains(&edge);
    if !fits(request.width) || !fits(request.height) {
        return Err(format!(
            "A picture is between 16 and {MOST_EDGE} pixels wide and high."
        ));
    }
    Ok((path, kind))
}

fn finish(world: &mut World, result: Result<String, String>) {
    let success = result.is_ok();
    let message = result.unwrap_or_else(|message| message);
    if let Some(mut outbound) = world.get_resource_mut::<crate::OutboundUiMessages>() {
        outbound.send(BevyToUi::ProjectOperationFinished {
            operation: OPERATION.into(),
            success,
            message,
        });
    }
}

/// Start to make a picture of the present view.
pub(super) fn begin(world: &mut World, request: PictureRequest) {
    if busy(world) {
        return tell(world, "The last picture is not finished yet.".into());
    }
    if let Err(message) = check(&request).and_then(|(path, kind)| start(world, request, path, kind))
    {
        finish(world, Err(message));
    }
}

fn target(width: u32, height: u32, kind: Kind) -> Image {
    let size = Extent3d {
        width,
        height,
        depth_or_array_layers: 1,
    };
    let mut image = Image::new_fill(
        size,
        TextureDimension::D2,
        match kind {
            Kind::Png => &[0; 4],
            Kind::Exr => &[0; 8],
        },
        kind.format(),
        RenderAssetUsages::RENDER_WORLD,
    );
    image.texture_descriptor.usage =
        TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_SRC | TextureUsages::RENDER_ATTACHMENT;
    image
}

fn start(
    world: &mut World,
    request: PictureRequest,
    path: PathBuf,
    kind: Kind,
) -> Result<(), String> {
    let (width, height) = (request.width, request.height);
    let scale = if width.max(height) * 2 <= MOST_EDGE {
        2
    } else {
        1
    };
    let look = world.resource::<SceneLook>().clone();
    let view = &look.view;
    let medium = medium::Before::of(world);
    type Main<'a> = (
        &'a Transform,
        &'a OrbitCamera,
        Option<&'a ScreenSpaceAmbientOcclusion>,
    );
    let mut cameras = world.query_filtered::<Main, With<MainCamera>>();
    let main = cameras.iter(world).next().ok_or("There is no camera.")?;
    let (place, around) = (*main.0, main.1.distance);
    let shading = main.2.cloned();
    let target =
        world
            .resource_mut::<Assets<Image>>()
            .add(target(width * scale, height * scale, kind));
    let clear = match request.transparent {
        true => Color::NONE,
        false => surroundings::background_color(&look.surroundings),
    };
    let mut camera = world.spawn((
        Camera3d::default(),
        Camera {
            order: -2,
            // Without its light it would only make the engine prepare needless things.
            is_active: false,
            clear_color: ClearColorConfig::Custom(clear),
            ..default()
        },
        RenderTarget::Image(target.clone().into()),
        place,
        Projection::Perspective(PerspectiveProjection {
            fov: view.field_of_view.to_radians(),
            aspect_ratio: width as f32 / height as f32,
            ..default()
        }),
        bevy::camera::Hdr,
        Exposure {
            ev100: view.exposure,
        },
        match kind {
            Kind::Png => view::tones(view),
            // The program that reads the light brings a tone curve of its own.
            Kind::Exr => Tonemapping::None,
        },
        // Edges against nothing are smoothed by the larger size alone. Otherwise the
        // colour behind them would shine through.
        match request.transparent || shading.is_some() {
            true => Msaa::Off,
            false => Msaa::default(),
        },
    ));
    if kind == Kind::Exr {
        // Noise against bands is for pictures of few steps.
        camera.insert(DebandDither::Disabled);
    }
    if let Some(shading) = shading {
        camera.insert(shading);
    }
    if let Some(medium) = medium {
        camera.insert(medium);
    }
    if let Some(bloom) = view::bloom(view) {
        camera.insert(bloom);
    }
    // The blur of a lens makes every pixel opaque.
    let lens = view::lens(view, around, (height * scale) as f32);
    let sharpened = lens.is_some() && request.transparent;
    if let Some(lens) = lens.filter(|_| !sharpened) {
        camera.insert(lens);
    }
    let camera = camera.id();
    #[cfg(feature = "mesh_painting")]
    super::scattering::sharpen(world, camera, scale);
    let hidden = match request.transparent {
        true => hide_ground(world),
        false => Vec::new(),
    };
    let task = Task {
        lines: show_lines(world, false),
        request,
        path,
        kind,
        scale,
        camera,
        target,
        since: Instant::now(),
        lit: false,
        ready: 0,
        taken: false,
        hidden,
        sharpened,
    };
    world.insert_resource(task);
    world.insert_resource(Drawing);
    Ok(())
}

/// Light the picture as the viewport is lit now.
fn light(world: &mut World, camera: Entity, transparent: bool) {
    type Main<'a> = (Option<&'a EnvironmentMapLight>, Option<&'a Skybox>);
    let mut cameras = world.query_filtered::<Main, With<MainCamera>>();
    let main = cameras.iter(world).next();
    let (light, background) = main.map_or((None, None), |(a, b)| (a.cloned(), b.cloned()));
    let sky = world.resource::<SceneLook>().surroundings.kind == SurroundingsKind::Sky;
    let mut camera = world.entity_mut(camera);
    camera.insert(light.unwrap_or_default());
    if let Some(mut camera) = camera.get_mut::<Camera>() {
        camera.is_active = true;
    }
    if sky {
        // The air also colours the sun. What it draws behind the objects is
        // transparent.
        camera.insert(AtmosphereSettings::default());
    } else if let Some(background) = background.filter(|_| !transparent) {
        camera.insert(background);
    }
}

fn hide_ground(world: &mut World) -> Vec<(Entity, Visibility)> {
    let mut grounds = world.query_filtered::<(Entity, &mut Visibility), With<Ground>>();
    let grounds = grounds.iter_mut(world);
    grounds
        .map(|(entity, mut visible)| (entity, std::mem::replace(&mut *visible, Visibility::Hidden)))
        .collect()
}

/// Show or hide handles, signs and other lines, and return what it was.
fn show_lines(world: &mut World, shown: bool) -> bool {
    let Some(mut store) = world.get_resource_mut::<GizmoConfigStore>() else {
        return shown;
    };
    let (config, _) = store.config_mut::<DefaultGizmoConfigGroup>();
    std::mem::replace(&mut config.enabled, shown)
}

/// Take the picture as soon as everything is there.
fn advance(world: &mut World) {
    let surrounded = world.resource::<surroundings::Cubes>().ready();
    // An object that changes sides in the frame of the picture could be missing from it.
    let prepared = world.resource::<Prepared>().now()
        && surrounded
        && area_shadows::ready_for_picture(world)
        && light_pattern::ready_for_picture(world)
        && !crate::edit_mode::is_between(world);
    #[cfg(feature = "mesh_painting")]
    let filled = crate::live_layers::ready_for_picture(world);
    #[cfg(not(feature = "mesh_painting"))]
    let filled: Result<bool, String> = Ok(true);
    let filled = match filled {
        Ok(filled) => filled,
        Err(message) => {
            end(world);
            return finish(world, Err(message));
        }
    };
    let mut task = world.resource_mut::<Task>();
    if !filled && !task.taken {
        // Materials come one after the other, however long all of them take.
        task.since = Instant::now();
    }
    if task.since.elapsed() > LONGEST_WAIT {
        end(world);
        let message = "The picture could not be drawn. Try a smaller one.";
        return finish(world, Err(message.into()));
    }
    if task.taken {
        return;
    }
    if surrounded && !std::mem::replace(&mut task.lit, true) {
        let (camera, transparent) = (task.camera, task.request.transparent);
        return light(world, camera, transparent);
    }
    task.ready = if prepared && filled {
        task.ready + 1
    } else {
        0
    };
    if task.ready < READY_FRAMES {
        // The engine sorts lights with numbers that come back from the graphics card. A
        // slow card is some frames behind, and the picture would lack the lights.
        if let Some(device) = world.get_resource::<RenderDevice>()
            && let Err(problem) = device.poll(PollType::wait_indefinitely())
        {
            warn!("The graphics card did not answer in time for the picture: {problem}");
        }
        return;
    }
    task.taken = true;
    let shot = Screenshot::image(task.target.clone());
    world
        .spawn(shot)
        .observe(|captured: On<ScreenshotCaptured>, mut commands: Commands| {
            let image = captured.image.clone();
            commands.queue(move |world: &mut World| save(world, image));
        });
}

/// Put the scene back as it was before the picture.
fn end(world: &mut World) -> Option<Task> {
    let task = world.remove_resource::<Task>()?;
    world.remove_resource::<Drawing>();
    for (entity, visible) in &task.hidden {
        if let Some(mut now) = world.get_mut::<Visibility>(*entity) {
            *now = *visible;
        }
    }
    show_lines(world, task.lines);
    if let Ok(camera) = world.get_entity_mut(task.camera) {
        camera.despawn();
    }
    if let Some(mut images) = world.get_resource_mut::<Assets<Image>>() {
        images.remove(&task.target);
    }
    Some(task)
}

fn save(world: &mut World, image: Image) {
    let Some(task) = end(world) else {
        return;
    };
    crate::project::run_file_work(world, OPERATION, "Saving the picture.", move || {
        let request = &task.request;
        let (width, height) = (request.width, request.height);
        let drawn = image.data.ok_or("The picture could not be read.")?;
        let bytes = match task.kind {
            Kind::Png => {
                let swapped = image.texture_descriptor.format == TextureFormat::Bgra8UnormSrgb;
                let (scale, transparent) = (task.scale, request.transparent);
                reduced(&drawn, width, height, scale, transparent, swapped)
                    .map(|pixels| png_file(&pixels, width, height))
            }
            Kind::Exr => reduced_light(&drawn, width, height, task.scale, request.transparent)
                .map(|pixels| exr_file(&pixels, width, height)),
        };
        let bytes = bytes.ok_or("The picture could not be read.")??;
        crate::export::write_file(&task.path, request.replace, |file| file.write_all(&bytes))?;
        let name = task.path.file_name().unwrap_or_default().to_string_lossy();
        let mut message = format!("Saved {name}, {width} by {height} pixels.");
        if task.sharpened {
            message += " Depth of field was left out, because it needs a background.";
        }
        Ok(Box::new(move |_: &mut World| Ok(message)))
    });
}

/// Average groups of pixels as light, weighted by how much each covers.
fn reduced(
    drawn: &[u8],
    width: u32,
    height: u32,
    scale: u32,
    transparent: bool,
    swapped: bool,
) -> Option<Vec<u8>> {
    let (width, height, scale) = (width as usize, height as usize, scale as usize);
    if drawn.len() != width * height * scale * scale * 4 {
        return None;
    }
    let light: Vec<f32> = (0..=255)
        .map(|v| Srgba::gamma_function(v as f32 / 255.0))
        .collect();
    let stride = width * scale * 4;
    let mut pixels = vec![0u8; width * height * 4];
    let rows = pixels.par_chunks_exact_mut(width * 4).enumerate();
    rows.for_each(|(y, row)| {
        for (x, pixel) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let (mut sum, mut covered) = (Vec3::ZERO, 0.0);
            for part in 0..scale * scale {
                let (column, line) = (x * scale + part % scale, y * scale + part / scale);
                let at = line * stride + column * 4;
                let weight = match transparent {
                    true => f32::from(drawn[at + 3]) / 255.0,
                    false => 1.0,
                };
                let color = Vec3::from_array([0, 1, 2].map(|c| light[drawn[at + c] as usize]));
                sum += color * weight;
                covered += weight;
            }
            if covered > 0.0 {
                let color = (sum / covered)
                    .to_array()
                    .map(Srgba::gamma_function_inverse);
                let byte = |v: f32| (v * 255.0).round().clamp(0.0, 255.0) as u8;
                pixel[..3].copy_from_slice(&color.map(byte));
                pixel[3] = byte(covered / (scale * scale) as f32);
            }
            if swapped {
                pixel.swap(0, 2);
            }
        }
    });
    Some(pixels)
}

/// The same average for light in half floats. Colour is multiplied by how much of the
/// pixel is covered, as readers of .exr files expect.
fn reduced_light(
    drawn: &[u8],
    width: u32,
    height: u32,
    scale: u32,
    transparent: bool,
) -> Option<Vec<[f16; 4]>> {
    let (width, height, scale) = (width as usize, height as usize, scale as usize);
    let texels = drawn.as_chunks::<8>().0;
    if drawn.len() != width * height * scale * scale * 8 {
        return None;
    }
    let most = f16::MAX.to_f32();
    let number = |texel: &[u8; 8], channel: usize| {
        let value = f16::from_le_bytes([texel[channel * 2], texel[channel * 2 + 1]]).to_f32();
        // One pixel without a value would spoil every filter that is used on the file.
        if value.is_nan() {
            0.0
        } else {
            value.clamp(0.0, most)
        }
    };
    let mut pixels = vec![[f16::ZERO; 4]; width * height];
    let rows = pixels.par_chunks_exact_mut(width).enumerate();
    rows.for_each(|(y, row)| {
        for (x, pixel) in row.iter_mut().enumerate() {
            let mut sum = Vec4::ZERO;
            for part in 0..scale * scale {
                let (column, line) = (x * scale + part % scale, y * scale + part / scale);
                let texel = &texels[line * width * scale + column];
                let weight = match transparent {
                    true => number(texel, 3).min(1.0),
                    false => 1.0,
                };
                let color = Vec3::from_array([0, 1, 2].map(|c| number(texel, c)));
                sum += (color * weight).extend(weight);
            }
            *pixel = (sum / (scale * scale) as f32).to_array().map(f16::from_f32);
        }
    });
    Some(pixels)
}

fn exr_file(pixels: &[[f16; 4]], width: u32, height: u32) -> Result<Vec<u8>, String> {
    let (width, height) = (width as usize, height as usize);
    let channels = SpecificChannels::rgba(|at: Place<usize>| {
        let [r, g, b, a] = pixels[at.y() * width + at.x()];
        (r, g, b, a)
    });
    let mut light =
        Light::from_encoded_channels((width, height), Encoding::SMALL_LOSSLESS, channels);
    // Rec. 709, the colours of the renderer.
    light.attributes.chromaticities = Some(Chromaticities {
        red: Place(0.64, 0.33),
        green: Place(0.30, 0.60),
        blue: Place(0.15, 0.06),
        white: Place(0.3127, 0.3290),
    });
    let mut bytes = std::io::Cursor::new(Vec::new());
    let written = light.write().to_buffered(&mut bytes);
    written.map_err(|e| format!("Cannot write the picture: {e}"))?;
    Ok(bytes.into_inner())
}

fn png_file(pixels: &[u8], width: u32, height: u32) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    let mut encoder = png::Encoder::new(&mut bytes, width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_source_srgb(png::SrgbRenderingIntent::Perceptual);
    let failed = |e: png::EncodingError| format!("Cannot write the picture: {e}");
    let mut writer = encoder.write_header().map_err(failed)?;
    writer.write_image_data(pixels).map_err(failed)?;
    writer.finish().map_err(failed)?;
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edges_against_nothing_keep_the_color_of_the_object() {
        // One pixel, half covered by red, with sky behind that is not to be seen.
        let red = [255, 0, 0, 255];
        let sky = [90, 120, 255, 0];
        let drawn = [red, sky, red, sky].concat();
        let pixel = reduced(&drawn, 1, 1, 2, true, false).unwrap();
        assert_eq!(pixel, [255, 0, 0, 128]);
        let nothing = [sky; 4].concat();
        assert_eq!(reduced(&nothing, 1, 1, 2, true, false).unwrap(), [0; 4]);
    }

    #[test]
    fn light_is_averaged_and_not_its_coding() {
        let (black, white) = ([0, 0, 0, 255], [255; 4]);
        let drawn = [black, white, white, black].concat();
        let pixel = reduced(&drawn, 1, 1, 2, false, false).unwrap();
        assert_eq!(pixel, [188, 188, 188, 255]);
        let blue = reduced(&[1, 2, 3, 255], 1, 1, 1, false, true).unwrap();
        assert_eq!(blue, [3, 2, 1, 255]);
        assert!(reduced(&drawn, 2, 2, 2, false, false).is_none());
    }

    fn halves(texels: &[[f32; 4]]) -> Vec<u8> {
        let numbers = texels.iter().flatten();
        numbers
            .flat_map(|v| f16::from_f32(*v).to_le_bytes())
            .collect()
    }

    #[test]
    fn light_brighter_than_white_reaches_the_file() {
        let drawn = halves(&[
            [12.0, 0.25, 0.0, 1.0],
            [4.0, 0.25, 0.0, 1.0],
            [0.0, 0.25, 0.0, 1.0],
            [0.0, 0.25, 0.0, 1.0],
        ]);
        let pixels = reduced_light(&drawn, 1, 1, 2, false).unwrap();
        assert_eq!(pixels[0].map(f16::to_f32), [4.0, 0.25, 0.0, 1.0]);
        assert!(reduced_light(&drawn, 2, 2, 2, false).is_none());

        // Two rows of different colours, so that a turned picture is noticed.
        let texels = [[7.5, 0.0, 0.0, 1.0], [0.0, 0.125, 30.0, 1.0]];
        let pixels = reduced_light(&halves(&texels), 1, 2, 1, false).unwrap();
        let file = exr_file(&pixels, 1, 2).unwrap();
        // In the list of channels, 1 stands for half floats and 2 for 32 bits.
        let red = file.windows(6).position(|w| w == b"R\0\x01\0\0\0");
        assert!(red.is_some(), "the file holds 16-bit numbers");
        let read = image::load_from_memory_with_format(&file, image::ImageFormat::OpenExr);
        let read = read.unwrap().into_rgba32f();
        assert_eq!(read.dimensions(), (1, 2));
        assert_eq!(read.get_pixel(0, 0).0, texels[0]);
        assert_eq!(read.get_pixel(0, 1).0, texels[1]);
    }

    #[test]
    fn light_against_nothing_is_multiplied_by_what_it_covers() {
        let (lit, sky) = ([8.0, 2.0, 0.0, 1.0], [5.0, 5.0, 5.0, 0.0]);
        let pixels = reduced_light(&halves(&[lit, sky, lit, sky]), 1, 1, 2, true).unwrap();
        assert_eq!(pixels[0].map(f16::to_f32), [4.0, 1.0, 0.0, 0.5]);
    }

    #[test]
    fn numbers_that_are_none_do_not_reach_the_file() {
        let texel = [f32::NAN, f32::INFINITY, -1.0, 1.0];
        let pixels = reduced_light(&halves(&[texel]), 1, 1, 1, false).unwrap();
        assert_eq!(pixels[0], [f16::ZERO, f16::MAX, f16::ZERO, f16::ONE]);
    }

    #[test]
    fn impossible_pictures_are_refused_before_anything_is_drawn() {
        let folder = std::env::temp_dir();
        let request = |name: &str, width| PictureRequest {
            path: folder.join(name).to_string_lossy().into_owned(),
            width,
            height: 100,
            transparent: false,
            replace: false,
        };
        let kind = |name| check(&request(name, 100)).unwrap().1;
        assert_eq!(kind("pentimento-new.png"), Kind::Png);
        assert_eq!(kind("pentimento-new.EXR"), Kind::Exr);
        assert!(check(&request("pentimento-new.jpg", 100)).is_err());
        assert!(check(&request("pentimento-new.png", 9000)).is_err());
        assert!(check(&request("pentimento-new.png", 0)).is_err());
        assert!(check(&request("no-such-folder/new.png", 100)).is_err());
        let mut relative = request("a.png", 100);
        relative.path = "a.png".into();
        assert!(check(&relative).is_err());
    }
}
