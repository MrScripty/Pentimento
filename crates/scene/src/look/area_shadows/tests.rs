//! Shadows as the renderer draws them, beside shadows by rays from every pixel.

use super::*;
use bevy::camera::{Hdr, RenderTarget};
use bevy::core_pipeline::tonemapping::Tonemapping;
use bevy::diagnostic::DiagnosticsStore;
use bevy::light::GlobalAmbientLight;
use bevy::render::RenderPlugin;
use bevy::render::diagnostic::RenderDiagnosticsPlugin;
use bevy::render::gpu_readback::{Readback, ReadbackComplete};
use bevy::render::render_resource::{PollType, TextureFormat, TextureUsages};
use bevy::render::renderer::RenderDevice;
use pentimento_ipc::LightSettings;
use rayon::prelude::*;

const FIELD: f32 = std::f32::consts::FRAC_PI_4;

/// Sizes and places that rays can be tested against exactly.
#[derive(Clone, Copy)]
enum Shape {
    Floor,
    Block { at: Vec3, half: Vec3, turn: f32 },
    Ball { at: Vec3, radius: f32 },
}

impl Shape {
    /// Where a ray meets the shape first, and which way the surface faces there.
    fn hit(self, from: Vec3, along: Vec3, nearest: f32) -> Option<(f32, Vec3)> {
        match self {
            Shape::Floor => {
                let t = -from.y / along.y;
                (t > nearest).then_some((t, Vec3::Y))
            }
            Shape::Block { at, half, turn } => {
                let turned = Quat::from_rotation_y(turn);
                let back = turned.inverse();
                let (o, d) = (back * (from - at), back * along);
                let (a, b) = ((-half - o) / d, (half - o) / d);
                let (low, high) = (a.min(b), a.max(b));
                let (enter, leave) = (low.max_element(), high.min_element());
                if enter > leave {
                    return None;
                }
                let (t, sides) = match enter > nearest {
                    true => (enter, low),
                    false => (leave, high),
                };
                let side = Vec3::from(sides.to_array().map(|s| f32::from(s == t)));
                let out = side * (o + d * t).signum();
                (t > nearest).then_some((t, turned * out))
            }
            Shape::Ball { at, radius } => {
                let o = from - at;
                let (a, b) = (along.length_squared(), o.dot(along));
                let root = (b * b - a * (o.length_squared() - radius * radius)).sqrt();
                let t = [(-b - root) / a, (-b + root) / a];
                let t = t.into_iter().find(|t| *t > nearest)?;
                Some((t, (o + along * t) / radius))
            }
        }
    }
}

#[derive(Clone)]
struct Scene {
    shapes: Vec<Shape>,
    lights: Vec<(Transform, Vec2)>,
    eye: Vec3,
    target: Vec3,
}

/// Objects of several kinds on a floor below a light from the side.
fn still_life() -> Scene {
    Scene {
        shapes: vec![
            Shape::Floor,
            Shape::Block {
                at: Vec3::new(-0.9, 0.5, 0.0),
                half: Vec3::splat(0.5),
                turn: 0.5,
            },
            Shape::Ball {
                at: Vec3::new(0.7, 0.5, 0.2),
                radius: 0.5,
            },
            Shape::Block {
                at: Vec3::new(0.0, 0.9, -1.2),
                half: Vec3::new(0.04, 0.9, 0.04),
                turn: 0.0,
            },
            // Something small that floats close to the floor.
            Shape::Block {
                at: Vec3::new(1.6, 0.2, 1.0),
                half: Vec3::new(0.25, 0.02, 0.25),
                turn: 0.2,
            },
        ],
        lights: vec![(
            Transform::from_xyz(2.0, 3.0, 1.5).looking_at(Vec3::ZERO, Vec3::Y),
            Vec2::new(1.4, 0.7),
        )],
        eye: Vec3::new(0.0, 3.2, 5.0),
        target: Vec3::new(0.0, 0.4, 0.0),
    }
}

#[derive(Resource, Default)]
struct Picture(Vec<u8>);

/// Something out of sight that can move.
#[derive(Component)]
struct Stirred;

/// An editor without a window that draws a scene.
struct Studio {
    app: App,
    size: UVec2,
}

impl Studio {
    fn new(scene: &Scene, size: UVec2) -> Self {
        Self::with(scene, size, |app| {
            app.add_plugins(AreaShadowsPlugin);
        })
    }

