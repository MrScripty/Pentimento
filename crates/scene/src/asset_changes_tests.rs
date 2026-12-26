//! Pictures that something else changed are found just as by comparing them all in every
//! frame in which any picture changed.

use crate::asset_changes::{Changes, drop_unused, listen};
use crate::mesh_painting_system::{sync_mesh_paint_owners, upload_mesh_dirty_tiles};
use crate::*;
use bevy::asset::{AssetTrackingSystems, RenderAssetUsages};
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use painting::MeshStorageMode;
use painting::uv_layers::UvLayerOp;

const ID: u32 = 7;

/// When in a frame something outside of painting acts.
#[derive(Clone, Copy, Debug, PartialEq)]
enum When {
    BetweenFrames,
    BeforeTheCheck,
    AfterTheUpload,
    AfterTheMessages,
}
const TIMES: [When; 4] = [
    When::BetweenFrames,
    When::BeforeTheCheck,
    When::AfterTheUpload,
    When::AfterTheMessages,
];

type Act = fn(&mut World, Entity);

#[derive(Resource, Default)]
struct Plan(Option<(When, Act, Entity)>);

fn act(at: When) -> impl Fn(&mut World) {
    move |world| {
        let plan = world.resource::<Plan>().0;
        if let Some((_, act, object)) = plan.filter(|(when, ..)| *when == at) {
            world.resource_mut::<Plan>().0 = None;
            act(world, object);
        }
    }
}

fn picture(shade: u8) -> Image {
    Image::new_fill(
        Extent3d {
            width: 64,
            height: 64,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        &[shade, 90, 40, 255],
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::default(),
    )
}

/// An object with a texture of its own that is painted on. `always` compares after any
/// change, whatever the messages say.
fn painted(layered: bool, always: bool) -> (App, Entity) {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, AssetPlugin::default()))
        .init_asset::<Mesh>()
        .init_asset::<Image>()
        .init_asset::<StandardMaterial>()
        .init_resource::<Plan>()
        .add_message::<MeshPaintEvent>()
        .add_plugins(MeshPaintingSystemPlugin)
        .add_systems(
            Update,
            (
                act(When::BeforeTheCheck).before(sync_mesh_paint_owners),
                act(When::AfterTheUpload).after(upload_mesh_dirty_tiles),
            ),
        )
        .add_systems(
            PostUpdate,
            act(When::AfterTheMessages).after(listen::<Image>),
        );
    if always {
        let doubt = |mut changes: ResMut<Changes<Image>>| changes.doubt();
        app.add_systems(PreUpdate, doubt.after(drop_unused::<Image>))
            .add_systems(PreUpdate, doubt.after(AssetTrackingSystems))
            .add_systems(PostUpdate, doubt.after(listen::<Image>));
    }
    let world = app.world_mut();
    let own = world.resource_mut::<Assets<Image>>().add(picture(200));
    let material = StandardMaterial {
        base_color_texture: Some(own),
        ..default()
    };
    let material = world
        .resource_mut::<Assets<StandardMaterial>>()
        .add(material);
    let mesh = world
        .resource_mut::<Assets<Mesh>>()
        .add(Cuboid::from_length(1.0));
    let storage_mode = MeshStorageMode::UvAtlas {
        resolution: (64, 64),
    };
    let object = world
        .spawn((
            Mesh3d(mesh),
            MeshMaterial3d(material),
            GlobalTransform::IDENTITY,
            PaintableMesh {
                mesh_id: ID,
                storage_mode,
            },
        ))
        .id();
    app.update();
    app.update();
    if layered {
        crate::uv_layer_scene::enable(app.world_mut(), object).unwrap();
    } else {
        let mut painting = app.world_mut().resource_mut::<MeshPaintingResource>();
        let atlas = &mut painting.get_uv_surface_mut(ID).unwrap().atlas;
        atlas.surface_mut().pixels_mut().fill([1.0, 0.0, 0.0, 1.0]);
        atlas.mark_region_dirty(0, 0, 64, 64);
    }
    (0..3).for_each(|_| app.update());
    assert!(!conflict(&app));
    (app, object)
}

fn conflict(app: &App) -> bool {
    let painting = app.world().resource::<MeshPaintingResource>();
    painting.history_conflicted(ID)
}
fn shown(world: &World, object: Entity) -> Handle<Image> {
    let texture = world.get::<MeshPaintTexture>(object).unwrap();
    texture.image_handle.clone()
}
fn original(world: &World, object: Entity) -> Handle<Image> {
    let texture = world.get::<MeshPaintTexture>(object).unwrap();
    texture.original_texture.clone().unwrap()
}
fn change_a_byte(world: &mut World, handle: &Handle<Image>) {
    let mut images = world.resource_mut::<Assets<Image>>();
    let mut image = images.get_mut(handle).unwrap();
    image.data.as_mut().unwrap()[64 * 4 * 33 + 5] ^= 1;
}
fn change_opacity(world: &mut World) {
    let mut painting = world.resource_mut::<MeshPaintingResource>();
    painting
        .edit_uv_layer(ID, UvLayerOp::Opacity(0, 0.5))
        .unwrap();
}

