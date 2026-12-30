//! Objects so large that work on them goes to the background.
use super::*;
#[cfg(feature = "mesh_painting")]
mod painted;
use web_time::{Duration, Instant};

/// A wavy grid of squares between -1 and 1.
fn grid(side: u32) -> Mesh {
    let point = |i: u32| {
        let (x, y) = (i % (side + 1), i / (side + 1));
        Vec3::new(x as f32, y as f32, (x as f32 * 0.1).sin()) * (2.0 / side as f32)
            - Vec3::new(1.0, 1.0, 0.0)
    };
    let points: Vec<Vec3> = (0..(side + 1) * (side + 1)).map(point).collect();
    let faces: Vec<[u32; 4]> = (0..side * side)
        .map(|i| {
            let a = i / side * (side + 1) + i % side;
            [a, a + 1, a + side + 2, a + side + 1]
        })
        .collect();
    let mesh = PolyMesh::from_polygons(points, faces.iter().map(|f| &f[..]), true).unwrap();
    let mut asset = Mesh::from(Cuboid::default());
    ModelPolygons::show(mesh, &mut asset);
    asset
}

/// Just large enough for the background.
fn large() -> Editor {
    let side = (LARGE as f64).sqrt() as u32 + 2;
    let mut editor = Editor::new(grid(side));
    editor.enter();
    editor.settle();
    editor
}

#[test]
fn a_large_object_is_changed_and_restored_as_a_small_one() {
    let mut editor = large();
    let before = editor.mesh();
    let [vertices, _, faces] = editor.counts();
    assert!(faces > LARGE);
    editor.faces_mode();
    editor.click(Vec3::splat(0.0));
    editor.settle();
    assert_eq!(editor.selected()[2], 1);
    editor.command(ModelingCommand::Run(EXTRUDE));
    editor.settle();
    assert_eq!(editor.counts()[0], vertices + 4);
    assert_eq!(editor.counts()[2], faces + 4);
    let extruded = editor.mesh();
    editor.press(&[KeyCode::KeyA]);
    editor.settle();
    assert_eq!(editor.selected(), editor.counts());
    for key in [KeyCode::KeyG, KeyCode::KeyX, KeyCode::Digit2] {
        editor.press(&[key]);
    }
    editor.press(&[KeyCode::Enter]);
    editor.settle();
    let moved = editor.mesh();
    for vertex in extruded.vertices() {
        let way = moved.position(vertex) - extruded.position(vertex);
        assert!(way.distance(Vec3::X * 2.0) < 1.0e-5);
    }
    for expected in [&extruded, &before] {
        editor.command(ModelingCommand::Undo);
        editor.settle();
        assert_eq!(&editor.mesh(), expected);
    }
    for expected in [&extruded, &moved] {
        editor.command(ModelingCommand::Redo);
        editor.settle();
        assert_eq!(&editor.mesh(), expected);
    }
    assert!(editor.errors().is_empty(), "{:?}", editor.errors());
}

#[test]
fn commands_during_long_work_follow_in_order_and_escape_ends_it() {
    let mut editor = large();
    let before = editor.mesh();
    let [_, _, faces] = editor.counts();
    let split = ModelOperation::Subdivide { cuts: 1 };
    editor.press(&[KeyCode::KeyA]);
    editor.settle();
    // All are sent before the first is done.
    editor.command(ModelingCommand::Run(split));
    assert!(editor.session().is_working());
    editor.command(ModelingCommand::Undo);
    editor.settle();
    assert_eq!(editor.mesh(), before);
    assert_eq!(editor.counts()[2], faces);
    assert!(editor.session().can_redo());

    editor.command(ModelingCommand::Run(split));
    assert!(editor.session().is_working());
    editor.command(ModelingCommand::Act(ModelAction::DeleteFaces));
    editor.press(&[KeyCode::Escape]);
    assert!(!editor.session().is_working());
    editor.settle();
    assert_eq!(editor.mesh(), before);
    assert_eq!(editor.counts()[2], faces);
    assert!(editor.errors().is_empty(), "{:?}", editor.errors());
}

