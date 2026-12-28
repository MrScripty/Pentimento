//! Whole files brought into the scene by the command of the interface.

use super::textures::tests::png;
use crate::project::tests::{editor, open, save};
use bevy::image::{ImageAddressMode, ImageSampler};
use bevy::prelude::*;
use pentimento_ipc::{BevyToUi, ModelCommand, UiToBevy};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

/// A folder of a test, removed at its end.
pub(crate) struct Folder(pub PathBuf);

impl Folder {
    pub fn new() -> Self {
        static COUNT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "pentimento-model-{}-{}",
            std::process::id(),
            COUNT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }

    pub fn file(&self, name: &str, bytes: impl AsRef<[u8]>) -> PathBuf {
        let path = self.0.join(name);
        std::fs::write(&path, bytes).unwrap();
        path
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Carry out a command and return what the user is told.
pub(crate) fn run(app: &mut App, command: ModelCommand) -> Result<String, String> {
    use crate::OutboundUiMessages;
    app.world_mut().resource_mut::<OutboundUiMessages>().drain();
    let command = UiToBevy::ModelCommand(command);
    assert!(crate::dispatch_brush_ui_command(app.world_mut(), &command));
    crate::project::wait_for_project_operation(app.world_mut());
    let mut messages = app.world_mut().resource_mut::<OutboundUiMessages>().drain();
    messages.reverse();
    let told = messages.into_iter().find_map(|m| match m {
        BevyToUi::ProjectOperationFinished {
            success, message, ..
        } => Some(if success { Ok(message) } else { Err(message) }),
        _ => None,
    });
    told.expect("every command is answered")
}

pub(crate) fn import(app: &mut App, path: &std::path::Path) -> Result<String, String> {
    let path = path.to_string_lossy().into_owned();
    run(app, ModelCommand::Import { path })
}

pub(crate) fn named(app: &mut App, name: &str) -> Entity {
    let mut names = app.world_mut().query::<(Entity, &Name)>();
    let found = names.iter(app.world()).find(|(_, n)| n.as_str() == name);
    found.unwrap_or_else(|| panic!("no object {name}")).0
}

pub(crate) fn mesh(app: &App, entity: Entity) -> &Mesh {
    let handle = &app.world().get::<Mesh3d>(entity).unwrap().0;
    app.world().resource::<Assets<Mesh>>().get(handle).unwrap()
}

pub(crate) fn material(app: &App, entity: Entity) -> &StandardMaterial {
    let handle = app.world().get::<MeshMaterial3d<StandardMaterial>>(entity);
    let materials = app.world().resource::<Assets<StandardMaterial>>();
    materials.get(&handle.unwrap().0).unwrap()
}

fn image<'a>(app: &'a App, handle: &Option<Handle<Image>>) -> &'a Image {
    let images = app.world().resource::<Assets<Image>>();
    images.get(handle.as_ref().unwrap()).unwrap()
}

/// Everything a failed command must leave alone.
fn state(app: &mut App) -> (usize, usize, usize, usize, u64) {
    let world = app.world_mut();
    let objects = world.query::<&Mesh3d>().iter(world).len();
    (
        objects,
        world.resource::<Assets<Mesh>>().len(),
        world.resource::<Assets<Image>>().len(),
        world.resource::<Assets<StandardMaterial>>().len(),
        crate::project_generation(world),
    )
}

/// A square whose texture is repeated twice in each direction.
const TILED: &str = "mtllib tile.mtl\no Tile\n\
    v -1 0 -1\nv 1 0 -1\nv 1 0 1\nv -1 0 1\n\
    vt 0 0\nvt 2 0\nvt 2 2\nvt 0 2\nusemtl tile\nf 4/4 3/3 2/2 1/1\n";

