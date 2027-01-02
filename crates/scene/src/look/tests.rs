//! Lights and look through the commands of the interface, with save and open.

mod light_patterns;
mod medium;
#[cfg(feature = "mesh_editing")]
mod object_edits;

use super::*;
use crate::import::tests::{Folder, material, named};
use crate::project::tests::{editor, open, save};
use bevy::light::{AtmosphereEnvironmentMapLight, EnvironmentMapLight, Skybox};
use bevy::pbr::AtmosphereSettings;
use pentimento_ipc::{
    LightKind, LookCommand, LookState, SceneObjectCommand, SurroundingsKind, ToneMapping, UiToBevy,
};
use std::path::Path;

/// The editor with everything of object mode but a renderer.
fn studio() -> App {
    let (mut app, receiver) = editor();
    app.init_resource::<crate::GizmoState>()
        .init_resource::<crate::EditModeState>()
        .init_resource::<crate::SelectionState>()
        .init_resource::<crate::SceneLighting>()
        .init_resource::<crate::SceneAmbientOcclusion>()
        .add_plugins(LookPlugin);
    let world = app.world_mut();
    let camera = world
        .query_filtered::<Entity, With<crate::MainCamera>>()
        .single(world)
        .unwrap();
    world.entity_mut(camera).insert((
        crate::OrbitCamera::default(),
        Camera3d::default(),
        bevy::core_pipeline::tonemapping::Tonemapping::default(),
        AtmosphereSettings::default(),
        AtmosphereEnvironmentMapLight::default(),
    ));
    crate::selection::register(world, receiver, "object_1".into(), false);
    app.update();
    app
}

fn state(app: &mut App) -> LookState {
    send(app, LookCommand::GetState);
    app.update();
    let mut outbound = app.world_mut().resource_mut::<crate::OutboundUiMessages>();
    let sent = outbound.drain().into_iter().rev().find_map(|m| match m {
        BevyToUi::LookStateChanged(state) => Some(*state),
        _ => None,
    });
    sent.expect("the state was asked for")
}

fn send(app: &mut App, command: LookCommand) {
    let command = UiToBevy::LookCommand(command);
    assert!(crate::dispatch_brush_ui_command(app.world_mut(), &command));
}

/// The refusal that a command meets.
fn refusal(app: &mut App, command: LookCommand) -> String {
    let mut outbound = app.world_mut().resource_mut::<crate::OutboundUiMessages>();
    outbound.drain();
    send(app, command);
    let mut outbound = app.world_mut().resource_mut::<crate::OutboundUiMessages>();
    let refused = outbound.drain().into_iter().find_map(|m| match m {
        BevyToUi::Error { message, .. } => Some(message),
        _ => None,
    });
    refused.expect("the command was refused")
}

fn object(app: &mut App, command: SceneObjectCommand) {
    send(app, LookCommand::Object(command));
    app.update();
}

fn select(app: &mut App, name: &str) -> Entity {
    let entity = named(app, name);
    crate::selection::clear(app.world_mut());
    crate::selection::add(app.world_mut(), entity);
    entity
}

/// Give an object layers with red paint on the first texels.
#[cfg(feature = "mesh_painting")]
fn paint(app: &mut App, entity: Entity) {
    let mut layers = painting::uv_layers::UvLayers::new(8, 8).unwrap();
    let mut pixels = vec![[0.0; 4]; 64];
    pixels[..8].fill([1.0, 0.0, 0.0, 1.0]);
    let id = layers.document().active_layer;
    assert!(layers.paint(id, pixels).unwrap());
    let document = layers.document().clone();
    let world = app.world_mut();
    let mesh_id = world.resource_mut::<crate::MeshIdGenerator>().next();
    let handle = world.get::<MeshMaterial3d<StandardMaterial>>(entity);
    let handle = handle.unwrap().0.clone();
    world.entity_mut(entity).insert(crate::PaintableMesh {
        mesh_id,
        storage_mode: painting::MeshStorageMode::UvAtlas { resolution: (8, 8) },
    });
    crate::uv_layer_scene::install(world, entity, mesh_id, document, handle);
}

/// Texels of the colour that an object shows.
fn shown(app: &App, entity: Entity) -> Vec<[u8; 4]> {
    let texture = material(app, entity).base_color_texture.clone().unwrap();
    let images = app.world().resource::<Assets<Image>>();
    let bytes = images.get(&texture).unwrap().data.as_ref().unwrap();
    bytes.as_chunks::<4>().0.to_vec()
}

