use super::display::show_sculpted_surface;
use super::guides::{Guide, GuidePoint, SculptGuides, show_guides};
use super::native::handle_sculpt_events;
use super::tests::{
    batched_input_app, finish_operation, pointer_button, pointer_move, reported, run_pointer_batch,
    shown_faces,
};
use super::*;
use pentimento_ipc::{
    ProjectCommand, SculptCommand, SculptFlowCommand, SculptFlowSettings, SculptGuideInfo,
    SculptOperation,
};
use sculpting::validate_sculpt_surface;

/// A ball of radius 1 seen from the front, with pointer input, operations and what
/// follows them.
pub(super) fn guide_app() -> (App, Entity) {
    let (mut app, window) = batched_input_app();
    app.init_resource::<ButtonInput<KeyCode>>();
    app.init_resource::<Assets<GizmoAsset>>();
    app.add_systems(
        Update,
        (
            operations::finish.before(handle_sculpt_events),
            (show_sculpted_surface, show_guides, operations::report_mesh)
                .chain()
                .after(handle_sculpt_events),
        ),
    );
    app.update();
    (app, window)
}

pub(super) fn flow(app: &mut App, command: SculptFlowCommand) {
    apply_sculpt_command(app.world_mut(), &SculptCommand::Flow { command });
    app.update();
}

pub(super) fn drag(app: &mut App, window: Entity, path: &[[f32; 2]]) {
    let mut events = vec![pointer_move(window, path[0][0], path[0][1])];
    events.push(pointer_button(window, true));
    events.extend(path[1..].iter().map(|[x, y]| pointer_move(window, *x, *y)));
    run_pointer_batch(app, events);
    run_pointer_batch(app, vec![pointer_button(window, false)]);
}

fn guides(app: &App) -> &[Guide] {
    &app.world().resource::<SculptingData>().guides.guides
}

fn points(guide: &Guide) -> impl Iterator<Item = Vec3> {
    guide.lines.iter().flatten().map(|point| point.at)
}

fn count(app: &mut App) -> SculptGuideInfo {
    app.update();
    let data = app.world().resource::<SculptingData>();
    data.guides.info()
}

#[test]
fn strokes_draw_guides_on_the_surface_instead_of_sculpting() {
    let (mut app, window) = guide_app();
    let faces = shown_faces(&app);
    let before = app.world().resource::<SculptingData>().chunked_mesh.clone();
    flow(&mut app, SculptFlowCommand::SetDrawing { enabled: true });
    drag(
        &mut app,
        window,
        &[[380., 480.], [500., 520.], [600., 480.]],
    );
    let info = reported(&mut app).unwrap();
    assert_eq!((info.guides.count, info.guides.drawing), (1, true));
    let data = app.world().resource::<SculptingData>();
    let mesh = data.chunked_mesh.as_ref().unwrap();
    assert!(mesh.same_authoritative_state(before.as_ref().unwrap()));
    assert_eq!(shown_faces(&app), faces);
    // The line lies on the ball and goes from one end of the drag to the other.
    let line: Vec<_> = points(&guides(&app)[0]).collect();
    assert!(line.len() > 30);
    assert!(line.iter().all(|p| (0.9..1.01).contains(&p.length())));
    assert!(line[0].x < -0.25 && line[line.len() - 1].x > 0.2);
    let entity = app.world().resource::<SculptState>().target_entity.unwrap();
    assert_eq!(app.world().get::<SculptGuides>(entity).unwrap().0.len(), 1);

    // Undo and redo are about guides meanwhile, and a tool ends the drawing.
    let step = |app: &mut App, command| {
        apply_sculpt_command(app.world_mut(), &command);
        count(app).count
    };
    assert_eq!(step(&mut app, SculptCommand::Undo), 0);
    assert!(app.world().get::<SculptGuides>(entity).is_none());
    assert_eq!(step(&mut app, SculptCommand::Redo), 1);
    let tool = pentimento_ipc::SculptTool::Push;
    step(&mut app, SculptCommand::SetTool { tool });
    assert!(!count(&mut app).drawing);
    drag(&mut app, window, &[[480., 500.], [520., 500.]]);
    let data = app.world().resource::<SculptingData>();
    assert_eq!(data.guides.info().count, 1);
    let mesh = data.chunked_mesh.as_ref().unwrap();
    assert!(!mesh.same_authoritative_state(before.as_ref().unwrap()));
}