/// What may happen to pictures, and whether it is an outside change of the paint.
const ACTS: [(&str, Act, bool); 9] = [
    ("nothing", |_, _| {}, false),
    (
        "the shown picture is edited",
        |world, object| change_a_byte(world, &shown(world, object)),
        true,
    ),
    (
        "the object's own picture is edited",
        |world, object| change_a_byte(world, &original(world, object)),
        true,
    ),
    (
        "the shown picture is replaced",
        |world, object| {
            let id = shown(world, object).id();
            let mut images = world.resource_mut::<Assets<Image>>();
            images.insert(id, picture(1)).unwrap();
        },
        true,
    ),
    (
        "the shown picture is removed",
        |world, object| {
            let id = shown(world, object).id();
            world.resource_mut::<Assets<Image>>().remove(id);
        },
        true,
    ),
    (
        "the object's own picture is removed",
        |world, object| {
            let id = original(world, object).id();
            world.resource_mut::<Assets<Image>>().remove(id);
        },
        true,
    ),
    (
        "another picture comes and goes",
        |world, _| {
            let mut images = world.resource_mut::<Assets<Image>>();
            let other = images.add(picture(3));
            images.get_mut(&other).unwrap().data = None;
        },
        false,
    ),
    (
        "another picture is edited, then the shown one",
        |world, object| {
            let shown = shown(world, object);
            let mut images = world.resource_mut::<Assets<Image>>();
            images.add(picture(3));
            change_a_byte(world, &shown);
        },
        true,
    ),
    (
        "an edit is taken back",
        |world, object| {
            let shown = shown(world, object);
            change_a_byte(world, &shown);
            change_a_byte(world, &shown);
        },
        false,
    ),
];

#[test]
fn outside_changes_are_found_when_comparing_everything_finds_them() {
    for layered in [true, false] {
        let mut conflicts = 0;
        for (name, act, is_conflict) in ACTS {
            for when in TIMES {
                let found: [Vec<bool>; 2] = [false, true].map(|always| {
                    let (mut app, object) = painted(layered, always);
                    app.world_mut().resource_mut::<Plan>().0 = Some((when, act, object));
                    self::act(When::BetweenFrames)(app.world_mut());
                    (0..4).map(|_| (app.update(), conflict(&app)).1).collect()
                });
                assert_eq!(found[0], found[1], "{name}, {when:?}, layered: {layered}");
                assert!(!layered || found[0][3] == is_conflict, "{name}, {when:?}");
                conflicts += usize::from(found[0][3]);
            }
        }
        assert!(conflicts > 0, "layered: {layered}");
    }
}

#[test]
fn an_outside_change_in_a_frame_with_new_paint_is_found() {
    let edit: Act = |world, object| change_a_byte(world, &shown(world, object));
    for when in TIMES {
        let found = [false, true].map(|always| {
            let (mut app, object) = painted(true, always);
            app.world_mut().resource_mut::<Plan>().0 = Some((when, edit, object));
            self::act(When::BetweenFrames)(app.world_mut());
            change_opacity(app.world_mut());
            let frames = (0..4).map(|_| (app.update(), conflict(&app)).1);
            frames.collect::<Vec<bool>>()
        });
        assert_eq!(found[0], found[1], "{when:?}");
        assert!(found[0][3], "{when:?}");
    }
}

#[test]
fn undo_refuses_pictures_that_something_else_changed() {
    for always in [false, true] {
        let (mut app, object) = painted(true, always);
        change_opacity(app.world_mut());
        app.update();
        let picture = shown(app.world(), object);
        change_a_byte(app.world_mut(), &picture);
        assert!(!undo_mesh_paint(app.world_mut(), object));
        let (mut app, object) = painted(true, always);
        change_opacity(app.world_mut());
        app.update();
        assert!(undo_mesh_paint(app.world_mut(), object));
        (0..3).for_each(|_| app.update());
        assert!(!conflict(&app));
        let picture = shown(app.world(), object);
        change_a_byte(app.world_mut(), &picture);
        app.update();
        assert!(conflict(&app));
    }
}

#[test]
fn neither_paint_nor_other_pictures_make_an_object_worth_a_look() {
    let (mut app, object) = painted(true, false);
    app.add_systems(
        Update,
        (move |world: &World| {
            let changes = world.resource::<Changes<Image>>();
            let tick = world.resource_ref::<Assets<Image>>().last_changed();
            assert!(changes.are_told(tick));
            assert!(!changes.contains(shown(world, object).id()));
        })
        .before(sync_mesh_paint_owners),
    );
    for _ in 0..3 {
        change_opacity(app.world_mut());
        app.world_mut().resource_mut::<Plan>().0 = Some((When::AfterTheUpload, ACTS[6].1, object));
        app.update();
        app.update();
    }
    assert!(!conflict(&app));
}

