//! Painted height through the commands that interfaces send.

mod export;

use super::*;
use crate::paint_workflow_tests::Studio;
use crate::sculpt_mode::SculptingData;
use crate::{SculptEvent, Selected};
use bevy::input::ButtonState;
use bevy::input::mouse::MouseButtonInput;
use bevy::mesh::VertexAttributeValues;
use bevy::window::{CursorMoved, WindowEvent};
use pentimento_ipc::{
    EditMode, LiveLayerCommand, PaintCommand, PaintMaterial, PaintedHeightView, ProjectCommand,
    SculptCommand, SculptOperation, UiToBevy, UvLayerCommand,
};
use std::collections::HashMap;

/// Front of the object, and how far a stroke of these tests raises it.
pub(super) const FRONT: f32 = 0.75;
pub(super) const RAISED: f32 = 0.1;
const RED: [u8; 4] = [255, 0, 0, 255];
const WHITE: [u8; 4] = [255; 4];

pub(super) fn studio(mesh: Option<Mesh>) -> Studio {
    let mut s = Studio::new();
    s.app.add_plugins(PaintedHeightPlugin);
    crate::sculpt_mode::headless(&mut s.app);
    if let Some(mesh) = mesh {
        let mesh = s.app.world_mut().resource_mut::<Assets<Mesh>>().add(mesh);
        s.app.world_mut().entity_mut(s.cube).insert(Mesh3d(mesh));
    }
    s.app.world_mut().entity_mut(s.cube).insert(Selected);
    s
}

/// A ball that is closed to the last bit. Its seam and its poles are not as they come.
pub(super) fn ball(sectors: u32) -> Mesh {
    let mut mesh = Sphere::new(FRONT).mesh().uv(sectors, sectors / 2);
    let Some(VertexAttributeValues::Float32x3(positions)) =
        mesh.attribute_mut(Mesh::ATTRIBUTE_POSITION)
    else {
        panic!("no positions");
    };
    let mut known: HashMap<[i32; 3], [f32; 3]> = HashMap::new();
    for at in positions {
        let place = at.map(|v| (v * 1e5).round() as i32);
        *at = *known.entry(place).or_insert(*at);
    }
    mesh
}

/// A red stroke across the middle of the front, ten centimetres high.
pub(super) fn paint(s: &mut Studio) {
    enter(s, EditMode::Paint);
    s.paint(PaintCommand::SetBrushSize { size: 30. });
    s.paint(PaintCommand::SetBrushHardness { hardness: 1. });
    s.paint(PaintCommand::SetBrushColor {
        color: [1., 0., 0., 1.],
    });
    s.paint(PaintCommand::SetMaterial {
        material: PaintMaterial {
            height: Some(RAISED * 100.0),
            ..default()
        },
    });
    s.drag(500.);
}

pub(super) fn painted(mesh: Option<Mesh>) -> Studio {
    let mut s = studio(mesh);
    paint(&mut s);
    s
}

pub(super) fn enter(s: &mut Studio, mode: EditMode) {
    s.send(UiToBevy::SetEditMode { mode });
    s.settle();
}

/// What the last command was refused with.
pub(super) fn refusal(s: &mut Studio, command: PaintedHeightCommand) -> Option<String> {
    let outbound = |s: &mut Studio| {
        let mut outbound = s.app.world_mut().resource_mut::<OutboundUiMessages>();
        outbound.drain()
    };
    outbound(s);
    s.send(UiToBevy::PaintedHeight(command));
    finish(s);
    outbound(s).into_iter().find_map(|message| match message {
        BevyToUi::Error { message, .. } => Some(message),
        _ => None,
    })
}

pub(super) fn send(s: &mut Studio, command: PaintedHeightCommand) {
    assert_eq!(refusal(s, command), None, "{command:?}");
}

/// Run until nothing is being worked out, with a bound on the time.
pub(super) fn finish(s: &mut Studio) {
    let started = std::time::Instant::now();
    // The end of one work can begin another in the frames after it.
    let mut quiet = 0;
    while quiet < 4 {
        s.app.update();
        let world = s.app.world();
        let displaced = world.get::<Displaced>(s.cube);
        let data = world.resource::<SculptingData>();
        let id = world.get::<PaintableMesh>(s.cube).map(|p| p.mesh_id);
        let busy = bake::busy(world, s.cube).is_some()
            || crate::sculpt_mode::is_changing(world)
            || displaced.is_some_and(Displaced::is_making)
            || data.height.is_working()
            || id.is_some_and(|id| crate::live_layers::settled(world, id, |_, _| true).is_err());
        quiet = if busy { 0 } else { quiet + 1 };
        assert!(started.elapsed().as_secs() < 120, "it hangs");
        std::thread::sleep(std::time::Duration::from_millis(busy.into()));
    }
}