fn tiled(folder: &Folder) -> PathBuf {
    folder.file(
        "tile.mtl",
        "newmtl tile\nKd 0.5 0.5 0.5\nPr 0.3\nPm 0.6\nmap_Kd color.png\nmap_Pr rough.png\n\
         norm normal.png\nmap_Ke color.png\n",
    );
    let color = |x: u32, y: u32| [255 * (x % 2) as u8, 255 * (y % 2) as u8, 30, 255];
    folder.file("color.png", png(8, 8, color));
    folder.file("rough.png", png(4, 4, |x, _| [x as u8 * 60; 4]));
    folder.file("normal.png", png(4, 4, |_, _| [150, 128, 250, 255]));
    folder.file("tile.obj", TILED)
}

#[test]
fn selected_materials_and_pictures_stay_with_the_model() {
    let (mut app, _) = editor();
    let expected = [177, 13, 92, 255];
    let companions = [
        (
            "tile.mtl".into(),
            b"newmtl tile\nmap_Kd images/tile.png\n".to_vec(),
        ),
        ("tile.png".into(), png(8, 4, |_, _| expected)),
    ];
    let report =
        crate::import_model_files(app.world_mut(), "tile.obj", TILED.as_bytes(), companions)
            .unwrap();
    assert!(report.contains("tile: 1 object, 2 triangles"), "{report}");
    let bytes = crate::project_bytes(app.world_mut()).unwrap();
    drop(app);
    let (mut host, _) = editor();
    crate::open_project_bytes(host.world_mut(), bytes).unwrap();
    let tile = named(&mut host, "Tile");
    let color = image(&host, &material(&host, tile).base_color_texture);
    assert_eq!(color.data.as_deref().unwrap(), expected.repeat(8 * 4));
}

#[test]
fn an_imported_model_is_saved_with_its_textures_and_needs_its_files_no_more() {
    let folder = Folder::new();
    let (mut app, _) = editor();
    let path = tiled(&folder);
    let message = import(&mut app, &path).unwrap();
    assert!(message.contains("tile: 1 object, 2 triangles"), "{message}");
    let project = folder.0.join("tile.pentimento");
    assert!(save(&mut app, &project));
    for name in [
        "tile.obj",
        "tile.mtl",
        "color.png",
        "rough.png",
        "normal.png",
    ] {
        std::fs::remove_file(folder.0.join(name)).unwrap();
    }
    let (mut opened, _) = editor();
    assert!(open(&mut opened, &project));
    let (from, to) = (named(&mut app, "Tile"), named(&mut opened, "Tile"));
    let (before, after) = (material(&app, from), material(&opened, to));
    assert_eq!(before.base_color, after.base_color);
    assert_eq!(before.perceptual_roughness, after.perceptual_roughness);
    assert_eq!(before.metallic, after.metallic);
    let slots = |m: &StandardMaterial| {
        [
            m.base_color_texture.clone(),
            m.metallic_roughness_texture.clone(),
            m.normal_map_texture.clone(),
            m.emissive_texture.clone(),
        ]
    };
    for (a, b) in slots(before).iter().zip(&slots(after)) {
        let (a, b) = (image(&app, a), image(&opened, b));
        assert_eq!(a.data, b.data);
        assert_eq!(a.texture_descriptor.format, b.texture_descriptor.format);
        for image in [a, b] {
            assert!(matches!(&image.sampler, ImageSampler::Descriptor(d)
                if d.address_mode_u == ImageAddressMode::Repeat));
        }
    }
    let (before, after) = (mesh(&app, from), mesh(&opened, to));
    for attribute in [
        Mesh::ATTRIBUTE_POSITION,
        Mesh::ATTRIBUTE_NORMAL,
        Mesh::ATTRIBUTE_UV_0,
        Mesh::ATTRIBUTE_TANGENT,
    ] {
        let bytes = |mesh: &Mesh| {
            let values = mesh.attribute(attribute).unwrap();
            values.get_bytes().to_vec()
        };
        assert_eq!(bytes(before), bytes(after), "{attribute:?}");
    }
}

