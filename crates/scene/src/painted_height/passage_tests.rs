//! Entering and leaving sculpt mode with a large object ends exactly like the short way
//! that small ones take, and what is asked for meanwhile follows in order.

use super::tests::*;
use super::*;
use crate::SculptEvent;
use crate::paint_workflow_tests::Studio;
use crate::painted_relief::PaintedRelief;
use crate::sculpt_mode::{Passage, SculptSurface, SculptingData, apply_sculpt_command};
use pentimento_ipc::{
    EditMode, PaintedHeightView, ProjectCommand, SculptCommand, SculptOperation, UiToBevy,
};
use std::sync::MutexGuard;

/// Let every object go in and out of sculpting in the background, or none.
fn take_long(s: &mut Studio, long: bool) {
    let mut passage = s.app.world_mut().resource_mut::<Passage>();
    passage.quick_faces = if long { 0 } else { usize::MAX };
}

fn event(s: &mut Studio, event: SculptEvent) {
    s.app.world_mut().write_message(event);
}

fn mode(s: &Studio) -> EditMode {
    crate::edit_mode::current(s.app.world())
}

fn stroke(s: &mut Studio) {
    let at = |x: f32| Vec3::new(x, 0., FRONT);
    event(
        s,
        SculptEvent::StrokeStart {
            world_pos: at(0.),
            normal: Vec3::Z,
            pressure: 1.,
            stroke_id: 5,
        },
    );
    for x in [0.05, 0.1] {
        event(
            s,
            SculptEvent::StrokeMove {
                world_pos: at(x),
                normal: Vec3::Z,
                pressure: 1.,
            },
        );
    }
    event(s, SculptEvent::StrokeEnd);
    s.app.update();
}

fn bytes(mesh: &Mesh) -> Vec<Vec<u8>> {
    let attributes = mesh
        .attributes()
        .map(|(_, values)| values.get_bytes().to_vec());
    let indices = mesh
        .indices()
        .map(|indices| indices.iter().collect::<Vec<_>>());
    let indices = bytemuck::cast_slice::<usize, u8>(&indices.unwrap()).to_vec();
    attributes.chain([indices]).collect()
}

/// Everything that is shown of the object and kept with it.
#[derive(PartialEq)]
struct Looks {
    own: Vec<Vec<u8>>,
    surface: Option<usize>,
    normals: Option<Vec<u8>>,
    pieces: Vec<Vec<Vec<u8>>>,
    layers: Option<bevy::camera::visibility::RenderLayers>,
}

fn looks(s: &mut Studio) -> Looks {
    let world = s.app.world_mut();
    let mut pieces = world.query_filtered::<(Entity, &Mesh3d), With<HeightPiece>>();
    let mut pieces: Vec<_> = pieces.iter(world).map(|(e, m)| (e, m.0.clone())).collect();
    let children = world.get::<Children>(s.cube);
    let order = |e: &Entity| children.and_then(|c| c.iter().position(|child| child == *e));
    pieces.sort_by_key(|(entity, _)| order(entity));
    let meshes = world.resource::<Assets<Mesh>>();
    let mesh = meshes.get(&world.get::<Mesh3d>(s.cube).unwrap().0).unwrap();
    let surface = world.get::<SculptSurface>(s.cube);
    let surface = surface.and_then(|surface| surface.current(mesh));
    let material = &world
        .get::<MeshMaterial3d<StandardMaterial>>(s.cube)
        .unwrap()
        .0;
    let materials = world.resource::<Assets<StandardMaterial>>();
    let normals = materials.get(material).unwrap().normal_map_texture.as_ref();
    let normals = normals.and_then(|n| world.resource::<Assets<Image>>().get(n));
    Looks {
        own: bytes(mesh),
        surface: surface.map(|surface| surface.total_face_count()),
        normals: normals.map(|image| image.data.clone().unwrap()),
        pieces: pieces
            .iter()
            .map(|(_, mesh)| bytes(meshes.get(mesh).unwrap()))
            .collect(),
        layers: world.get(s.cube).cloned(),
    }
}