#[test]
fn the_pointer_route_of_the_native_window_draws_guides_too() {
    let (mut app, _) = guide_app();
    flow(&mut app, SculptFlowCommand::SetDrawing { enabled: true });
    let mut send = |event| {
        app.world_mut().write_message(event);
        app.update();
    };
    send(SculptEvent::NativeFrameBegin { generation: 0 });
    send(SculptEvent::NativePointerPress {
        position: Some(Vec2::new(400., 500.)),
        pressure: 1.,
        stroke_id: 40,
    });
    send(SculptEvent::NativePointerMove {
        position: Vec2::new(600., 500.),
        pressure: 1.,
    });
    send(SculptEvent::NativePointerRelease);
    assert_eq!(count(&mut app).count, 1);
    assert!(points(&guides(&app)[0]).count() > 30);
}

#[test]
fn mirrored_guides_belong_together_and_ctrl_removes_them() {
    let (mut app, window) = guide_app();
    let axes = [true, false, false];
    apply_sculpt_command(app.world_mut(), &SculptCommand::SetSymmetry { axes });
    flow(&mut app, SculptFlowCommand::SetDrawing { enabled: true });
    drag(&mut app, window, &[[580., 420.], [600., 580.]]);
    let guide = &guides(&app)[0];
    assert_eq!(guide.lines.len(), 2);
    for point in &guide.lines[0] {
        let image = point.at * Vec3::new(-1., 1., 1.);
        let near = guide.lines[1].iter().map(|p| p.at.distance(image));
        assert!(near.fold(f32::MAX, f32::min) < 0.02);
    }
    // Along the mirror plane there is one line, exactly in it.
    drag(&mut app, window, &[[501., 400.], [500., 600.]]);
    let guide = &guides(&app)[1];
    assert_eq!(guide.lines.len(), 1);
    assert!(points(guide).all(|p| p.x.abs() < 1e-3));

    let keys = |app: &mut App, pressed: bool| {
        let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
        match pressed {
            true => keys.press(KeyCode::ControlLeft),
            false => keys.release(KeyCode::ControlLeft),
        }
    };
    keys(&mut app, true);
    // Beside every line nothing happens; on the image of the first both go.
    drag(&mut app, window, &[[545., 500.], [546., 500.]]);
    assert_eq!(count(&mut app).count, 2);
    drag(&mut app, window, &[[420., 500.], [405., 500.]]);
    keys(&mut app, false);
    assert_eq!(count(&mut app).count, 1);
    apply_sculpt_command(app.world_mut(), &SculptCommand::Undo);
    assert_eq!(count(&mut app).count, 2);
    flow(&mut app, SculptFlowCommand::RemoveLast);
    assert_eq!(guides(&app)[0].lines.len(), 2);
    flow(&mut app, SculptFlowCommand::ClearGuides);
    assert_eq!(count(&mut app).count, 0);
}

