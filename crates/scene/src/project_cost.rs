//! How long a project takes to open and to save, and how much memory that needs.
//!
//! It draws with a real renderer, so it needs a graphics adapter; `WGPU_ADAPTER_NAME`
//! chooses one. `docs/performance/projects.md` says how to run it and holds the results.

use crate::project::ProjectState;
use crate::*;
use bevy::camera::RenderTarget;
use bevy::render::RenderPlugin;
use bevy::render::render_resource::{PollType, TextureFormat};
use bevy::render::renderer::RenderDevice;
use pentimento_ipc::{ProjectCommand, UiToBevy};
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// Megabytes of the program now, and the most since `forget_peak`.
pub(crate) fn memory() -> [u64; 2] {
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    ["VmRSS:", "VmHWM:"].map(|name| {
        let line = status.lines().find_map(|l| l.strip_prefix(name));
        let number = line.and_then(|l| l.trim().strip_suffix("kB"));
        number.map_or(0, |n| n.trim().parse::<u64>().unwrap_or(0) / 1000)
    })
}
pub(crate) fn forget_peak() {
    let _ = std::fs::write("/proc/self/clear_refs", "5");
}

/// The whole editor, looking into a picture instead of a window.
pub(crate) fn editor() -> App {
    let mut app = App::new();
    crate::offscreen::graphics(
        &mut app,
        RenderPlugin {
            synchronous_pipeline_compilation: true,
            ..default()
        },
    )
    .add_plugins(ScenePlugin)
    .add_systems(
        PostStartup,
        |mut commands: Commands,
         camera: Single<Entity, With<MainCamera>>,
         mut images: ResMut<Assets<Image>>| {
            let seen = Image::new_target_texture(1280, 720, TextureFormat::Rgba8UnormSrgb, None);
            let seen = RenderTarget::Image(images.add(seen).into());
            commands.entity(*camera).insert(seen);
        },
    );
    app.finish();
    app.cleanup();
    app.update();
    app
}

pub(crate) fn send(app: &mut App, command: ProjectCommand) {
    let command = UiToBevy::ProjectCommand(command);
    assert!(dispatch_brush_ui_command(app.world_mut(), &command));
}

/// Draw a frame as the application does: a new one begins every sixtieth of a second, and
/// not before the card has drawn the last one. Without a screen nothing else would keep
/// frames from piling up.
fn frame(app: &mut App) -> Duration {
    let from = Instant::now();
    app.update();
    let took = from.elapsed();
    let device = app.world().resource::<RenderDevice>().wgpu_device().clone();
    device.poll(PollType::wait_indefinitely()).unwrap();
    std::thread::sleep(Duration::from_millis(16).saturating_sub(from.elapsed()));
    took
}

/// Draw frames until `done`. Gives the time and the longest frame.
pub(crate) fn until(app: &mut App, done: impl Fn(&mut World) -> bool) -> [Duration; 2] {
    let started = Instant::now();
    let mut longest = Duration::ZERO;
    while !done(app.world_mut()) {
        longest = longest.max(frame(app));
        assert!(started.elapsed().as_secs() < 900, "this never ends");
    }
    [started.elapsed(), longest]
}

fn is_idle(world: &mut World) -> bool {
    !world.resource::<ProjectState>().is_running()
}

/// Whether every object shows all of its live layers, confirmed by the processor.
pub(crate) fn is_filled(world: &mut World) -> bool {
    let mut painted = world.query::<&PaintableMesh>();
    let ids: Vec<u32> = painted.iter(world).map(|p| p.mesh_id).collect();
    ids.iter()
        .all(|id| crate::live_layers::settled(world, *id, |_, _| true).is_ok())
}

fn tell(app: &mut App, step: &str, [time, longest]: [Duration; 2]) {
    let [now, most] = memory();
    println!(
        "{step:<28}{:>8.1} s  longest frame {:>7.0} ms  memory {now:>6} MB, at most {most:>6} MB",
        time.as_secs_f64(),
        longest.as_secs_f64() * 1000.0
    );
    let world = app.world();
    let megabytes = |bytes: usize| bytes / 1_000_000;
    let images = world.resource::<Assets<Image>>().iter();
    let images = images
        .filter_map(|(_, i)| Some(i.data.as_ref()?.len()))
        .sum();
    let meshes = world.resource::<Assets<Mesh>>().iter();
    let meshes = meshes
        .map(|(_, m)| crate::surface_cache::size(m) as usize)
        .sum();
    let paint = world.resource::<MeshPaintingResource>().memory();
    println!(
        "    pictures {}, meshes {}, layers {}, brush surfaces {}, copies to compare {} MB",
        megabytes(images),
        megabytes(meshes),
        megabytes(paint[0]),
        megabytes(paint[1]),
        megabytes(paint[2])
    );
    forget_peak();
}