    fn with(scene: &Scene, size: UVec2, add: impl FnOnce(&mut App)) -> Self {
        let mut app = App::new();
        app.add_plugins(
            DefaultPlugins
                .set(WindowPlugin {
                    primary_window: None,
                    exit_condition: bevy::window::ExitCondition::DontExit,
                    ..default()
                })
                .set(RenderPlugin {
                    synchronous_pipeline_compilation: true,
                    ..default()
                }),
        )
        .add_plugins(RenderDiagnosticsPlugin)
        .insert_resource(GlobalAmbientLight::NONE)
        .insert_resource(ClearColor(Color::BLACK))
        .init_resource::<Picture>();
        add(&mut app);
        let mut target =
            Image::new_target_texture(size.x, size.y, TextureFormat::Rgba16Float, None);
        target.texture_descriptor.usage |= TextureUsages::COPY_SRC;
        let world = app.world_mut();
        let target = world.resource_mut::<Assets<Image>>().add(target);
        world.spawn((
            MainCamera,
            Camera3d::default(),
            Hdr,
            RenderTarget::Image(target.clone().into()),
            Tonemapping::None,
            Msaa::Off,
            Projection::Perspective(PerspectiveProjection {
                fov: FIELD,
                ..default()
            }),
            Transform::from_translation(scene.eye).looking_at(scene.target, Vec3::Y),
        ));
        world.spawn(Readback::texture(target)).observe(
            |done: On<ReadbackComplete>, mut picture: ResMut<Picture>| {
                picture.0.clone_from(&done.data);
            },
        );
        let paint = world
            .resource_mut::<Assets<StandardMaterial>>()
            .add(StandardMaterial {
                perceptual_roughness: 1.0,
                reflectance: 0.0,
                ..default()
            });
        for shape in &scene.shapes {
            let (mesh, place) = match *shape {
                Shape::Floor => (
                    Plane3d::new(Vec3::Y, Vec2::splat(20.0)).into(),
                    Transform::default(),
                ),
                Shape::Block { at, half, turn } => (
                    Mesh::from(Cuboid::from_size(half * 2.0)),
                    Transform::from_translation(at).with_rotation(Quat::from_rotation_y(turn)),
                ),
                Shape::Ball { at, radius } => (
                    Sphere::new(radius).mesh().uv(256, 128),
                    Transform::from_translation(at),
                ),
            };
            let mesh = world.resource_mut::<Assets<Mesh>>().add(mesh);
            world.spawn((Mesh3d(mesh), MeshMaterial3d(paint.clone()), place));
        }
        let small = world.resource_mut::<Assets<Mesh>>().add(Cuboid::default());
        world.spawn((
            Stirred,
            Mesh3d(small),
            MeshMaterial3d(paint),
            Transform::from_xyz(0.0, -50.0, 0.0),
        ));
        for (id, (place, sides)) in (1..).zip(&scene.lights) {
            let settings = LightSettings {
                size: sides.to_array(),
                shadows: true,
                ..LightSettings::new(LightKind::Area)
            };
            let source = RectLight {
                intensity: settings.intensity,
                width: sides.x,
                height: sides.y,
                range: 500.0,
                ..default()
            };
            world.spawn((SceneLight { id, settings }, source, *place));
        }
        app.finish();
        app.cleanup();
        Self { app, size }
    }

    fn frames(&mut self, count: usize) {
        for _ in 0..count {
            self.app.update();
        }
    }

    /// Update until nothing is left to refine, and then until the picture has arrived.
    fn rest(&mut self) {
        let started = std::time::Instant::now();
        self.frames(8);
        while !self.app.world().resource::<Planner>().finished() {
            assert!(
                started.elapsed().as_secs() < 60,
                "shadows are never finished"
            );
            self.frames(1);
        }
        self.frames(8);
    }

    /// Update while something moves that no light reaches.
    fn stir(&mut self, count: usize) {
        for _ in 0..count {
            let world = self.app.world_mut();
            let mut stirred = world.query_filtered::<&mut Transform, With<Stirred>>();
            stirred.single_mut(world).unwrap().translation.x += 0.01;
            self.frames(1);
        }
    }

    fn shadows(&mut self, on: bool) {
        let world = self.app.world_mut();
        for mut light in world.query::<&mut SceneLight>().iter_mut(world) {
            light.settings.shadows = on;
        }
    }

