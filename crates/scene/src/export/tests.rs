use crate::import::tests::{Folder, import, material, mesh, named, run};
use crate::project::tests::editor;
use bevy::mesh::VertexAttributeValues;
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use pentimento_ipc::ModelCommand;
use std::path::{Path, PathBuf};

/// A textured box beside a mirrored, bright sphere.
fn scene() -> App {
    let (mut app, target) = editor();
    app.world_mut().despawn(target);
    let size = Extent3d {
        width: 4,
        height: 2,
        depth_or_array_layers: 1,
    };
    let picture = |app: &mut App, format, seed: u8| {
        let data = (0..32u8).map(|i| i.wrapping_mul(37) ^ seed | 1).collect();
        let image = Image::new(size, TextureDimension::D2, data, format, default());
        app.world_mut().resource_mut::<Assets<Image>>().add(image)
    };
    let color = picture(&mut app, TextureFormat::Rgba8UnormSrgb, 3);
    let surface = picture(&mut app, TextureFormat::Rgba8Unorm, 90);
    let looks = [
        StandardMaterial {
            base_color: Color::linear_rgb(0.5, 0.25, 0.75),
            base_color_texture: Some(color),
            metallic_roughness_texture: Some(surface),
            metallic: 0.5,
            perceptual_roughness: 0.25,
            ..default()
        },
        StandardMaterial {
            emissive: LinearRgba::rgb(8.0, 2.0, 0.0),
            clearcoat: 0.5,
            anisotropy_strength: 0.75,
            anisotropy_rotation: 0.5,
            ior: 1.75,
            ..default()
        },
    ];
    let shapes = [
        ("Box", Mesh::from(Cuboid::new(1.0, 2.0, 3.0))),
        ("Ball", Sphere::new(0.5).mesh().uv(16, 8)),
    ];
    let places = [
        Transform::from_xyz(0.5, 1.0, 0.0).with_rotation(Quat::from_rotation_y(0.4)),
        Transform::from_xyz(-4.0, 1.0, 0.0).with_scale(Vec3::new(-1.0, 2.0, 1.0)),
    ];
    for (i, ((name, shape), look)) in shapes.into_iter().zip(looks).enumerate() {
        let shape = app.world_mut().resource_mut::<Assets<Mesh>>().add(shape);
        let look = app
            .world_mut()
            .resource_mut::<Assets<StandardMaterial>>()
            .add(look);
        let entity = app
            .world_mut()
            .spawn((
                Name::new(name),
                Mesh3d(shape),
                MeshMaterial3d(look),
                places[i],
            ))
            .id();
        #[cfg(feature = "selection")]
        crate::selection::register(app.world_mut(), entity, name.to_lowercase(), i == 0);
        #[cfg(not(feature = "selection"))]
        let _ = entity;
        if name == "Ball" {
            app.world_mut().entity_mut(entity).insert(FILM);
        }
    }
    app
}

const FILM: crate::waves::Waves = crate::waves::Waves {
    smoke: None,
    film: 350.0,
    film_ior: 1.4,
    dispersion: 0.5,
    hair: None,
};

fn export(
    app: &mut App,
    path: &Path,
    selected_only: bool,
    replace: bool,
) -> Result<String, String> {
    let path = path.to_string_lossy().into_owned();
    let command = ModelCommand::Export {
        path,
        selected_only,
        replace,
        own_geometry: false,
    };
    run(app, command)
}

fn reimported(path: &Path) -> App {
    let (mut app, target) = editor();
    app.world_mut().despawn(target);
    import(&mut app, path).unwrap();
    app
}

/// Corners of all triangles in the world, with their normals and texture places.
fn corners(app: &App, entity: Entity) -> Vec<(Vec3, Vec3, Vec2)> {
    let mesh = mesh(app, entity);
    let place = app
        .world()
        .get::<Transform>(entity)
        .unwrap()
        .compute_affine();
    let turned = place.matrix3.inverse().transpose();
    let floats = |a| mesh.attribute(a).unwrap().as_float3().unwrap();
    let positions = floats(Mesh::ATTRIBUTE_POSITION);
    let normals = floats(Mesh::ATTRIBUTE_NORMAL);
    let Some(VertexAttributeValues::Float32x2(uvs)) = mesh.attribute(Mesh::ATTRIBUTE_UV_0) else {
        panic!("no texture coordinates");
    };
    let mut indices: Vec<usize> = mesh.indices().unwrap().iter().collect();
    if place.matrix3.determinant() < 0.0 {
        indices
            .as_chunks_mut::<3>()
            .0
            .iter_mut()
            .for_each(|t| t.swap(1, 2));
    }
    // The triangles may begin at another corner, but none of the readers does that.
    let corner = |v: &usize| {
        let normal = (turned * Vec3A::from(normals[*v])).normalize();
        let at = place.transform_point3(positions[*v].into());
        (at, normal.into(), uvs[*v].into())
    };
    indices.iter().map(corner).collect()
}