#[test]
fn lights_are_changed_undone_saved_and_opened() {
    let folder = Folder::new();
    let path = folder.0.join("lights.pentimento");
    let mut app = studio();
    for kind in [
        LightKind::Point,
        LightKind::Spot,
        LightKind::Directional,
        LightKind::Area,
    ] {
        send(&mut app, LookCommand::AddLight { kind });
    }
    let before = state(&mut app);
    assert_eq!(before.lights.len(), 4);
    assert_eq!(before.lights.iter().filter(|l| l.selected).count(), 1);
    let world = app.world_mut();
    assert_eq!(world.query::<&SpotLight>().iter(world).len(), 1);
    let mut spot = before.lights[1].light.clone();
    spot.intensity = 5000.0;
    spot.cone = 90.0;
    spot.temperature = Some(2700.0);
    let id = before.lights[1].id;
    send(&mut app, LookCommand::SetLight { id, light: spot });
    let name = "Lamp".to_owned();
    send(&mut app, LookCommand::RenameLight { id, name });
    app.update();
    let world = app.world_mut();
    let light = world.query::<&SpotLight>().single(world).unwrap();
    assert_eq!(light.intensity, 5000.0);
    assert!((light.outer_angle - 45.0f32.to_radians()).abs() < 1.0e-5);
    let changed = state(&mut app);
    assert_eq!(changed.lights[1].name, "Lamp");
    assert!(save(&mut app, &path));

    object(&mut app, SceneObjectCommand::Undo);
    object(&mut app, SceneObjectCommand::Undo);
    assert_eq!(state(&mut app).lights, before.lights);
    object(&mut app, SceneObjectCommand::Undo);
    let fewer = state(&mut app);
    assert_eq!(fewer.lights.len(), 3, "adding a light is a step too");
    let world = app.world_mut();
    assert_eq!(
        world.query::<&bevy::light::RectLight>().iter(world).len(),
        0
    );
    object(&mut app, SceneObjectCommand::Redo);
    let world = app.world_mut();
    assert_eq!(
        world.query::<&bevy::light::RectLight>().iter(world).len(),
        1
    );

    let mut other = studio();
    assert!(open(&mut other, &path));
    let mut opened = state(&mut other);
    assert!(!opened.can_undo && !opened.lights.iter().any(|l| l.selected));
    for (light, saved) in opened.lights.iter_mut().zip(&changed.lights) {
        light.selected = saved.selected;
    }
    assert_eq!(opened.lights, changed.lights);
    // A project without lights takes them away again.
    let empty = folder.0.join("empty.pentimento");
    assert!(save(&mut studio(), &empty));
    assert!(open(&mut other, &empty));
    assert!(state(&mut other).lights.is_empty());
}

#[test]
fn shadows_of_area_lights_are_a_setting_like_others() {
    let folder = Folder::new();
    let path = folder.0.join("area.pentimento");
    let mut app = studio();
    let kind = LightKind::Area;
    send(&mut app, LookCommand::AddLight { kind });
    let new = state(&mut app).lights[0].clone();
    assert!(new.light.shadows, "a new light has shadows");
    let light = pentimento_ipc::LightSettings {
        shadows: false,
        ..new.light.clone()
    };
    send(&mut app, LookCommand::SetLight { id: new.id, light });
    assert!(!state(&mut app).lights[0].light.shadows);
    assert!(save(&mut app, &path));
    object(&mut app, SceneObjectCommand::Undo);
    assert!(state(&mut app).lights[0].light.shadows);

    // Projects from before area lights had shadows say that they have none.
    let mut other = studio();
    assert!(open(&mut other, &path));
    assert!(!state(&mut other).lights[0].light.shadows);
    assert!(save(&mut app, &path));
    assert!(open(&mut other, &path));
    assert!(state(&mut other).lights[0].light.shadows);
}

#[test]
fn one_movement_of_a_slider_is_one_step() {
    let mut app = studio();
    let first = state(&mut app).view;
    for exposure in [12.0, 11.0, 10.0] {
        let view = ViewSettings {
            exposure,
            ..first.clone()
        };
        send(&mut app, LookCommand::SetView(view));
    }
    send(&mut app, LookCommand::ShowGround { visible: true });
    app.update();
    let camera = |app: &mut App| {
        let world = app.world_mut();
        let mut cameras =
            world.query_filtered::<&bevy::camera::Exposure, With<crate::MainCamera>>();
        cameras.single(world).unwrap().ev100
    };
    assert_eq!(camera(&mut app), 10.0);
    object(&mut app, SceneObjectCommand::Undo);
    let ground = state(&mut app);
    assert!(!ground.ground && ground.view.exposure == 10.0);
    object(&mut app, SceneObjectCommand::Undo);
    let last = state(&mut app);
    assert_eq!(last.view, first);
    assert!(!last.can_undo && last.can_redo);
    assert_eq!(camera(&mut app), 13.0);
    object(&mut app, SceneObjectCommand::Redo);
    assert_eq!(camera(&mut app), 10.0);
}

