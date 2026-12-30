//! Modeling through the real commands, keys and pointer.
mod large;

use super::*;
use crate::sculpt_mode::SculptingData;
use crate::{SculptEvent, SculptState};
use bevy::camera::visibility::RenderLayers;
use bevy::camera::{ComputedCameraValues, RenderTargetInfo};
use bevy::ecs::system::RunSystemOnce;
use bevy::window::PrimaryWindow;
use painting::poly_mesh::PolyMesh;
use pentimento_ipc::{ExtrudeAlong, ModelAction, ModelMenu, ModelOperation, ProjectCommand};

/// The window is a square of 1000 pixels, 4 units in front of the origin.
const EYE: Vec3 = Vec3::new(0.0, 0.0, 4.0);

struct Editor {
    app: App,
    object: Entity,
    window: Entity,
}

impl Editor {
    fn new(mesh: impl Into<Mesh>) -> Self {
        let mut app = crate::sculpt_mode::tests::project_sculpt_app();
        app.init_resource::<Assets<Image>>()
            .init_resource::<crate::PaintingResource>()
            .init_resource::<crate::project::ProjectState>()
            .init_resource::<crate::ProjectionTargets>()
            .init_resource::<FrontendInputBlockState>()
            .init_resource::<ButtonInput<KeyCode>>()
            .init_resource::<ButtonInput<MouseButton>>()
            .add_message::<MouseWheel>()
            .add_plugins(MeshEditModePlugin);
        let window = app
            .world_mut()
            .spawn((
                Window {
                    resolution: (1000, 1000).into(),
                    ..default()
                },
                PrimaryWindow,
            ))
            .id();
        let view = Transform::from_translation(EYE).looking_at(Vec3::ZERO, Vec3::Y);
        let clip_from_view =
            bevy::math::proj::perspective_infinite_reverse(std::f32::consts::FRAC_PI_4, 1.0, 0.1);
        app.world_mut().spawn((
            crate::MainCamera,
            crate::OrbitCamera::default(),
            Camera {
                computed: ComputedCameraValues {
                    clip_from_view,
                    target_info: Some(RenderTargetInfo {
                        physical_size: UVec2::splat(1000),
                        scale_factor: 1.0,
                    }),
                    ..default()
                },
                ..default()
            },
            view,
            GlobalTransform::from(view),
        ));
        let mesh = app.world_mut().resource_mut::<Assets<Mesh>>().add(mesh);
        let material = app
            .world_mut()
            .resource_mut::<Assets<StandardMaterial>>()
            .add(StandardMaterial::default());
        let object = app
            .world_mut()
            .spawn((
                Name::new("Object"),
                Mesh3d(mesh),
                MeshMaterial3d(material),
                Transform::default(),
                GlobalTransform::IDENTITY,
            ))
            .id();
        Self {
            app,
            object,
            window,
        }
    }
    fn cube() -> Self {
        let mut editor = Self::new(Cuboid::new(1.0, 1.0, 1.0));
        editor.enter();
        editor
    }
    fn send(&mut self, event: MeshEditEvent) {
        self.app.world_mut().write_message(event);
        self.app.update();
    }
    fn enter(&mut self) {
        let entity = self.object;
        self.send(MeshEditEvent::Enter { entity });
        self.finish_opening();
        assert!(self.state().target_entity.is_some(), "{:?}", self.errors());
    }
    /// Wait for a large object that was announced first.
    fn finish_opening(&mut self) {
        while self.state().opening.is_some() {
            self.app.update();
        }
    }
    /// Wait for work in the background and until the result is shown.
    fn settle(&mut self) {
        loop {
            let state = self.state();
            let session = state.session.as_ref();
            let working = session.is_some_and(|s| s.has_preview() && s.is_working());
            let shown = session.is_none_or(|session| state.display.shows(session.shown()));
            if !working && shown && state.writing.is_none() && state.waiting.is_empty() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
            self.app.update();
        }
    }
    /// Messages to the interfaces since the last call.
    fn heard(&mut self) -> Vec<BevyToUi> {
        let mut outbound = self.app.world_mut().resource_mut::<OutboundUiMessages>();
        outbound.drain()
    }
    fn command(&mut self, command: ModelingCommand) {
        self.send(MeshEditEvent::Command(command));
    }
    fn state(&self) -> &MeshEditState {
        self.app.world().resource()
    }
    fn session(&self) -> &Session {
        self.state().session.as_ref().unwrap()
    }
    fn mesh(&self) -> PolyMesh {
        self.session().now().mesh.clone()
    }
    fn counts(&self) -> [usize; 3] {
        self.state().display.counts().totals
    }
    fn selected(&self) -> [usize; 3] {
        self.state().display.counts().selected
    }
    fn asset(&self) -> &Mesh {
        let world = self.app.world();
        let handle = &world.get::<Mesh3d>(self.object).unwrap().0;
        world.resource::<Assets<Mesh>>().get(handle).unwrap()
    }
    fn errors(&self) -> Vec<String> {
        let messages = &self.app.world().resource::<OutboundUiMessages>().messages;
        let error = |message: &BevyToUi| match message {
            BevyToUi::Error { message, .. } => Some(message.clone()),
            _ => None,
        };
        messages.iter().filter_map(error).collect()
    }
    fn parts(&mut self) -> usize {
        let world = self.app.world_mut();
        world
            .query_filtered::<Entity, With<ModelDisplay>>()
            .iter(world)
            .count()
    }
    /// Press keys together; the last one is new in this frame.
    fn press(&mut self, keys: &[KeyCode]) {
        let mut input = self.app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
        for key in keys {
            input.press(*key);
        }
        for key in &keys[..keys.len() - 1] {
            input.clear_just_pressed(*key);
        }
        self.app.update();
        let mut input = self.app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
        input.reset_all();
    }
    fn hold(&mut self, keys: &[KeyCode]) {
        let mut input = self.app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
        input.reset_all();
        for key in keys {
            input.press(*key);
            input.clear_just_pressed(*key);
        }
    }
    /// Move the pointer over a point of the scene.
    fn point(&mut self, at: Vec3) {
        let depth = EYE.z - at.z;
        let scale = 500.0 / (depth * std::f32::consts::FRAC_PI_8.tan());
        let pixel = Vec2::new(500.0 + at.x * scale, 500.0 - at.y * scale);
        let mut window = self.app.world_mut().get_mut::<Window>(self.window).unwrap();
        window.set_cursor_position(Some(pixel));
        self.app.update();
    }
    fn button(&mut self, down: bool) {
        let mut buttons = self
            .app
            .world_mut()
            .resource_mut::<ButtonInput<MouseButton>>();
        if down {
            buttons.press(MouseButton::Left);
        } else {
            buttons.release(MouseButton::Left);
        }
        self.app.update();
        let mut buttons = self
            .app
            .world_mut()
            .resource_mut::<ButtonInput<MouseButton>>();
        buttons.clear();
    }
    fn click(&mut self, at: Vec3) {
        self.point(at);
        self.button(true);
        self.button(false);
    }
    fn drag(&mut self, from: Vec3, to: Vec3) {
        self.point(from);
        self.button(true);
        self.point(from.lerp(to, 0.5));
        self.point(to);
        self.button(false);
    }
    fn faces_mode(&mut self) {
        self.send(MeshEditEvent::SetSelectionMode(MeshSelectionMode::Face));
    }
    /// Select the face toward the camera.
    fn front_face(&mut self) {
        self.faces_mode();
        self.click(Vec3::new(0.1, 0.1, 0.5));
        assert_eq!(self.selected(), [4, 4, 1]);
    }
    fn highest_z(&self) -> f32 {
        let mesh = self.mesh();
        mesh.positions().iter().fold(f32::MIN, |z, p| z.max(p.z))
    }
}