    /// Red of each pixel as light. A slow card is behind by some frames, so wait for it.
    fn light(&mut self) -> Vec<f32> {
        for _ in 0..4 {
            self.app.update();
            let device = self.app.world().resource::<RenderDevice>();
            device.poll(PollType::wait_indefinitely()).unwrap();
        }
        let bytes = &self.app.world().resource::<Picture>().0;
        let pixels = (self.size.x * self.size.y) as usize;
        assert_eq!(bytes.len(), pixels * 8);
        let (texels, _) = bytes.as_chunks::<8>();
        let red = texels.iter().map(|t| u16::from_le_bytes([t[0], t[1]]));
        red.map(whole).collect()
    }

    /// The part of the light that arrives at each pixel, where any would.
    fn arriving(&mut self) -> Vec<f32> {
        let shadowed = self.light();
        self.shadows(false);
        self.frames(12);
        let open = self.light();
        self.shadows(true);
        let least = open.iter().copied().fold(0.0, f32::max) * 1.0e-3;
        let part = |(a, b): (&f32, &f32)| if *b > least { a / b } else { f32::NAN };
        shadowed.iter().zip(&open).map(part).collect()
    }
}

/// A number of 16 bits. The pictures have neither infinity nor very small numbers.
fn whole(bits: u16) -> f32 {
    let power = i32::from((bits >> 10) & 31);
    let part = f32::from(bits & 0x3ff) / 1024.0;
    match power {
        0 => part * 2.0f32.powi(-14),
        _ => (1.0 + part) * 2.0f32.powi(power - 15),
    }
}

/// The same part by rays from each pixel to more than a thousand points of the light,
/// each counted by what it would give.
fn by_rays(scene: &Scene, size: UVec2) -> Vec<f32> {
    const SIDE: usize = 36;
    let camera = Transform::from_translation(scene.eye).looking_at(scene.target, Vec3::Y);
    let (place, sides) = scene.lights[0];
    let high = (FIELD / 2.0).tan();
    let wide = high * size.x as f32 / size.y as f32;
    let pixels = (0..size.x * size.y).into_par_iter();
    let part = |index: u32| {
        let at = (UVec2::new(index % size.x, index / size.x).as_vec2() + 0.5) / size.as_vec2();
        let ray = Vec3::new((at.x * 2.0 - 1.0) * wide, (1.0 - at.y * 2.0) * high, -1.0);
        let ray = camera.rotation * ray;
        let shapes = scene.shapes.iter();
        let met = shapes
            .filter_map(|s| s.hit(scene.eye, ray, 1.0e-3))
            .min_by(|a, b| a.0.total_cmp(&b.0));
        let Some((t, facing)) = met else {
            return f32::NAN;
        };
        let from = scene.eye + ray * t + facing * 1.0e-4;
        let (mut free, mut all) = (0.0, 0.0);
        for i in 0..SIDE * SIDE {
            let own = Vec2::new((i % SIDE) as f32 + 0.5, (i / SIDE) as f32 + 0.5);
            let own = (own / SIDE as f32 - 0.5) * sides;
            let way = place.transform_point(own.extend(0.0)) - from;
            let far = way.length_squared();
            let weight = way.dot(facing).max(0.0) * (-way).dot(*place.forward()).max(0.0);
            let weight = weight / (far * far);
            all += weight;
            let blocked = weight > 0.0
                && scene.shapes.iter().any(|s| {
                    let hit = s.hit(from, way, 1.0e-4);
                    hit.is_some_and(|(t, _)| t < 1.0)
                });
            if !blocked {
                free += weight;
            }
        }
        if all > 0.0 { free / all } else { f32::NAN }
    };
    pixels.map(part).collect()
}

/// Mean difference, and that which 95, 99 and 99.9 of 100 pixels stay below.
fn differences(a: &[f32], b: &[f32]) -> [f32; 4] {
    let pairs = a.iter().zip(b).map(|(a, b)| (a - b).abs());
    let mut apart: Vec<f32> = pairs.filter(|d| d.is_finite()).collect();
    assert!(apart.len() > a.len() / 2, "hardly anything is lit");
    apart.sort_by(f32::total_cmp);
    let at = |part: f64| apart[((apart.len() - 1) as f64 * part) as usize];
    let mean = apart.iter().sum::<f32>() / apart.len() as f32;
    [mean, at(0.95), at(0.99), at(0.999)]
}

