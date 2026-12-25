//! Large objects as artists have them: uneven all over, with a texture in many pieces
//! that carries paint and a material which follows the object.
use super::*;
use crate::paint_workflow_tests::Studio;
use painting::poly_mesh::{Corner, NewFace};
use pentimento_ipc::{LiveLayerCommand, PaintCommand, UiToBevy, UvLayerCommand};

/// Pieces of the texture along an edge of the cube.
const PIECES: u32 = 4;
/// Pieces that would fit beside each other on the texture.
const COLUMNS: u32 = 10;

/// A cube with rounded corners and bumps. Every side has `side` times `side` faces.
fn sculpture(side: u32) -> PolyMesh {
    let count = side * PIECES;
    let line = count + 1;
    let mut points = Vec::new();
    let mut faces = Vec::new();
    let mut known = std::collections::HashMap::new();
    for wall in 0..6 {
        let axis = [Vec3::X, Vec3::Y, Vec3::Z][wall as usize / 2];
        let out = if wall % 2 == 0 { axis } else { -axis };
        let (right, up) = out.any_orthonormal_pair();
        let numbers: Vec<u32> = (0..line * line)
            .map(|i| {
                let place = |i: u32| 2 * i as i32 - count as i32;
                let (x, y) = (place(i % line), place(i / line));
                let cell = out * count as f32 + right * x as f32 + up * y as f32;
                *known.entry(cell.as_ivec3()).or_insert_with(|| {
                    let flat = cell / count as f32;
                    let round = flat.lerp(flat.normalize(), 0.4) * 0.8;
                    let bump = (round * 40.0).to_array().map(f32::sin);
                    points.push(round * (1.0 + 0.01 * (bump[0] + bump[1] * bump[2])));
                    points.len() as u32 - 1
                })
            })
            .collect();
        for i in 0..count * count {
            let (x, y) = (i % count, i / count);
            let piece = wall * PIECES * PIECES + y / side * PIECES + x / side;
            let origin = Vec2::new((piece % COLUMNS) as f32, (piece / COLUMNS) as f32);
            let corners = [(0, 0), (1, 0), (1, 1), (0, 1)].map(|(dx, dy)| {
                let inside = Vec2::new((x % side + dx) as f32, (y % side + dy) as f32);
                let uv = origin + 0.05 + inside / side as f32 * 0.9;
                Corner {
                    vertex: numbers[((y + dy) * line + x + dx) as usize],
                    uv: uv / COLUMNS as f32,
                    hard: false,
                }
            });
            faces.push(NewFace {
                corners: corners.into(),
                smooth: true,
            });
        }
    }
    PolyMesh::from_faces(points, faces, true).unwrap()
}

/// Such an object with a stroke of paint and bricks all over it, before it is edited.
fn painted(mesh: PolyMesh) -> Editor {
    let mut studio = Studio::new();
    crate::sculpt_mode::headless(&mut studio.app);
    studio.app.add_plugins(MeshEditModePlugin);
    let object = studio.cube;
    let world = studio.app.world_mut();
    let mut asset = Mesh::from(Cuboid::default());
    let polygons = ModelPolygons::show(mesh, &mut asset);
    let handle = world.resource_mut::<Assets<Mesh>>().add(asset);
    let parts = (Mesh3d(handle), polygons, crate::Selected);
    world.entity_mut(object).insert(parts);
    let mode = EditMode::Paint;
    studio.send(UiToBevy::SetEditMode { mode });
    studio.settle();
    studio.paint(PaintCommand::SetBrushColor {
        color: [1.0, 0.0, 0.0, 1.0],
    });
    studio.drag(500.0);
    let command = LiveLayerCommand::CreateMaterial {
        material: "bricks".into(),
    };
    let command = UvLayerCommand::Live { command };
    studio.paint(PaintCommand::UvLayers { command });
    let mut editor = Editor {
        app: studio.app,
        object,
        window: studio.window,
    };
    follow_material(&mut editor);
    let mode = EditMode::None;
    let command = UiToBevy::SetEditMode { mode };
    assert!(crate::dispatch_brush_ui_command(
        editor.app.world_mut(),
        &command
    ));
    editor.app.update();
    editor.app.update();
    editor
}