/// Whether painting may start, found out the usual way and by comparing everything.
fn may_paint(app: &mut App, object: Entity) -> bool {
    let world = app.world_mut();
    let material = &world.get::<MeshMaterial3d<StandardMaterial>>(object);
    let material = world
        .resource::<Assets<StandardMaterial>>()
        .get(&material.unwrap().0);
    let is_same = crate::uv_layer_scene::validate_display(world, object, material.unwrap()).is_ok();
    let painting = world.resource::<MeshPaintingResource>();
    let expected = is_same && !painting.history_conflicted(ID);
    let found = crate::direct_uv_tool::admitted(world, object);
    assert_eq!(found, expected);
    found
}

#[test]
fn painting_starts_only_if_comparing_everything_allows_it() {
    let edit_pixels: Act = |world, _| {
        let mut painting = world.resource_mut::<MeshPaintingResource>();
        let atlas = &mut painting.get_uv_surface_mut(ID).unwrap().atlas;
        atlas.surface_mut().pixels_mut()[70][1] += 0.25;
    };
    let edit_pixels = ("the pixels of the layer are edited", edit_pixels, true);
    for (name, act, is_refused) in ACTS.into_iter().chain([edit_pixels]) {
        for when in TIMES {
            let (mut app, object) = painted(true, false);
            assert!(may_paint(&mut app, object));
            let is_known = crate::mesh_painting_system::is_known;
            assert!(is_known(app.world(), object, ID));
            app.world_mut().resource_mut::<Plan>().0 = Some((when, act, object));
            self::act(When::BetweenFrames)(app.world_mut());
            let mut found = may_paint(&mut app, object);
            for _ in 0..4 {
                app.update();
                found = may_paint(&mut app, object);
            }
            assert_eq!(found, !is_refused, "{name}, {when:?}");
        }
    }
}

#[test]
fn a_mesh_that_cannot_be_saved_takes_no_paint() {
    let (mut app, object) = painted(true, false);
    assert!(may_paint(&mut app, object));
    let mesh = app.world().get::<Mesh3d>(object).unwrap().0.clone();
    {
        let mut meshes = app.world_mut().resource_mut::<Assets<Mesh>>();
        let mut mesh = meshes.get_mut(&mesh).unwrap();
        let count = mesh.count_vertices();
        // The surface that paint lies on does not read these.
        mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, vec![[f32::NAN; 4]; count]);
    }
    for _ in 0..3 {
        assert!(!crate::direct_uv_tool::admitted(app.world_mut(), object));
        app.update();
    }
}

/// Paint on the usual object, save it, open it again and return what was opened.
#[cfg(feature = "selection")]
fn opened(always: bool) -> (App, Entity) {
    use pentimento_ipc::{EditMode, ProjectCommand, UiToBevy};
    let mut studio = crate::paint_workflow_tests::Studio::new();
    if always {
        let doubt = |mut changes: ResMut<Changes<Image>>| changes.doubt();
        studio.app.add_systems(PreUpdate, doubt);
        studio.app.add_systems(Update, doubt);
        studio.app.add_systems(PostUpdate, doubt);
    }
    studio.send(UiToBevy::SetEditMode {
        mode: EditMode::Paint,
    });
    studio.settle();
    studio.drag(500.);
    let name = format!("pentimento-pictures-{}-{always}", std::process::id());
    let folder = std::env::temp_dir().join(name);
    std::fs::create_dir_all(&folder).unwrap();
    let path = folder.join("a.pentimento.json").display().to_string();
    let save = ProjectCommand::Save { path: path.clone() };
    studio.succeeded(save).unwrap();
    // These frames see the pictures of both scenes come and go.
    studio.succeeded(ProjectCommand::Open { path }).unwrap();
    std::fs::remove_dir_all(&folder).unwrap();
    let mut app = studio.app;
    let mut objects = app
        .world_mut()
        .query_filtered::<Entity, With<PaintableMesh>>();
    let object = objects.single(app.world()).unwrap();
    (app, object)
}

#[cfg(feature = "selection")]
#[test]
fn an_outside_change_after_opening_a_project_is_found() {
    let acts: [(Act, bool); 2] = [
        (|_, _| {}, false),
        (
            |world, object| change_a_byte(world, &shown(world, object)),
            true,
        ),
    ];
    for (act, is_conflict) in acts {
        // As soon as the object has its pictures, and once everything is at rest.
        for frames in [1, 2, 5] {
            let found = [false, true].map(|always| {
                let (mut app, object) = opened(always);
                (0..frames).for_each(|_| app.update());
                act(app.world_mut(), object);
                (0..4).for_each(|_| app.update());
                let id = app.world().get::<PaintableMesh>(object).unwrap().mesh_id;
                let painting = app.world().resource::<MeshPaintingResource>();
                painting.history_conflicted(id)
            });
            assert_eq!(found, [is_conflict; 2], "after {frames} frames");
        }
    }
}