#[test]
fn a_failed_import_changes_nothing() {
    let folder = Folder::new();
    let (mut app, _) = editor();
    let before = state(&mut app);
    let files = [
        folder.0.join("missing.glb"),
        PathBuf::from("relative.obj"),
        folder.file("words.txt", "hello"),
        folder.file("empty.obj", ""),
        folder.file("cut.glb", b"glTF\x02\0\0\0"),
        folder.file("bad.obj", "v 0 0 0\nf 1 2 3\n"),
        folder.file(
            "claims.stl",
            [&[0u8; 80][..], &u32::MAX.to_le_bytes()].concat(),
        ),
        folder.0.clone(),
    ];
    for path in files {
        let error = import(&mut app, &path).unwrap_err();
        assert!(error.ends_with('.') || error.contains(':'), "{error}");
        assert_eq!(state(&mut app), before, "{path:?}: {error}");
    }
}

#[test]
fn an_import_with_too_few_identifiers_leaves_no_partial_model() {
    let folder = Folder::new();
    let path = folder.file(
        "two.obj",
        "v 0 0 0\nv 1 0 0\nv 0 1 0\no First\nf 1 2 3\no Second\nf 1 2 3\n",
    );
    let (mut app, _) = editor();
    crate::add_object::restore_project_counter(app.world_mut(), u64::MAX - 2);
    let before = state(&mut app);
    assert!(import(&mut app, &path).unwrap_err().contains("identifiers"));
    assert_eq!(state(&mut app), before);
    assert_eq!(
        crate::add_object::project_counter(app.world()),
        u64::MAX - 2
    );
}

#[test]
fn many_parts_sharing_materials_keep_their_names_and_surfaces() {
    let folder = Folder::new();
    folder.file("two.mtl", "newmtl m0\nKd 1 0 0\nnewmtl m1\nKd 0 0 1\n");
    let mut text = "mtllib two.mtl\n".to_owned();
    for i in 0..300 {
        let x = i * 3;
        text += &format!(
            "o Part{i}\nusemtl m{}\nv {x} 0 0\nv {x} 1 0\nv {x} 0 1\n",
            i % 2
        );
        text += "f -3 -2 -1\n";
    }
    let path = folder.file("many.obj", text);
    let (mut app, _) = editor();
    let before = state(&mut app).0;
    let message = import(&mut app, &path).unwrap();
    assert!(message.contains("300 objects"), "{message}");
    assert_eq!(state(&mut app).0, before + 300);
    for i in 0..300 {
        let entity = named(&mut app, &format!("Part{i}"));
        assert_eq!(mesh(&app, entity).count_vertices(), 3);
        let color = material(&app, entity).base_color.to_srgba();
        assert_eq!(color.red > color.blue, i % 2 == 0);
    }
}

#[test]
fn models_stand_on_the_ground_at_a_workable_size_beside_each_other() {
    let folder = Folder::new();
    // A box in millimetres, as printers use, standing upright along Z.
    let mut text = "solid box\n".to_owned();
    let corners = [[0, 0, 0], [80, 0, 0], [0, 80, 0], [0, 0, 160]];
    for face in [[0, 2, 1], [0, 1, 3], [0, 3, 2], [1, 2, 3]] {
        text += "facet normal 0 0 0\nouter loop\n";
        for v in face {
            let [x, y, z]: [i32; 3] = corners[v];
            text += &format!("vertex {} {} {}\n", x + 1000, y, z + 500);
        }
        text += "endloop\nendfacet\n";
    }
    let path = folder.file("box.stl", text + "endsolid box\n");
    let (mut app, target) = editor();
    app.world_mut().despawn(target);
    let message = import(&mut app, &path).unwrap();
    assert!(message.contains("scaled by 0.01"), "{message}");
    let place = |app: &App, entity| {
        let transform = app.world().get::<Transform>(entity).unwrap().to_matrix();
        let (mut low, mut high) = (Vec3::INFINITY, Vec3::NEG_INFINITY);
        let positions = mesh(app, entity).attribute(Mesh::ATTRIBUTE_POSITION);
        for p in positions.unwrap().as_float3().unwrap() {
            let p = transform.transform_point3((*p).into());
            (low, high) = (low.min(p), high.max(p));
        }
        (low, high)
    };
    let first = named(&mut app, "box");
    let (low, high) = place(&app, first);
    assert!((high - low).distance(Vec3::new(0.8, 1.6, 0.8)) < 1.0e-4);
    assert!(low.y.abs() < 1.0e-4 && (low.x + high.x).abs() < 1.0e-4);
    app.world_mut().entity_mut(first).insert(Name::new("first"));
    import(&mut app, &path).unwrap();
    let second = named(&mut app, "box");
    assert!(place(&app, second).0.x > high.x);
    #[cfg(feature = "selection")]
    {
        let world = app.world();
        assert!(world.get::<crate::Selected>(second).is_some());
        assert!(world.get::<crate::Selected>(first).is_none());
    }
}