const EXTRUDE: ModelOperation = ModelOperation::Extrude {
    distance: 0.5,
    along: ExtrudeAlong::Together,
};

#[test]
fn plain_tab_does_not_replace_sculpt_owner() {
    let mut world = World::new();
    world.init_resource::<ButtonInput<KeyCode>>();
    world.init_resource::<ActiveCanvasPlane>();
    world.init_resource::<FrontendInputBlockState>();
    world.init_resource::<MeshEditState>();
    world.init_resource::<Messages<MeshEditEvent>>();
    let entity = world.spawn((Selected, Mesh3d(Handle::default()))).id();
    world.insert_resource(EditModeState {
        mode: EditMode::Sculpt,
        target_entity: Some(entity),
    });
    world
        .resource_mut::<ButtonInput<KeyCode>>()
        .press(KeyCode::Tab);
    world.run_system_once(handle_tab_key).unwrap();
    assert_eq!(world.resource::<Messages<MeshEditEvent>>().len(), 0);
    let mode = world.resource::<EditModeState>();
    assert_eq!(mode.mode, EditMode::Sculpt);
    assert_eq!(mode.target_entity, Some(entity));
}

#[test]
fn direct_mesh_entry_cannot_replace_sculpt_owner() {
    let mut world = World::new();
    world.init_resource::<MeshEditState>();
    world.init_resource::<Assets<Mesh>>();
    world.init_resource::<OutboundUiMessages>();
    world.init_resource::<Messages<MeshEditEvent>>();
    let entity = world.spawn_empty().id();
    world.insert_resource(EditModeState {
        mode: EditMode::Sculpt,
        target_entity: Some(entity),
    });
    world.write_message(MeshEditEvent::Enter { entity });
    world.run_system_once(handle_events).unwrap();
    let mode = world.resource::<EditModeState>();
    assert_eq!(mode.mode, EditMode::Sculpt);
    assert_eq!(mode.target_entity, Some(entity));
    assert!(world.resource::<MeshEditState>().target_entity.is_none());
    assert!(matches!(
        world.resource::<OutboundUiMessages>().messages.as_slice(),
        [BevyToUi::Error { code, .. }] if code == "sculpt_session_active"
    ));
}