#[test]
fn impossible_values_change_nothing() {
    let mut app = studio();
    send(
        &mut app,
        LookCommand::AddLight {
            kind: LightKind::Point,
        },
    );
    let before = state(&mut app);
    let (id, mut light) = (before.lights[0].id, before.lights[0].light.clone());
    light.intensity = f32::INFINITY;
    refusal(
        &mut app,
        LookCommand::SetLight {
            id,
            light: light.clone(),
        },
    );
    light.intensity = 1.0;
    light.kind = LightKind::Spot;
    refusal(&mut app, LookCommand::SetLight { id, light });
    let mut view = before.view.clone();
    view.field_of_view = 180.0;
    refusal(&mut app, LookCommand::SetView(view));
    let surroundings = Surroundings {
        kind: SurroundingsKind::Image,
        ..default()
    };
    let missing = refusal(&mut app, LookCommand::SetSurroundings(surroundings));
    assert!(missing.contains("Choose a .hdr or .exr file"));
    assert_eq!(state(&mut app), before);
}

#[test]
fn a_new_scene_is_saved_as_before() {
    let mut app = studio();
    assert!(capture(app.world_mut()).is_none());
    send(
        &mut app,
        LookCommand::AddLight {
            kind: LightKind::Area,
        },
    );
    let document = capture(app.world_mut()).unwrap();
    document.validate().unwrap();
    let good = serde_json::to_value(&document).unwrap();
    let read = |value: serde_json::Value| {
        serde_json::from_value::<LookDocument>(value)
            .map_err(|e| e.to_string())
            .and_then(|d| d.validate())
    };
    read(good.clone()).unwrap();
    type Change = fn(&mut serde_json::Value);
    let damages: [Change; 6] = [
        |v| v["lights"][0]["light"]["intensity"] = (-5.0).into(),
        |v| v["lights"][0]["rotation"][3] = 9.0.into(),
        |v| v["lights"][0]["id"] = 0.into(),
        |v| {
            let light = v["lights"][0].clone();
            v["lights"].as_array_mut().unwrap().push(light);
        },
        |v| v["surroundings"] = serde_json::json!({"kind": "Image"}),
        |v| v["unknown"] = 1.into(),
    ];
    for damage in damages {
        let mut damaged = good.clone();
        damage(&mut damaged);
        assert!(read(damaged.clone()).is_err(), "{damaged}");
    }
}

#[test]
fn a_panorama_belongs_to_the_project() {
    let folder = Folder::new();
    let bytes = environment::tests::hdr(64, 32, |x, _| [128, 128, 200, 128 + (x / 32) as u8]);
    let file = folder.file("sunset.hdr", bytes);
    let mut app = studio();
    let load = |app: &mut App, path: &Path| {
        let path = path.to_string_lossy().into_owned();
        send(app, LookCommand::LoadSurroundings { path });
        crate::project::wait_for_project_operation(app.world_mut());
    };
    load(&mut app, &folder.file("broken.hdr", "#?RADIANCE\n"));
    assert_eq!(state(&mut app).surroundings.kind, SurroundingsKind::Sky);
    load(&mut app, &file);
    let lit = state(&mut app);
    assert_eq!(lit.surroundings.kind, SurroundingsKind::Image);
    assert_eq!(lit.panorama.as_deref(), Some("sunset.hdr"));
    let before = app.world().resource::<SceneLook>().panorama.clone();
    let path = folder.0.join("lit.pentimento");
    assert!(save(&mut app, &path));
    std::fs::remove_file(&file).unwrap();
    let mut other = studio();
    assert!(open(&mut other, &path));
    assert_eq!(state(&mut other).surroundings, lit.surroundings);
    assert_eq!(other.world().resource::<SceneLook>().panorama, before);
    object(&mut app, SceneObjectCommand::Undo);
    let back = state(&mut app);
    assert_eq!(back.surroundings.kind, SurroundingsKind::Sky);
    assert_eq!(back.panorama, None);
}

