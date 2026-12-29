//! Shadows in the whole editor, with what its tools make.

use super::*;
use pentimento_ipc::{
    BevyToUi, LookCommand, PictureRequest, SceneObjectCommand, SurroundingsKind, UiToBevy,
};

pub(super) fn send(app: &mut App, command: UiToBevy) {
    assert!(crate::dispatch_brush_ui_command(app.world_mut(), &command));
    app.update();
}

pub(super) fn look(app: &mut App, command: LookCommand) {
    send(app, UiToBevy::LookCommand(command));
}

impl Studio {
    /// The whole editor with a scene of its own, which only its lights light.
    pub(super) fn editor(scene: &Scene, size: UVec2) -> Self {
        Self::editor_on(scene, size, without_window())
    }

    pub(super) fn editor_on(scene: &Scene, size: UVec2, mut app: App) -> Self {
        app.add_plugins((crate::ScenePlugin, RenderDiagnosticsPlugin))
            .insert_resource(GlobalAmbientLight::NONE);
        // There is no window, and the sky must have a view.
        let target = seen_by_tests(&mut app, size);
        app.add_systems(
            PostStartup,
            move |mut commands: Commands, camera: Single<Entity, With<MainCamera>>| {
                commands.entity(*camera).insert(target.clone());
            },
        );
        app.finish();
        app.cleanup();
        app.update();
        let world = app.world_mut();
        let mut objects = world.query_filtered::<Entity, With<Mesh3d>>();
        for object in objects.iter(world).collect::<Vec<_>>() {
            world.despawn(object);
        }
        let mut shading = world.resource_mut::<crate::SceneAmbientOcclusion>();
        let mut without = shading.settings.clone();
        without.enabled = false;
        shading.update(without);
        let mut cameras = world.query_filtered::<Entity, With<MainCamera>>();
        let camera = cameras.single(world).unwrap();
        let away = scene.eye - scene.target;
        let orbit = OrbitCamera {
            target: scene.target,
            distance: away.length(),
            yaw: away.x.atan2(away.z),
            pitch: (away.y / away.length()).asin(),
            ..default()
        };
        world
            .entity_mut(camera)
            .insert((orbit, Hdr, Msaa::Off))
            .remove::<crate::OutlineCamera>();
        let settings = world.resource::<crate::look::SceneLook>().clone();
        look(
            &mut app,
            LookCommand::SetSurroundings(pentimento_ipc::Surroundings {
                kind: SurroundingsKind::SoftBox,
                brightness: 0.0,
                background: false,
                background_color: [0.0; 3],
                ..settings.surroundings
            }),
        );
        look(
            &mut app,
            LookCommand::SetView(pentimento_ipc::ViewSettings {
                exposure: 9.7,
                tone: pentimento_ipc::ToneMapping::None,
                ..settings.view
            }),
        );
        let world = app.world_mut();
        let parts = build(world, &scene.shapes);
        for (index, part) in parts.iter().enumerate() {
            world
                .entity_mut(*part)
                .insert(Name::new(format!("Part {index}")));
            crate::selection::register(world, *part, format!("part_{index}"), false);
        }
        for (place, sides) in &scene.lights {
            let settings = LightSettings {
                size: sides.to_array(),
                ..LightSettings::new(LightKind::Area)
            };
            crate::look::lights::spawn(world, settings, None, "Area light".into(), *place);
        }
        let mut studio = Self { app, size, parts };
        // The surroundings are made in the background.
        type Sky = bevy::pbr::AtmosphereSettings;
        studio.wait(|world| world.get::<Sky>(camera).is_none());
        if !scene.lights.is_empty() {
            studio.wait(|world| !world.resource::<Planner>().slots.is_empty());
        }
        studio
    }

    pub(super) fn wait(&mut self, until: impl Fn(&World) -> bool) {
        let started = web_time::Instant::now();
        while !until(self.app.world()) {
            assert!(started.elapsed().as_secs() < 60, "this never happens");
            self.app.update();
        }
    }

    fn select(&mut self, part: Option<usize>) {
        crate::selection::clear(self.app.world_mut());
        if let Some(part) = part {
            crate::selection::add(self.app.world_mut(), self.parts[part]);
        }
        self.app.update();
    }
}