#[test]
fn exported_files_bring_back_the_same_objects() {
    let folder = Folder::new();
    let mut app = scene();
    for name in ["scene.glb", "scene.obj"] {
        let path = folder.0.join(name);
        export(&mut app, &path, false, false).unwrap();
        let mut again = reimported(&path);
        let mut moved = None;
        for object in ["Box", "Ball"] {
            let (from, to) = (named(&mut app, object), named(&mut again, object));
            let (before, after) = (corners(&app, from), corners(&again, to));
            assert_eq!(before.len(), after.len(), "{name} {object}");
            // The import puts the whole scene in the middle.
            let offset = *moved.get_or_insert(after[0].0 - before[0].0);
            for (a, b) in before.iter().zip(&after) {
                assert!((a.0 + offset).distance(b.0) < 1.0e-3, "{name} {object}");
                assert!(a.1.distance(b.1) < 1.0e-2, "{name} {object}");
                assert!(a.2.distance(b.2) < 1.0e-4, "{name} {object}");
            }
            let (before, after) = (material(&app, from), material(&again, to));
            let (a, b) = (before.emissive, after.emissive);
            assert!((a.red - b.red).abs() + (a.green - b.green).abs() < 1.0e-4);
            assert_eq!(before.clearcoat, after.clearcoat);
            if name.ends_with("glb") {
                let optics = |app: &App, entity| {
                    let m = material(app, entity);
                    let angle = m.anisotropy_rotation.to_degrees().round();
                    let waves = crate::waves::Waves::of_object(app.world(), entity);
                    (m.anisotropy_strength, angle, m.ior, waves)
                };
                assert_eq!(optics(&app, from), optics(&again, to), "{object}");
            }
        }
        // What the surface shows: OBJ files keep the numbers inside of the images.
        let shown = |app: &App, entity| {
            let material = material(app, entity);
            let images = app.world().resource::<Assets<Image>>();
            let data = |h: &Option<Handle<Image>>| {
                images
                    .get(h.as_ref().unwrap())
                    .unwrap()
                    .data
                    .clone()
                    .unwrap()
            };
            let color = data(&material.base_color_texture);
            let surface = data(&material.metallic_roughness_texture);
            let tint = material.base_color.to_linear().to_vec4();
            let texel = |(c, s): (&[u8], &[u8])| {
                let c = Srgba::from_u8_array([c[0], c[1], c[2], c[3]]);
                let unit = |v: u8| f32::from(v) / 255.0;
                let c = LinearRgba::from(c).to_vec4() * tint;
                let rough = unit(s[1]) * material.perceptual_roughness;
                (c, Vec2::new(rough, unit(s[2]) * material.metallic))
            };
            color
                .chunks(4)
                .zip(surface.chunks(4))
                .map(texel)
                .collect::<Vec<_>>()
        };
        let (from, to) = (named(&mut app, "Box"), named(&mut again, "Box"));
        let (before, after) = (shown(&app, from), shown(&again, to));
        assert_eq!(before.len(), after.len());
        for (a, b) in before.iter().zip(&after) {
            assert!(a.0.abs_diff_eq(b.0, 0.005), "{name}: {} {}", a.0, b.0);
            assert!(a.1.abs_diff_eq(b.1, 0.003), "{name}: {} {}", a.1, b.1);
        }
    }
}