#[test]
fn studios_replace_the_sky_and_give_it_back() {
    let mut app = studio();
    let sun = app
        .world_mut()
        .spawn((crate::SunLight, DirectionalLight::default()))
        .id();
    let set = |app: &mut App, surroundings: &Surroundings| {
        send(app, LookCommand::SetSurroundings(surroundings.clone()));
        let started = std::time::Instant::now();
        app.update();
        while !app.world().resource::<surroundings::Cubes>().ready() {
            assert!(started.elapsed().as_secs() < 60);
            app.update();
        }
        app.update();
    };
    type View = (
        Has<AtmosphereSettings>,
        Has<Skybox>,
        Has<EnvironmentMapLight>,
    );
    let view = |app: &mut App| {
        let world = app.world_mut();
        let mut cameras = world.query_filtered::<View, With<crate::MainCamera>>();
        cameras.single(world).unwrap()
    };
    assert_eq!(view(&mut app), (true, false, false));
    let mut chosen = Surroundings {
        kind: SurroundingsKind::SoftBox,
        blur: 0.5,
        ..default()
    };
    set(&mut app, &chosen);
    assert_eq!(view(&mut app), (false, true, true));
    let visible = |app: &App| *app.world().get::<Visibility>(sun).unwrap();
    assert_eq!(visible(&app), Visibility::Hidden);
    chosen.background = false;
    chosen.rotation = 90.0;
    set(&mut app, &chosen);
    assert_eq!(view(&mut app), (false, false, true));
    let world = app.world_mut();
    let mut lit = world.query::<&EnvironmentMapLight>();
    let turned = lit.single(world).unwrap().rotation * Vec3::Z;
    assert!(turned.distance(Vec3::X) < 1.0e-5);
    chosen.kind = SurroundingsKind::Sky;
    set(&mut app, &chosen);
    assert_eq!(view(&mut app), (true, false, false));
    assert_eq!(visible(&app), Visibility::Inherited);
}

#[test]
fn colors_stay_exact_while_a_canvas_is_painted() {
    use bevy::core_pipeline::tonemapping::Tonemapping;
    let mut app = studio();
    app.init_resource::<crate::PaintMode>();
    let view = ViewSettings {
        tone: ToneMapping::AgX,
        ..default()
    };
    send(&mut app, LookCommand::SetView(view));
    let mut tones = |canvas: bool| {
        let mut paint = app.world_mut().resource_mut::<crate::PaintMode>();
        paint.active = canvas;
        paint.target = pentimento_ipc::PaintTarget::Canvas;
        app.update();
        let world = app.world_mut();
        let mut cameras = world.query_filtered::<&Tonemapping, With<crate::MainCamera>>();
        *cameras.single(world).unwrap()
    };
    assert_eq!(tones(false), Tonemapping::AgX);
    assert_eq!(tones(true), Tonemapping::None);
    assert_eq!(tones(false), Tonemapping::AgX);
}

#[test]
fn a_move_with_the_handles_is_undone() {
    let mut app = studio();
    let receiver = select(&mut app, "Receiver");
    let place = |app: &App| app.world().get::<Transform>(receiver).unwrap().translation;
    let before = place(&app);
    let mut gizmo = app.world_mut().resource_mut::<crate::GizmoState>();
    gizmo.original_transforms = vec![(receiver, Transform::from_translation(before))];
    gizmo.is_active = true;
    app.update();
    let mut transform = app.world_mut().get_mut::<Transform>(receiver).unwrap();
    transform.translation.x += 3.0;
    app.update();
    app.world_mut()
        .resource_mut::<crate::GizmoState>()
        .confirm();
    app.update();
    object(&mut app, SceneObjectCommand::Undo);
    assert_eq!(place(&app), before);
    object(&mut app, SceneObjectCommand::Redo);
    assert_eq!(place(&app), before + Vec3::X * 3.0);
}

