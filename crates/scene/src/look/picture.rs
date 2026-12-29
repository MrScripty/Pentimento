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

#[cfg(all(test, not(target_arch = "wasm32")))]
mod file_tests;
mod job;
use super::{Ground, SceneLook, light_pattern, surroundings, view};
#[cfg(not(target_arch = "wasm32"))]
use super::{area_shadows, medium, tell};
use super::{exr_file, png_file};
use crate::{MainCamera, OrbitCamera};
use bevy::asset::RenderAssetUsages;
use bevy::camera::{Exposure, RenderTarget};
use bevy::core_pipeline::tonemapping::{DebandDither, Tonemapping};
use bevy::light::{EnvironmentMapLight, Skybox};
#[cfg(not(target_arch = "wasm32"))]
use bevy::pbr::AtmosphereSettings;
use bevy::pbr::ScreenSpaceAmbientOcclusion;
use bevy::prelude::*;
use bevy::render::render_resource::{
    Extent3d, PipelineCache, TextureDimension, TextureFormat, TextureUsages,
};
use bevy::render::view::screenshot::{Screenshot, ScreenshotCaptured};
use bevy::render::{Render, RenderApp};
#[cfg(not(target_arch = "wasm32"))]
use bevy::render::{render_resource::PollType, renderer::RenderDevice};
use exr::prelude::f16;
use job::Destination;
pub use job::PictureRender;
use pentimento_ipc::PictureRequest;
#[cfg(not(target_arch = "wasm32"))]
use pentimento_ipc::{BevyToUi, SurroundingsKind};
use rayon::prelude::*;
#[cfg(not(target_arch = "wasm32"))]
use std::io::Write;
use std::path::Path;
#[cfg(not(target_arch = "wasm32"))]
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use web_time::{Duration, Instant};

#[cfg(not(target_arch = "wasm32"))]
const OPERATION: &str = "Render";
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
    destination: Destination,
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
    #[cfg(not(target_arch = "wasm32"))]
    sharpened: bool,
    /// Whether lines such as handles were drawn before.
    lines: bool,
}

pub(super) fn busy(world: &World) -> bool {
    world.contains_resource::<Task>()
}

#[cfg(not(target_arch = "wasm32"))]
fn check(request: &PictureRequest) -> Result<(PathBuf, Kind), String> {
    let path = PathBuf::from(request.path.trim());
    if !path.is_absolute() {
        return Err("Enter the full path of the new file, starting with /.".into());
    }
    let kind = Kind::of(&path).ok_or("Choose a name ending in .png or .exr.")?;
    if !path.parent().is_some_and(Path::is_dir) {
        return Err("The folder for the new file does not exist.".into());
    }
    if request.width == 0 || request.height == 0 {
        return Err("Use positive picture dimensions.".into());
    }
    Ok((path, kind))
}

#[cfg(not(target_arch = "wasm32"))]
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
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn begin(world: &mut World, request: PictureRequest) {
    if busy(world) {
        return tell(world, "The last picture is not finished yet.".into());
    }
    if let Err(message) = check(&request).and_then(|(path, kind)| {
        let previous = world.resource::<SceneLook>().render;
        let profile = pentimento_ipc::RenderProfile {
            width: request.width,
            height: request.height,
            transparent: request.transparent,
            ..previous
        };
        profile.validate()?;
        if profile.renderer == pentimento_ipc::Renderer::PathTracer {
            let shot = crate::export::tracer::Snapshot::with_profile(world, profile)?;
            super::commands::set_render(world, profile)?;
            crate::project::run_file_work(world, OPERATION, "Tracing camera paths…", move || {
                shot.save(&path, request.replace, |_, _| true)?;
                Ok(Box::new(move |_| Ok(format!("Saved {}", path.display()))))
            });
            return Ok(());
        }
        crate::project::run_file_work(
            world,
            OPERATION,
            "Checking picture destination…",
            move || {
                let output = Box::new(crate::export::Batch::prepare(
                    &path,
                    [],
                    request.replace,
                    None,
                )?);
                Ok(Box::new(move |world| {
                    if busy(world) || world.resource::<SceneLook>().render != previous {
                        return Err("The render settings changed. Check them and try again.".into());
                    }
                    crate::project::FileStep::begin(world, OPERATION, |world, step| {
                        start(world, request, Destination::File { step, output }, kind)?;
                        super::commands::set_render(world, profile)
                    })?;
                    Ok("Drawing the picture…".into())
                }))
            },
        );
        Ok(())
    }) {
        finish(world, Err(message));
    }
}