/// Corners of the sculpted surface in the world, each chunk by itself. The renderer
/// takes the meshes of the chunks away, so this is what they were made from.
#[cfg(feature = "sculpting")]
fn chunks(app: &App) -> Vec<Vec<Vec3>> {
    let data = app.world().resource::<crate::sculpt_mode::SculptingData>();
    let place = data.model_matrix.unwrap();
    let chunks = data.chunked_mesh.as_ref().unwrap().chunks.values();
    let corners = |mesh: &sculpting::trimesh::TriMesh| -> Vec<Vec3> {
        let corners = mesh.triangles().as_flattened().iter();
        let places = corners.map(|i| mesh.positions()[*i as usize]);
        places.map(|at| place.transform_point3(at)).collect()
    };
    chunks.map(|chunk| corners(&chunk.mesh)).collect()
}

#[cfg(feature = "sculpting")]
fn faces(chunks: &[Vec<Vec3>]) -> Shape {
    let corners: Vec<[f32; 3]> = chunks.iter().flatten().map(|v| v.to_array()).collect();
    let all = 0..corners.len() as u32;
    let mesh = SurfaceMesh::new(&corners, &[], all).unwrap();
    Shape::Faces(Box::leak(Box::new(mesh)))
}

/// A surface consists of many objects while it is sculpted, and a stroke changes few.
#[cfg(feature = "sculpting")]
#[test]
#[ignore = "needs a graphics adapter"]
fn sculpted_objects_cast_the_shadow_of_what_was_sculpted() {
    use crate::SculptEvent;
    use pentimento_ipc::{EditMode, SculptCommand};
    const BALL: usize = 2;
    let mut scene = still_life();
    let mut studio = Studio::editor(&scene, UVec2::new(640, 360));
    studio.rest();
    studio.compare(&scene, "sculpt-object", 0.003, 0.055);
    studio.select(Some(BALL));
    let mode = EditMode::Sculpt;
    send(&mut studio.app, UiToBevy::SetEditMode { mode });
    studio.wait(|world| world.resource::<crate::SculptState>().active);
    studio.select(None);
    let whole = studio.settled("sculpt-entered");
    let before = chunks(&studio.app);
    assert!(before.len() > 8, "{} chunks", before.len());
    scene.shapes[BALL] = faces(&before);
    studio.compare(&scene, "sculpt-entered", 0.003, 0.055);

    for command in [
        SculptCommand::SetTool {
            tool: pentimento_ipc::SculptTool::Grab,
        },
        SculptCommand::SetRadius { radius: 0.2 },
        SculptCommand::SetStrength { strength: 1.0 },
    ] {
        send(&mut studio.app, UiToBevy::SculptCommand(command));
    }
    // Across the way of the light, so that the shadow gets longer.
    let out = Vec3::new(-0.7, 0.1, 0.9).normalize();
    let start = Vec3::new(0.7, 0.5, 0.2) + out * 0.5;
    let stroke = |studio: &mut Studio, event: SculptEvent| {
        studio.app.world_mut().write_message(event);
        studio.app.update();
    };
    let (normal, pressure) = (out, 1.0);
    let begin = SculptEvent::StrokeStart {
        world_pos: start,
        normal,
        pressure,
        stroke_id: 1,
    };
    stroke(&mut studio, begin);
    for step in 1..=8 {
        let world_pos = start + Vec3::new(-0.3, 0.1, 0.6) * step as f32 / 8.0;
        let next = SculptEvent::StrokeMove {
            world_pos,
            normal,
            pressure,
        };
        stroke(&mut studio, next);
    }
    // First while the button is held, then when it was let go.
    studio.settled("sculpt-held");
    stroke(&mut studio, SculptEvent::StrokeEnd);
    let pulled = studio.settled("sculpt-stroke");
    let after = chunks(&studio.app);
    let same = after.iter().filter(|chunk| before.contains(chunk)).count();
    println!("{same} of {} chunks are the same", after.len());
    assert!(same > 0 && same < after.len());
    let changed = changes::differing(&whole, &pulled);
    println!("sculpt-stroke: {changed} pixels are others");
    assert!(changed > 1000);
    scene.shapes[BALL] = faces(&after);
    studio.compare(&scene, "sculpt-stroke", 0.003, 0.055);

    send(
        &mut studio.app,
        UiToBevy::SculptCommand(SculptCommand::Undo),
    );
    let undone = studio.settled("sculpt-undone");
    assert_eq!(changes::differing(&whole, &undone), 0);
    send(
        &mut studio.app,
        UiToBevy::SculptCommand(SculptCommand::Redo),
    );
    studio.settled("sculpt-redone");
    let mode = EditMode::None;
    send(&mut studio.app, UiToBevy::SetEditMode { mode });
    studio.wait(|world| !world.resource::<crate::SculptState>().active);
    let left = studio.settled("sculpt-left");
    let apart = changes::differing(&pulled, &left);
    assert!(apart < 100, "{apart} pixels change with the mode");
}