#[test]
fn a_deleted_object_leaves_the_project_and_comes_back() {
    let folder = Folder::new();
    let mut app = studio();
    let receiver = select(&mut app, "Receiver");
    let objects = |app: &mut App| {
        let world = app.world_mut();
        world.query::<&Mesh3d>().iter(world).len()
    };
    let before = objects(&mut app);
    object(&mut app, SceneObjectCommand::Delete);
    assert_eq!(objects(&mut app), before - 1);
    assert_eq!(state(&mut app).selected, 0);
    let path = folder.0.join("less.pentimento");
    assert!(save(&mut app, &path));
    object(&mut app, SceneObjectCommand::Undo);
    assert_eq!(objects(&mut app), before);
    assert_eq!(named(&mut app, "Receiver"), receiver);
    assert_eq!(state(&mut app).selected, 1);
    let mut other = studio();
    assert!(open(&mut other, &path));
    assert_eq!(objects(&mut other), before - 1);
    // Opening another project forgets what could have come back.
    object(&mut app, SceneObjectCommand::Delete);
    assert!(open(&mut app, &path));
    assert!(app.world().get_entity(receiver).is_err());
}

#[cfg(all(feature = "mesh_painting", feature = "sculpting"))]
#[test]
fn editable_copy_keeps_the_original_and_bakes_color_under_paint() {
    let folder = Folder::new();
    let path = folder.0.join("copy.pentimento");
    let mut app = studio();
    app.init_resource::<crate::MeshPaintingResource>()
        .init_resource::<crate::MeshIdGenerator>();
    let original = select(&mut app, "Receiver");
    let world = app.world_mut();
    crate::add_object::restore_project_counter(world, 1);
    let mut mesh = Mesh::from(Rectangle::new(2., 2.));
    mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, vec![[0.5, 1., 0., 0.5]; 4]);
    mesh.insert_attribute(Mesh::ATTRIBUTE_UV_1, vec![[0., 0.]; 4]);
    let handle = world.resource_mut::<Assets<Mesh>>().add(mesh);
    world.entity_mut(original).insert(Mesh3d(handle));
    paint(&mut app, original);
    object(&mut app, SceneObjectCommand::EditableCopy);
    let copy = named(&mut app, "Receiver copy");
    assert!(crate::editable::protected(app.world(), original));
    assert!(!crate::editable::protected(app.world(), copy));
    let image = shown(&app, copy);
    assert_eq!(image[0], [255, 0, 0, 255]);
    assert_eq!(image[34], [188, 255, 0, 128]);
    object(&mut app, SceneObjectCommand::Undo);
    assert!(app.world().get::<Mesh3d>(copy).is_none());
    object(&mut app, SceneObjectCommand::Redo);
    assert_eq!(shown(&app, copy), image);
    assert!(save(&mut app, &path));
    let mut other = studio();
    assert!(open(&mut other, &path));
    let copy = named(&mut other, "Receiver copy");
    assert_eq!(shown(&other, copy), image);
    let original = named(&mut other, "Receiver");
    assert!(crate::editable::protected(other.world(), original));
}

#[cfg(feature = "mesh_painting")]
#[test]
fn copies_have_paint_of_their_own() {
    let mut app = studio();
    app.init_resource::<crate::MeshPaintingResource>()
        .init_resource::<crate::MeshIdGenerator>();
    let original = select(&mut app, "Receiver");
    paint(&mut app, original);
    object(&mut app, SceneObjectCommand::Duplicate);
    let world = app.world_mut();
    let copy = world
        .query_filtered::<Entity, With<crate::Selected>>()
        .single(world)
        .unwrap();
    assert_ne!(copy, original);
    let id = |app: &App, e| app.world().get::<crate::PaintableMesh>(e).unwrap().mesh_id;
    assert_ne!(id(&app, original), id(&app, copy));
    assert_eq!(shown(&app, copy), shown(&app, original));
    assert_eq!(shown(&app, copy)[0], [255, 0, 0, 255]);
    assert_ne!(
        material(&app, copy).base_color_texture,
        material(&app, original).base_color_texture
    );
    let place = |app: &App, e| app.world().get::<Transform>(e).unwrap().translation;
    assert!(place(&app, copy).x > place(&app, original).x + 0.1);
}