fn target(width: u32, height: u32, kind: Kind) -> Image {
    let size = Extent3d {
        width,
        height,
        depth_or_array_layers: 1,
    };
    // Every pixel is cleared by the camera. A full-size zero-filled CPU
    // image would only double staging memory for a large capture.
    let mut image = Image::new_uninit(
        size,
        TextureDimension::D2,
        kind.format(),
        RenderAssetUsages::RENDER_WORLD,
    );
    image.texture_descriptor.usage =
        TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_SRC | TextureUsages::RENDER_ATTACHMENT;
    image
}

/// A screen grab needs both a render attachment and a row-aligned copy
/// buffer. Prefer drawing at double resolution when both fit the device.
fn render_scale(
    width: u32,
    height: u32,
    kind: Kind,
    edge: u32,
    buffer: u64,
) -> Result<u32, String> {
    let bytes = if kind == Kind::Exr { 8 } else { 4 };
    let fits = |scale: u32| {
        if width == 0 || height == 0 || width.max(height) > edge / scale {
            return false;
        }
        let stride = (u64::from(width * scale) * bytes).next_multiple_of(256);
        stride
            .checked_mul(u64::from(height * scale))
            .is_some_and(|size| size <= buffer && size <= isize::MAX as u64)
    };
    [2,1].into_iter().find(|&scale|fits(scale)).ok_or_else(|| format!(
        "The {width} × {height} picture exceeds the device's {edge}-pixel texture or {buffer}-byte readback buffer. Choose a smaller size or the path tracer."
    ))
}

fn start(
    world: &mut World,
    request: PictureRequest,
    destination: Destination,
    kind: Kind,
) -> Result<(), String> {
    start_scaled(world, request, destination, kind, 2).map_err(|(_, message)| message)
}

