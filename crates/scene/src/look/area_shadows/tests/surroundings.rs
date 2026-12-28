//! Surroundings as the renderer shows them, beside those of very many samples.

use super::editor::look;
use super::*;
use crate::look::environment::Environment;
use crate::look::picture::Prepared;
use crate::look::reflections::tests::{reference, sunny};
use crate::look::rehearsal::Stage;
use crate::look::surroundings::Cubes;
use crate::look::{Panorama, SceneLook, studio};
use bevy::light::{EnvironmentMapLight, GeneratedEnvironmentMapLight};
use pentimento_ipc::{LookCommand, SurroundingsKind};

/// Errors are parts of what is right.
struct Apart {
    mean: f32,
    /// All but one of a thousand pixels are below this.
    most: f32,
    /// What is left without the mean of the pixels around, which are seen as blotches.
    blotches: f32,
}

fn compare(drawn: &[f32], right: &[f32], size: UVec2) -> Apart {
    const AROUND: i32 = 6;
    let part = |(a, b): (&f32, &f32)| if *b > 0.0 { a / b - 1.0 } else { f32::NAN };
    let apart: Vec<f32> = drawn.iter().zip(right).map(part).collect();
    let mut sizes: Vec<f32> = apart.iter().map(|v| v.abs()).collect();
    sizes.retain(|v| v.is_finite());
    sizes.sort_by(f32::total_cmp);
    let (wide, high) = (size.x as i32, size.y as i32);
    let blotch = |i: usize| {
        let (x, y) = (i as i32 % wide, i as i32 / wide);
        let inside = |v: i32, most: i32| (AROUND..most - AROUND).contains(&v);
        if !inside(x, wide) || !inside(y, high) {
            return None;
        }
        let rows = (y - AROUND..=y + AROUND).map(|y| y * wide + x);
        let near = rows.flat_map(|at| &apart[(at - AROUND) as usize..=(at + AROUND) as usize]);
        let mean = near.sum::<f32>() / (2 * AROUND + 1).pow(2) as f32;
        mean.is_finite().then(|| (apart[i] - mean).powi(2))
    };
    let blotches: Vec<f32> = (0..apart.len()).filter_map(blotch).collect();
    Apart {
        mean: sizes.iter().sum::<f32>() / sizes.len() as f32,
        most: sizes[(sizes.len() - 1) * 999 / 1000],
        blotches: (blotches.iter().sum::<f32>() / blotches.len() as f32).sqrt(),
    }
}

/// A ball and a block of the material that the first cube of a project has.
fn smooth_things() -> Scene {
    let mut scene = still_life();
    scene.shapes = vec![
        Shape::Ball {
            at: Vec3::new(-0.75, 0.0, 0.0),
            radius: 0.7,
        },
        Shape::Block {
            at: Vec3::new(0.85, 0.0, 0.0),
            half: Vec3::splat(0.5),
            turn: 0.5,
        },
    ];
    (scene.eye, scene.target) = (Vec3::new(0.0, 1.0, 3.0), Vec3::ZERO);
    scene
}

impl Studio {
    fn camera(&mut self) -> Entity {
        let world = self.app.world_mut();
        let mut cameras = world.query_filtered::<Entity, With<MainCamera>>();
        cameras.single(world).unwrap()
    }

    /// Light the scene with a studio or a panorama, and wait until it is seen.
    fn surround(&mut self, kind: SurroundingsKind, panorama: Option<Environment>) {
        let mut settings = self.app.world().resource::<SceneLook>().clone();
        settings.surroundings.kind = kind;
        settings.surroundings.brightness = 1.0;
        if let Some(light) = panorama {
            let name = "panorama".into();
            let panorama = Panorama { name, light };
            self.app.world_mut().resource_mut::<SceneLook>().panorama = Some(panorama.into());
        }
        let of = settings.surroundings;
        look(&mut self.app, LookCommand::SetSurroundings(of));
        self.wait(|world| world.resource::<Cubes>().ready());
        self.frames(8);
    }
}