#[cfg(feature = "mesh_painting")]
#[test]
fn the_material_changes_below_the_paint() {
    let folder = Folder::new();
    let mut app = studio();
    app.init_resource::<crate::MeshPaintingResource>()
        .init_resource::<crate::MeshIdGenerator>()
        .add_systems(Update, crate::mesh_painting_system::upload_mesh_dirty_tiles);
    let receiver = select(&mut app, "Receiver");
    paint(&mut app, receiver);
    let mut values = state(&mut app).material.unwrap().material;
    values.color = [0.0, 0.0, 1.0];
    values.roughness = 0.25;
    values.clearcoat = 1.0;
    values.optics = pentimento_ipc::Optics {
        smoke: Some(pentimento_ipc::Smoke {
            seed: 7,
            ..Default::default()
        }),
        hair: Some(pentimento_ipc::Hair {
            curl: 0.5,
            ..Default::default()
        }),
        stretch: 0.5,
        stretch_angle: 90.0,
        film: 300.0,
        ior: 2.0,
        dispersion: 1.5,
        ..Default::default()
    };
    send(&mut app, LookCommand::SetMaterial(values.clone()));
    app.update();
    let texels = shown(&app, receiver);
    assert_eq!(
        (texels[0], texels[63]),
        ([255, 0, 0, 255], [0, 0, 255, 255])
    );
    assert_eq!(material(&app, receiver).base_color, Color::WHITE);
    assert_eq!(material(&app, receiver).perceptual_roughness, 0.25);
    assert_eq!(state(&mut app).material.unwrap().material, values);
    let path = folder.0.join("material.pentimento");
    assert!(save(&mut app, &path));
    object(&mut app, SceneObjectCommand::Undo);
    app.update();
    assert_eq!(shown(&app, receiver)[63], [255, 255, 255, 255]);

    let mut other = studio();
    assert!(open(&mut other, &path));
    let receiver = select(&mut other, "Receiver");
    assert_eq!(shown(&other, receiver), texels);
    let opened = state(&mut other).material.unwrap().material;
    assert!(
        opened
            .color
            .iter()
            .zip(values.color)
            .all(|(a, b)| (a - b).abs() < 1.0e-4)
    );
    assert_eq!(opened.clearcoat, 1.0);
    assert_eq!(opened.optics, values.optics);
    // Ordinary values leave nothing behind.
    let ordinary = pentimento_ipc::ObjectMaterial {
        optics: Default::default(),
        ..opened
    };
    send(&mut other, LookCommand::SetMaterial(ordinary));
    assert!(
        !other
            .world()
            .entity(receiver)
            .contains::<crate::waves::Waves>()
    );
    object(&mut other, SceneObjectCommand::Undo);
    assert_eq!(
        state(&mut other).material.unwrap().material.optics,
        values.optics
    );
    object(&mut other, SceneObjectCommand::Duplicate);
    assert_eq!(
        state(&mut other).material.unwrap().material.optics,
        values.optics
    );
}

/// The editor as it is with a renderer whose shaders know how light spreads.
#[cfg(feature = "mesh_painting")]
fn shading_studio() -> App {
    let mut app = studio();
    app.init_resource::<crate::MeshPaintingResource>()
        .init_resource::<crate::MeshIdGenerator>()
        .init_resource::<crate::surface_shading::MadeShading>()
        .insert_resource(crate::surface_shading::Abilities {
            scatters: true,
            ..default()
        })
        .add_systems(
            Update,
            (
                crate::surface_shading::show_shading,
                crate::mesh_painting_system::upload_mesh_dirty_tiles,
            )
                .chain(),
        );
    app
}

/// A graph with one node that is a whole surface.
#[cfg(feature = "mesh_painting")]
fn surface(kind: &str, values: serde_json::Value) -> serde_json::Value {
    serde_json::json!({
        "nodes": [
            { "id": 1, "kind": "Material" },
            { "id": 2, "kind": kind, "values": values },
        ],
        "links": [{ "from": 2, "output": "surface", "to": 1, "input": "surface" }],
    })
}
#[cfg(feature = "mesh_painting")]
fn set_surface(app: &mut App, graph: Option<serde_json::Value>, edit: u32) {
    send(
        app,
        LookCommand::SetSurface {
            owner: None,
            graph,
            edit,
        },
    );
    app.update();
}
/// Whether light spreads below an object, and then whether it shines through thin parts,
/// as the material tells the shaders.
#[cfg(feature = "mesh_painting")]
fn spreads(app: &App, entity: Entity) -> Option<bool> {
    crate::surface_shading::scatters(material(app, entity))
}