/// Write pictures below each other if `PENTIMENTO_SHADOW_PICTURES` names a folder.
fn keep(name: &str, size: UVec2, pictures: &[&[f32]]) {
    let Some(folder) = std::env::var_os("PENTIMENTO_SHADOW_PICTURES") else {
        return;
    };
    let path = std::path::Path::new(&folder).join(format!("{name}.png"));
    let file = std::fs::File::create(path).unwrap();
    let mut encoder = png::Encoder::new(file, size.x, size.y * pictures.len() as u32);
    encoder.set_color(png::ColorType::Grayscale);
    let gray = |v: &f32| (v.clamp(0.0, 1.0).powf(1.0 / 2.2) * 255.0) as u8;
    let bytes: Vec<u8> = pictures.iter().flat_map(|p| p.iter().map(gray)).collect();
    let mut writer = encoder.write_header().unwrap();
    writer.write_image_data(&bytes).unwrap();
}

/// The same under a light almost as large as all of it, from close above.
fn below_a_wide_light() -> Scene {
    let place = Transform::from_xyz(0.3, 2.4, 0.2);
    let turned = place.looking_at(Vec3::ZERO, Vec3::Z);
    Scene {
        lights: vec![(turned, Vec2::new(2.5, 2.0))],
        ..still_life()
    }
}

/// The same beside a long tube that stands upright.
fn beside_a_tube() -> Scene {
    let place = Transform::from_xyz(3.0, 1.3, 2.0);
    Scene {
        lights: vec![(
            place.looking_at(Vec3::new(0.0, 0.6, 0.0), Vec3::Y),
            Vec2::new(0.08, 2.4),
        )],
        ..still_life()
    }
}

#[test]
#[ignore = "needs a graphics adapter"]
fn shadows_are_those_of_rays_to_the_whole_light() {
    let size = UVec2::new(640, 360);
    let scenes = [
        ("side", still_life()),
        ("wide", below_a_wide_light()),
        ("tube", beside_a_tube()),
    ];
    let mut wrong = Vec::new();
    for (scene_name, scene) in scenes {
        // A light this large makes most of the floor a soft edge.
        let more = if scene_name == "wide" { 1.8 } else { 1.0 };
        let rays = by_rays(&scene, size);
        let mut studio = Studio::new(&scene, size);
        let mut compare = |studio: &mut Studio, name: &str, mean: f32, most: f32| {
            let drawn = studio.arriving();
            let found = differences(&drawn, &rays);
            println!("{scene_name} {name}: {found:?}");
            let apart = drawn.iter().zip(&rays).map(|(a, b)| (a - b).abs() * 4.0);
            let apart: Vec<f32> = apart.collect();
            keep(
                &format!("{scene_name}-{name}"),
                size,
                &[&drawn, &rays, &apart],
            );
            if found[0] > mean * more || found[2] > most * more {
                wrong.push(format!("{scene_name} {name}: {found:?}"));
            }
        };
        studio.rest();
        compare(&mut studio, "rest", 0.003, 0.055);
        studio.stir(20);
        // A slow card may show any of the states between two changes here.
        compare(&mut studio, "moving", 0.006, 0.12);
        studio.app.insert_resource(picture::Drawing);
        studio.rest();
        compare(&mut studio, "picture", 0.002, 0.04);
    }
    assert!(wrong.is_empty(), "{wrong:?}");
}

/// A closed room of thin walls below a light, seen from inside.
fn room_without_windows() -> Scene {
    let wall = |at: [f32; 3], half: [f32; 3]| Shape::Block {
        at: Vec3::from(at),
        half: Vec3::from(half),
        turn: 0.0,
    };
    Scene {
        shapes: vec![
            Shape::Floor,
            wall([0.0, 1.0, -2.0], [2.0, 1.0, 0.02]),
            wall([0.0, 1.0, 2.0], [2.0, 1.0, 0.02]),
            wall([-2.0, 1.0, 0.0], [0.02, 1.0, 2.0]),
            wall([2.0, 1.0, 0.0], [0.02, 1.0, 2.0]),
            wall([0.0, 2.0, 0.0], [2.02, 0.02, 2.02]),
        ],
        lights: vec![(
            Transform::from_xyz(3.0, 4.0, 2.0).looking_at(Vec3::ZERO, Vec3::Y),
            Vec2::new(2.0, 1.0),
        )],
        eye: Vec3::new(-1.6, 1.6, 1.6),
        target: Vec3::new(0.6, 0.3, -0.6),
    }
}