/// Paint can close the holes of a picture. It reaches the graphics card in pieces.
#[cfg(feature = "mesh_painting")]
#[test]
#[ignore = "needs a graphics adapter"]
fn painted_objects_cast_shadows_with_the_holes_that_are_left() {
    use crate::painting_system::{DirtyTileUpload, DirtyTileUploadBuffer};
    use painting::uv_layers::{UvLayerOp, UvLayers};
    const SHEET: usize = 1;
    const TEXELS: u32 = Holes::TEXELS;
    let sheet = |closed: u32| Scene {
        shapes: vec![
            Shape::Floor,
            Shape::Sheet {
                at: Vec3::new(-0.6, 0.7, 0.0),
                half: 0.7,
                holes: Holes::Fields { closed },
            },
            Shape::Ball {
                at: Vec3::new(1.0, 0.5, 0.2),
                radius: 0.5,
            },
        ],
        ..still_life()
    };
    let mut studio = Studio::editor(&sheet(0), UVec2::new(640, 360));
    studio.rest();
    studio.compare(&sheet(0), "paint-without", 0.004, 0.07);

    // Two layers that cover the first and the second column of fields.
    let mut layers = UvLayers::new(TEXELS, TEXELS).unwrap();
    let column = |column: u32| {
        let texels = (0..TEXELS * TEXELS).map(|i| match i % TEXELS / 16 == column {
            true => [1.0; 4],
            false => [0.0; 4],
        });
        texels.collect::<Vec<[f32; 4]>>()
    };
    let first = layers.document().active_layer;
    assert!(layers.paint(first, column(0)).unwrap());
    layers.edit(UvLayerOp::Create("Second".into())).unwrap();
    let second = layers.document().active_layer;
    assert!(layers.paint(second, column(1)).unwrap());
    // The ball is painted too, which changes nothing.
    let world = studio.app.world_mut();
    let mut painted = Vec::new();
    for part in [SHEET, 2] {
        let entity = studio.parts[part];
        let id = world.resource_mut::<crate::MeshIdGenerator>().next();
        let paint = world.get::<MeshMaterial3d<StandardMaterial>>(entity);
        let paint = paint.unwrap().0.clone();
        // Objects that are painted have a material of their own.
        let own = world.resource::<Assets<StandardMaterial>>().get(&paint);
        let own = own.unwrap().clone();
        let own = world.resource_mut::<Assets<StandardMaterial>>().add(own);
        world.entity_mut(entity).insert((
            MeshMaterial3d(own.clone()),
            crate::PaintableMesh {
                mesh_id: id,
                storage_mode: painting::MeshStorageMode::UvAtlas {
                    resolution: (TEXELS, TEXELS),
                },
            },
        ));
        let document = layers.document().clone();
        crate::uv_layer_scene::install(world, entity, id, document, own.clone());
        painted.push((id, own));
    }
    studio.settled("paint-layers");
    studio.compare(&sheet(2), "paint-layers", 0.004, 0.07);

    let (id, paint) = painted[0].clone();
    let world = studio.app.world_mut();
    let mut paints = world.resource_mut::<crate::MeshPaintingResource>();
    paints
        .edit_uv_layer(id, UvLayerOp::Visible(second, false))
        .unwrap();
    studio.settled("paint-layer-hidden");
    studio.compare(&sheet(1), "paint-layer-hidden", 0.004, 0.07);

    // A stroke of a brush sends what it changed like this.
    let world = studio.app.world_mut();
    let materials = world.resource::<Assets<StandardMaterial>>();
    let picture = materials.get(&paint).unwrap().base_color_texture.clone();
    let stroke = DirtyTileUpload {
        offset: (0, 0),
        size: (TEXELS, TEXELS),
        data: Holes::Fields { closed: 4 }.texels().into(),
    };
    let mut uploads = world.resource_mut::<DirtyTileUploadBuffer>();
    uploads.merge(picture.unwrap().id(), vec![stroke]);
    studio.settled("paint-stroke");
    studio.compare(&sheet(4), "paint-stroke", 0.004, 0.07);
}