#[test]
#[ignore = "opens the project that PROJECT_FILE names"]
fn time_and_memory_of_a_project() {
    let path = std::env::var("PROJECT_FILE").expect("PROJECT_FILE names a project");
    let copy = std::env::var("PROJECT_COPY").ok().map(PathBuf::from);
    let mut app = editor();
    tell(&mut app, "started", [Duration::ZERO; 2]);
    send(&mut app, ProjectCommand::Open { path });
    let spent = until(&mut app, is_idle);
    let notice = app.world().resource::<ProjectState>().notice().to_owned();
    println!("{notice}");
    tell(&mut app, "opened", spent);
    let mut frames = 0;
    while frames < 3 {
        frame(&mut app);
        frames += 1;
    }
    tell(&mut app, "three frames later", [Duration::ZERO; 2]);
    if let Some(copy) = &copy {
        save(&mut app, copy);
    }
    let spent = until(&mut app, is_filled);
    tell(&mut app, "all materials are there", spent);
    let confirmed = |world: &mut World| !crate::live_layers::unconfirmed(world);
    let spent = until(&mut app, confirmed);
    tell(&mut app, "all are confirmed", spent);
    let spent = until(&mut app, |world| {
        let mut painted = world.query::<&PaintableMesh>();
        let painting = world.resource::<MeshPaintingResource>();
        let mode = world.resource::<PaintMode>().direct_target;
        let chosen = mode.and_then(|entity| painted.get(world, entity).ok());
        let chosen = chosen.map(|p| p.mesh_id);
        let mut others = painted.iter(world).map(|p| p.mesh_id);
        !others.any(|id| Some(id) != chosen && painting.is_awake(id))
    });
    tell(&mut app, "all rest", spent);
    if let Some(copy) = &copy {
        save(&mut app, copy);
        autosave(&mut app, copy, "autosaved, nothing new");
        let mut objects = app.world_mut().query::<(&PaintableMesh, &mut Transform)>();
        let moved = objects.iter_mut(app.world_mut()).next();
        moved.expect("no object is there").1.translation.x += 0.01;
        autosave(&mut app, copy, "autosaved after an edit");
        until(&mut app, is_idle);
    }
}

/// How long an autosave holds up the window: the call itself, and frames until its end.
fn autosave(app: &mut App, copy: &std::path::Path, step: &str) {
    let folder = copy.with_extension("recovery");
    let started = Instant::now();
    crate::project::autosave_into(app.world_mut(), &folder);
    println!(
        "the window waited {:.0} ms",
        started.elapsed().as_secs_f64() * 1000.0
    );
    let spent = until(app, is_idle);
    tell(app, step, spent);
}

fn save(app: &mut App, copy: &std::path::Path) {
    let path = copy.to_string_lossy().into_owned();
    send(app, ProjectCommand::SaveOver { path });
    let spent = until(app, is_idle);
    println!("{}", app.world().resource::<ProjectState>().notice());
    tell(app, "saved", spent);
    let bytes = std::fs::metadata(copy).map_or(0, |file| file.len());
    println!("{bytes} bytes");
}

/// Save a picture of the view and read it again.
fn picture(app: &mut App, path: &std::path::Path) -> image::RgbaImage {
    let request = pentimento_ipc::PictureRequest {
        path: path.to_string_lossy().into_owned(),
        width: 320,
        height: 180,
        transparent: false,
        replace: false,
    };
    let command = pentimento_ipc::LookCommand::SavePicture(request);
    let command = UiToBevy::LookCommand(command);
    assert!(dispatch_brush_ui_command(app.world_mut(), &command));
    until(app, |_| path.exists());
    until(app, is_idle);
    image::open(path).unwrap().into_rgba8()
}

#[test]
#[ignore = "needs a graphics adapter"]
fn a_picture_waits_for_the_materials_of_an_opened_project() {
    use painting::live_layer::LiveLayer;
    use painting::procedural::built_in_materials;
    let folder = std::env::temp_dir().join(format!("pentimento-picture-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let mut app = editor();
    let world = app.world_mut();
    let mut objects = world.query_filtered::<Entity, With<Selectable>>();
    let object = objects.iter(world).next().unwrap();
    paint_receivers::prepare(world, object).unwrap();
    let id = world.get::<PaintableMesh>(object).unwrap().mesh_id;
    let bare = picture(&mut app, &folder.join("bare.png"));
    let bricks = built_in_materials().iter().find(|m| m.key == "bricks");
    let live = LiveLayer {
        graph: Some(bricks.unwrap().graph()),
        masks: default(),
    };
    let add = painting::uv_layers::UvLayerOp::CreateLive("Bricks".into(), live);
    let mut painting = app.world_mut().resource_mut::<MeshPaintingResource>();
    painting.edit_uv_layer(id, add).unwrap();
    app.update();
    until(&mut app, |world| {
        is_filled(world) && !live_layers::unconfirmed(world)
    });
    let before = picture(&mut app, &folder.join("before.png"));
    let project = folder.join("a.pentimento").to_string_lossy().into_owned();
    let path = project.clone();
    send(&mut app, ProjectCommand::Save { path });
    until(&mut app, is_idle);
    send(&mut app, ProjectCommand::Open { path: project });
    until(&mut app, is_idle);
    assert!(!is_filled(app.world_mut()));
    let after = picture(&mut app, &folder.join("after.png"));
    std::fs::remove_dir_all(&folder).unwrap();
    let difference = |other: &image::RgbaImage| {
        let pairs = before.as_raw().iter().zip(other.as_raw());
        let sum: f64 = pairs.map(|(a, b)| f64::from(a.abs_diff(*b))).sum();
        sum / before.as_raw().len() as f64
    };
    let [bare, after] = [&bare, &after].map(difference);
    println!("without the material {bare:.3}, after opening {after:.3}");
    assert!(bare > 0.5, "the material can be seen");
    assert!(after < 0.05 && after < bare / 20.0, "{after} of {bare}");
}