pub(super) fn view(view: PaintedHeightView, amount: f32) -> PaintedHeightCommand {
    PaintedHeightCommand::Set(PaintedHeightSettings {
        view,
        amount,
        finer: true,
    })
}

/// Triangles on screen, whoever shows them.
pub(super) fn seen_triangles(s: &mut Studio) -> Vec<[Vec3; 3]> {
    let cube = s.cube;
    let world = s.app.world_mut();
    let mut pieces = world.query_filtered::<&Mesh3d, With<HeightPiece>>();
    let mut handles: Vec<_> = pieces.iter(world).map(|mesh| mesh.0.clone()).collect();
    let data = world.resource::<SculptingData>();
    handles.extend(data.display.meshes().cloned());
    if handles.is_empty() {
        handles.push(world.get::<Mesh3d>(cube).unwrap().0.clone());
    }
    let meshes = world.resource::<Assets<Mesh>>();
    let of = |handle: &Handle<Mesh>| triangles_of(meshes.get(handle).unwrap());
    handles.iter().flat_map(of).collect()
}

fn triangles_of(mesh: &Mesh) -> Vec<[Vec3; 3]> {
    let Some(VertexAttributeValues::Float32x3(at)) = mesh.attribute(Mesh::ATTRIBUTE_POSITION)
    else {
        panic!("no positions");
    };
    let indices: Vec<usize> = mesh.indices().unwrap().iter().collect();
    let corners = indices.as_chunks::<3>().0.iter();
    corners.map(|t| t.map(|i| Vec3::from(at[i]))).collect()
}

/// Every edge has a neighbour that runs the other way between exactly the same places.
pub(super) fn assert_closed(triangles: &[[Vec3; 3]]) {
    let mut edges: HashMap<[[u32; 3]; 2], i32> = HashMap::new();
    // Zero has two signs.
    let key = |at: Vec3| (at + 0.0).to_array().map(|v| (v + 0.0).to_bits());
    for t in triangles {
        for i in 0..3 {
            let [a, b] = [key(t[i]), key(t[(i + 1) % 3])];
            if a != b {
                *edges.entry([a, b]).or_default() += 1;
                *edges.entry([b, a]).or_default() -= 1;
            }
        }
    }
    let open = edges.values().filter(|n| **n != 0).count();
    assert_eq!(open, 0, "of {}", edges.len());
}

/// How far the surface reaches to the front in the middle of the stroke.
pub(super) fn front(triangles: &[[Vec3; 3]]) -> f32 {
    depths(triangles).fold(f32::NEG_INFINITY, f32::max)
}

/// Where a line from the front through the middle crosses the front half.
fn depths(triangles: &[[Vec3; 3]]) -> impl Iterator<Item = f32> {
    let at = Vec2::new(0.0031, 0.0017);
    triangles.iter().filter_map(move |t| {
        let [a, b, c] = t.map(|corner| corner.truncate() - at);
        let parts = Vec3::new(b.perp_dot(c), c.perp_dot(a), a.perp_dot(b));
        let whole = parts.element_sum();
        let weights = parts / whole;
        let depth = t[0].z * weights.x + t[1].z * weights.y + t[2].z * weights.z;
        (whole != 0.0 && weights.min_element() >= 0.0 && depth > 0.0).then_some(depth)
    })
}

fn seen_front(s: &mut Studio) -> f32 {
    front(&seen_triangles(s))
}

/// The object's own geometry, as files hold it.
pub(super) fn own(s: &Studio) -> Vec<[Vec3; 3]> {
    let world = s.app.world();
    let mesh = &world.get::<Mesh3d>(s.cube).unwrap().0;
    triangles_of(world.resource::<Assets<Mesh>>().get(mesh).unwrap())
}

pub(super) fn assert_near(value: f32, wanted: f32) {
    assert!((value - wanted).abs() < 2e-3, "{value} instead of {wanted}");
}

pub(super) fn height_left(s: &Studio) -> bool {
    let world = s.app.world();
    let id = world.get::<PaintableMesh>(s.cube).unwrap().mesh_id;
    let painting = world.resource::<MeshPaintingResource>();
    painting.uv_layers(id).unwrap().document().has_height()
}

fn relief_is_shown(s: &Studio) -> bool {
    let relief = s.app.world().get::<PaintedRelief>(s.cube);
    relief.is_some_and(|r| r.bound)
}

fn scene_step(s: &mut Studio, redo: bool) {
    let world = s.app.world_mut();
    assert!(match redo {
        true => crate::look::redo(world),
        false => crate::look::undo(world),
    });
    finish(s);
}