#[test]
#[ignore = "needs a graphics adapter"]
fn shadows_go_and_come_with_undone_and_deleted_objects() {
    const BLOCK: usize = 1;
    let scene = still_life();
    let mut studio = Studio::editor(&scene, UVec2::new(640, 360));
    let whole = studio.settled("undo-start");
    let mut without = scene.clone();
    without.shapes.remove(BLOCK);
    studio.select(Some(BLOCK));
    for command in [
        SceneObjectCommand::Delete,
        SceneObjectCommand::Undo,
        SceneObjectCommand::Redo,
        SceneObjectCommand::Undo,
    ] {
        look(&mut studio.app, LookCommand::Object(command));
        crate::selection::clear(studio.app.world_mut());
        let name = format!("undo-{command:?}");
        let seen = studio.settled(&name);
        if command == SceneObjectCommand::Undo {
            assert_eq!(changes::differing(&whole, &seen), 0, "{name}");
        } else {
            studio.compare(&without, &name, 0.003, 0.055);
        }
    }
}

#[test]
#[ignore = "needs a graphics adapter"]
fn a_panorama_and_an_area_light_show_together() {
    let scene = Scene {
        eye: Vec3::new(0.0, 1.2, 5.0),
        target: Vec3::new(0.0, 0.6, 0.0),
        ..still_life()
    };
    let size = UVec2::new(640, 360);
    let mut studio = Studio::editor(&scene, size);
    let folder = crate::import::tests::Folder::new();
    // Even light from all sides, a sixteenth of white.
    let panorama = crate::look::environment::tests::hdr(64, 32, |_, _| [128, 128, 128, 125]);
    let path = folder.file("even.hdr", panorama);
    let path = path.to_string_lossy().into_owned();
    look(&mut studio.app, LookCommand::LoadSurroundings { path });
    crate::project::wait_for_project_operation(studio.app.world_mut());
    let mut of = studio
        .app
        .world()
        .resource::<crate::look::SceneLook>()
        .surroundings
        .clone();
    assert_eq!(of.kind, SurroundingsKind::Image);
    (of.brightness, of.background) = (1.0, true);
    look(&mut studio.app, LookCommand::SetSurroundings(of));
    studio.wait(|world| world.resource::<crate::look::surroundings::Cubes>().ready());
    studio.rest();
    let all = studio.light();
    studio.shadows(false);
    studio.frames(12);
    let open = studio.light();
    let world = studio.app.world_mut();
    for mut light in world.query::<&mut SceneLight>().iter_mut(world) {
        light.settings.enabled = false;
    }
    studio.frames(12);
    let panorama = studio.light();
    let most = open.iter().copied().fold(0.0, f32::max);
    let gray: Vec<f32> = all.iter().map(|v| v / most).collect();
    let alone: Vec<f32> = panorama.iter().map(|v| v / most).collect();
    keep("panorama", size, &[&gray, &alone]);
    let (first, floor) = (panorama[0], panorama[panorama.len() - 1]);
    println!("background {first}, floor {floor}, brightest {most}");
    assert!(first > 0.0 && floor > 0.0, "the panorama shows and lights");
    assert!((all[0] - first).abs() < first * 1.0e-2, "it stays behind");
    // What the light adds has the shadows, and the panorama fills them.
    let less = |a: &[f32]| -> Vec<f32> {
        let light = a.iter().zip(&panorama).map(|(a, b)| (a - b).max(0.0));
        light.collect()
    };
    let drawn = parts_of(&less(&all), &less(&open));
    let found = differences(&drawn, &by_rays(&scene, size));
    println!("panorama: {found:?}");
    assert!(found[0] < 0.004 && found[2] < 0.06, "{found:?}");
}