#[test]
fn a_remesh_follows_the_guide_as_one_undo_step() {
    let (mut app, window) = guide_app();
    let round = SculptOperation::Subdivide;
    for _ in 0..2 {
        let command = SculptCommand::Operation { operation: round };
        apply_sculpt_command(app.world_mut(), &command);
        finish_operation(&mut app);
    }
    app.update();
    let faces = shown_faces(&app);
    flow(&mut app, SculptFlowCommand::SetDrawing { enabled: true });
    drag(&mut app, window, &[[400., 420.], [600., 560.]]);
    let settings = SculptFlowSettings {
        faces: 1200,
        ..Default::default()
    };
    flow(&mut app, SculptFlowCommand::Remesh { settings });
    let busy = reported(&mut app).unwrap().busy;
    if app.world().resource::<SculptingData>().running.is_some() {
        assert_eq!(busy.unwrap(), "Remeshing to quads");
    }
    finish_operation(&mut app);
    app.update();
    let info = reported(&mut app).unwrap();
    assert!((1000..1400).contains(&info.quads), "{} quads", info.quads);
    assert!(info.faces >= info.quads * 2 && info.faces < info.quads * 21 / 10);
    assert_eq!((info.guides.count, info.guides.drawing), (1, false));

    let data = app.world().resource::<SculptingData>();
    let mesh = data.chunked_mesh.as_ref().unwrap();
    validate_sculpt_surface(mesh).unwrap();
    // A row of edges lies on the guide: every part of it is close to an edge.
    let surface = mesh.surface();
    let polygons = surface.polygons().faces;
    let edges = polygons.iter().flat_map(|face| {
        let own = &face[..if face[3] == u32::MAX { 3 } else { 4 }];
        (0..own.len()).map(|i| [own[i], own[(i + 1) % own.len()]])
    });
    let edges: Vec<_> = edges
        .map(|ends| ends.map(|v| surface.positions[v as usize]))
        .collect();
    let size = (4.0 * std::f32::consts::PI / 1200.0_f32).sqrt();
    let line: Vec<_> = points(&data.guides.guides[0]).collect();
    let near = line.iter().filter(|p| {
        edges.iter().any(|[a, b]| {
            let way = *b - *a;
            let share = ((**p - *a).dot(way) / way.length_squared()).clamp(0., 1.);
            p.distance(*a + way * share) < size * 0.12
        })
    });
    let near = near.count();
    assert!(near * 10 >= line.len() * 9, "{near} of {}", line.len());

    app.world_mut().write_message(SculptEvent::Undo);
    app.update();
    assert_eq!(shown_faces(&app), faces);
    assert_eq!(count(&mut app).count, 1);
    app.world_mut().write_message(SculptEvent::Redo);
    app.update();
    assert_eq!(reported(&mut app).unwrap().quads, info.quads);
}

#[test]
fn guides_and_quads_come_back_with_the_project() {
    let (mut app, window) = guide_app();
    app.init_resource::<Assets<Image>>()
        .init_resource::<crate::PaintingResource>()
        .init_resource::<crate::project::ProjectState>()
        .init_resource::<crate::ProjectionTargets>();
    let entity = app.world().resource::<SculptState>().target_entity.unwrap();
    let material = app
        .world_mut()
        .resource_mut::<Assets<StandardMaterial>>()
        .add(StandardMaterial::default());
    app.world_mut()
        .entity_mut(entity)
        .insert(MeshMaterial3d(material));
    let settings = SculptFlowSettings {
        faces: 500,
        ..Default::default()
    };
    flow(&mut app, SculptFlowCommand::Remesh { settings });
    finish_operation(&mut app);
    app.update();
    let quads = reported(&mut app).unwrap().quads;
    assert!(quads > 400);
    flow(&mut app, SculptFlowCommand::SetDrawing { enabled: true });
    drag(&mut app, window, &[[400., 420.], [600., 560.]]);
    let drawn = guides(&app).to_vec();
    app.world_mut().write_message(SculptEvent::Exit);
    app.update();
    app.update();
    app.world_mut()
        .resource_mut::<Messages<SculptEvent>>()
        .clear();

    let name = format!("pentimento-guides-{}.pentimento.json", std::process::id());
    let path = std::env::temp_dir().join(name);
    let name = path.to_string_lossy().into_owned();
    for command in [
        ProjectCommand::Save { path: name.clone() },
        ProjectCommand::Open { path: name },
    ] {
        app.world_mut()
            .resource_mut::<crate::OutboundUiMessages>()
            .messages
            .clear();
        crate::project::dispatch(app.world_mut(), &command);
        let messages = &app.world().resource::<crate::OutboundUiMessages>().messages;
        let done = |message: &pentimento_ipc::BevyToUi| {
            use pentimento_ipc::BevyToUi::ProjectOperationFinished;
            matches!(message, ProjectOperationFinished { success: true, .. })
        };
        assert!(messages.iter().any(done), "{messages:?}");
    }
    std::fs::remove_file(&path).unwrap();
    let mut saved = app.world_mut().query::<(Entity, &SculptGuides)>();
    let (entity, saved) = saved.single(app.world()).unwrap();
    assert_eq!(saved.0, drawn);
    app.world_mut().write_message(SculptEvent::Enter { entity });
    app.update();
    let info = reported(&mut app).unwrap();
    assert_eq!((info.quads, info.guides.count), (quads, 1));
}