#[test]
fn the_object_is_hidden_behind_its_polygons_until_the_mode_ends() {
    let mut editor = Editor::cube();
    let before = editor.asset().clone();
    assert_eq!(editor.counts(), [8, 12, 6]);
    assert!(editor.parts() >= 2);
    let layers = |editor: &Editor| {
        let world = editor.app.world();
        world.get::<RenderLayers>(editor.object).cloned()
    };
    assert_eq!(layers(&editor), Some(RenderLayers::none()));
    editor.send(MeshEditEvent::Exit);
    assert_eq!(editor.parts(), 0);
    assert_eq!(layers(&editor), None);
    let positions = |mesh: &Mesh| {
        let positions = mesh.attribute(Mesh::ATTRIBUTE_POSITION).unwrap();
        positions.as_float3().unwrap().to_vec()
    };
    assert_eq!(
        positions(editor.asset()),
        positions(&before),
        "only looked at"
    );
    let mode = editor.app.world().resource::<EditModeState>();
    assert_eq!(mode.mode, EditMode::None);
}

#[test]
fn extruding_the_clicked_face_can_be_adjusted_undone_and_redone() {
    let mut editor = Editor::cube();
    let cube = editor.mesh();
    editor.front_face();
    editor.command(ModelingCommand::Run(EXTRUDE));
    assert_eq!(editor.counts(), [12, 20, 10]);
    assert_eq!(editor.highest_z(), 1.0);
    let extruded = editor.mesh();
    let farther = ModelOperation::Extrude {
        distance: 0.75,
        along: ExtrudeAlong::Together,
    };
    editor.command(ModelingCommand::Adjust(farther));
    assert_eq!(editor.highest_z(), 1.25);
    assert_eq!(editor.session().last(), Some(farther));
    editor.command(ModelingCommand::Adjust(EXTRUDE));
    assert_eq!(editor.mesh(), extruded);
    let adjusted = editor.mesh();
    editor.command(ModelingCommand::Undo);
    assert_eq!(editor.mesh(), cube, "adjusting is part of the same step");
    assert_eq!(editor.counts(), [8, 12, 6]);
    editor.command(ModelingCommand::Redo);
    assert_eq!(editor.mesh(), adjusted);
    editor.command(ModelingCommand::Undo);
    editor.command(ModelingCommand::Undo);
    assert_eq!(editor.mesh(), cube);
    assert!(editor.errors().is_empty(), "{:?}", editor.errors());
}

#[test]
fn leaving_and_returning_keeps_polygons_and_steps() {
    let mut editor = Editor::cube();
    editor.front_face();
    editor.command(ModelingCommand::Run(EXTRUDE));
    let extruded = editor.mesh();
    editor.send(MeshEditEvent::Exit);
    // Ten quads.
    assert_eq!(editor.asset().indices().unwrap().len(), 60);
    editor.enter();
    assert_eq!(editor.mesh(), extruded);
    editor.command(ModelingCommand::Undo);
    assert_eq!(editor.counts(), [8, 12, 6]);
    editor.send(MeshEditEvent::Exit);
    assert_eq!(editor.asset().indices().unwrap().len(), 36);
}

#[test]
fn an_asset_shared_with_another_object_changes_for_the_edited_one_only() {
    let mut editor = Editor::cube();
    let handle = editor
        .app
        .world()
        .get::<Mesh3d>(editor.object)
        .unwrap()
        .clone();
    editor.app.world_mut().spawn(handle.clone());
    editor.front_face();
    editor.command(ModelingCommand::Run(EXTRUDE));
    editor.send(MeshEditEvent::Exit);
    let meshes = editor.app.world().resource::<Assets<Mesh>>();
    assert_eq!(meshes.get(&handle.0).unwrap().indices().unwrap().len(), 36);
    assert_eq!(editor.asset().indices().unwrap().len(), 60);
}