fn assert_same(a: &Looks, b: &Looks, name: &str) {
    assert!(a.own == b.own, "{name}: the object's own mesh");
    assert_eq!(a.surface, b.surface, "{name}: the sculpted surface");
    assert!(a.normals == b.normals, "{name}: the normal map");
    assert_eq!(a.pieces.len(), b.pieces.len(), "{name}: the pieces");
    assert!(a.pieces == b.pieces, "{name}: the displaced surface");
    assert_eq!(a.layers, b.layers, "{name}: the layers");
}

/// The chunks of the sculpted surface, as they are shown.
fn chunks(s: &Studio) -> Vec<Vec<Vec<u8>>> {
    let world = s.app.world();
    let meshes = world.resource::<Assets<Mesh>>();
    let data = world.resource::<SculptingData>();
    let shown = data.display.meshes();
    shown.map(|mesh| bytes(meshes.get(mesh).unwrap())).collect()
}

#[test]
fn both_ways_through_sculpting_end_the_same() {
    use PaintedHeightView::{Displaced, Hidden, Relief};
    for how in [Relief, Displaced, Hidden] {
        for strokes in [false, true] {
            // The second time the surface is known already, and the paint is new.
            let results = [false, true].map(|long| {
                let mut s = painted(Some(ball(64)));
                send(&mut s, view(how, 0.7));
                take_long(&mut s, long);
                let mut seen = Vec::new();
                for round in 0..2 {
                    enter(&mut s, EditMode::Sculpt);
                    finish(&mut s);
                    assert_eq!(mode(&s), EditMode::Sculpt);
                    let entered = chunks(&s);
                    if strokes {
                        stroke(&mut s);
                        finish(&mut s);
                    }
                    if round == 1 {
                        // Paint that changes during sculpting.
                        send(&mut s, view(how, 0.9));
                    }
                    enter(&mut s, EditMode::Paint);
                    finish(&mut s);
                    assert_eq!(mode(&s), EditMode::Paint);
                    seen.push((entered, looks(&mut s)));
                    s.drag(560.);
                    finish(&mut s);
                    seen.push((Vec::new(), looks(&mut s)));
                }
                seen
            });
            let [short, long] = results;
            for (at, (short, long)) in short.iter().zip(&long).enumerate() {
                let name = format!("{how:?}, strokes: {strokes}, look {at}");
                assert!(short.0 == long.0, "{name}: the chunks");
                assert_same(&short.1, &long.1, &name);
            }
            let is_displaced = how == Displaced;
            assert_eq!(!long[0].1.pieces.is_empty(), is_displaced, "{how:?}");
        }
    }
}

#[test]
fn a_change_of_the_paint_while_the_object_is_written_is_not_lost() {
    use PaintedHeightView::{Displaced, Relief};
    for (before, after) in [
        (Displaced, Relief),
        (Relief, Displaced),
        (Displaced, Displaced),
    ] {
        let results = [false, true].map(|long| {
            let mut s = painted(Some(ball(64)));
            send(&mut s, view(before, 1.0));
            take_long(&mut s, long);
            enter(&mut s, EditMode::Sculpt);
            finish(&mut s);
            stroke(&mut s);
            let gate = s.app.world().resource::<Passage>().gate.clone();
            let turn = gate.lock().unwrap();
            s.send(UiToBevy::SetEditMode {
                mode: EditMode::Paint,
            });
            s.settle();
            s.send(UiToBevy::PaintedHeight(view(after, 0.5)));
            s.settle();
            drop(turn);
            finish(&mut s);
            looks(&mut s)
        });
        assert_same(
            &results[0],
            &results[1],
            &format!("{before:?} to {after:?}"),
        );
    }
}