#[cfg(feature = "mesh_painting")]
#[test]
fn a_tiled_model_gets_room_for_paint_and_keeps_its_look() {
    let folder = Folder::new();
    let path = tiled(&folder);
    let (mut app, _) = editor();
    app.init_resource::<crate::MeshPaintingResource>();
    import(&mut app, &path).unwrap();
    let tile = named(&mut app, "Tile");
    crate::paint_receivers::prepare(app.world_mut(), tile).unwrap();
    let uvs = |app: &App| match mesh(app, tile).attribute(Mesh::ATTRIBUTE_UV_0) {
        Some(bevy::mesh::VertexAttributeValues::Float32x2(uvs)) => uvs.clone(),
        _ => panic!("no texture coordinates"),
    };
    let inside = uvs(&app).iter().flatten().all(|v| (0.0..=1.0).contains(v));
    assert!(inside, "every place has its own texels");
    // Both halves of the checks are still there, about equally often.
    let shown = image(&app, &material(&app, tile).base_color_texture);
    let (width, height) = (shown.width() as usize, shown.height() as usize);
    let pixels = shown.data.as_ref().unwrap();
    let mut reds = [0u32; 2];
    for uv in 0..10_000 {
        let at = Vec2::new((uv % 100) as f32 + 0.5, (uv / 100) as f32 + 0.5) / 100.0;
        let corners = uvs(&app);
        let at = Vec2::from(corners[0])
            + (Vec2::from(corners[1]) - Vec2::from(corners[0])) * at.x * 0.5
            + (Vec2::from(corners[2]) - Vec2::from(corners[0])) * at.y * 0.5;
        let (x, y) = (at.x * width as f32, at.y * height as f32);
        reds[usize::from(pixels[(y as usize * width + x as usize) * 4] > 127)] += 1;
    }
    assert!(reds[0].abs_diff(reds[1]) < 2500, "{reds:?}");
}

#[cfg(feature = "sculpting")]
#[test]
fn an_imported_model_can_be_sculpted() {
    let folder = Folder::new();
    let path = tiled(&folder);
    let mut app = crate::sculpt_mode::tests::project_sculpt_app();
    app.init_resource::<Assets<Image>>()
        .init_resource::<crate::project::ProjectState>();
    import(&mut app, &path).unwrap();
    let entity = named(&mut app, "Tile");
    let enter = crate::SculptEvent::Enter { entity };
    app.world_mut().write_message(enter);
    app.update();
    let state = app.world().resource::<crate::SculptState>();
    assert!(state.active);
    assert_eq!(state.target_entity, Some(entity));
}