#[test]
fn keys_move_the_selection_along_an_axis_by_a_typed_number() {
    let mut editor = Editor::cube();
    let cube = editor.mesh();
    editor.front_face();
    editor.press(&[KeyCode::KeyG]);
    assert!(is_busy(editor.app.world()));
    let hold = *editor.app.world().resource::<ViewHold>();
    assert!(hold.view && hold.wheel && hold.keys);
    editor.press(&[KeyCode::KeyZ]);
    for key in [KeyCode::Digit2, KeyCode::Period, KeyCode::Digit5] {
        editor.press(&[key]);
    }
    assert_eq!(editor.mesh(), cube, "nothing changed yet");
    editor.press(&[KeyCode::Enter]);
    assert_eq!(editor.highest_z(), 3.0);
    assert!(!is_busy(editor.app.world()));
    // Escape leaves everything as it was.
    let moved = editor.mesh();
    editor.press(&[KeyCode::KeyS]);
    editor.press(&[KeyCode::Digit3]);
    editor.press(&[KeyCode::Escape]);
    assert_eq!(editor.mesh(), moved);
    editor.press(&[KeyCode::ControlLeft, KeyCode::KeyZ]);
    assert_eq!(editor.mesh(), cube);
    editor.press(&[KeyCode::ControlLeft, KeyCode::ShiftLeft, KeyCode::KeyZ]);
    assert_eq!(editor.mesh(), moved);
}

#[test]
fn numbers_can_be_typed_while_the_pointer_is_over_the_interface() {
    let mut editor = Editor::cube();
    editor.front_face();
    editor
        .app
        .world_mut()
        .resource_mut::<FrontendInputBlockState>()
        .block_pointer = true;
    for key in [KeyCode::KeyE, KeyCode::Digit2, KeyCode::Enter] {
        editor.press(&[key]);
    }
    assert_eq!(editor.counts(), [12, 20, 10]);
    assert_eq!(editor.highest_z(), 2.5);
}

#[test]
fn typing_in_a_field_does_not_model() {
    let mut editor = Editor::cube();
    editor.front_face();
    let mut blocks = editor
        .app
        .world_mut()
        .resource_mut::<FrontendInputBlockState>();
    blocks.block_keyboard = true;
    editor.press(&[KeyCode::KeyG]);
    editor.press(&[KeyCode::KeyX]);
    assert!(!is_busy(editor.app.world()));
    assert!(editor.state().controls.menu.is_none());
}

#[test]
fn the_pointer_selects_elements_boxes_and_loops() {
    let mut editor = Editor::cube();
    editor.click(Vec3::splat(0.5));
    assert_eq!(editor.selected(), [1, 0, 0]);
    editor.hold(&[KeyCode::ShiftLeft]);
    editor.click(Vec3::new(-0.5, 0.5, 0.5));
    assert_eq!(editor.selected(), [2, 1, 0]);
    editor.hold(&[]);
    editor.click(Vec3::new(1.4, 1.4, 0.0));
    assert_eq!(editor.selected(), [0; 3], "beside the object");
    // Vertices behind the front face are hidden from the box.
    editor.drag(Vec3::new(-0.9, -0.9, 0.5), Vec3::new(0.9, 0.9, 0.5));
    assert_eq!(editor.selected(), [4, 4, 1]);
    editor.press(&[KeyCode::AltLeft, KeyCode::KeyZ]);
    assert!(editor.state().controls.see_through);
    editor.drag(Vec3::new(-0.9, -0.9, 0.5), Vec3::new(0.9, 0.9, 0.5));
    assert_eq!(editor.selected(), [8, 12, 6]);
    editor.press(&[KeyCode::AltLeft, KeyCode::KeyZ]);
    // A ring of four faces around the cube.
    editor.press(&[KeyCode::Digit3]);
    editor.hold(&[KeyCode::AltLeft]);
    editor.click(Vec3::new(0.5, 0.0, 0.5));
    assert_eq!(editor.selected()[2], 4);
    editor.hold(&[]);
    editor.press(&[KeyCode::KeyA]);
    assert_eq!(editor.selected()[2], 6);
    editor.press(&[KeyCode::KeyA]);
    assert_eq!(editor.selected()[2], 0);
}