#[test]
fn a_file_with_impossible_guides_is_refused() {
    let point = |x: f32| GuidePoint::from([[x, 0.0, 0.0], [0.0, 1.0, 0.0]]);
    let of = |line: Vec<GuidePoint>| SculptGuides(vec![Guide { lines: vec![line] }]);
    assert!(of(vec![point(0.0), point(1.0)]).validate().is_ok());
    assert!(of(vec![point(0.0)]).validate().is_err());
    assert!(of(vec![point(0.0), point(f32::NAN)]).validate().is_err());
    assert!(of(vec![point(0.0); 5000]).validate().is_err());
    let flat = GuidePoint::from([[0.0; 3]; 2]);
    assert!(of(vec![flat; 2]).validate().is_err());
}

#[test]
fn quads_are_reduced_to_quads_and_what_was_reached_is_told() {
    let (mut app, _) = guide_app();
    let settings = SculptFlowSettings {
        faces: 2000,
        ..Default::default()
    };
    flow(&mut app, SculptFlowCommand::Remesh { settings });
    finish_operation(&mut app);
    app.update();
    let made = reported(&mut app).unwrap();
    let text = made.outcome.clone().unwrap();
    assert!(
        text.contains("quads") && text.contains("% of the object's size"),
        "{text}"
    );

    let reduce = |app: &mut App, ratio: f32, quads: bool, deviation: Option<f32>| {
        let operation = SculptOperation::Decimate {
            ratio,
            quads,
            deviation,
        };
        apply_sculpt_command(app.world_mut(), &SculptCommand::Operation { operation });
        finish_operation(app);
        app.update();
        reported(app).unwrap()
    };
    let halved = reduce(&mut app, 0.5, true, None);
    let share = halved.faces as f32 / made.faces as f32;
    assert!((0.44..0.56).contains(&share), "{share}");
    assert!(halved.quads * 2 > halved.faces * 9 / 10, "{halved:?}");
    validate_sculpt_surface(
        app.world()
            .resource::<SculptingData>()
            .chunked_mesh
            .as_ref()
            .unwrap(),
    )
    .unwrap();

    // One step back, and nothing is said about a surface that is gone.
    app.world_mut().write_message(SculptEvent::Undo);
    app.update();
    let undone = reported(&mut app).unwrap();
    assert_eq!((undone.faces, undone.quads), (made.faces, made.quads));
    assert_eq!(undone.outcome, None);

    let triangles = reduce(&mut app, 0.5, false, None);
    assert_eq!(triangles.quads, 0);
    let within = reduce(&mut app, 0.5, true, Some(1e-6));
    assert!(within.outcome.unwrap().contains("could not be kept"));
}

#[test]
fn leaving_stops_a_remesh() {
    let (mut app, _) = guide_app();
    let settings = SculptFlowSettings {
        faces: 200_000,
        ..Default::default()
    };
    flow(&mut app, SculptFlowCommand::Remesh { settings });
    let running = app.world().resource::<SculptingData>().running.as_ref();
    let cancel = running.unwrap().cancel.clone();
    app.world_mut().write_message(SculptEvent::Exit);
    app.update();
    assert!(app.world().resource::<SculptingData>().running.is_none());
    assert!(cancel.is_cancelled());
}