#[test]
#[ignore = "needs a graphics adapter"]
fn no_light_is_seen_behind_closed_walls() {
    let size = UVec2::new(640, 360);
    let mut studio = Studio::new(&room_without_windows(), size);
    studio.rest();
    let drawn = studio.light();
    studio.shadows(false);
    studio.frames(12);
    let open = studio.light().into_iter().fold(0.0, f32::max);
    let drawn: Vec<f32> = drawn.iter().map(|v| v / open).collect();
    keep("room", size, &[&drawn]);
    let most = drawn.iter().copied().fold(0.0, f32::max);
    let lit = drawn.iter().filter(|v| **v > 0.0).count();
    println!("{lit} pixels with at most {most} of the light");
    // A pixel across the corner of two walls has no plane of its own.
    assert!(open > 0.0 && most < 1.0e-2 && lit <= 3, "{lit} with {most}");
}

#[test]
#[ignore = "needs a graphics adapter"]
fn light_without_anything_in_its_way_is_that_of_the_engine() {
    let size = UVec2::new(320, 180);
    let mut scene = still_life();
    scene.shapes.truncate(1);
    let mut plain = Studio::with(&scene, size, |_| ());
    plain.frames(20);
    let plain = plain.light();
    assert!(plain.iter().any(|v| *v > 0.0));
    let mut studio = Studio::new(&scene, size);
    studio.shadows(false);
    studio.frames(20);
    assert_eq!(studio.light(), plain);
    studio.shadows(true);
    studio.rest();
    let shadowed = studio.light();
    let apart = shadowed.iter().zip(&plain).map(|(a, b)| (a - b).abs());
    let most = plain.iter().copied().fold(0.0, f32::max);
    assert!(apart.fold(0.0, f32::max) < most * 2.0e-3);
    studio.shadows(false);
    studio.frames(20);
    assert_eq!(studio.light(), plain);
}

/// The engine keeps all depth of point lights in one texture, which area lights change.
#[test]
#[ignore = "needs a graphics adapter"]
fn shadows_of_other_lights_stay_as_they_are() {
    let size = UVec2::new(320, 180);
    let mut scene = still_life();
    // This light is below the floor and shines away from everything.
    let away = Transform::from_xyz(0.0, -1.0, 0.0).looking_at(Vec3::NEG_Y, Vec3::Z);
    scene.lights = vec![(away, Vec2::ONE)];
    let picture = |lamps: bool, shadows: &[bool]| {
        let mut studio = Studio::new(&scene, size);
        for at in [Vec3::new(2.0, 3.0, 1.0), Vec3::new(-2.5, 2.0, 2.0)] {
            let lamp = PointLight {
                intensity: 1.0e6,
                shadow_maps_enabled: lamps,
                ..default()
            };
            let place = Transform::from_translation(at);
            studio.app.world_mut().spawn((lamp, place));
        }
        let mut seen = Vec::new();
        for on in shadows {
            studio.shadows(*on);
            if *on {
                studio.rest();
            }
            studio.frames(12);
            seen.push(studio.light());
        }
        seen
    };
    let open = picture(false, &[false]);
    let seen = picture(true, &[false, true, false, true]);
    assert_ne!(open[0], seen[0], "the lamps have shadows");
    let bright = seen[0].iter().copied().fold(0.0, f32::max);
    for (i, later) in seen.iter().enumerate().skip(1) {
        // The lights are added up in another order.
        let apart = later.iter().zip(&seen[0]).map(|(a, b)| (a - b).abs());
        let most = apart.fold(0.0, f32::max) / bright;
        assert!(most < 1.0e-3, "changed at {i} by {most}");
    }
}