/// Make the object a sculpted one with the same texture, by subdividing one with fewer
/// faces twice.
fn sculpt(editor: &mut Editor, side: u32) {
    use sculpting::{ChunkedMesh, LevelChange, Operation};
    let mut asset = Mesh::from(Cuboid::default());
    ModelPolygons::show(sculpture(side), &mut asset);
    let mut mesh = ChunkedMesh::from_bevy_mesh(&asset).unwrap();
    for change in [LevelChange::Add, LevelChange::Add, LevelChange::DeleteLower] {
        mesh = Operation::Level(change).apply(&mesh).unwrap();
    }
    let mut asset = mesh.to_bevy_mesh();
    let tangents = crate::painted_relief::new_tangents(&asset).unwrap();
    asset.insert_attribute(Mesh::ATTRIBUTE_TANGENT, tangents);
    let surface = crate::sculpt_mode::SculptSurface::new(mesh, &asset);
    let world = editor.app.world_mut();
    let handle = world.get::<Mesh3d>(editor.object).unwrap().0.clone();
    let mut meshes = world.resource_mut::<Assets<Mesh>>();
    meshes.insert(handle.id(), asset).unwrap();
    let mut object = world.entity_mut(editor.object);
    object.remove::<ModelPolygons>().insert(surface);
    follow_material(editor);
}