#[test]
#[ignore = "needs a graphics adapter"]
fn smooth_things_reflect_their_surroundings_without_blotches() {
    let size = UVec2::new(640, 360);
    let mut studio = Studio::editor(&smooth_things(), size);
    let camera = studio.camera();
    let world = studio.app.world_mut();
    for mut light in world.query::<&mut SceneLight>().iter_mut(world) {
        light.settings.enabled = false;
    }
    let mut wrong = Vec::new();
    for (name, kind) in [
        ("three", SurroundingsKind::ThreePoint),
        ("soft", SurroundingsKind::SoftBox),
        ("rim", SurroundingsKind::Rim),
        ("sun", SurroundingsKind::Image),
    ] {
        let source = studio::studio(kind);
        let panorama = source.is_none().then(|| sunny(4096));
        studio.surround(kind, panorama.clone());
        let source = source.or(panorama).unwrap();
        let ours = studio.app.world().get::<EnvironmentMapLight>(camera);
        let ours = ours.unwrap().clone();
        for roughness in [0.1, 0.3, 0.6] {
            let world = studio.app.world_mut();
            let paint = StandardMaterial {
                base_color: Color::srgb(0.8, 0.2, 0.2),
                metallic: 0.5,
                perceptual_roughness: roughness,
                ..default()
            };
            let paint = world.resource_mut::<Assets<StandardMaterial>>().add(paint);
            for part in &studio.parts {
                let paint = MeshMaterial3d(paint.clone());
                world.entity_mut(*part).insert(paint);
            }
            studio.frames(4);
            let drawn = studio.light();

            let right = reference(&source, roughness);
            let world = studio.app.world_mut();
            let right = world.resource_mut::<Assets<Image>>().add(right);
            studio.frames(4);
            let world = studio.app.world_mut();
            world.entity_mut(camera).insert(EnvironmentMapLight {
                specular_map: right,
                ..ours.clone()
            });
            studio.frames(4);
            let right = studio.light();

            // As the engine does it when it is given the panorama as a cube.
            let world = studio.app.world_mut();
            let mut cube = source.cube(0.0);
            cube.asset_usage = default();
            let cube = world.resource_mut::<Assets<Image>>().add(cube);
            world
                .entity_mut(camera)
                .remove::<EnvironmentMapLight>()
                .insert(GeneratedEnvironmentMapLight {
                    environment_map: cube,
                    intensity: ours.intensity,
                    rotation: ours.rotation,
                    ..default()
                });
            studio.frames(12);
            let engine = studio.light();
            let world = studio.app.world_mut();
            world
                .entity_mut(camera)
                .remove::<GeneratedEnvironmentMapLight>()
                .insert(ours.clone());

            let most = right.iter().copied().fold(0.0, f32::max).min(6.0);
            let gray = |light: &[f32]| light.iter().map(|v| v / most).collect::<Vec<f32>>();
            let pictures = [gray(&engine), gray(&drawn), gray(&right)];
            keep(
                &format!("reflections-{name}-{roughness}"),
                size,
                &pictures.each_ref().map(Vec::as_slice),
            );
            for (how, light) in [("engine", &engine), ("ours", &drawn)] {
                let Apart {
                    mean,
                    most,
                    blotches,
                } = compare(light, &right, size);
                let line = format!(
                    "{name} {roughness} {how}: mean {mean:.4}, most {most:.4}, \
                     blotches {blotches:.4}"
                );
                println!("{line}");
                if how == "ours" && (mean > 0.06 || blotches > 0.02) {
                    wrong.push(line);
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// What is seen in the middle of the view, frame by frame, until the surroundings are
/// others. That is the first cube of a new project.
fn change(studio: &mut Studio, kind: SurroundingsKind) -> (Vec<f32>, std::time::Duration) {
    let middle = (studio.size.y / 2 * studio.size.x + studio.size.x / 2) as usize;
    let settings = studio.app.world().resource::<SceneLook>().clone();
    let mut of = settings.surroundings;
    (of.kind, of.background) = (kind, false);
    look(&mut studio.app, LookCommand::SetSurroundings(of));
    let started = web_time::Instant::now();
    let (mut seen, mut ready) = (Vec::new(), None);
    // Long enough to see what the engine alone would leave out.
    while ready.is_none_or(|at: web_time::Instant| at.elapsed().as_secs() < 8) {
        assert!(started.elapsed().as_secs() < 90, "nothing changes");
        seen.push(studio.next_light()[middle]);
        if ready.is_none() && studio.app.world().resource::<Cubes>().ready() {
            ready = Some(web_time::Instant::now());
        }
    }
    (seen, ready.unwrap() - started)
}

/// Programs are made in the background here, as in the real editor. The engine only does
/// this when it is built with `--features bevy/multi_threaded`.
#[test]
#[ignore = "needs a graphics adapter"]
fn objects_are_seen_while_the_surroundings_change() {
    let size = UVec2::new(640, 360);
    let mut cube = None;
    for (name, wait, rehearsed) in [
        ("engine", 5, false),
        ("start", 0, true),
        ("later", 60, true),
    ] {
        let mut app = without_window_as(false);
        app.add_plugins(crate::ScenePlugin);
        let target = seen_by_tests(&mut app, size);
        app.add_systems(
            PostStartup,
            move |mut commands: Commands, camera: Single<Entity, With<MainCamera>>| {
                commands.entity(*camera).insert(target.clone());
            },
        );
        app.finish();
        app.cleanup();
        let parts = Vec::new();
        let mut studio = Studio { app, size, parts };
        if !rehearsed {
            studio.app.world_mut().resource_mut::<Stage>().close();
        }
        let started = web_time::Instant::now();
        let middle = (size.y / 2 * size.x + size.x / 2) as usize;
        studio.wait(|world| !world.resource::<Picture>().0.is_empty());
        // A newly visible cube still lacks the light from its environment
        // until those pipelines finish. Take the reference from the settled
        // sky before issuing the command, including on a cold shader cache.
        let mut settled = 0;
        let mut previous = 0.;
        while settled < 6 {
            assert!(
                started.elapsed().as_secs() < 60,
                "the initial sky did not settle"
            );
            let red = studio.next_light()[middle];
            let ready = studio.app.world().resource::<Prepared>().now();
            let same = |reference: f32| (red - reference).abs() < reference * 0.1;
            settled = if ready && same(previous) && cube.is_none_or(same) {
                settled + 1
            } else {
                0
            };
            previous = red;
        }
        cube.get_or_insert(previous);
        studio.wait(|world| {
            let stage = world.resource::<Stage>();
            stage.practised() || started.elapsed().as_secs() >= wait
        });
        println!(
            "{name}: {} ms until the change",
            started.elapsed().as_millis()
        );
        for kind in [SurroundingsKind::ThreePoint, SurroundingsKind::Sky] {
            let (seen, took) = change(&mut studio, kind);
            let (old, new) = (seen[0], seen[seen.len() - 1]);
            if kind == SurroundingsKind::ThreePoint {
                assert!(
                    (old - previous).abs() < previous * 0.1,
                    "{name} lost the initial sky"
                );
            }
            let known = |v: &f32| [old, new].iter().any(|k| (v - k).abs() < k * 0.1);
            let others: Vec<f32> = seen.iter().copied().filter(|v| !known(v)).collect();
            let missing = others.len();
            println!(
                "{name} {kind:?}: after {} ms, {missing} of {} frames show neither \
                 {old} nor {new} but {:?}",
                took.as_millis(),
                seen.len(),
                &others[..missing.min(5)]
            );
            assert!(old > 0.0 && new > 0.0);
            assert!(!rehearsed || missing <= 3, "{name} {kind:?}");
        }
    }
}

/// Prints how long a change takes, and what the engine's way costs on each frame.
#[test]
#[ignore = "measures time"]
fn time_of_changing_surroundings() {
    let mut studio = Studio::editor(&smooth_things(), UVec2::new(1280, 720));
    studio.rest();
    for (name, kind, panorama) in [
        ("three", SurroundingsKind::ThreePoint, None),
        ("rim", SurroundingsKind::Rim, None),
        ("panorama", SurroundingsKind::Image, Some(sunny(4096))),
        ("soft", SurroundingsKind::SoftBox, None),
    ] {
        let source = panorama.clone().or_else(|| studio::studio(kind)).unwrap();
        let started = web_time::Instant::now();
        let cube = source.cube(0.0);
        println!("{name}: a cube alone {} ms", started.elapsed().as_millis());
        let started = web_time::Instant::now();
        crate::look::reflections::lighting(&source);
        println!("{name}: its light {} ms", started.elapsed().as_millis());
        let started = web_time::Instant::now();
        studio.surround(kind, panorama);
        studio.light();
        println!("{name}: seen after {} ms", started.elapsed().as_millis());
        let camera = studio.camera();
        for engine in [false, true] {
            if engine {
                let world = studio.app.world_mut();
                let ours = world.get::<EnvironmentMapLight>(camera).unwrap().clone();
                let mut cube = cube.clone();
                cube.asset_usage = default();
                let cube = world.resource_mut::<Assets<Image>>().add(cube);
                world
                    .entity_mut(camera)
                    .remove::<EnvironmentMapLight>()
                    .insert(GeneratedEnvironmentMapLight {
                        environment_map: cube,
                        intensity: ours.intensity,
                        ..default()
                    });
            }
            for _ in 0..10 {
                studio.next_light();
            }
            let started = web_time::Instant::now();
            for _ in 0..30 {
                studio.next_light();
            }
            let frame = started.elapsed().as_secs_f64() * 1000.0 / 30.0;
            println!("{name}: {frame:.2} ms a frame, by the engine: {engine}");
        }
        let world = studio.app.world_mut();
        let mut camera = world.entity_mut(camera);
        camera.remove::<(GeneratedEnvironmentMapLight, EnvironmentMapLight)>();
    }
}