/// The whole editor: a light is added by a command and a picture saved by another.
/// `PENTIMENTO_SHADOW_PICTURES` keeps the pictures.
#[test]
#[ignore = "needs a graphics adapter"]
fn saved_pictures_have_the_shadows() {
    use pentimento_ipc::{BevyToUi, LookCommand, PictureRequest, SurroundingsKind, UiToBevy};
    let folder = crate::import::tests::Folder::new();
    let mut app = App::new();
    app.add_plugins(
        DefaultPlugins
            .set(WindowPlugin {
                primary_window: None,
                exit_condition: bevy::window::ExitCondition::DontExit,
                ..default()
            })
            .set(RenderPlugin {
                synchronous_pipeline_compilation: true,
                ..default()
            }),
    )
    .add_plugins(crate::ScenePlugin)
    // There is no window, and the sky must have a view.
    .add_systems(
        PostStartup,
        |mut commands: Commands,
         camera: Single<Entity, With<MainCamera>>,
         mut images: ResMut<Assets<Image>>| {
            let seen = Image::new_target_texture(320, 180, TextureFormat::Rgba8UnormSrgb, None);
            let seen = RenderTarget::Image(images.add(seen).into());
            commands.entity(*camera).insert(seen);
        },
    );
    app.finish();
    app.cleanup();
    // Two systems that start the scene have no order, and one needs this of the other.
    let world = app.world_mut();
    let mut air = world.resource_mut::<Assets<bevy::light::atmosphere::ScatteringMedium>>();
    let medium = air.add(bevy::light::atmosphere::ScatteringMedium::default());
    world.insert_resource(crate::AtmosphereState { medium });
    app.update();
    let send = |app: &mut App, command: LookCommand| {
        let command = UiToBevy::LookCommand(command);
        assert!(crate::dispatch_brush_ui_command(app.world_mut(), &command));
        app.update();
    };
    let kind = LightKind::Area;
    send(&mut app, LookCommand::AddLight { kind });
    let look = app.world().resource::<super::super::SceneLook>().clone();
    let dark = pentimento_ipc::Surroundings {
        kind: SurroundingsKind::SoftBox,
        brightness: 0.05,
        ..look.surroundings
    };
    send(&mut app, LookCommand::SetSurroundings(dark));
    let world = app.world_mut();
    let mut lights = world.query::<(&mut Transform, &SceneLight)>();
    let (mut place, light) = lights.single_mut(world).unwrap();
    assert!(light.settings.shadows);
    *place = Transform::from_xyz(-1.5, 3.0, 1.5).looking_at(Vec3::Y * 0.3, Vec3::Y);
    let (id, light) = (light.id, light.settings.clone());
    let mut dark = Vec::new();
    let mut pictures = Vec::new();
    for (name, shadows, depth_of_field) in [
        ("editor-with", true, false),
        ("editor-lens", true, true),
        ("editor-without", false, false),
    ] {
        let light = LightSettings {
            shadows,
            ..light.clone()
        };
        send(&mut app, LookCommand::SetLight { id, light });
        let view = pentimento_ipc::ViewSettings {
            depth_of_field,
            focus: Some(3.0),
            aperture: 0.3,
            ..look.view.clone()
        };
        send(&mut app, LookCommand::SetView(view));
        let path = folder.0.join(format!("{name}.png"));
        let request = PictureRequest {
            path: path.to_string_lossy().into_owned(),
            width: 640,
            height: 360,
            transparent: false,
            replace: false,
        };
        send(&mut app, LookCommand::SavePicture(request));
        let started = std::time::Instant::now();
        let message = loop {
            app.update();
            let mut sent = app.world_mut().resource_mut::<crate::OutboundUiMessages>();
            let done = sent.drain().into_iter().find_map(|m| match m {
                BevyToUi::ProjectOperationFinished {
                    success, message, ..
                } => Some((success, message)),
                _ => None,
            });
            if let Some(done) = done {
                break done;
            }
            assert!(started.elapsed().as_secs() < 90, "no picture was made");
        };
        assert!(message.0, "{}", message.1);
        assert!(!app.world().contains_resource::<picture::Drawing>());
        if let Some(kept) = std::env::var_os("PENTIMENTO_SHADOW_PICTURES") {
            let kept = std::path::Path::new(&kept).join(format!("{name}.png"));
            std::fs::copy(&path, kept).unwrap();
        }
        let decoder =
            png::Decoder::new(std::io::BufReader::new(std::fs::File::open(&path).unwrap()));
        let mut reader = decoder.read_info().unwrap();
        let mut bytes = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut bytes).unwrap();
        let texels = bytes.chunks_exact(info.color_type.samples());
        dark.push(texels.filter(|t| t[0].max(t[1]) < 40).count());
        pictures.push(bytes);
    }
    println!("dark pixels: {dark:?}");
    assert!(pictures[0] != pictures[1], "the lens blurs");
    assert!(dark[0] > dark[2] + 2000 && dark[1] > dark[2] + 2000);
}