/// Let the material be worked out again for the present shape.
fn follow_material(editor: &mut Editor) {
    let world = editor.app.world();
    let id = world.get::<crate::PaintableMesh>(editor.object);
    let id = id.unwrap().mesh_id;
    while crate::live_layers::settled(editor.app.world(), id, |_, _| true).is_err() {
        editor.app.update();
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// Click as the window tells it, because this app reads its input itself.
fn click(editor: &mut Editor, at: Vec3) {
    use bevy::input::mouse::MouseButtonInput;
    use bevy::window::WindowEvent;
    editor.point(at);
    for state in [
        bevy::input::ButtonState::Pressed,
        bevy::input::ButtonState::Released,
    ] {
        let event = MouseButtonInput {
            button: MouseButton::Left,
            state,
            window: editor.window,
        };
        let world = editor.app.world_mut();
        world.write_message(event);
        world.write_message(WindowEvent::MouseButtonInput(event));
        editor.app.update();
    }
}

/// The layers of paint, the lowest first.
fn layers(editor: &Editor) -> painting::uv_layers::UvLayersDocument {
    let world = editor.app.world();
    let id = world.get::<crate::PaintableMesh>(editor.object);
    let paint = world.resource::<crate::MeshPaintingResource>();
    paint
        .uv_layers(id.unwrap().mesh_id)
        .unwrap()
        .document()
        .clone()
}

/// The polygons that the object has now.
fn own(editor: &Editor) -> PolyMesh {
    let polygons = editor.app.world().get::<ModelPolygons>(editor.object);
    assert!(polygons.unwrap().current(editor.asset()).is_some());
    polygons.unwrap().mesh.clone()
}

#[test]
fn new_faces_take_paint_along_and_the_rest_keeps_its_own() {
    let mut editor = painted(sculpture(8));
    let e = &mut editor;
    let (before, painted) = (own(e), layers(e));
    let size = (painted.width, painted.height);
    assert_eq!(painted.layers.len(), 2);
    e.enter();
    e.faces_mode();
    let front = Vec3::new(0.02, 0.02, 0.8);
    click(e, front);
    assert_eq!(e.selected()[2], 1);
    e.command(ModelingCommand::Run(EXTRUDE));
    let extruded = e.mesh();
    e.send(MeshEditEvent::Exit);
    assert!(e.errors().is_empty(), "{:?}", e.errors());
    let after = own(e);
    assert_eq!(after.face_count(), before.face_count() + 4);
    assert!(painting::poly_mesh::room::is_paintable(&after, size));

    // Only the sides of the extrusion got other coordinates.
    let texel = |uv: Vec2| {
        let [x, y] = (uv * Vec2::new(size.0 as f32, size.1 as f32)).to_array();
        y as usize * size.0 as usize + x as usize
    };
    let mut sides = Vec::new();
    for face in after.faces() {
        let uvs = |mesh: &PolyMesh| mesh.face(face).iter().map(|c| c.uv).collect::<Vec<_>>();
        if uvs(&after) != uvs(&extruded) {
            sides.push(texel(uvs(&after).iter().sum::<Vec2>() / 4.0));
        }
    }
    assert_eq!(sides.len(), 4);
    let red = [1.0, 0.0, 0.0, 1.0];
    let stroke = &painted.layers[0].pixels;
    let moved = layers(e);
    for side in &sides {
        assert_ne!(stroke[*side], red, "it was free");
        assert_eq!(moved.layers[0].pixels[*side], red, "like the face below");
    }
    let changed = stroke.iter().zip(&moved.layers[0].pixels);
    let changed: Vec<_> = changed.filter(|(old, new)| old != new).collect();
    assert!(changed.len() > 100, "{}", changed.len());
    assert!(changed.iter().all(|(old, _)| old[3] == 0.0), "it was free");
    follow_material(e);

    // Its steps are still there, and undoing leaves the paint of the others alone.
    e.enter();
    assert!(e.session().can_undo());
    e.command(ModelingCommand::Undo);
    assert_eq!(e.mesh(), before);
    e.send(MeshEditEvent::Exit);
    assert_eq!(own(e), before);
    let place = texel(before.face(0)[0].uv.lerp(before.face(0)[2].uv, 0.5));
    let last = layers(e);
    assert_eq!(last.layers[0].pixels[place], stroke[place]);
}

#[test]
fn tangents_are_those_of_the_renderer() {
    use bevy::mesh::VertexAttributeValues;
    // More faces than are drawn together.
    let mesh = sculpture(12);
    let mut asset = Mesh::from(Cuboid::default());
    asset.generate_tangents().unwrap();
    ModelPolygons::show(mesh, &mut asset);
    let tangents = |asset: &Mesh| match asset.attribute(Mesh::ATTRIBUTE_TANGENT) {
        Some(VertexAttributeValues::Float32x4(tangents)) => tangents.clone(),
        _ => panic!("no tangents"),
    };
    let own = tangents(&asset);
    asset.generate_tangents().unwrap();
    let expected = tangents(&asset);
    assert_eq!(own.len(), expected.len());
    let differ = own.iter().zip(&expected).filter(|(a, b)| {
        let [a, b] = [a, b].map(|t| Vec4::from_array(**t));
        a.w != b.w || a.truncate().dot(b.truncate()) < 0.9999
    });
    assert_eq!(differ.count(), 0);
}

/// Times of opening and leaving a painted object with new faces. Run it with
/// optimization. `PENTIMENTO_SIDES` lists faces along a quarter of an edge; 229 makes
/// five million faces.
#[test]
#[ignore = "measures time"]
fn time_of_editing_painted_objects() {
    let sides = std::env::var("PENTIMENTO_SIDES").unwrap_or("100".into());
    for side in sides.split_whitespace().map(|s| s.parse::<u32>().unwrap()) {
        let mut editor = painted(sculpture(side));
        let e = &mut editor;
        let entity = e.object;
        for source in ["polygons", "triangles", "sculpture"] {
            match source {
                "triangles" => {
                    // As after importing it.
                    let world = e.app.world_mut();
                    world.entity_mut(entity).remove::<ModelPolygons>();
                }
                "sculpture" => sculpt(e, side / 4),
                _ => {}
            }
            measure("enter", e, |e| e.send(MeshEditEvent::Enter { entity }));
            assert!(e.state().target_entity.is_some(), "{:?}", e.errors());
            let [_, _, faces] = e.counts();
            println!("--- {faces} faces from {source}, {}", memory());
            e.faces_mode();
            click(e, Vec3::new(0.02, 0.02, 0.8));
            e.settle();
            assert_eq!(e.selected()[2], 1);
            measure("extrude", e, |e| e.command(ModelingCommand::Run(EXTRUDE)));
            measure("leave", e, |e| e.send(MeshEditEvent::Exit));
            assert_eq!(e.state().target_entity, None);
            measure("idle frame", e, |e| e.app.update());
            let start = Instant::now();
            follow_material(e);
            let seconds = start.elapsed().as_secs_f64();
            println!("material after {seconds:.2} s, {}", memory());
            assert!(e.errors().is_empty(), "{:?}", e.errors());
        }
    }
}
