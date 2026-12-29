use super::display::show_sculpted_surface;
use super::guide_tests::{drag, flow, guide_app};
use super::native::handle_sculpt_events;
use super::tests::{finish_operation, reported, shown_faces};
use super::*;
use crate::OutboundUiMessages;
use pentimento_ipc::{
    BevyToUi, SculptCommand, SculptFlowCommand, SculptFlowSettings, SculptMeshInfo,
    SculptOperation, SculptPreviewCommand, SculptPreviewStage, SculptRebuild,
};
use sculpting::{Cancel, GuideCurve, Original, Rebuild, flow_from};
use std::time::{Duration, Instant};

/// A ball with enough faces to remesh, whose previews are followed.
pub(super) fn preview_app() -> (App, Entity) {
    let (mut app, window) = guide_app();
    app.add_systems(
        Update,
        preview::follow
            .after(show_sculpted_surface)
            .after(handle_sculpt_events)
            .before(operations::report_mesh),
    );
    for _ in 0..2 {
        let operation = SculptOperation::Subdivide;
        apply_sculpt_command(app.world_mut(), &SculptCommand::Operation { operation });
        finish_operation(&mut app);
    }
    app.update();
    (app, window)
}

fn preview(app: &mut App, command: SculptPreviewCommand) {
    apply_sculpt_command(app.world_mut(), &SculptCommand::Preview { command });
    app.update();
}

pub(super) fn quads(faces: u32) -> SculptRebuild {
    SculptRebuild::Flow {
        settings: SculptFlowSettings {
            faces,
            ..Default::default()
        },
    }
}

fn show(app: &mut App, rebuild: SculptRebuild) {
    preview(app, SculptPreviewCommand::Show { rebuild });
}

fn data(app: &App) -> &SculptingData {
    app.world().resource::<SculptingData>()
}

fn object(app: &App) -> &ChunkedMesh {
    data(app).chunked_mesh.as_ref().unwrap()
}

/// Run frames until something is so.
fn until(app: &mut App, what: &str, done: impl Fn(&App) -> bool) {
    let started = Instant::now();
    while !done(app) {
        assert!(started.elapsed().as_secs() < 60, "waiting for {what}");
        std::thread::sleep(Duration::from_millis(2));
        app.update();
    }
}

fn is_ready(app: &App) -> bool {
    let preview = data(app).preview.as_ref();
    preview.is_some_and(|preview| preview.info().stage == SculptPreviewStage::Ready)
}

fn apply(app: &mut App) -> SculptMeshInfo {
    preview(app, SculptPreviewCommand::Apply);
    until(app, "the result", |app| {
        data(app).preview.is_none() && data(app).running.is_none()
    });
    app.update();
    reported(app).unwrap()
}

/// Whether nothing of a preview is left and the object is shown.
fn assert_ended(app: &mut App) {
    app.update();
    assert!(data(app).preview.is_none());
    let chunks = object(app).chunk_count();
    let mut shown = app
        .world_mut()
        .query_filtered::<Option<&Visibility>, With<SculptChunkDisplay>>();
    let shown: Vec<_> = shown
        .iter(app.world())
        .map(|visibility| visibility.copied().unwrap_or_default())
        .collect();
    assert_eq!(shown.len(), chunks);
    assert!(shown.iter().all(|shown| *shown != Visibility::Hidden));
}

pub(super) fn single(
    mesh: &ChunkedMesh,
    rebuild: SculptRebuild,
    guides: Vec<GuideCurve>,
) -> ChunkedMesh {
    let Some(Rebuild::Flow(settings, guides)) = operations::rebuild(rebuild, guides) else {
        panic!("a remesh");
    };
    let original = Original::of(mesh).unwrap();
    let made = flow_from(&original, &settings, &guides, &Cancel::default());
    made.unwrap().mesh
}