#[test]
fn displacing_moves_what_is_shown_and_nothing_else() {
    // Few vertices with 16-bit indices, and many with 32-bit ones.
    for mesh in [None, Some(ball(48)), Some(ball(400))] {
        let mut s = painted(mesh);
        let before = own(&s);
        assert_near(seen_front(&mut s), FRONT);
        send(&mut s, view(PaintedHeightView::Displaced, 1.0));
        let shown = seen_triangles(&mut s);
        assert_near(front(&shown), FRONT + RAISED);
        assert_closed(&shown);
        // Places without height stay exactly where they were.
        let back = |triangles: &[[Vec3; 3]]| {
            let depth = triangles.iter().flatten().map(|at| at.z);
            depth.fold(f32::INFINITY, f32::min)
        };
        assert_near(back(&shown), back(&before));
        assert!(relief_is_shown(&s), "fine details stay in the normal map");
        assert_eq!(own(&s), before);

        send(&mut s, view(PaintedHeightView::Displaced, -0.5));
        assert_closed(&seen_triangles(&mut s));
        assert_near(seen_front(&mut s), FRONT - 0.5 * RAISED);

        send(&mut s, view(PaintedHeightView::Hidden, 1.0));
        assert!(!relief_is_shown(&s));
        assert_eq!(seen_triangles(&mut s), before);
        let world = s.app.world_mut();
        let pieces = world.query::<&HeightPiece>().iter(world).count();
        assert_eq!(pieces, 0);
    }
}

#[test]
fn a_displaced_surface_follows_the_brush_and_is_met_where_it_is_seen() {
    let mut s = painted(None);
    send(&mut s, view(PaintedHeightView::Displaced, 1.0));
    // The same stroke again lies on top of the first.
    s.drag(500.);
    finish(&mut s);
    let shown = seen_triangles(&mut s);
    assert_near(front(&shown), FRONT + 2.0 * RAISED);
    assert_closed(&shown);

    let world = s.app.world();
    let (surface, below) = world.get::<Displaced>(s.cube).unwrap().surface().unwrap();
    let place = GlobalTransform::IDENTITY;
    let ray = Ray3d::new(Vec3::new(0.01, 0.01, 4.0), Dir3::NEG_Z);
    let sides = painting::FaceSides::Front;
    let hit = raycast(surface, below, &place, &ray, sides).unwrap();
    assert_near(4.0 - hit.t, FRONT + 2.0 * RAISED);
    // From the side, the hill hides nothing below it but itself.
    let ray = Ray3d::new(Vec3::new(4.0, 0.0, FRONT + RAISED), Dir3::NEG_X);
    assert!(raycast(surface, below, &place, &ray, sides).is_some());

    s.paint(PaintCommand::Undo);
    finish(&mut s);
    assert_near(seen_front(&mut s), FRONT + RAISED);
    s.paint(PaintCommand::Undo);
    finish(&mut s);
    assert_near(seen_front(&mut s), FRONT);
}