#[test]
fn height_that_is_shown_only_during_sculpting_is_ready_afterwards() {
    use PaintedHeightView::{Displaced, Hidden, Relief};
    // Hidden from the start, hidden later, or baked for a moment.
    for how in 0..3 {
        for (after, strokes) in [(Relief, false), (Displaced, false), (Displaced, true)] {
            let results = [false, true].map(|long| {
                let mut s = studio(Some(ball(64)));
                if how == 0 {
                    send(&mut s, view(Hidden, 0.7));
                }
                paint(&mut s);
                match how {
                    1 => send(&mut s, view(Hidden, 0.7)),
                    2 => send(&mut s, view(after, 0.7)),
                    _ => {}
                }
                take_long(&mut s, long);
                enter(&mut s, EditMode::Sculpt);
                finish(&mut s);
                if strokes {
                    stroke(&mut s);
                    finish(&mut s);
                }
                if how == 2 {
                    let bake = PaintedHeightCommand::Bake {
                        splits: 0,
                        keep_height: false,
                    };
                    send(&mut s, bake);
                    event(&mut s, SculptEvent::Undo);
                    finish(&mut s);
                } else {
                    send(&mut s, view(after, 0.7));
                }
                s.send(UiToBevy::SetEditMode {
                    mode: EditMode::Paint,
                });
                while mode(&s) == EditMode::Sculpt {
                    s.app.update();
                }
                if long {
                    let shown = s.app.world().get::<PaintedRelief>(s.cube);
                    let is_shown = shown.is_some_and(|painted| painted.bound);
                    assert!(is_shown, "{how} {after:?}: the normal map is made too late");
                    let displaced = s.app.world().get::<super::Displaced>(s.cube);
                    let is_shown = displaced.is_some_and(|displaced| displaced.is_shown());
                    assert_eq!(is_shown, after == Displaced, "{how}: the shape");
                }
                finish(&mut s);
                looks(&mut s)
            });
            let name = format!("{how} {after:?}, strokes: {strokes}");
            assert!(results[0].normals.is_some(), "{name}");
            assert_same(&results[0], &results[1], &name);
        }
    }
}

/// An object in the middle of being written, with a stroke that made it higher.
fn leaving(s: &mut Studio, gate: &std::sync::Arc<std::sync::Mutex<()>>) -> Vec<[Vec3; 3]> {
    leaving_with(s, gate, |_| {})
}

/// The same with something that happens before the writing can end.
fn leaving_with(
    s: &mut Studio,
    gate: &std::sync::Arc<std::sync::Mutex<()>>,
    meanwhile: impl FnOnce(&mut Studio),
) -> Vec<[Vec3; 3]> {
    send(s, view(PaintedHeightView::Displaced, 1.0));
    take_long(s, true);
    enter(s, EditMode::Sculpt);
    finish(s);
    stroke(s);
    let shown = seen_triangles(s);
    let _turn: MutexGuard<()> = gate.lock().unwrap();
    s.send(UiToBevy::SetEditMode {
        mode: EditMode::Paint,
    });
    s.settle();
    assert!(crate::sculpt_mode::is_leaving(s.app.world()));
    meanwhile(s);
    shown
}

fn told_busy(s: &Studio) -> Option<String> {
    let world = s.app.world();
    let outbound = world.resource::<OutboundUiMessages>();
    let told = |message: &BevyToUi| match message {
        BevyToUi::SculptMeshChanged { mesh } => mesh.as_ref()?.busy.clone(),
        _ => None,
    };
    // An open object is described when somebody asks.
    let asked = crate::sculpt_mode::mesh_message(world);
    let asked = asked.as_ref().and_then(told);
    asked.or_else(|| outbound.messages.iter().rev().find_map(told))
}