#[test]
fn saving_and_leaving_wait_for_the_mesh_of_a_large_object() {
    let mut editor = large();
    editor.faces_mode();
    editor.click(Vec3::splat(0.0));
    editor.command(ModelingCommand::Run(EXTRUDE));
    editor.settle();
    let saved = editor.mesh();
    let folder = std::env::temp_dir().join(format!("pentimento-large-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let path = folder.join("large.pentimento");
    let path = path.to_string_lossy().into_owned();
    // Let the last commands settle.
    editor.app.update();
    editor.app.update();
    let save = ProjectCommand::Save { path: path.clone() };
    crate::project::dispatch(editor.app.world_mut(), &save);
    assert!(editor.state().writing.is_some(), "in the background");
    editor.settle();
    crate::project::wait_for_project_operation(editor.app.world_mut());
    assert!(editor.errors().is_empty(), "{:?}", editor.errors());
    assert_eq!(editor.mesh(), saved, "still modeling");
    assert!(!editor.session().edited);

    editor.command(ModelingCommand::Act(ModelAction::DeleteFaces));
    editor.settle();
    let deleted = editor.mesh().face_count();
    editor.send(MeshEditEvent::Exit);
    assert!(editor.state().writing.is_some(), "in the background");
    editor.settle();
    assert_eq!(editor.state().target_entity, None);
    assert_eq!(editor.parts(), 0);
    editor.enter();
    assert_eq!(editor.mesh().face_count(), deleted);
    editor.send(MeshEditEvent::Exit);
    editor.app.update();
    editor.app.update();

    assert!(file(&mut editor, ProjectCommand::Open { path }));
    let world = editor.app.world_mut();
    let mut objects = world.query::<(Entity, &Name)>();
    let object = objects.iter(world).find(|(_, n)| n.as_str() == "Object");
    editor.object = object.unwrap().0;
    editor.enter();
    assert_eq!(*editor.mesh().compact(), *saved.compact());
    std::fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn another_mode_opens_once_a_large_object_is_written() {
    let mut editor = large();
    editor.app.add_plugins(crate::EditModePlugin);
    let object = editor.object;
    editor
        .app
        .world_mut()
        .entity_mut(object)
        .insert(crate::Selected);
    editor.faces_mode();
    editor.click(Vec3::splat(0.0));
    editor.command(ModelingCommand::Run(EXTRUDE));
    editor.settle();
    let faces = editor.mesh().triangle_count();
    crate::edit_mode::request(editor.app.world_mut(), EditMode::Sculpt);
    editor.app.update();
    editor.app.update();
    assert!(editor.state().writing.is_some(), "in the background");
    editor.settle();
    for _ in 0..4 {
        editor.app.update();
    }
    let world = editor.app.world();
    assert_eq!(crate::edit_mode::current(world), EditMode::Sculpt);
    let sculpted = world.resource::<crate::sculpt_mode::SculptingData>();
    let mesh = sculpted.chunked_mesh.as_ref().unwrap();
    assert_eq!(mesh.total_face_count(), faces);
    // Sculpting leaves the look of the object to the user.
    let material = world.get::<MeshMaterial3d<StandardMaterial>>(object);
    let materials = world.resource::<Assets<StandardMaterial>>();
    assert!(!materials.get(&material.unwrap().0).unwrap().double_sided);
}

#[test]
fn escape_ends_the_opening_of_a_large_object() {
    let mut editor = Editor::new(grid(720));
    let entity = editor.object;
    editor.send(MeshEditEvent::Enter { entity });
    let is_working = |editor: &Editor| {
        let opening = editor.state().opening.as_ref();
        opening.is_some_and(|opening| opening.reading.is_some())
    };
    while !is_working(&editor) {
        assert!(editor.state().opening.is_some(), "{:?}", editor.errors());
        editor.app.update();
    }
    editor.press(&[KeyCode::Escape]);
    assert!(editor.state().opening.is_none());
    assert!(editor.state().target_entity.is_none());
    assert!(editor.errors().is_empty(), "{:?}", editor.errors());
}

/// What a step costs: the longest and the summed work of the frames, and the time until
/// its result is shown.
fn measure(what: &str, editor: &mut Editor, step: impl FnOnce(&mut Editor)) {
    let start = Instant::now();
    step(editor);
    let first = start.elapsed();
    let mut longest = first;
    let mut opened = editor.state().opening.is_none().then_some(first);
    loop {
        let frame = Instant::now();
        editor.app.update();
        longest = longest.max(frame.elapsed());
        let state = editor.state();
        let session = state.session.as_ref();
        if opened.is_none() && state.opening.is_none() {
            opened = Some(start.elapsed());
        }
        let working = state.opening.is_some()
            || state.writing.is_some()
            || !state.waiting.is_empty()
            || session.is_some_and(|session| !session.is_settled())
            || session.is_some_and(|session| !state.display.shows(session.shown()));
        if !working {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    let ms = |time: Duration| time.as_secs_f64() * 1000.0;
    let [first, longest, shown] = [first, longest, start.elapsed()].map(ms);
    print!("{what}: first frame {first:.1}, longest {longest:.1}, ");
    if let Some(opened) = opened.map(ms).filter(|opened| *opened > first) {
        // Elements can be selected, while groups of faces are still being drawn.
        print!("opened after {opened:.1}, ");
    }
    println!("shown after {shown:.1} ms");
}

/// Memory of this program now and at most since the start, in megabytes.
fn memory() -> String {
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    let of = |name: &str| {
        let line = status.lines().find(|line| line.starts_with(name));
        line.and_then(|line| line.split_whitespace().nth(1)?.parse::<u64>().ok())
            .unwrap_or(0)
            / 1024
    };
    format!("{} MB, at most {} MB", of("VmRSS"), of("VmHWM"))
}

/// Times of the steps that a user waits for. Run it with optimization.
/// `PENTIMENTO_SIDES` lists the sides of the grids; 2236 has five million faces.
#[test]
#[ignore = "measures time"]
fn time_of_editing_large_objects() {
    let sides = std::env::var("PENTIMENTO_SIDES").unwrap_or("316 1000".into());
    for side in sides.split_whitespace().map(|s| s.parse::<u32>().unwrap()) {
        let mut editor = Editor::new(grid(side));
        println!("--- {} faces, {}", side * side, memory());
        let entity = editor.object;
        let e = &mut editor;
        measure("enter", e, |e| e.send(MeshEditEvent::Enter { entity }));
        assert!(e.state().target_entity.is_some(), "{:?}", e.errors());
        println!("open: {}", memory());
        measure("idle frame", e, |e| e.app.update());
        measure("pointer moves", e, |e| e.point(Vec3::splat(0.01)));
        measure("click", e, |e| e.click(Vec3::splat(0.02)));
        measure("start moving", e, |e| e.press(&[KeyCode::KeyG]));
        measure("move one vertex", e, |e| e.point(Vec3::splat(0.05)));
        measure("move it again", e, |e| e.point(Vec3::splat(0.06)));
        measure("apply", e, |e| e.press(&[KeyCode::Enter]));
        measure("undo", e, |e| e.command(ModelingCommand::Undo));
        measure("faces", e, |e| e.faces_mode());
        measure("one face", e, |e| e.click(Vec3::splat(0.02)));
        measure("extrude", e, |e| e.command(ModelingCommand::Run(EXTRUDE)));
        measure("undo", e, |e| e.command(ModelingCommand::Undo));
        let bevel = ModelOperation::Inset {
            width: 0.1 / side as f32,
            depth: 0.0,
            each: false,
        };
        measure("inset", e, |e| e.command(ModelingCommand::Run(bevel)));
        // About one in a hundred.
        measure("box", e, |e| {
            e.drag(Vec3::splat(-0.1), Vec3::new(0.1, 0.1, -0.1))
        });
        println!("{} in the box", e.selected()[2]);
        measure("start moving box", e, |e| e.press(&[KeyCode::KeyG]));
        measure("move box", e, |e| e.point(Vec3::splat(0.07)));
        measure("move box again", e, |e| e.point(Vec3::splat(0.08)));
        measure("apply box", e, |e| e.press(&[KeyCode::Enter]));
        measure("select all", e, |e| e.press(&[KeyCode::KeyA]));
        measure("start moving all", e, |e| e.press(&[KeyCode::KeyG]));
        measure("move all", e, |e| e.point(Vec3::splat(0.12)));
        measure("move all again", e, |e| e.point(Vec3::splat(0.13)));
        measure("apply all", e, |e| e.press(&[KeyCode::Enter]));
        measure("undo all", e, |e| e.command(ModelingCommand::Undo));
        println!("before leaving: {}", memory());
        measure("leave", e, |e| e.send(MeshEditEvent::Exit));
        assert_eq!(e.state().target_entity, None);
        assert!(e.errors().is_empty(), "{:?}", e.errors());
        println!("after leaving: {}", memory());
    }
}

/// Times of files with such objects: the frame in which the command comes, and the time
/// until it is done. `PENTIMENTO_BENCH_FOLDER` says where to write, which needs a few
/// gigabytes.
#[test]
#[ignore = "measures time and writes large files"]
fn time_of_files_with_large_objects() {
    let folder = std::env::var("PENTIMENTO_BENCH_FOLDER").expect("a folder to write to");
    let folder = std::path::PathBuf::from(folder);
    let sides = std::env::var("PENTIMENTO_SIDES").unwrap_or("1000".into());
    for side in sides.split_whitespace().map(|s| s.parse::<u32>().unwrap()) {
        let mut editor = Editor::new(grid(side));
        let object = editor.object;
        let mut object = editor.app.world_mut().entity_mut(object);
        object.insert(crate::Selectable { id: "grid".into() });
        editor.enter();
        editor.settle();
        editor.faces_mode();
        editor.click(Vec3::splat(0.0));
        editor.command(ModelingCommand::Run(EXTRUDE));
        editor.settle();
        let edited = editor.mesh();
        println!("--- {} faces, {}", edited.face_count(), memory());
        editor.send(MeshEditEvent::Exit);
        editor.settle();
        editor.app.update();
        editor.app.update();
        let place = |name: &str| folder.join(name).to_string_lossy().into_owned();
        let project = place("large.pentimento");
        let time = |what: &str, editor: &mut Editor, step: &mut dyn FnMut(&mut World)| {
            let start = Instant::now();
            step(editor.app.world_mut());
            let first = start.elapsed().as_secs_f64() * 1000.0;
            crate::project::wait_for_project_operation(editor.app.world_mut());
            let all = start.elapsed().as_secs_f64();
            println!(
                "{what}: first frame {first:.1} ms, done after {all:.2} s, {}",
                memory()
            );
            assert!(editor.errors().is_empty(), "{:?}", editor.errors());
        };
        let save = ProjectCommand::SaveOver {
            path: project.clone(),
        };
        time("save", &mut editor, &mut |world| {
            crate::project::dispatch(world, &save)
        });
        let size = std::fs::metadata(&project).unwrap().len();
        println!("project: {} MB", size >> 20);
        for name in ["large.glb", "large.obj"] {
            let path = place(name);
            time(&format!("export {name}"), &mut editor, &mut |world| {
                let choice = crate::export::Choice {
                    selected_only: false,
                    own_geometry: false,
                    appearance: false,
                };
                crate::export::export(world, &path, choice, true)
            });
        }
        let open = ProjectCommand::Open {
            path: project.clone(),
        };
        time("open", &mut editor, &mut |world| {
            crate::project::dispatch(world, &open)
        });
        let world = editor.app.world_mut();
        let mut objects = world.query::<(Entity, &ModelPolygons)>();
        let (entity, polygons) = objects.iter(world).next().expect("the object");
        assert_eq!(polygons.mesh, *edited.compact());
        world.despawn(entity);
        for name in ["large.glb", "large.obj"] {
            let path = place(name);
            time(&format!("import {name}"), &mut editor, &mut |world| {
                crate::import::import(world, &path)
            });
            let world = editor.app.world_mut();
            let mut objects = world.query::<(Entity, &Mesh3d)>();
            let (entity, mesh) = objects.iter(world).next().expect("the object");
            let mesh = world.resource::<Assets<Mesh>>().get(&mesh.0).unwrap();
            assert_eq!(mesh.indices().unwrap().len(), edited.triangle_count() * 3);
            world.despawn(entity);
        }
        for name in ["large.pentimento", "large.glb", "large.obj", "large.mtl"] {
            std::fs::remove_file(folder.join(name)).ok();
        }
    }
}