#[test]
fn many_changes_end_in_the_same_as_a_single_run() {
    let (mut app, window) = preview_app();
    let before = object(&app).clone();
    show(&mut app, quads(400));
    until(&mut app, "a preview", is_ready);
    assert_eq!(object(&app).surface(), before.surface());
    let info = reported(&mut app).unwrap();
    assert_eq!(
        info.faces,
        before.total_face_count(),
        "the object is as it was"
    );
    assert!(info.preview.unwrap().text.unwrap().contains("quads"));

    // Settings and guides change faster than results are made.
    flow(&mut app, SculptFlowCommand::SetDrawing { enabled: true });
    drag(&mut app, window, &[[400., 420.], [600., 560.]]);
    for faces in [500, 700, 900, 1200, 1500, 800, 1100] {
        show(&mut app, quads(faces));
    }
    until(&mut app, "the last settings", is_ready);
    let guides = data(&app)
        .guides
        .curves(SculptFlowSettings::default().reach);
    assert!(!guides.is_empty());
    let info = apply(&mut app);
    assert!(info.preview.is_none() && info.outcome.is_some());
    let wanted = single(&before, quads(1100), guides);
    assert_eq!(object(&app).surface(), wanted.surface());
    assert_ended(&mut app);

    // All of it is one step.
    app.world_mut().write_message(SculptEvent::Undo);
    app.update();
    assert_eq!(object(&app).surface(), before.surface());
}

#[test]
fn an_applied_result_can_be_adjusted_from_the_same_original() {
    let (mut app, _) = preview_app();
    let before = object(&app).clone();
    let steps = |app: &App| {
        let pipeline = data(app).pipeline.as_ref().unwrap();
        pipeline.history_status().undo_strokes
    };
    show(&mut app, quads(300));
    apply(&mut app);
    let after_one = steps(&app);
    show(&mut app, quads(1000));
    assert!(data(&app).preview.as_ref().unwrap().info().again);
    apply(&mut app);
    assert_eq!(steps(&app), after_one, "it took the place of the first");
    let wanted = single(&before, quads(1000), Vec::new());
    assert_eq!(object(&app).surface(), wanted.surface());

    // Reducing is about the quads that are there now.
    let made = shown_faces(&app);
    let reduce = SculptRebuild::Reduce {
        ratio: 0.5,
        quads: true,
        deviation: None,
    };
    show(&mut app, reduce);
    assert!(!data(&app).preview.as_ref().unwrap().info().again);
    let info = apply(&mut app);
    assert!((info.faces as f32 / made as f32 - 0.5).abs() < 0.08);
    assert_eq!(steps(&app), after_one + 1);
}

#[test]
fn every_way_out_leaves_the_object_as_it_was() {
    type Out = fn(&mut App);
    let outs: [(&str, Out); 3] = [
        ("cancel", |app| preview(app, SculptPreviewCommand::Cancel)),
        ("undo", |app| {
            app.world_mut().write_message(SculptEvent::Undo);
            app.update();
        }),
        ("redo", |app| {
            app.world_mut().write_message(SculptEvent::Redo);
            app.update();
        }),
    ];
    let (mut app, _) = preview_app();
    let before = object(&app).clone();
    for (name, out) in outs {
        for wait in [false, true] {
            show(&mut app, quads(600));
            if wait {
                until(&mut app, name, is_ready);
            }
            out(&mut app);
            assert_ended(&mut app);
            assert_eq!(object(&app).surface(), before.surface(), "{name}");
        }
    }

    // Another operation works on the object itself.
    show(&mut app, quads(600));
    let operation = SculptOperation::FillMask;
    apply_sculpt_command(app.world_mut(), &SculptCommand::Operation { operation });
    finish_operation(&mut app);
    assert_ended(&mut app);
    assert_eq!(shown_faces(&app), before.total_face_count());

    show(&mut app, quads(600));
    until(&mut app, "a preview", is_ready);
    app.world_mut().write_message(SculptEvent::Exit);
    app.update();
    let mut left = app
        .world_mut()
        .query_filtered::<(), With<SculptChunkDisplay>>();
    assert_eq!(left.iter(app.world()).count(), 0);
    let messages = app.world_mut().resource_mut::<OutboundUiMessages>().drain();
    assert!(messages.iter().any(|message| matches!(
        message,
        BevyToUi::Error { message, .. } if message.contains("preview was not applied")
    )));
}

#[test]
fn a_preview_does_not_let_brushes_change_the_hidden_object() {
    let (mut app, window) = preview_app();
    let before = object(&app).clone();
    show(&mut app, quads(600));
    until(&mut app, "a preview", is_ready);
    drag(&mut app, window, &[[400., 420.], [600., 560.]]);
    assert_eq!(object(&app).surface(), before.surface());
    let messages = app.world_mut().resource_mut::<OutboundUiMessages>().drain();
    assert!(messages.iter().any(|message| matches!(
        message,
        BevyToUi::Error { message, .. } if message.contains("Apply the preview")
    )));
}