#[cfg(feature = "mesh_painting")]
#[test]
fn an_object_made_of_nodes_is_undone_copied_saved_and_opened() {
    let folder = Folder::new();
    let mut app = shading_studio();
    let receiver = select(&mut app, "Receiver");
    let plain = state(&mut app).material.unwrap();
    assert!(plain.surface.is_none());
    let skin = serde_json::json!({ "color": [1.0, 0.0, 0.0], "roughness": 0.25, "reach": 2.0 });
    set_surface(&mut app, Some(surface("SkinSurface", skin)), 1);

    assert_eq!(spreads(&app, receiver), Some(true));
    let now = state(&mut app).material.unwrap();
    assert_eq!(now.surface.as_ref().unwrap().edit, 1);
    let [red, green, blue] = now.material.color;
    assert!(red > 0.999 && (green, blue) == (0.0, 0.0));
    assert_eq!(now.material.roughness, 0.25);
    assert!(material(&app, receiver).depth_map.is_none(), "it is even");
    // What the nodes decide stays, and the rest is free.
    let mut other = now.material.clone();
    (other.roughness, other.clearcoat) = (0.9, 1.0);
    send(&mut app, LookCommand::SetMaterial(other));
    let both = state(&mut app).material.unwrap().material;
    assert_eq!((both.roughness, both.clearcoat), (0.25, 1.0));

    let path = folder.0.join("skin.pentimento");
    assert!(save(&mut app, &path));
    object(&mut app, SceneObjectCommand::Duplicate);
    app.update();
    let world = app.world_mut();
    let copy = world
        .query_filtered::<Entity, With<crate::Selected>>()
        .single(world)
        .unwrap();
    assert_ne!(copy, receiver);
    assert_eq!(spreads(&app, copy), Some(true));

    // The copy has the same name.
    crate::selection::clear(app.world_mut());
    crate::selection::add(app.world_mut(), receiver);
    set_surface(&mut app, None, 2);
    let bare = state(&mut app).material.unwrap();
    assert!(bare.surface.is_none());
    assert_eq!(bare.material, both, "the looks stay");
    assert_eq!(spreads(&app, receiver), None);
    assert_eq!(spreads(&app, copy), Some(true));
    object(&mut app, SceneObjectCommand::Undo);
    app.update();
    assert_eq!(spreads(&app, receiver), Some(true));
    let again = state(&mut app).material.unwrap();
    assert_eq!(again.surface.unwrap().graph, now.surface.unwrap().graph);
    object(&mut app, SceneObjectCommand::Redo);
    app.update();
    assert_eq!(spreads(&app, receiver), None);

    let mut other = shading_studio();
    assert!(open(&mut other, &path));
    other.update();
    let receiver = select(&mut other, "Receiver");
    assert_eq!(spreads(&other, receiver), Some(true));
    let opened = state(&mut other).material.unwrap();
    assert_eq!(opened.material.roughness, 0.25);
    assert!(opened.surface.is_some());
}

#[cfg(feature = "mesh_painting")]
#[test]
fn an_object_refuses_nodes_that_differ_from_place_to_place() {
    let mut app = shading_studio();
    let receiver = select(&mut app, "Receiver");
    let mut graph = surface("SkinSurface", serde_json::json!({}));
    set_surface(&mut app, Some(graph.clone()), 1);
    let nodes = graph["nodes"].as_array_mut().unwrap();
    nodes.push(serde_json::json!({ "id": 3, "kind": "Noise" }));
    let links = graph["links"].as_array_mut().unwrap();
    links.push(serde_json::json!({ "from": 3, "output": "value", "to": 2, "input": "amount" }));
    let edit = 2;
    let graph = Some(graph);
    let why = refusal(
        &mut app,
        LookCommand::SetSurface {
            owner: None,
            graph,
            edit,
        },
    );
    assert!(why.contains("switch to Paint"), "{why}");
    // The number comes back with the graph that stays.
    let kept = state(&mut app).material.unwrap().surface.unwrap();
    assert_eq!(kept.edit, 2);
    assert_eq!(kept.graph["nodes"].as_array().unwrap().len(), 2);
    app.update();
    assert_eq!(spreads(&app, receiver), Some(true));

    let nonsense = Some(serde_json::json!({ "nodes": [] }));
    let command = LookCommand::SetSurface {
        owner: None,
        graph: nonsense,
        edit: 3,
    };
    assert!(!refusal(&mut app, command).is_empty());
}

#[cfg(feature = "mesh_painting")]
#[test]
fn paint_lies_on_skin_that_scatters_below_it() {
    let folder = Folder::new();
    let mut app = shading_studio();
    let receiver = select(&mut app, "Receiver");
    set_surface(
        &mut app,
        Some(surface("SkinSurface", serde_json::json!({}))),
        1,
    );
    paint(&mut app, receiver);
    app.update();
    // Paint that says nothing about shading leaves it as it is, without a texture.
    let shown = material(&app, receiver);
    assert_eq!(spreads(&app, receiver), Some(true));
    assert!(shown.depth_map.is_none());
    let path = folder.0.join("painted-skin.pentimento");
    assert!(save(&mut app, &path));
    let mut other = shading_studio();
    assert!(open(&mut other, &path));
    other.update();
    let receiver = select(&mut other, "Receiver");
    assert_eq!(spreads(&other, receiver), Some(true));
    assert_eq!(
        crate::object_material::read(other.world(), receiver)
            .unwrap()
            .values
            .color,
        state(&mut other).material.unwrap().material.color
    );
}