#[test]
fn dragging_with_the_extrude_tool_pulls_out_the_face_under_the_pointer() {
    let mut editor = Editor::cube();
    editor.faces_mode();
    editor.send(MeshEditEvent::SetTool(MeshEditTool::Extrude));
    editor.drag(Vec3::new(0.1, 0.0, 0.5), Vec3::new(0.1, 0.4, 0.5));
    assert_eq!(editor.counts(), [12, 20, 10]);
    assert!(editor.highest_z() > 0.7, "{}", editor.highest_z());
    assert!(editor.session().last().is_some());
}

#[test]
fn loop_cut_follows_the_pointer_and_the_knife_waits_for_enter() {
    let mut editor = Editor::cube();
    editor.press(&[KeyCode::ControlLeft, KeyCode::KeyR]);
    editor.point(Vec3::new(0.5, 0.05, 0.5));
    let Some(control::Running::Loop { lines, .. }) = &editor.state().controls.running else {
        panic!("loop cut waits for a click");
    };
    assert_eq!(lines.len(), 4);
    editor.press(&[KeyCode::Digit2]);
    editor.button(true);
    editor.button(false);
    // Two loops of four vertices.
    assert_eq!(editor.counts(), [16, 28, 14]);
    assert!(editor.state().controls.running.is_none(), "used once");

    editor.command(ModelingCommand::Undo);
    editor.press(&[KeyCode::KeyK]);
    editor.click(Vec3::new(-0.5, 0.0, 0.5));
    editor.click(Vec3::new(0.5, 0.0, 0.5));
    assert_eq!(editor.counts(), [8, 12, 6]);
    assert!(is_busy(editor.app.world()));
    editor.press(&[KeyCode::Enter]);
    assert_eq!(editor.counts()[2], 7, "{:?}", editor.errors());
    assert_eq!(editor.counts()[0], 10);
}

#[test]
fn reading_the_project_leaves_a_waiting_tool_alone() {
    let mut editor = Editor::cube();
    editor.front_face();
    editor.command(ModelingCommand::Run(EXTRUDE));
    let read = |editor: &mut Editor| crate::project_revision(editor.app.world_mut()).unwrap();
    editor.press(&[KeyCode::ControlLeft, KeyCode::KeyR]);
    let before = read(&mut editor);
    let running = &editor.state().controls.running;
    assert!(matches!(running, Some(control::Running::Loop { .. })));
    assert_eq!(read(&mut editor), before);
    let [_, _, faces] = editor.counts();
    editor.point(Vec3::new(0.5, 0.05, 0.5));
    editor.button(true);
    editor.button(false);
    assert!(editor.counts()[2] > faces, "{:?}", editor.errors());
    editor.press(&[KeyCode::KeyK]);
    assert_ne!(read(&mut editor), before);
    let running = &editor.state().controls.running;
    assert!(matches!(running, Some(control::Running::Knife { .. })));
}

#[test]
fn menus_wait_for_a_letter() {
    let mut editor = Editor::cube();
    editor.press(&[KeyCode::KeyX]);
    assert_eq!(editor.errors(), ["Select something first."]);
    editor.front_face();
    editor.press(&[KeyCode::KeyX]);
    assert_eq!(editor.state().controls.menu, Some(ModelMenu::Delete));
    editor.press(&[KeyCode::KeyF]);
    assert_eq!(editor.counts(), [8, 12, 5]);
    // Close the hole again.
    editor.press(&[KeyCode::Digit2]);
    editor.press(&[KeyCode::KeyA]);
    editor.press(&[KeyCode::KeyF]);
    assert_eq!(editor.counts(), [8, 12, 6], "{:?}", editor.errors());
}

fn file(editor: &mut Editor, command: ProjectCommand) -> bool {
    crate::project::dispatch(editor.app.world_mut(), &command);
    crate::project::wait_for_project_operation(editor.app.world_mut());
    let messages = &editor.app.world().resource::<OutboundUiMessages>().messages;
    let result = messages.iter().rev().find_map(|message| match message {
        BevyToUi::ProjectOperationFinished { success, .. } => Some(*success),
        _ => None,
    });
    result.unwrap()
}