/// `BENCH_FACES` sets the size and `BENCH_FOLDER` where files go. Prints milliseconds.
#[test]
#[ignore = "manual CPU benchmark; run with --release --ignored --nocapture"]
fn benchmark_large_models() {
    use std::fmt::Write;
    let faces: u32 = std::env::var("BENCH_FACES").map_or(1_000_000, |v| v.parse().unwrap());
    let folder = std::env::var("BENCH_FOLDER").map_or_else(|_| Folder::new(), |f| Folder(f.into()));
    let sectors = (faces as f32).sqrt() as u32;
    let sphere = Sphere::new(1.0).mesh().uv(sectors, faces / 2 / sectors);
    let positions = sphere.attribute(Mesh::ATTRIBUTE_POSITION).unwrap();
    let positions = positions.as_float3().unwrap();
    let indices: Vec<usize> = sphere.indices().unwrap().iter().collect();
    let mut obj = String::new();
    for p in positions {
        writeln!(obj, "v {} {} {}\nvt {} {}", p[0], p[1], p[2], p[0], p[1]).unwrap();
    }
    let mut stl = vec![0; 80];
    stl.extend((indices.len() as u32 / 3).to_le_bytes());
    for t in indices.as_chunks::<3>().0 {
        let [a, b, c] = t.map(|v| v + 1);
        writeln!(obj, "f {a}/{a} {b}/{b} {c}/{c}").unwrap();
        stl.extend([0; 12]);
        for v in t {
            stl.extend(positions[*v].iter().flat_map(|v| v.to_le_bytes()));
        }
        stl.extend([0; 2]);
    }
    let read = |path: PathBuf| {
        let started = std::time::Instant::now();
        let model = super::read(&path).unwrap();
        let time = started.elapsed().as_millis();
        println!(
            "{:?}: {} triangles, {time} ms",
            path.extension(),
            model.triangles
        );
        let (mut app, _) = editor();
        let started = std::time::Instant::now();
        let model = super::read(&path).unwrap();
        println!("again {} ms", started.elapsed().as_millis());
        let started = std::time::Instant::now();
        super::place::add(app.world_mut(), model).unwrap();
        println!(
            "added on the main thread in {} ms",
            started.elapsed().as_millis()
        );
        std::fs::remove_file(path).unwrap();
        app
    };
    drop(read(folder.file("large.stl", stl)));
    let mut app = read(folder.file("large.obj", obj));
    let path = folder.0.join("large.glb");
    let export = ModelCommand::Export {
        path: path.to_string_lossy().into_owned(),
        selected_only: true,
        replace: false,
        own_geometry: false,
    };
    let started = std::time::Instant::now();
    run(&mut app, export).unwrap();
    println!("exported in {} ms", started.elapsed().as_millis());
    drop(read(path));
}

#[test]
fn vertex_colors_survive_embedded_model_and_project_storage() {
    let obj = b"v 0 0 0 1 0 0\nv 1 0 0 0 1 0\nv 0 1 0 0 0 1\nf 1 2 3\n";
    let ply = b"ply\nformat ascii 1.0\nelement vertex 3\nproperty float x\nproperty float y\nproperty float z\nproperty uchar red\nproperty uchar green\nproperty uchar blue\nelement face 1\nproperty list uchar int vertex_indices\nend_header\n0 0 0 255 0 0\n1 0 0 0 255 0\n0 1 0 0 0 255\n3 0 1 2\n";
    for (name, bytes) in [("color.obj", &obj[..]), ("color.ply", &ply[..])] {
        let (mut app, _) = crate::project::tests::editor();
        crate::import_model_bytes(app.world_mut(), name, bytes).unwrap();
        let bytes = crate::project_bytes(app.world_mut()).unwrap();
        let (mut host, _) = crate::project::tests::editor();
        crate::open_project_bytes(host.world_mut(), bytes).unwrap();
        let world = host.world_mut();
        let meshes = world.resource::<Assets<Mesh>>();
        let values = meshes
            .iter()
            .find_map(|(_, m)| m.attribute(Mesh::ATTRIBUTE_COLOR))
            .unwrap();
        let bevy::mesh::VertexAttributeValues::Float32x4(colors) = values else {
            panic!()
        };
        for expected in [[1., 0., 0., 1.], [0., 1., 0., 1.], [0., 0., 1., 1.]] {
            assert!(colors.contains(&expected), "{name} {colors:?}");
        }
    }
}