#[test]
fn existing_files_are_replaced_only_on_request() {
    let folder = Folder::new();
    let mut app = scene();
    let names = |folder: &Folder| {
        let entries = std::fs::read_dir(&folder.0).unwrap();
        let mut names: Vec<_> = entries.map(|e| e.unwrap().file_name()).collect();
        names.sort();
        names
    };
    let path: PathBuf = folder.0.join("box.obj");
    export(&mut app, &path, false, false).unwrap();
    let written = names(&folder).into_iter();
    let written: Vec<_> = written.map(|n| n.into_string().unwrap()).collect();
    let image = written.iter().find(|n| n.ends_with("-color.png")).unwrap();
    for name in &written {
        std::fs::remove_file(folder.0.join(name)).unwrap();
    }
    // An image of an export lies in the way, so nothing at all is written.
    let kept = folder.file(image, "mine");
    let error = export(&mut app, &path, false, false).unwrap_err();
    assert!(error.contains(&format!("{image} already")), "{error}");
    assert_eq!(names(&folder).len(), 1);
    assert_eq!(std::fs::read(&kept).unwrap(), b"mine");
    let library = folder.file("box.mtl", "also mine");
    let conflicts = export(&mut app, &path, false, true).unwrap_err();
    assert!(conflicts.contains(image) && conflicts.contains("box.mtl"));
    assert_eq!(std::fs::read(&kept).unwrap(), b"mine");
    assert_eq!(std::fs::read(&library).unwrap(), b"also mine");
    let approved = vec![kept.clone(), library];
    app.insert_resource(crate::ExportConfirmation::new(move |paths| {
        paths == approved
    }));
    export(&mut app, &path, false, true).unwrap();
    assert_ne!(std::fs::read(&kept).unwrap(), b"mine");
    assert!(
        names(&folder)
            .iter()
            .all(|n| !n.to_string_lossy().ends_with(".tmp"))
    );
    for wrong in ["box", "box.fbx", "missing/box.glb"] {
        assert!(export(&mut app, &folder.0.join(wrong), false, false).is_err());
    }
    assert!(export(&mut app, Path::new("box.glb"), false, false).is_err());
}

#[cfg(feature = "selection")]
#[test]
fn only_the_selection_is_exported_on_request() {
    let folder = Folder::new();
    let mut app = scene();
    let path = folder.0.join("one.glb");
    let message = export(&mut app, &path, true, false).unwrap();
    assert!(message.contains("1 object "), "{message}");
    crate::selection::clear(app.world_mut());
    let error = export(&mut app, &path, true, true).unwrap_err();
    assert!(error.contains("Select"), "{error}");
}

#[cfg(feature = "sculpting")]
#[test]
fn a_model_is_exported_as_it_is_sculpted() {
    use crate::sculpt_mode::SculptingData;
    let folder = Folder::new();
    let mut app = crate::sculpt_mode::tests::project_sculpt_app();
    app.init_resource::<Assets<Image>>()
        .init_resource::<crate::project::ProjectState>();
    let ball = Sphere::new(1.0).mesh().uv(16, 8);
    let ball = app.world_mut().resource_mut::<Assets<Mesh>>().add(ball);
    let look = StandardMaterial::default();
    let look = app
        .world_mut()
        .resource_mut::<Assets<StandardMaterial>>()
        .add(look);
    let entity = app
        .world_mut()
        .spawn((
            Mesh3d(ball),
            MeshMaterial3d(look),
            GlobalTransform::IDENTITY,
        ))
        .id();
    crate::selection::register(app.world_mut(), entity, "ball".into(), true);
    app.world_mut()
        .write_message(crate::SculptEvent::Enter { entity });
    app.update();
    let faces = {
        let data = app.world().resource::<SculptingData>();
        let shown = data.chunked_mesh.as_ref().unwrap().to_bevy_mesh();
        shown.indices().unwrap().len() / 3
    };
    let path = folder.0.join("ball.glb");
    export(&mut app, &path, false, false).unwrap();
    let message = import(&mut editor().0, &path).unwrap();
    assert!(message.contains(&format!("{faces} triangles")), "{message}");
}

#[test]
fn painted_relief_is_written_with_eight_bits() {
    let texel = |x: u32, y: u32, z: u32| (x | y << 10 | z << 20 | 3 << 30).to_le_bytes();
    let texels = [texel(0, 512, 1023), texel(1023, 256, 0)].concat();
    assert_eq!(
        super::eight_bits(&texels),
        [0, 128, 255, 255, 255, 64, 0, 255]
    );
}