#[test]
fn what_is_asked_for_while_the_object_is_written_follows_in_order() {
    let mut s = painted(Some(ball(64)));
    let gate = s.app.world().resource::<Passage>().gate.clone();
    let folder = std::env::temp_dir().join(format!("pentimento-passage-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let path = folder.join("a.pentimento.json");
    let before = settings(s.app.world(), s.cube);
    let shown = {
        send(&mut s, view(PaintedHeightView::Displaced, 1.0));
        take_long(&mut s, true);
        enter(&mut s, EditMode::Sculpt);
        finish(&mut s);
        stroke(&mut s);
        seen_triangles(&mut s)
    };
    let displaced = settings(s.app.world(), s.cube);
    let turn = gate.lock().unwrap();
    s.send(UiToBevy::SetEditMode {
        mode: EditMode::None,
    });
    s.settle();
    assert!(crate::sculpt_mode::is_leaving(s.app.world()));
    // The surface stays, however long it takes, and nothing changes it any more.
    event(&mut s, SculptEvent::KeyboardUndo);
    stroke(&mut s);
    let subdivide = SculptCommand::Operation {
        operation: SculptOperation::Subdivide,
    };
    apply_sculpt_command(s.app.world_mut(), &subdivide);
    let save = ProjectCommand::Save {
        path: path.display().to_string(),
    };
    s.send(UiToBevy::ProjectCommand(save));
    for _ in 0..20 {
        s.app.update();
        crate::project::finish_project_operation(s.app.world_mut());
    }
    assert!(seen_triangles(&mut s) == shown);
    assert_eq!(mode(&s), EditMode::Sculpt);
    assert!(!path.exists(), "saved before the object was written");
    let now = settings(s.app.world(), s.cube);
    assert!(now == displaced, "undone before the object was written");
    let busy = told_busy(&s).unwrap();
    assert!(busy.starts_with("Writing the object"), "{busy}");

    drop(turn);
    finish(&mut s);
    assert_eq!(mode(&s), EditMode::None);
    let now = settings(s.app.world(), s.cube);
    assert!(now == before, "the last step of the scene is undone");
    crate::project::wait_for_project_operation(s.app.world_mut());
    assert!(path.exists());
    let sculpted = own(&s);
    assert!(front(&sculpted) > FRONT + 0.001);
    let open = ProjectCommand::Open {
        path: path.display().to_string(),
    };
    s.succeeded(open).unwrap();
    std::fs::remove_dir_all(&folder).unwrap();
    let world = s.app.world_mut();
    let mut objects = world.query_filtered::<Entity, With<PaintableMesh>>();
    s.cube = objects.single(world).unwrap();
    finish(&mut s);
    let now = settings(s.app.world(), s.cube);
    assert!(now == before && own(&s) == sculpted, "the file has both");
}

/// Much longer than a chosen mode waits for a session that does not end.
const MANY_FRAMES: usize = 40;

#[test]
fn a_mode_chosen_while_the_object_is_written_begins_afterwards() {
    for (at_once, wanted) in [
        (true, EditMode::Paint),
        (false, EditMode::Paint),
        #[cfg(feature = "mesh_editing")]
        (true, EditMode::MeshEdit),
        #[cfg(feature = "mesh_editing")]
        (false, EditMode::MeshEdit),
    ] {
        let mut s = painted(Some(ball(64)));
        #[cfg(feature = "mesh_editing")]
        s.app.add_message::<crate::MeshEditEvent>();
        send(&mut s, view(PaintedHeightView::Displaced, 1.0));
        take_long(&mut s, true);
        enter(&mut s, EditMode::Sculpt);
        finish(&mut s);
        stroke(&mut s);
        let before = own(&s);
        let gate = s.app.world().resource::<Passage>().gate.clone();
        let turn = gate.lock().unwrap();
        if !at_once {
            // Sculpting ends first, and the other mode is chosen right after that.
            event(&mut s, SculptEvent::Exit);
            s.app.update();
        }
        s.send(UiToBevy::SetEditMode { mode: wanted });
        let begun = |s: &mut Studio| match wanted {
            #[cfg(feature = "mesh_editing")]
            EditMode::MeshEdit => {
                let mut asked = s
                    .app
                    .world_mut()
                    .resource_mut::<Messages<crate::MeshEditEvent>>();
                let cube = s.cube;
                asked
                    .drain()
                    .any(|e| matches!(e, crate::MeshEditEvent::Enter { entity } if entity == cube))
            }
            _ => mode(s) == wanted,
        };
        for _ in 0..MANY_FRAMES {
            s.app.update();
            assert!(!begun(&mut s), "{wanted:?} began too early");
            assert_eq!(mode(&s), EditMode::Sculpt);
        }
        drop(turn);
        let started = std::time::Instant::now();
        while !begun(&mut s) {
            assert!(started.elapsed().as_secs() < 60, "{wanted:?} got lost");
            s.app.update();
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert!(
            own(&s) != before,
            "{wanted:?} works on the sculpted surface"
        );
        assert!(!crate::sculpt_mode::is_changing(s.app.world()));
    }
}

#[test]
fn files_of_the_object_wait_until_it_was_written() {
    use crate::import::tests::{Folder, run};
    let mut s = painted(Some(ball(64)));
    let gate = s.app.world().resource::<Passage>().gate.clone();
    let folder = Folder::new();
    let path = folder.0.join("a.glb");
    let export = || pentimento_ipc::ModelCommand::Export {
        path: path.to_string_lossy().into_owned(),
        selected_only: false,
        replace: false,
        own_geometry: true,
    };
    assert!(!crate::edit_mode::is_between(s.app.world()));
    leaving_with(&mut s, &gate, |s| {
        assert!(crate::edit_mode::is_between(s.app.world()));
        let refused = run(&mut s.app, export()).unwrap_err();
        assert!(
            refused.contains("Wait until the sculpted object"),
            "{refused}"
        );
        assert!(!path.exists());
    });
    finish(&mut s);
    assert!(!crate::edit_mode::is_between(s.app.world()));
    run(&mut s.app, export()).unwrap();
    assert!(path.exists());
}

#[test]
fn sculpting_goes_on_after_an_object_was_written() {
    let mut s = painted(Some(ball(64)));
    let gate = s.app.world().resource::<Passage>().gate.clone();
    leaving(&mut s, &gate);
    // Whether it was ready in between or not.
    s.send(UiToBevy::SetEditMode {
        mode: EditMode::Sculpt,
    });
    finish(&mut s);
    finish(&mut s);
    assert_eq!(mode(&s), EditMode::Sculpt);
    let cube = s.cube;
    let turn = gate.lock().unwrap();
    for next in [
        SculptEvent::Exit,
        SculptEvent::Enter { entity: cube },
        SculptEvent::Exit,
        SculptEvent::Enter { entity: cube },
    ] {
        event(&mut s, next);
        s.app.update();
    }
    drop(turn);
    finish(&mut s);
    assert_eq!(mode(&s), EditMode::Sculpt);
    assert!(front(&seen_triangles(&mut s)) > FRONT + RAISED);
}

#[test]
fn an_object_that_vanishes_while_it_is_written_leaves_no_trace() {
    let mut s = painted(Some(ball(64)));
    let gate = s.app.world().resource::<Passage>().gate.clone();
    leaving(&mut s, &gate);
    let cube = s.cube;
    s.app.world_mut().entity_mut(cube).despawn();
    let started = std::time::Instant::now();
    while crate::sculpt_mode::is_changing(s.app.world()) {
        s.app.update();
        assert!(started.elapsed().as_secs() < 60, "it hangs");
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    s.settle();
    assert_eq!(mode(&s), EditMode::Paint);
}

#[test]
fn commands_for_an_object_that_is_being_opened_wait_for_it() {
    let mut s = painted(Some(ball(64)));
    take_long(&mut s, true);
    let faces = own(&s).len();
    let gate = s.app.world().resource::<Passage>().gate.clone();
    let turn = gate.lock().unwrap();
    s.send(UiToBevy::SetEditMode {
        mode: EditMode::Sculpt,
    });
    s.settle();
    assert!(crate::sculpt_mode::is_opening(s.app.world()));
    assert_eq!(mode(&s), EditMode::Sculpt);
    let busy = told_busy(&s).unwrap();
    assert!(busy.starts_with("Opening the object"), "{busy}");
    let subdivide = SculptCommand::Operation {
        operation: SculptOperation::Subdivide,
    };
    apply_sculpt_command(s.app.world_mut(), &subdivide);
    // This belongs to the open session, not to the paint of before.
    event(&mut s, SculptEvent::KeyboardUndo);
    s.settle();
    drop(turn);
    finish(&mut s);
    assert!(height_left(&s));
    assert_eq!(faces_in_sculpt(&s), faces, "undo came first");
    event(&mut s, SculptEvent::KeyboardRedo);
    finish(&mut s);
    assert_eq!(faces_in_sculpt(&s), faces * 4, "nothing was subdivided");
}

#[test]
fn opening_an_object_can_be_called_off() {
    for how in 0..4 {
        let mut s = painted(Some(ball(64)));
        send(&mut s, view(PaintedHeightView::Displaced, 1.0));
        let before = looks(&mut s);
        take_long(&mut s, true);
        let gate = s.app.world().resource::<Passage>().gate.clone();
        let turn = gate.lock().unwrap();
        enter(&mut s, EditMode::Sculpt);
        assert!(crate::sculpt_mode::is_opening(s.app.world()));
        event(&mut s, SculptEvent::KeyboardUndo);
        let expected = match how {
            // Leaving sculpting ends in object mode, wherever it began.
            0 => {
                event(&mut s, SculptEvent::KeyboardCancel);
                EditMode::None
            }
            1 => {
                event(&mut s, SculptEvent::Exit);
                EditMode::None
            }
            2 => {
                let mode = EditMode::Paint;
                s.send(UiToBevy::SetEditMode { mode });
                mode
            }
            _ => {
                let mode = EditMode::None;
                s.send(UiToBevy::SetEditMode { mode });
                mode
            }
        };
        s.settle();
        s.settle();
        assert_eq!(mode(&s), expected, "{how}");
        let outbound = s.app.world().resource::<OutboundUiMessages>();
        let told = outbound.messages.iter().rev().find_map(|m| match m {
            BevyToUi::EditModeChanged { mode } => Some(*mode),
            _ => None,
        });
        assert_eq!(told, Some(expected), "{how}");
        drop(turn);
        finish(&mut s);
        assert_eq!(mode(&s), expected, "{how}");
        assert_same(&before, &looks(&mut s), "called off");
        assert!(height_left(&s), "undo was meant for sculpting");
    }
}

#[test]
fn an_object_that_changes_while_it_is_opened_is_read_again() {
    let mut s = painted(Some(ball(64)));
    take_long(&mut s, true);
    let gate = s.app.world().resource::<Passage>().gate.clone();
    let turn = gate.lock().unwrap();
    enter(&mut s, EditMode::Sculpt);
    let handle = s.app.world().get::<Mesh3d>(s.cube).unwrap().0.clone();
    let mut meshes = s.app.world_mut().resource_mut::<Assets<Mesh>>();
    let smaller = ball(32).scaled_by(Vec3::splat(0.5));
    *meshes.get_mut(&handle).unwrap() = smaller;
    drop(turn);
    finish(&mut s);
    assert_eq!(mode(&s), EditMode::Sculpt);
    let world = s.app.world();
    let data = world.resource::<SculptingData>();
    let surface = data.chunked_mesh.as_ref().unwrap().surface();
    let front = surface.positions.iter().map(|at| at.z).fold(0.0, f32::max);
    assert_near(front, FRONT * 0.5);
}