#[test]
fn how_height_is_shown_is_undone_copied_and_saved() {
    let mut s = painted(None);
    enter(&mut s, EditMode::None);
    let wanted = PaintedHeightSettings {
        view: PaintedHeightView::Displaced,
        amount: 0.5,
        finer: true,
    };
    send(&mut s, PaintedHeightCommand::Set(wanted));
    assert_near(seen_front(&mut s), FRONT + 0.5 * RAISED);
    scene_step(&mut s, false);
    assert_eq!(settings(s.app.world(), s.cube), default());
    assert_near(seen_front(&mut s), FRONT);
    scene_step(&mut s, true);
    assert_near(seen_front(&mut s), FRONT + 0.5 * RAISED);

    let wrong = PaintedHeightSettings {
        amount: f32::NAN,
        ..wanted
    };
    assert!(refusal(&mut s, PaintedHeightCommand::Set(wrong)).is_some());

    let folder = std::env::temp_dir().join(format!("pentimento-height-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let path = folder.join("a.pentimento.json").display().to_string();
    s.succeeded(ProjectCommand::Save { path: path.clone() })
        .unwrap();
    s.succeeded(ProjectCommand::Open { path }).unwrap();
    std::fs::remove_dir_all(&folder).unwrap();
    let world = s.app.world_mut();
    let mut objects = world.query::<(Entity, &Name)>();
    let cube = objects
        .iter(world)
        .find(|(_, name)| name.as_str() == "Cube");
    s.cube = cube.unwrap().0;
    finish(&mut s);
    assert_eq!(settings(s.app.world(), s.cube), wanted);
    assert_near(seen_front(&mut s), FRONT + 0.5 * RAISED);

    crate::look::duplicate_objects(s.app.world_mut(), &[s.cube]).unwrap();
    let world = s.app.world_mut();
    let mut all = world.query::<&PaintedHeight>();
    assert_eq!(all.iter(world).filter(|own| own.0 == wanted).count(), 2);
}

#[test]
fn baking_makes_geometry_of_the_height_and_undoes_in_one_step() {
    for (mesh, splits) in [(None, 5), (Some(ball(48)), 2), (Some(ball(400)), 0)] {
        let mut s = painted(mesh);
        let before = (own(&s), relief_is_shown(&s));
        let middle = s.color_at(Vec3::Z * FRONT);
        assert_eq!(middle, RED);
        let bake = PaintedHeightCommand::Bake {
            splits,
            keep_height: false,
        };
        send(&mut s, bake);
        let baked = own(&s);
        assert_eq!(baked.len(), before.0.len() << (2 * splits));
        assert_closed(&baked);
        assert_near(front(&baked), FRONT + RAISED);
        assert_eq!(seen_triangles(&mut s), baked);
        assert!(!height_left(&s) && !relief_is_shown(&s));
        // Colour stays where it was.
        assert_eq!(s.color_at(Vec3::Z * (FRONT + RAISED)), RED);
        assert_eq!(s.color_at(Vec3::NEG_Z * FRONT), WHITE);

        // Paint mode takes it back, and the scene does as well.
        s.paint(PaintCommand::Undo);
        finish(&mut s);
        assert!((own(&s), relief_is_shown(&s)) == before && height_left(&s));
        s.paint(PaintCommand::Redo);
        finish(&mut s);
        assert!(own(&s) == baked && !height_left(&s));
        enter(&mut s, EditMode::None);
        scene_step(&mut s, false);
        assert!((own(&s), relief_is_shown(&s)) == before && height_left(&s));
        assert_eq!(s.color_at(Vec3::Z * FRONT), RED);
        scene_step(&mut s, true);
        assert!(own(&s) == baked && !relief_is_shown(&s));
    }
}

#[test]
fn height_that_is_kept_after_baking_does_not_show_twice() {
    let mut s = painted(None);
    send(&mut s, view(PaintedHeightView::Displaced, 0.5));
    let bake = PaintedHeightCommand::Bake {
        splits: 4,
        keep_height: true,
    };
    send(&mut s, bake);
    // As much as was shown, and once.
    assert_near(front(&own(&s)), FRONT + 0.5 * RAISED);
    assert_near(seen_front(&mut s), FRONT + 0.5 * RAISED);
    assert!(height_left(&s) && !relief_is_shown(&s));
    let shown = settings(s.app.world(), s.cube);
    assert_eq!((shown.view, shown.amount), (PaintedHeightView::Hidden, 0.5));
    assert!(refusal(&mut s, bake).unwrap().contains("hidden"));
    // Undo of painting reaches the bake before the stroke that it was made from.
    s.paint(PaintCommand::Undo);
    finish(&mut s);
    assert_near(front(&own(&s)), FRONT);
    assert!(height_left(&s) && relief_is_shown(&s));
    s.paint(PaintCommand::Redo);
    finish(&mut s);
    assert_near(front(&own(&s)), FRONT + 0.5 * RAISED);
    enter(&mut s, EditMode::None);
    scene_step(&mut s, false);
    assert_near(front(&own(&s)), FRONT);
    assert_near(seen_front(&mut s), FRONT + 0.5 * RAISED);
}

#[test]
fn copies_of_an_object_keep_their_geometry() {
    let mut s = painted(None);
    let shared = s.app.world().get::<Mesh3d>(s.cube).unwrap().clone();
    let before = own(&s);
    let bake = PaintedHeightCommand::Bake {
        splits: 3,
        keep_height: false,
    };
    send(&mut s, bake);
    let meshes = s.app.world().resource::<Assets<Mesh>>();
    assert_eq!(triangles_of(meshes.get(&shared.0).unwrap()), before);
}

#[test]
fn a_live_material_goes_on_without_its_height() {
    let mut s = studio(None);
    enter(&mut s, EditMode::Paint);
    let layers = |s: &mut Studio, command| {
        s.paint(PaintCommand::UvLayers {
            command: UvLayerCommand::Live { command },
        });
        finish(s);
    };
    let material = "bricks".into();
    layers(&mut s, LiveLayerCommand::CreateMaterial { material });
    assert!(height_left(&s) && relief_is_shown(&s));
    let document = |s: &Studio| {
        let world = s.app.world();
        let id = world.get::<PaintableMesh>(s.cube).unwrap().mesh_id;
        let painting = world.resource::<MeshPaintingResource>();
        painting.uv_layers(id).unwrap().document().clone()
    };
    let before = document(&s);
    let bake = PaintedHeightCommand::Bake {
        splits: 7,
        keep_height: false,
    };
    send(&mut s, bake);
    assert!(!height_left(&s) && !relief_is_shown(&s));
    let after = document(&s);
    let (old, new) = (&before.layers[1], &after.layers[1]);
    assert!(new.live.is_some() && new.height.is_none());
    // It is worked out again for the new shape, and looks the same but for that.
    let texels = old.pixels.iter().zip(&new.pixels);
    let apart = texels.map(|(a, b)| (Vec4::from(*a) - Vec4::from(*b)).abs().max_element());
    let apart = apart.sum::<f32>() / new.pixels.len() as f32;
    assert!(apart < 0.03, "{apart}");
    assert!(new.material.is_some());
    let deepest = |triangles: &[[Vec3; 3]]| {
        let all = triangles
            .iter()
            .flatten()
            .filter(|at| at.y.abs() < 0.7 && at.x.abs() < 0.7);
        all.filter(|at| at.z > 0.0)
            .map(|at| at.z)
            .fold(1.0, f32::min)
    };
    // The joints became grooves, none deeper than the texture says. Its texels are
    // wider than a joint, so corners seldom meet the lowest one.
    let joint = FRONT - deepest(&own(&s));
    let most = painting::HeightMap::of(&before, None, None).most();
    assert!(
        joint > 0.1 * most && joint <= most + 1e-5,
        "{joint} of {most}"
    );
    s.paint(PaintCommand::Undo);
    finish(&mut s);
    assert!(document(&s) == before);
    s.paint(PaintCommand::Redo);
    finish(&mut s);
    assert!(document(&s) == after);
}

#[test]
fn baking_is_refused_with_a_reason_and_changes_nothing() {
    let mut s = studio(None);
    let bake = PaintedHeightCommand::Bake {
        splits: 0,
        keep_height: false,
    };
    assert!(
        refusal(&mut s, bake)
            .unwrap()
            .contains("Nothing is painted")
    );
    paint(&mut s);
    let before = own(&s);
    let huge = PaintedHeightCommand::Bake {
        splits: 14,
        keep_height: false,
    };
    assert!(
        refusal(&mut s, huge)
            .unwrap()
            .contains("most that can be numbered")
    );
    send(&mut s, view(PaintedHeightView::Displaced, 0.0));
    assert!(refusal(&mut s, bake).unwrap().contains("amount of zero"));
    assert!(own(&s) == before && height_left(&s));
}

#[test]
fn interfaces_hear_what_baking_would_make() {
    let mut s = painted(None);
    let told = |s: &mut Studio| {
        let mut outbound = s.app.world_mut().resource_mut::<OutboundUiMessages>();
        let all = outbound.drain().into_iter().rev();
        let mut told = all.filter_map(|message| match message {
            BevyToUi::PaintedHeightChanged { object } => Some(object),
            _ => None,
        });
        told.next()
    };
    s.settle();
    assert_eq!(told(&mut s), None, "nobody asked");
    s.send(UiToBevy::PaintedHeight(PaintedHeightCommand::GetState));
    s.settle();
    let info = told(&mut s).unwrap().unwrap();
    assert_eq!(info.object, "Cube");
    assert!(info.painted && info.busy.is_none() && info.shown_faces.is_none());
    assert_eq!(info.faces[..3], [12, 48, 192]);
    assert!(info.faces.len() as u32 > info.detailed);
    s.settle();
    assert_eq!(told(&mut s), None, "nothing changed");
    s.send(UiToBevy::PaintedHeight(view(
        PaintedHeightView::Displaced,
        1.0,
    )));
    finish(&mut s);
    let info = told(&mut s).unwrap().unwrap();
    assert_eq!(info.settings.view, PaintedHeightView::Displaced);
    assert!(info.shown_faces.unwrap() > 1000);
}

#[cfg(feature = "mesh_editing")]
#[test]
fn polygons_stay_polygons_after_baking() {
    let mut s = painted(None);
    crate::ModelPolygons::give(s.app.world_mut(), s.cube);
    s.settle();
    let polygons = |s: &Studio| {
        let polygons = s.app.world().get::<crate::ModelPolygons>(s.cube);
        polygons.map(|p| (p.mesh().face_count(), p.mesh().triangle_count()))
    };
    let (faces, triangles) = polygons(&s).unwrap();
    let bake = PaintedHeightCommand::Bake {
        splits: 4,
        keep_height: false,
    };
    send(&mut s, bake);
    let (more, _) = polygons(&s).unwrap();
    assert!(more >= faces * 256 && more <= triangles * 3 * 64, "{more}");
    let world = s.app.world();
    let handle = &world.get::<Mesh3d>(s.cube).unwrap().0;
    let asset = world.resource::<Assets<Mesh>>().get(handle).unwrap();
    let own_polygons = world.get::<crate::ModelPolygons>(s.cube).unwrap();
    assert!(own_polygons.current(asset).is_some());
    assert_closed(&own(&s));
    assert_near(front(&own(&s)), FRONT + RAISED);
    s.paint(PaintCommand::Undo);
    assert_eq!(polygons(&s), Some((faces, triangles)));
}

fn sculpt(s: &mut Studio, command: SculptCommand) {
    crate::sculpt_mode::apply_sculpt_command(s.app.world_mut(), &command);
    finish(s);
}
fn history(s: &mut Studio, event: SculptEvent) {
    s.app.world_mut().write_message(event);
    finish(s);
}
pub(super) fn faces_in_sculpt(s: &Studio) -> usize {
    let data = s.app.world().resource::<SculptingData>();
    data.chunked_mesh.as_ref().unwrap().total_face_count()
}

#[test]
fn sculpting_shows_painted_height_when_that_is_switched_on() {
    let mut s = painted(Some(ball(96)));
    send(&mut s, view(PaintedHeightView::Displaced, 1.0));
    enter(&mut s, EditMode::Sculpt);
    finish(&mut s);
    let shown = seen_triangles(&mut s);
    assert_near(front(&shown), FRONT + RAISED);
    assert_closed(&shown);
    sculpt(&mut s, SculptCommand::SetPaintedHeight { visible: false });
    assert_near(seen_front(&mut s), FRONT);
    sculpt(&mut s, SculptCommand::SetPaintedHeight { visible: true });
    assert_near(seen_front(&mut s), FRONT + RAISED);

    // Nothing is looked through again while nothing happens.
    let touched = |s: &Studio| {
        let world = s.app.world();
        let images = world.resource_ref::<Assets<Image>>().last_changed();
        let meshes = world.resource_ref::<Assets<Mesh>>().last_changed();
        (images, meshes)
    };
    let before = touched(&s);
    s.app.update();
    s.app.update();
    assert!(touched(&s) == before);

    // Strokes, a new surface and its undo keep it, and never crack.
    s.app.world_mut().write_message(SculptEvent::StrokeStart {
        world_pos: Vec3::Z * FRONT,
        normal: Vec3::Z,
        pressure: 1.,
        stroke_id: 5,
    });
    s.app.update();
    s.app.world_mut().write_message(SculptEvent::StrokeMove {
        world_pos: Vec3::new(0.05, 0., FRONT),
        normal: Vec3::Z,
        pressure: 1.,
    });
    s.app.update();
    assert_closed(&seen_triangles(&mut s));
    history(&mut s, SculptEvent::StrokeEnd);
    let stroked = seen_triangles(&mut s);
    assert_closed(&stroked);
    assert!(
        front(&stroked) > FRONT + RAISED + 0.001,
        "{}",
        front(&stroked)
    );
    history(&mut s, SculptEvent::Undo);
    assert_near(seen_front(&mut s), FRONT + RAISED);

    let remesh = SculptOperation::Remesh { faces: 30_000 };
    sculpt(&mut s, SculptCommand::Operation { operation: remesh });
    let rebuilt = seen_triangles(&mut s);
    assert_closed(&rebuilt);
    let height = front(&rebuilt);
    assert!((height - FRONT - RAISED).abs() < 0.006, "{height}");
    history(&mut s, SculptEvent::Undo);
    assert_near(seen_front(&mut s), FRONT + RAISED);

    // The sculpted geometry itself never moved.
    enter(&mut s, EditMode::Paint);
    finish(&mut s);
    assert_near(front(&own(&s)), FRONT);
}

#[test]
fn baking_while_sculpting_is_one_step_of_its_history() {
    let mut s = painted(Some(ball(96)));
    enter(&mut s, EditMode::Sculpt);
    let faces = faces_in_sculpt(&s);
    let bake = PaintedHeightCommand::Bake {
        splits: 1,
        keep_height: false,
    };
    send(&mut s, bake);
    let baked = seen_triangles(&mut s);
    assert_eq!(faces_in_sculpt(&s), faces * 4);
    assert_near(front(&baked), FRONT + RAISED);
    assert_closed(&baked);
    assert!(!height_left(&s));
    let sculpted = |s: &Studio| {
        let data = s.app.world().resource::<SculptingData>();
        let mesh = data.chunked_mesh.as_ref().unwrap();
        let positions = mesh.surface().positions;
        positions.iter().map(|at| at.z).fold(0.0, f32::max)
    };
    assert_near(sculpted(&s), FRONT + RAISED);
    history(&mut s, SculptEvent::Undo);
    assert_eq!(faces_in_sculpt(&s), faces);
    assert_near(sculpted(&s), FRONT);
    assert!(height_left(&s));
    history(&mut s, SculptEvent::Redo);
    assert_near(sculpted(&s), FRONT + RAISED);
    assert!(!height_left(&s));

    // A remesh on top of it moves the paint, and undoing goes back through both.
    let remesh = SculptOperation::Remesh { faces: 30_000 };
    sculpt(&mut s, SculptCommand::Operation { operation: remesh });
    assert!(!height_left(&s));
    history(&mut s, SculptEvent::Undo);
    history(&mut s, SculptEvent::Undo);
    assert!(height_left(&s));
    assert_near(sculpted(&s), FRONT);
    history(&mut s, SculptEvent::Redo);
    enter(&mut s, EditMode::Paint);
    finish(&mut s);
    assert!(!height_left(&s) && !relief_is_shown(&s));
    assert_near(front(&own(&s)), FRONT + RAISED);
    assert_eq!(s.color_at(Vec3::Z * (FRONT + RAISED)), RED);
    assert_eq!(s.color_at(Vec3::NEG_Z * FRONT), WHITE);
}

#[test]
fn baking_into_an_object_with_levels_adds_one() {
    use pentimento_ipc::SculptLevelChange;
    let mut s = painted(Some(ball(48)));
    enter(&mut s, EditMode::Sculpt);
    let change = SculptLevelChange::Add;
    sculpt(&mut s, SculptCommand::Level { change });
    enter(&mut s, EditMode::Paint);
    let levels = |s: &Studio| {
        let surface = s
            .app
            .world()
            .get::<crate::sculpt_mode::SculptSurface>(s.cube);
        surface.map(|surface| (surface.mesh().level(), surface.mesh().level_count()))
    };
    assert_eq!(levels(&s), Some((1, 2)));
    let bake = PaintedHeightCommand::Bake {
        splits: 1,
        keep_height: false,
    };
    send(&mut s, bake);
    assert_eq!(levels(&s), Some((2, 3)));
    // The surface was rounded inwards a little when the first level was added.
    let height = front(&own(&s));
    assert!((height - FRONT - RAISED).abs() < 0.005, "{height}");
    assert_closed(&own(&s));
    s.paint(PaintCommand::Undo);
    finish(&mut s);
    assert_eq!(levels(&s), Some((1, 2)));
}

/// Frames that can be felt, with their places.
fn long_ones(frames: &[f64]) -> String {
    let long = frames.iter().enumerate().filter(|(_, time)| **time > 30.0);
    long.map(|(i, time)| format!("[{i}] {time:.0} ")).collect()
}

/// Time a step until nothing is being worked out, and its longest frame.
fn timed(s: &mut Studio, name: &str, step: impl FnOnce(&mut Studio)) {
    let started = std::time::Instant::now();
    step(s);
    let sent = started.elapsed();
    let mut frames = vec![sent.as_secs_f64() * 1e3];
    let mut quiet = 0;
    while quiet < 4 {
        let frame = std::time::Instant::now();
        s.app.update();
        frames.push(frame.elapsed().as_secs_f64() * 1e3);
        let world = s.app.world();
        let displaced = world.get::<Displaced>(s.cube);
        let busy = bake::busy(world, s.cube).is_some()
            || crate::sculpt_mode::is_changing(world)
            || displaced.is_some_and(Displaced::is_making)
            || world.resource::<SculptingData>().height.is_working();
        quiet = if busy { 0 } else { quiet + 1 };
        if busy {
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }
    println!(
        "{name}: done after {:.0} ms, longest frame {:.1} ms, all over 30: {}",
        started.elapsed().as_secs_f64() * 1e3,
        frames.iter().copied().fold(0.0, f64::max),
        long_ones(&frames)
    );
}

/// Paint a stroke with one step of the cursor in every frame, and time those.
fn timed_stroke(s: &mut Studio, name: &str, y: f32) {
    let window = s.window;
    let at = |x: f32| {
        WindowEvent::CursorMoved(CursorMoved {
            window,
            position: Vec2::new(x, y),
            delta: None,
        })
    };
    let button = |state| {
        WindowEvent::MouseButtonInput(MouseButtonInput {
            button: MouseButton::Left,
            state,
            window,
        })
    };
    let frame = |s: &mut Studio, event| {
        let started = std::time::Instant::now();
        s.events(vec![event]);
        started.elapsed().as_secs_f64() * 1e3
    };
    // The way of the hand to the object. Threads get the paint ready meanwhile.
    for _ in 0..20 {
        s.app.update();
        std::thread::sleep(std::time::Duration::from_millis(16));
    }
    s.events(vec![at(450.0)]);
    let press = frame(s, button(ButtonState::Pressed));
    let mut frames: Vec<f64> = (1..=30)
        .map(|step| frame(s, at(450.0 + 10.0 * step as f32)))
        .collect();
    let release = frame(s, button(ButtonState::Released));
    // Not every step is long enough for another dab.
    println!("{name}: over 30: {}", long_ones(&frames));
    frames.retain(|time| *time > 1.0);
    frames.sort_unstable_by(f64::total_cmp);
    println!(
        "{name}: press {press:.1} ms, {} frames of {:.1} ms, longest {:.1} ms, release {release:.1} ms",
        frames.len(),
        frames[frames.len() / 2],
        frames[frames.len() - 1]
    );
    s.settle();
}

#[test]
#[ignore = "manual CPU benchmark; run with --ignored --nocapture"]
fn benchmark_painted_height_at_five_million_faces() {
    let number = |name: &str, usual| std::env::var(name).map_or(usual, |v| v.parse().unwrap());
    let size: u32 = number("PENTIMENTO_BENCH_TEXTURE", 4096);
    let sectors = number("PENTIMENTO_BENCH_SECTORS", 2236);
    // A pole faces the camera, where all columns of the texture and all of its thin
    // triangles meet under the brush. The side is an ordinary place.
    let side = std::env::var_os("PENTIMENTO_BENCH_SIDE").is_some();
    let turn = Quat::from_rotation_x(if side {
        std::f32::consts::FRAC_PI_2
    } else {
        0.0
    });
    let mut s = studio(Some(ball(sectors).rotated_by(turn)));
    println!("faces: {}, texture: {size}, side: {side}", own(&s).len());
    timed(&mut s, "first stroke, with storage", paint);
    let operation = pentimento_ipc::PaintOperation::Resize { size };
    timed(&mut s, "resize the texture", |s| {
        s.paint(PaintCommand::Operation { operation });
    });
    timed_stroke(&mut s, "a stroke of height as shading", 480.);
    let set = |amount| UiToBevy::PaintedHeight(view(PaintedHeightView::Displaced, amount));
    timed(&mut s, "displace", |s| s.send(set(1.0)));
    timed(&mut s, "change the strength", |s| s.send(set(0.8)));
    timed_stroke(&mut s, "a stroke of height, displaced", 520.);
    timed_stroke(&mut s, "a stroke of height, displaced, again", 500.);
    timed(&mut s, "undo it", |s| s.paint(PaintCommand::Undo));
    timed(&mut s, "sculpt it", |s| {
        s.send(UiToBevy::SetEditMode {
            mode: EditMode::Sculpt,
        });
    });
    for (visible, id) in [(true, 1), (false, 2)] {
        let command = SculptCommand::SetPaintedHeight { visible };
        timed(&mut s, &format!("show height: {visible}"), |s| {
            crate::sculpt_mode::apply_sculpt_command(s.app.world_mut(), &command);
        });
        s.app.world_mut().write_message(SculptEvent::StrokeStart {
            world_pos: Vec3::Z * FRONT,
            normal: Vec3::Z,
            pressure: 1.,
            stroke_id: id,
        });
        s.app.update();
        for step in 1..4 {
            timed(&mut s, "a dab, four frames", |s| {
                s.app.world_mut().write_message(SculptEvent::StrokeMove {
                    world_pos: Vec3::new(0.05 * step as f32, 0., FRONT),
                    normal: Vec3::Z,
                    pressure: 1.,
                });
            });
        }
        timed(&mut s, "end of the stroke", |s| {
            s.app.world_mut().write_message(SculptEvent::StrokeEnd);
        });
        timed(&mut s, "undo", |s| {
            s.app.world_mut().write_message(SculptEvent::Undo);
        });
    }
    let bake = |keep_height| {
        UiToBevy::PaintedHeight(PaintedHeightCommand::Bake {
            splits: 0,
            keep_height,
        })
    };
    timed(&mut s, "bake while sculpting", |s| s.send(bake(false)));
    timed(&mut s, "undo it", |s| {
        s.app.world_mut().write_message(SculptEvent::Undo);
    });
    timed(&mut s, "back to painting", |s| {
        s.send(UiToBevy::SetEditMode {
            mode: EditMode::Paint,
        });
    });
    assert!(height_left(&s));
    timed(&mut s, "bake", |s| s.send(bake(false)));
    // Three strokes lie on each other in the middle.
    assert_near(front(&own(&s)), FRONT + 3.0 * 0.8 * RAISED);
    timed(&mut s, "undo it", |s| s.paint(PaintCommand::Undo));
    assert!(height_left(&s));
}