fn start_scaled(
    world: &mut World,
    request: PictureRequest,
    destination: Destination,
    kind: Kind,
    max_scale: u32,
) -> Result<(), (Destination, String)> {
    let (width, height) = (request.width, request.height);
    let scale = match render_scale(
        width,
        height,
        kind,
        crate::graphics_limits::texture_edge(world),
        crate::graphics_limits::largest_buffer(world),
    ) {
        Ok(scale) => scale.min(max_scale),
        Err(message) => return Err((destination, message)),
    };
    let look = world.resource::<SceneLook>().clone();
    let view = &look.view;
    #[cfg(not(target_arch = "wasm32"))]
    let medium = medium::Before::of(world);
    type Main<'a> = (
        &'a Transform,
        &'a OrbitCamera,
        Option<&'a ScreenSpaceAmbientOcclusion>,
        Has<bevy::camera::Hdr>,
    );
    let mut cameras = world.query_filtered::<Main, With<MainCamera>>();
    let Some(main) = cameras.iter(world).next() else {
        return Err((destination, "There is no camera.".into()));
    };
    let (place, around) = (*main.0, main.1.distance);
    let shading = main.2.cloned();
    let hdr = main.3 || cfg!(not(target_arch = "wasm32"));
    if kind == Kind::Exr && !hdr {
        return Err((destination,"The graphics device lacks a floating-point render target. Use the path tracer to save an EXR.".into()));
    }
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
        match cfg!(target_arch = "wasm32") || request.transparent || shading.is_some() {
            true => Msaa::Off,
            false => Msaa::default(),
        },
    ));
    if hdr {
        camera.insert(bevy::camera::Hdr);
    }
    #[cfg(target_arch = "wasm32")]
    camera.insert(crate::depth_view::DepthViewCamera);
    if kind == Kind::Exr {
        // Noise against bands is for pictures of few steps.
        camera.insert(DebandDither::Disabled);
    }
    if let Some(shading) = shading {
        camera.insert(shading);
    }
    #[cfg(not(target_arch = "wasm32"))]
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
        destination,
        kind,
        scale,
        camera,
        target,
        since: Instant::now(),
        lit: false,
        ready: 0,
        taken: false,
        hidden,
        #[cfg(not(target_arch = "wasm32"))]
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
    #[cfg(not(target_arch = "wasm32"))]
    let sky = world.resource::<SceneLook>().surroundings.kind == SurroundingsKind::Sky;
    let mut camera = world.entity_mut(camera);
    camera.insert(light.unwrap_or_default());
    if let Some(mut camera) = camera.get_mut::<Camera>() {
        camera.is_active = true;
    }
    #[cfg(not(target_arch = "wasm32"))]
    if sky {
        // The air also colours the sun. What it draws behind the objects is
        // transparent.
        camera.insert(AtmosphereSettings::default());
        return;
    }
    if let Some(background) = background.filter(|_| !transparent) {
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
    use pentimento_ipc::BounceStatus;
    if world.resource::<Task>().destination.cancelled() {
        end(world);
        return;
    }
    let bounce = super::bounce::status(world, world.resource::<SceneLook>().bounce);
    if matches!(bounce, BounceStatus::Failed | BounceStatus::Unavailable) {
        return fail(world,"Bounced light is unavailable. Reduce the grid size or switch off bounced light and try again.".into());
    }
    #[cfg(not(target_arch = "wasm32"))]
    let (surrounded, lighting) = (
        world.resource::<surroundings::Cubes>().ready(),
        area_shadows::ready_for_picture(world) && light_pattern::ready_for_picture(world),
    );
    #[cfg(target_arch = "wasm32")]
    let (surrounded, lighting) = (true, light_pattern::packed::ready_for_picture(world));
    #[cfg(target_arch = "wasm32")]
    if light_pattern::packed::failed(world) {
        return fail(
            world,
            "The projected lighting could not fit on this graphics device. Try the path tracer."
                .into(),
        );
    }
    // An object that changes sides in the frame of the picture could be missing from it.
    let prepared = world.resource::<Prepared>().now()
        && bounce != BounceStatus::Baking
        && surrounded
        && lighting
        && !crate::edit_mode::is_between(world);
    #[cfg(feature = "mesh_painting")]
    let filled = crate::live_layers::ready_for_picture(world);
    #[cfg(not(feature = "mesh_painting"))]
    let filled: Result<bool, String> = Ok(true);
    let filled = match filled {
        Ok(filled) => filled,
        Err(message) => {
            return fail(world, message);
        }
    };
    let mut task = world.resource_mut::<Task>();
    if !filled && !task.taken {
        // Materials come one after the other, however long all of them take.
        task.since = Instant::now();
    }
    if task.since.elapsed() > LONGEST_WAIT {
        return fail(
            world,
            "The picture could not be drawn. Try a smaller one.".into(),
        );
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
    task.destination.progress(task.ready);
    if task.ready < READY_FRAMES {
        // The engine sorts lights with numbers that come back from the graphics card. A
        // slow card is some frames behind, and the picture would lack the lights.
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(device) = world.get_resource::<RenderDevice>()
            && let Err(problem) = device.poll(PollType::wait_indefinitely())
        {
            warn!("The graphics card did not answer in time for the picture: {problem}");
        }
        return;
    }
    take(world);
}

fn take(world: &mut World) {
    #[cfg(feature = "mesh_painting")]
    if super::scattering::missing_planes(world, world.resource::<Task>().camera) {
        return retry_unscaled(world);
    }
    let mut task = world.resource_mut::<Task>();
    task.taken = true;
    let shot = Screenshot::image(task.target.clone());
    let camera = task.camera;
    world.spawn(shot).observe(
        move |captured: On<ScreenshotCaptured>, mut commands: Commands| {
            let image = captured.image.clone();
            commands.queue(move |world: &mut World| {
                // A late GPU reply to a cancelled shot must not finish a retry.
                if world
                    .get_resource::<Task>()
                    .is_some_and(|t| t.camera == camera)
                {
                    save(world, image);
                }
            });
        },
    );
}

/// A live layer can introduce glass after the camera has started.
/// Keep the requested output size and retry once without supersampling.
#[cfg(feature = "mesh_painting")]
fn retry_unscaled(world: &mut World) {
    let Some(task) = end(world) else { return };
    if task.scale > 1 {
        if let Err((destination, message)) =
            start_scaled(world, task.request, task.destination, task.kind, 1)
        {
            failed_destination(destination, message);
        }
    } else {
        failed_destination(task.destination,
            "This graphics device cannot fit the light and glass buffers for this picture. Choose a smaller image or the path tracer.".into());
    }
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

fn fail(world: &mut World, message: String) {
    let Some(task) = end(world) else {
        return;
    };
    failed_destination(task.destination, message);
}

fn failed_destination(destination: Destination, message: String) {
    match destination {
        Destination::Memory { result, .. } => {
            let _ = result.send(Err(message));
        }
        #[cfg(not(target_arch = "wasm32"))]
        Destination::File { step, .. } => step.fail(message),
    }
}

fn encode(
    image: Image,
    request: &PictureRequest,
    kind: Kind,
    scale: u32,
) -> Result<Vec<u8>, String> {
    let (width, height) = (request.width, request.height);
    let drawn = image.data.ok_or("The picture could not be read.")?;
    let bytes = match kind {
        Kind::Png => {
            let swapped = image.texture_descriptor.format == TextureFormat::Bgra8UnormSrgb;
            reduced(&drawn, width, height, scale, request.transparent, swapped)
                .map(|pixels| png_file(&pixels, width, height))
        }
        Kind::Exr => reduced_light(&drawn, width, height, scale, request.transparent)
            .map(|pixels| exr_file(&pixels, width, height)),
    };
    bytes.ok_or("The picture could not be read.")?
}

fn save(world: &mut World, image: Image) {
    let Some(task) = end(world) else {
        return;
    };
    if task.destination.cancelled() {
        return;
    }
    match task.destination {
        Destination::Memory { result, .. } => {
            let _ = result.send(encode(image, &task.request, task.kind, task.scale));
        }
        #[cfg(not(target_arch = "wasm32"))]
        Destination::File { step, output } => {
            step.resume(world, "Saving the picture.", move || {
                let request = &task.request;
                let (width, height) = (request.width, request.height);
                let bytes = encode(image, request, task.kind, task.scale)?;
                output.write(0, |file| file.write_all(&bytes))?;
                let paths = output.publish()?;
                let name = paths[0].file_name().unwrap_or_default().to_string_lossy();
                let mut message = format!("Saved {name}, {width} by {height} pixels.");
                if task.sharpened {
                    message += " Depth of field was left out, because it needs a background.";
                }
                Ok(Box::new(move |_: &mut World| Ok(message)))
            });
        }
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn render_scale_accounts_for_buffer_padding_and_format() {
        let scale = |kind, edge, bytes| render_scale(65, 30, kind, edge, bytes);
        assert_eq!(scale(Kind::Png, 130, 768 * 60).unwrap(), 2);
        assert_eq!(scale(Kind::Png, 129, 768 * 60).unwrap(), 1);
        assert_eq!(scale(Kind::Png, 130, 768 * 60 - 1).unwrap(), 1);
        assert_eq!(scale(Kind::Exr, 130, 768 * 60).unwrap(), 1);
        assert!(scale(Kind::Exr, 130, 768 * 30 - 1).is_err());
        assert!(scale(Kind::Png, 64, u64::MAX).is_err());
        assert!(render_scale(u32::MAX, u32::MAX, Kind::Exr, u32::MAX, u64::MAX).is_err());
    }

    #[cfg(feature = "mesh_painting")]
    #[test]
    fn lost_surface_buffers_retry_once_then_restore_the_scene_and_report_failure() {
        let mut world = World::new();
        world.init_resource::<SceneLook>();
        world.init_resource::<Assets<Image>>();
        world.init_resource::<area_shadows::Shaders>();
        world.spawn((MainCamera, OrbitCamera::default(), Transform::default()));
        let floor = world.spawn((Ground, Visibility::Visible)).id();
        let (result, receiver) = std::sync::mpsc::channel();
        let frames = Arc::new(std::sync::atomic::AtomicU32::new(0));
        let destination = Destination::Memory {
            frames: Arc::downgrade(&frames),
            result,
        };
        let request = PictureRequest {
            path: "studio.png".into(),
            width: 129,
            height: 63,
            transparent: true,
            replace: false,
        };
        start(&mut world, request, destination, Kind::Png).unwrap();
        let first = world.resource::<Task>();
        let camera = first.camera;
        assert_eq!(first.scale, 2);
        first.destination.progress(4);
        retry_unscaled(&mut world);
        let second = world.resource::<Task>();
        assert_eq!(second.scale, 1);
        assert_ne!(second.camera, camera);
        assert!(world.get_entity(camera).is_err());
        assert_eq!(world.get::<Visibility>(floor), Some(&Visibility::Hidden));
        let images = world.resource::<Assets<Image>>();
        assert_eq!(images.len(), 1);
        assert_eq!(
            images.get(&second.target).unwrap().size(),
            UVec2::new(129, 63)
        );
        second.destination.progress(1);
        assert_eq!(frames.load(Ordering::Relaxed), 4);
        assert!(receiver.try_recv().is_err());
        retry_unscaled(&mut world);
        assert!(!busy(&world));
        assert!(world.resource::<Assets<Image>>().is_empty());
        assert_eq!(world.get::<Visibility>(floor), Some(&Visibility::Visible));
        let failure = receiver.try_recv().unwrap().unwrap_err();
        assert!(failure.contains("path tracer"), "{failure}");
    }

    #[test]
    fn a_missing_render_device_leaves_the_profile_alone() {
        let mut world = World::new();
        world.init_resource::<SceneLook>();
        let before = world.resource::<SceneLook>().render;
        let result = PictureRender::start(
            &mut world,
            PictureRequest {
                path: "camera.png".into(),
                width: 65,
                height: 30,
                transparent: true,
                replace: false,
            },
        );
        assert!(result.err().unwrap().contains("graphics device"));
        assert_eq!(world.resource::<SceneLook>().render, before);
        assert!(!busy(&world));
    }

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
    #[cfg(not(target_arch = "wasm32"))]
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
        assert!(check(&request("pentimento-new.png", 9000)).is_ok());
        assert!(check(&request("pentimento-new.exr", 1)).is_ok());
        assert!(check(&request("pentimento-new.png", 0)).is_err());
        assert!(check(&request("no-such-folder/new.png", 100)).is_err());
        let mut relative = request("a.png", 100);
        relative.path = "a.png".into();
        assert!(check(&relative).is_err());
    }
}