#[test]
fn saving_while_modeling_keeps_the_polygons() {
    let mut editor = Editor::cube();
    editor.front_face();
    editor.command(ModelingCommand::Run(EXTRUDE));
    let inset = ModelOperation::Inset {
        width: 0.1,
        depth: 0.0,
        each: false,
    };
    editor.command(ModelingCommand::Run(inset));
    let saved = editor.mesh();
    let folder = std::env::temp_dir().join(format!("pentimento-model-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let path = folder
        .join("model.pentimento")
        .to_string_lossy()
        .into_owned();
    // Let the last commands settle.
    editor.app.update();
    editor.app.update();
    editor.press(&[KeyCode::KeyG]);
    assert!(!file(
        &mut editor,
        ProjectCommand::Save { path: path.clone() }
    ));
    editor.press(&[KeyCode::Escape]);
    let done = file(&mut editor, ProjectCommand::Save { path: path.clone() });
    assert!(done, "{:?}", editor.errors());
    assert!(editor.state().target_entity.is_some(), "still modeling");
    assert_eq!(editor.mesh(), saved);
    editor.command(ModelingCommand::Act(ModelAction::DeleteFaces));
    editor.app.update();
    editor.app.update();
    assert!(file(
        &mut editor,
        ProjectCommand::Open { path: path.clone() }
    ));
    assert_eq!(editor.state().target_entity, None);
    assert_eq!(editor.parts(), 0);
    let world = editor.app.world_mut();
    let mut objects = world.query::<(Entity, &Name)>();
    editor.object = objects
        .iter(world)
        .find(|(_, name)| name.as_str() == "Object")
        .unwrap()
        .0;
    editor.enter();
    assert_eq!(editor.mesh(), saved);
    // Polygons that do not belong to the triangles are refused.
    let mut json = crate::project_file_as_json(std::path::Path::new(&path)).unwrap();
    json["objects"][0]["polygons"]["sizes"] = serde_json::json!([]);
    std::fs::write(&path, serde_json::to_vec(&json).unwrap()).unwrap();
    assert!(!file(&mut editor, ProjectCommand::Open { path }));
    std::fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn sculpting_continues_with_the_edited_shape() {
    let mut editor = Editor::cube();
    editor.front_face();
    editor.command(ModelingCommand::Run(EXTRUDE));
    editor.send(MeshEditEvent::Exit);
    let entity = editor.object;
    let world = editor.app.world_mut();
    world.write_message(SculptEvent::Enter { entity });
    editor.app.update();
    assert!(editor.app.world().resource::<SculptState>().active);
    let data = editor.app.world().resource::<SculptingData>();
    assert_eq!(data.chunked_mesh.as_ref().unwrap().total_face_count(), 20);
}

#[test]
fn deleting_the_object_ends_the_mode() {
    let mut editor = Editor::cube();
    let object = editor.object;
    editor.app.world_mut().entity_mut(object).despawn();
    editor.app.update();
    assert_eq!(editor.state().target_entity, None);
    assert_eq!(editor.parts(), 0);
}

#[test]
fn a_large_object_is_announced_before_it_is_opened() {
    let mut editor = Editor::new(Cuboid::new(1.0, 1.0, 1.0));
    let entity = editor.object;
    editor.heard();
    announce(editor.app.world_mut(), entity, 2_000_000);
    let heard = editor.heard();
    let said = heard.iter().any(|message| {
        matches!(message, BevyToUi::ModelingStateChanged(state)
            if state.running.as_deref().is_some_and(|text| text.contains("2.0 million")))
    });
    assert!(said);
    // Nothing is selected of it, whatever was of an earlier object.
    let none = |message: &BevyToUi| {
        matches!(
            message,
            BevyToUi::MeshEditSelectionChanged {
                vertex_count: 0,
                edge_count: 0,
                face_count: 0,
            }
        )
    };
    assert!(heard.iter().any(none));
    // It is not open yet, and asking again changes nothing.
    editor.send(MeshEditEvent::Enter { entity });
    assert!(editor.state().target_entity.is_none());
    editor.finish_opening();
    assert_eq!(editor.state().target_entity, Some(entity));
    let last = editor.heard().into_iter().rev().find_map(|m| match m {
        BevyToUi::ModelingStateChanged(state) => Some(state),
        _ => None,
    });
    assert_eq!(last.unwrap().running, None);
}

#[test]
fn an_announced_object_can_be_left_or_deleted_before_it_opens() {
    for deleted in [false, true] {
        let mut editor = Editor::new(Cuboid::new(1.0, 1.0, 1.0));
        let entity = editor.object;
        announce(editor.app.world_mut(), entity, 2_000_000);
        editor.heard();
        if deleted {
            editor.app.world_mut().despawn(entity);
            editor.finish_opening();
        } else {
            editor.send(MeshEditEvent::Exit);
        }
        assert!(editor.state().opening.is_none());
        assert!(editor.state().target_entity.is_none());
        assert!(editor.errors().is_empty(), "{:?}", editor.errors());
        let off = |m: &BevyToUi| matches!(m, BevyToUi::MeshEditModeChanged { active: false, .. });
        assert!(editor.heard().iter().any(off));
    }
}

/// Draws without a window, so it says whether the shader works at all. The picture is
/// written to the file that `PENTIMENTO_MODEL_PICTURE` names.
#[test]
#[ignore = "needs a graphics adapter"]
fn wires_points_and_selected_faces_are_drawn_over_the_surface() {
    use bevy::camera::RenderTarget;
    use bevy::core_pipeline::tonemapping::Tonemapping;
    use bevy::render::RenderPlugin;
    use bevy::render::gpu_readback::{Readback, ReadbackComplete};
    use bevy::render::render_resource::{TextureFormat, TextureUsages};

    #[derive(Resource, Default)]
    struct Picture(Vec<u8>);

    const SIZE: usize = 512;
    let mut app = App::new();
    crate::offscreen::graphics(
        &mut app,
        RenderPlugin {
            synchronous_pipeline_compilation: true,
            ..default()
        },
    )
    .init_resource::<EditModeState>()
    .init_resource::<ActiveCanvasPlane>()
    .init_resource::<OutboundUiMessages>()
    .init_resource::<FrontendInputBlockState>()
    .init_resource::<crate::PaintMode>()
    .init_resource::<crate::PaintingResource>()
    .init_resource::<Picture>()
    .add_message::<crate::PaintEvent>()
    .insert_resource(ClearColor(Color::BLACK))
    .add_plugins(MeshEditModePlugin);
    let mut target = Image::new_target_texture(
        SIZE as u32,
        SIZE as u32,
        TextureFormat::Rgba8UnormSrgb,
        None,
    );
    target.texture_descriptor.usage |= TextureUsages::COPY_SRC;
    let world = app.world_mut();
    let target = world.resource_mut::<Assets<Image>>().add(target);
    world.spawn((
        crate::MainCamera,
        Camera3d::default(),
        RenderTarget::Image(target.clone().into()),
        Tonemapping::None,
        Msaa::Off,
        Transform::from_translation(EYE).looking_at(Vec3::ZERO, Vec3::Y),
    ));
    world.spawn(Readback::texture(target)).observe(
        |done: On<ReadbackComplete>, mut picture: ResMut<Picture>| {
            picture.0.clone_from(&done.data);
        },
    );
    let mesh = world
        .resource_mut::<Assets<Mesh>>()
        .add(Cuboid::new(1.0, 1.0, 1.0));
    let material = world
        .resource_mut::<Assets<StandardMaterial>>()
        .add(StandardMaterial {
            base_color: Color::srgb(0.0, 0.0, 1.0),
            unlit: true,
            ..default()
        });
    let entity = world.spawn((Mesh3d(mesh), MeshMaterial3d(material))).id();
    app.finish();
    app.cleanup();
    let frames = |app: &mut App| {
        for _ in 0..30 {
            app.update();
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        app.world().resource::<Picture>().0.clone()
    };
    frames(&mut app);
    app.world_mut()
        .write_message(MeshEditEvent::Enter { entity });
    let plain = frames(&mut app);
    app.world_mut()
        .write_message(MeshEditEvent::SetSelectionMode(MeshSelectionMode::Face));
    app.world_mut().write_message(MeshEditEvent::SelectAll);
    let chosen = frames(&mut app);
    if let Some(path) = std::env::var_os("PENTIMENTO_MODEL_PICTURE") {
        let file = std::fs::File::create(path).unwrap();
        let mut encoder = png::Encoder::new(file, SIZE as u32, 2 * SIZE as u32);
        encoder.set_color(png::ColorType::Rgba);
        let mut writer = encoder.write_header().unwrap();
        let both = [plain.as_slice(), &chosen].concat();
        writer.write_image_data(&both).unwrap();
    }
    assert_eq!(plain.len(), SIZE * SIZE * 4);
    let at = |picture: &[u8], x: f32, y: f32| -> [u8; 4] {
        // The front of the cube is 3.5 in front of the camera.
        let scale = SIZE as f32 / 2.0 / (3.5 * std::f32::consts::FRAC_PI_8.tan());
        let column = (SIZE as f32 / 2.0 + x * scale) as usize;
        let row = (SIZE as f32 / 2.0 - y * scale) as usize;
        let start = (row * SIZE + column) * 4;
        picture[start..start + 4].try_into().unwrap()
    };
    let [red, green, blue, _] = at(&plain, 0.2, 0.1);
    assert!(blue > 100 && red < 60 && green < 60, "surface");
    let [_, _, corner, _] = at(&plain, 0.495, 0.495);
    assert!(corner < 100, "a dark point lies on the corner: {corner}");
    let [tinted, ..] = at(&chosen, 0.2, 0.1);
    assert!(tinted > red + 40, "selected faces are tinted: {tinted}");
}

#[test]
fn remeshed_quads_are_edited_and_laid_out_whole() {
    let mut editor = Editor::new(Sphere::new(1.0).mesh().uv(48, 24));
    let object = editor.object;
    let settings = sculpting::FlowSettings {
        faces: 300,
        ..default()
    };
    let world = editor.app.world_mut();
    let handle = world.get::<Mesh3d>(object).unwrap().0.clone();
    let mesh = world.resource::<Assets<Mesh>>().get(&handle).unwrap();
    let mesh = sculpting::ChunkedMesh::from_bevy_mesh(mesh).unwrap();
    let mesh = sculpting::flow(&mesh, &settings, &[]).unwrap();
    let wanted = mesh.quad_count();
    assert!(wanted > 200);
    let asset = mesh.to_bevy_mesh();
    let surface = crate::sculpt_mode::SculptSurface::new(mesh, &asset);
    world
        .resource_mut::<Assets<Mesh>>()
        .insert(handle.id(), asset)
        .unwrap();
    world.entity_mut(object).insert(surface);
    let quads = |mesh: &PolyMesh| {
        let faces = 0..mesh.face_count() as u32;
        faces.filter(|face| mesh.face(*face).len() == 4).count()
    };
    let paintable = |world: &World| {
        let handle = &world.get::<Mesh3d>(object).unwrap().0;
        let asset = world.resource::<Assets<Mesh>>().get(handle).unwrap();
        let surface = crate::surface_cache::build(asset).unwrap();
        painting::unwrap::uvs_are_paintable(&surface, 512, 512)
    };
    assert_eq!(quads(&object::open(world, object).unwrap()), wanted);
    // Painting lays the sculpted surface out, and no four-sided face is cut.
    let size = (512, 512);
    crate::sculpt_mode::lay_out_levels(world, object, size)
        .unwrap()
        .unwrap();
    let opened = object::open(world, object).unwrap();
    assert!(paintable(world) && opened.has_uvs());
    assert_eq!(quads(&opened), wanted);
    // So does painting an object that was edited.
    object::publish(world, object, &opened).unwrap();
    assert!(
        world
            .get::<crate::sculpt_mode::SculptSurface>(object)
            .is_none()
    );
    object::lay_out(world, object, size).unwrap().unwrap();
    assert!(paintable(world));
    assert_eq!(quads(&object::open(world, object).unwrap()), wanted);
}

#[test]
fn admitted_modeling_keys_preserve_order_repeated_digits_and_modifiers() {
    use crate::frontend_input::native_press;
    use pentimento_ipc::Modifiers;
    let mut editor = Editor::cube();
    editor.front_face();
    let cube = editor.mesh();
    native_press(
        &mut editor.app,
        &[
            (
                KeyCode::KeyS,
                Modifiers {
                    ctrl: true,
                    ..default()
                },
            ),
            (KeyCode::KeyG, default()),
            (KeyCode::KeyZ, default()),
            (KeyCode::Digit1, default()),
            (KeyCode::Digit1, default()),
            (KeyCode::Period, default()),
            (KeyCode::Digit5, default()),
            (KeyCode::Enter, default()),
        ],
    );
    assert!(!is_busy(editor.app.world()));
    assert_eq!(editor.highest_z(), 12.);
    native_press(
        &mut editor.app,
        &[(
            KeyCode::KeyZ,
            Modifiers {
                ctrl: true,
                ..default()
            },
        )],
    );
    assert_eq!(editor.mesh(), cube);
}

#[test]
fn keys_owned_by_a_text_field_cannot_model_even_if_raw_keys_are_down() {
    let mut editor = Editor::cube();
    editor.front_face();
    let mut native = crate::FrontendSceneKeyboardInput::default();
    native.begin_frame(crate::project_generation(editor.app.world()), true);
    editor.app.world_mut().insert_resource(native);
    editor.press(&[KeyCode::KeyG]);
    assert!(!is_busy(editor.app.world()));
    editor.press(&[KeyCode::Tab]);
    assert!(editor.state().target_entity.is_some());
}

#[test]
fn a_completed_mode_chord_is_not_plain_tab() {
    for shift in [false, true] {
        let mut editor = Editor::cube();
        crate::frontend_input::native_press(
            &mut editor.app,
            &[(
                KeyCode::Tab,
                pentimento_ipc::Modifiers {
                    ctrl: !shift,
                    shift,
                    ..default()
                },
            )],
        );
        assert!(editor.state().target_entity.is_some(), "shift={shift}");
    }
}