#[cfg(feature = "mesh_painting")]
#[test]
fn delayed_graph_edits_cannot_land_on_another_object_with_the_same_name() {
    let mut app = shading_studio();
    select(&mut app, "Receiver");
    let owner = state(&mut app).material.unwrap().owner.unwrap();
    let graph = surface("SkinSurface", serde_json::json!({}));
    object(&mut app, SceneObjectCommand::Duplicate);
    app.update();
    let world = app.world_mut();
    let copy = world
        .query_filtered::<Entity, With<crate::Selected>>()
        .single(world)
        .unwrap();
    world.entity_mut(copy).insert(Name::new("Receiver"));
    let next = state(&mut app).material.unwrap();
    assert_eq!(next.name, "Receiver");
    assert_ne!(next.owner.as_ref(), Some(&owner));
    let why = refusal(
        &mut app,
        LookCommand::SetSurface {
            owner: Some(owner),
            graph: Some(graph.clone()),
            edit: 1,
        },
    );
    assert!(why.contains("Selection changed"), "{why}");
    assert_eq!(state(&mut app).material.unwrap(), next);
    send(
        &mut app,
        LookCommand::SetSurface {
            owner: next.owner,
            graph: Some(graph),
            edit: 2,
        },
    );
    assert_eq!(state(&mut app).material.unwrap().surface.unwrap().edit, 2);
}

#[test]
fn rapid_grid_edits_keep_independent_controls_in_one_frame() {
    use pentimento_ipc::{BounceChange::*, BounceSettings};
    let mut app = studio();
    let before = state(&mut app).bounce;
    for change in [Enabled(true), Resolution(24), Rays(96), Strength(3.5)] {
        dispatch(app.world_mut(), &LookCommand::AdjustBounce(change));
    }
    let after = BounceSettings {
        enabled: true,
        resolution: 24,
        rays: 96,
        strength: 3.5,
        ..before
    };
    assert_eq!(state(&mut app).bounce, after);
    refusal(&mut app, LookCommand::AdjustBounce(Resolution(1)));
    assert_eq!(state(&mut app).bounce, after);
    object(&mut app, SceneObjectCommand::Undo);
    assert_eq!(state(&mut app).bounce, before);
    object(&mut app, SceneObjectCommand::Redo);
    assert_eq!(state(&mut app).bounce, after);
}

#[test]
fn object_keys_accept_only_admitted_shortcuts_in_their_original_order() {
    use crate::frontend_input::native_press;
    use pentimento_ipc::Modifiers;
    let mut app = studio();
    app.init_resource::<ButtonInput<KeyCode>>();
    let receiver = select(&mut app, "Receiver");
    let objects = |app: &mut App| {
        let world = app.world_mut();
        world.query::<&Mesh3d>().iter(world).len()
    };
    let before = objects(&mut app);
    let mut native = crate::FrontendSceneKeyboardInput::default();
    native.begin_frame(crate::project_generation(app.world()), true);
    // Delete went to a text field after a fresh click in the dock.
    app.world_mut().insert_resource(native);
    app.world_mut()
        .resource_mut::<ButtonInput<KeyCode>>()
        .press(KeyCode::Delete);
    app.update();
    assert_eq!(objects(&mut app), before);
    assert!(app.world().get::<crate::Selected>(receiver).is_some());
    // Duplicate, delete the copy, undo the deletion, all before redraw.
    let undo = || {
        (
            KeyCode::KeyZ,
            Modifiers {
                ctrl: true,
                ..default()
            },
        )
    };
    native_press(
        &mut app,
        &[
            (
                KeyCode::KeyD,
                Modifiers {
                    shift: true,
                    ..default()
                },
            ),
            (KeyCode::Delete, default()),
            undo(),
        ],
    );
    assert_eq!(objects(&mut app), before + 1);
    native_press(&mut app, &[undo()]);
    assert_eq!(objects(&mut app), before);
    assert!(app.world().get::<crate::Selected>(receiver).is_some());
}