/// Surfaces are seen by a light as by a camera: from behind only if they have two sides.
#[test]
#[ignore = "needs a graphics adapter"]
fn thin_surfaces_with_two_sides_cast_shadows_from_behind() {
    let size = UVec2::new(320, 180);
    let mut scene = still_life();
    scene.shapes.truncate(1);
    let dark = |two_sides: bool| {
        let mut studio = Studio::new(&scene, size);
        let world = studio.app.world_mut();
        let sheet = Plane3d::new(Vec3::NEG_Y, Vec2::splat(0.5));
        let sheet = world.resource_mut::<Assets<Mesh>>().add(sheet);
        let mut paint = StandardMaterial::default();
        if two_sides {
            paint.double_sided = true;
            paint.cull_mode = None;
        }
        let paint = world.resource_mut::<Assets<StandardMaterial>>().add(paint);
        let place = Transform::from_xyz(0.0, 0.5, 0.0);
        world.spawn((Mesh3d(sheet), MeshMaterial3d(paint), place));
        studio.rest();
        studio.arriving().iter().filter(|v| **v < 0.1).count()
    };
    assert_eq!(dark(false), 0);
    assert!(dark(true) > 100);
}

/// Hills of about five million triangles.
fn hills() -> Mesh {
    const SIDE: u32 = 1600;
    let height = |x: f32, z: f32| 0.15 * ((x * 9.0).sin() * (z * 7.0).cos() + 1.0);
    let mut mesh = Plane3d::new(Vec3::Y, Vec2::splat(1.5))
        .mesh()
        .subdivisions(SIDE)
        .build();
    if let Some(bevy::mesh::VertexAttributeValues::Float32x3(places)) =
        mesh.attribute_mut(Mesh::ATTRIBUTE_POSITION)
    {
        for [x, y, z] in places {
            *y = height(*x, *z);
        }
    }
    mesh.compute_smooth_normals();
    mesh
}

/// Prints times of the graphics card. `PENTIMENTO_SHADOW_FACES` adds the large object.
#[test]
#[ignore = "measures time"]
fn time_of_a_frame() {
    let mut scene = still_life();
    let first = scene.lights[0];
    for turn in 1..4 {
        let around = Quat::from_rotation_y(turn as f32 * 1.57);
        let place = Transform::from_translation(around * first.0.translation);
        scene
            .lights
            .push((place.looking_at(Vec3::ZERO, Vec3::Y), first.1));
    }
    for count in [1, 4] {
        let lights = scene.lights[..count].to_vec();
        let scene = Scene {
            shapes: scene.shapes.clone(),
            lights,
            ..scene
        };
        let mut studio = Studio::new(&scene, UVec2::new(1920, 1080));
        if std::env::var_os("PENTIMENTO_SHADOW_FACES").is_some() {
            let world = studio.app.world_mut();
            let mesh = world.resource_mut::<Assets<Mesh>>().add(hills());
            let paint = StandardMaterial::default();
            let paint = world.resource_mut::<Assets<StandardMaterial>>().add(paint);
            world.spawn((Mesh3d(mesh), MeshMaterial3d(paint)));
        }
        studio.rest();
        for state in ["rest", "moving", "without"] {
            match state {
                "moving" => studio.stir(60),
                "without" => {
                    studio.shadows(false);
                    studio.frames(60);
                }
                _ => studio.frames(60),
            }
            let started = std::time::Instant::now();
            match state {
                "moving" => studio.stir(60),
                _ => studio.frames(60),
            }
            let frame = started.elapsed().as_secs_f64() * 1000.0 / 60.0;
            println!("{count} lights, {state}: {frame:.2} ms a frame");
            let store = studio.app.world().resource::<DiagnosticsStore>();
            for d in store.iter() {
                let path = d.path().as_str();
                let recent = d
                    .measurement()
                    .is_some_and(|m| m.time.elapsed().as_secs() < 1);
                if path.ends_with("elapsed_gpu") && recent {
                    println!("    {path}: {:.3} ms", d.average().unwrap_or_default());
                }
            }
        }
    }
}