/// The whole editor: a light is added by a command and a picture saved by another.
/// `PENTIMENTO_SHADOW_PICTURES` keeps the pictures.
#[test]
#[ignore = "needs a graphics adapter"]
fn saved_pictures_have_the_shadows() {
    let folder = crate::import::tests::Folder::new();
    let mut app = without_window();
    app.add_plugins(crate::ScenePlugin)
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
    app.update();
    let kind = LightKind::Area;
    look(&mut app, LookCommand::AddLight { kind });
    let settings = app.world().resource::<crate::look::SceneLook>().clone();
    let dark = pentimento_ipc::Surroundings {
        kind: SurroundingsKind::SoftBox,
        brightness: 0.05,
        ..settings.surroundings
    };
    look(&mut app, LookCommand::SetSurroundings(dark));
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
        look(&mut app, LookCommand::SetLight { id, light });
        let view = pentimento_ipc::ViewSettings {
            depth_of_field,
            focus: Some(3.0),
            aperture: 0.3,
            ..settings.view.clone()
        };
        look(&mut app, LookCommand::SetView(view));
        let path = folder.0.join(format!("{name}.png"));
        save_picture(&mut app, &path);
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
    // Request a clear background, cancel while a frame is in flight, and
    // retry with an opaque shot. Cancellation must restore the hidden ground
    // and no late frame from the first camera can satisfy the second job.
    let mut request = PictureRequest {
        path: "cutout.png".into(),
        width: 385,
        height: 215,
        transparent: true,
        replace: false,
    };
    let cancelled = crate::PictureRender::start(app.world_mut(), request.clone()).unwrap();
    assert!(cancelled.waiting_for_frame());
    let start = web_time::Instant::now();
    while cancelled.progress() < 0.8 {
        app.update();
        assert!(start.elapsed().as_secs() < 60);
    }
    drop(cancelled);
    app.update();
    assert!(!picture::busy(app.world()));
    request.width = 640;
    request.height = 360;
    request.transparent = false;
    let mut retry = crate::PictureRender::start(app.world_mut(), request).unwrap();
    let bytes = loop {
        app.update();
        if let Some(output) = retry.advance(1) {
            break output.unwrap();
        }
        assert!(start.elapsed().as_secs() < 80);
    };
    assert_eq!(retry.progress(), 1.);
    let memory = image::load_from_memory(&bytes).unwrap().into_rgba8();
    assert_eq!(memory.dimensions(), (640, 360));
    assert!(memory.pixels().all(|p| p[3] == 255));
    let diff: f64 = memory
        .as_raw()
        .iter()
        .zip(pictures[2].iter())
        .map(|(&a, &b)| f64::from(a.abs_diff(b)))
        .sum();
    assert!(diff / (memory.len() as f64) < 1.0);
    // The same view as light, which a tone curve has not pressed below white.
    let path = folder.0.join("editor-light.exr");
    save_picture(&mut app, &path);
    let light = image::open(&path).unwrap().into_rgba32f();
    assert_eq!(light.dimensions(), (640, 360));
    let brightest = light.pixels().map(|p| p.0[0]).fold(0.0, f32::max);
    let mean = light.pixels().map(|p| p.0[1]).sum::<f32>() / (640.0 * 360.0);
    println!("light: {mean} on average, {brightest} at most");
    assert!(mean > 0.0 && brightest.is_finite());
    println!("dark pixels: {dark:?}");
    assert!(pictures[0] != pictures[1], "the lens blurs");
    assert!(dark[0] > dark[2] + 2000 && dark[1] > dark[2] + 2000);
}

fn save_picture(app: &mut App, path: &std::path::Path) {
    let request = PictureRequest {
        path: path.to_string_lossy().into_owned(),
        width: 640,
        height: 360,
        transparent: false,
        replace: false,
    };
    look(app, LookCommand::SavePicture(request));
    let started = web_time::Instant::now();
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
}
