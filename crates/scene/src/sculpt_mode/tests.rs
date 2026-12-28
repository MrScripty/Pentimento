use super::display::show_sculpted_surface;
use super::input::{handle_brush_adjustment, handle_sculpt_input};
use super::native::handle_sculpt_events;
use super::view::update_sculpt_screen_config;
use super::*;
use crate::OutboundUiMessages;
use crate::camera::MainCamera;
use crate::edit_mode::EditModeState;
use crate::frontend_input::FrontendInputBlockState;
use crate::paint_mode::StrokeIdGenerator;
use bevy::input::mouse::MouseButton;
use bevy::mesh::{PrimitiveTopology, VertexAttributeValues};
use bevy::window::{CursorMoved, PrimaryWindow, WindowEvent};
use painting::half_edge::HalfEdgeMesh;
use pentimento_ipc::{BevyToUi, EditMode, SculptCommand, SculptOperation, SculptTool};
use sculpting::BrushInput;

#[test]
fn adjustment_confirmation_consumes_pointer_until_release() {
    use bevy::ecs::system::RunSystemOnce;

    let mut world = World::new();
    world.init_resource::<ButtonInput<KeyCode>>();
    world.init_resource::<ButtonInput<MouseButton>>();
    world.init_resource::<SculptState>();
    world.init_resource::<SculptingData>();
    world.init_resource::<FrontendInputBlockState>();
    world.init_resource::<StrokeIdGenerator>();
    world.init_resource::<Time>();
    world.init_resource::<Messages<CursorMoved>>();
    world.init_resource::<Messages<WindowEvent>>();
    world.init_resource::<Messages<SculptEvent>>();
    world.spawn((Window::default(), PrimaryWindow));
    {
        let mut state = world.resource_mut::<SculptState>();
        state.active = true;
        state.adjust_mode = BrushAdjustMode::Radius;
        state.brush_radius = 1.25;
        // A stroke interrupted by F must not resume on the confirming press.
        state.current_stroke_id = Some(7);
    }
    world
        .resource_mut::<ButtonInput<MouseButton>>()
        .press(MouseButton::Left);
    world.run_system_once(handle_brush_adjustment).unwrap();
    assert_eq!(
        world.resource::<SculptState>().adjust_mode,
        BrushAdjustMode::None
    );
    assert!(world.resource::<SculptState>().suppress_left_until_release);
    assert_eq!(world.resource::<SculptState>().brush_radius, 1.25);
    world.run_system_once(handle_sculpt_input).unwrap();
    let events: Vec<_> = world
        .resource_mut::<Messages<SculptEvent>>()
        .drain()
        .collect();
    assert!(matches!(events.as_slice(), [SculptEvent::StrokeEnd]));
    world.resource_mut::<SculptState>().current_stroke_id = None;
    world.resource_mut::<ButtonInput<MouseButton>>().clear();
    // Still held after leaving the adjustment: no new or continued stroke.
    world.run_system_once(handle_sculpt_input).unwrap();
    assert!(world.resource::<SculptState>().suppress_left_until_release);
    assert!(world.resource::<Messages<SculptEvent>>().is_empty());
    // Release is consumed even if it occurs over UI; the following press is free.
    world
        .resource_mut::<FrontendInputBlockState>()
        .block_pointer = true;
    world
        .resource_mut::<ButtonInput<MouseButton>>()
        .release(MouseButton::Left);
    world.run_system_once(handle_sculpt_input).unwrap();
    assert!(!world.resource::<SculptState>().suppress_left_until_release);
    assert!(world.resource::<Messages<SculptEvent>>().is_empty());
}

pub(crate) fn sculpt_event_app() -> App {
    let mut app = App::new();
    app.init_resource::<Assets<Mesh>>()
        .init_resource::<Assets<StandardMaterial>>()
        .init_resource::<EditModeState>()
        .init_resource::<SculptState>()
        .init_resource::<SculptingData>()
        .init_resource::<crate::PaintMode>()
        .init_resource::<crate::ActiveCanvasPlane>()
        .init_resource::<OutboundUiMessages>()
        .init_resource::<Time>()
        .add_message::<SculptEvent>()
        .add_message::<crate::PaintEvent>()
        .add_systems(Update, handle_sculpt_events);
    app
}
pub(crate) fn project_sculpt_app() -> App {
    let mut app = sculpt_event_app();
    app.add_systems(
        Update,
        (show_sculpted_surface, super::guides::show_guides)
            .chain()
            .after(handle_sculpt_events),
    );
    app
}

fn entered_history_app() -> App {
    let mut app = sculpt_event_app();
    let handle = app
        .world_mut()
        .resource_mut::<Assets<Mesh>>()
        .add(Sphere::new(1.).mesh().uv(16, 8));
    let entity = app
        .world_mut()
        .spawn((
            Mesh3d(handle),
            MeshMaterial3d::<StandardMaterial>::default(),
            GlobalTransform::IDENTITY,
        ))
        .id();
    app.world_mut().write_message(SculptEvent::Enter { entity });
    app.update();
    apply_sculpt_command(
        app.world_mut(),
        &SculptCommand::SetTool {
            tool: SculptTool::Grab,
        },
    );
    apply_sculpt_command(app.world_mut(), &SculptCommand::SetRadius { radius: 0.75 });
    apply_sculpt_command(
        app.world_mut(),
        &SculptCommand::SetStrength { strength: 0.4 },
    );
    let mut data = app.world_mut().resource_mut::<SculptingData>();
    let pipeline = data.pipeline.as_mut().unwrap();
    pipeline.config.tessellation_enabled = false;
    pipeline.config.rebalance_after_stroke = false;
    app
}

fn move_history_stroke(app: &mut App) {
    app.world_mut().write_message(SculptEvent::StrokeStart {
        world_pos: Vec3::Z,
        normal: Vec3::Z,
        pressure: 1.,
        stroke_id: 8,
    });
    app.update();
    app.world_mut().write_message(SculptEvent::StrokeMove {
        world_pos: Vec3::new(0.02, 0., 1.),
        normal: Vec3::Z,
        pressure: 1.,
    });
    app.update();
}

#[test]
fn autosmooth_changes_committed_geometry_and_history_restores_exact_snapshots() {
    fn stamped_stroke(app: &mut App) {
        app.world_mut().write_message(SculptEvent::StrokeStart {
            world_pos: Vec3::Z,
            normal: Vec3::Z,
            pressure: 1.,
            stroke_id: 9,
        });
        app.update();
        app.world_mut().write_message(SculptEvent::StrokeMove {
            world_pos: Vec3::new(0.2, 0., 1.),
            normal: Vec3::Z,
            pressure: 1.,
        });
        app.update();
    }
    let mut app = entered_history_app();
    apply_sculpt_command(
        app.world_mut(),
        &SculptCommand::SetTool {
            tool: SculptTool::Push,
        },
    );
    apply_sculpt_command(
        app.world_mut(),
        &SculptCommand::SetStrength { strength: 0.15 },
    );
    apply_sculpt_command(
        app.world_mut(),
        &SculptCommand::SetAutoSmooth { amount: 0.0 },
    );
    let before = app
        .world()
        .resource::<SculptingData>()
        .chunked_mesh
        .clone()
        .unwrap();
    stamped_stroke(&mut app);
    app.world_mut().write_message(SculptEvent::StrokeEnd);
    app.update();
    let unsmoothed = app
        .world()
        .resource::<SculptingData>()
        .chunked_mesh
        .clone()
        .unwrap();
    assert!(!before.same_authoritative_state(&unsmoothed));
    assert_eq!(
        app.world()
            .resource::<SculptingData>()
            .pipeline
            .as_ref()
            .unwrap()
            .history_status()
            .undo_strokes,
        1
    );
    apply_sculpt_command(app.world_mut(), &SculptCommand::Undo);
    app.update();
    assert!(
        before.same_authoritative_state(
            app.world()
                .resource::<SculptingData>()
                .chunked_mesh
                .as_ref()
                .unwrap()
        )
    );
    apply_sculpt_command(
        app.world_mut(),
        &SculptCommand::SetAutoSmooth { amount: 1.0 },
    );
    assert_eq!(
        app.world()
            .resource::<SculptingData>()
            .pipeline
            .as_ref()
            .unwrap()
            .history_status()
            .redo_strokes,
        1,
        "A brush setting does not discard redo"
    );
    stamped_stroke(&mut app);
    let active = app
        .world()
        .resource::<SculptingData>()
        .chunked_mesh
        .clone()
        .unwrap();
    apply_sculpt_command(
        app.world_mut(),
        &SculptCommand::SetAutoSmooth { amount: 0.0 },
    );
    assert_eq!(
        sculpt_snapshot(app.world().resource::<SculptState>()).autosmooth,
        1.0
    );
    assert!(
        active.same_authoritative_state(
            app.world()
                .resource::<SculptingData>()
                .chunked_mesh
                .as_ref()
                .unwrap()
        )
    );
    assert!(app.world().resource::<OutboundUiMessages>().messages.iter().any(|message| matches!(message, BevyToUi::Error { code, .. } if code == "sculpt_autosmooth_unavailable")));
    app.world_mut().write_message(SculptEvent::StrokeEnd);
    app.update();
    let smoothed = app
        .world()
        .resource::<SculptingData>()
        .chunked_mesh
        .clone()
        .unwrap();
    assert!(
        !unsmoothed.same_authoritative_state(&smoothed),
        "The engine must actually apply the customized smoothing amount"
    );
    let mut changed_positions = 0;
    for (id, chunk) in &unsmoothed.chunks {
        let smooth_chunk = &smoothed.chunks[id];
        assert_eq!(chunk.seams(), smooth_chunk.seams());
        assert_eq!(chunk.mesh.triangles(), smooth_chunk.mesh.triangles());
        assert_eq!(chunk.mesh.uvs(), smooth_chunk.mesh.uvs());
        let positions = chunk.mesh.positions().iter();
        changed_positions += positions
            .zip(smooth_chunk.mesh.positions())
            .filter(|(plain, smooth)| plain != smooth)
            .count();
    }
    assert!(
        changed_positions > 0,
        "Smoothing must change vertex positions, not only derived normals"
    );
    assert_eq!(
        app.world()
            .resource::<SculptingData>()
            .pipeline
            .as_ref()
            .unwrap()
            .history_status()
            .redo_strokes,
        0
    );
    apply_sculpt_command(app.world_mut(), &SculptCommand::Undo);
    app.update();
    assert!(
        before.same_authoritative_state(
            app.world()
                .resource::<SculptingData>()
                .chunked_mesh
                .as_ref()
                .unwrap()
        )
    );
    apply_sculpt_command(app.world_mut(), &SculptCommand::Redo);
    app.update();
    assert!(
        smoothed.same_authoritative_state(
            app.world()
                .resource::<SculptingData>()
                .chunked_mesh
                .as_ref()
                .unwrap()
        )
    );
    stamped_stroke(&mut app);
    app.world_mut().write_message(SculptEvent::StrokeCancel);
    app.update();
    assert!(
        smoothed.same_authoritative_state(
            app.world()
                .resource::<SculptingData>()
                .chunked_mesh
                .as_ref()
                .unwrap()
        )
    );
    assert_eq!(
        app.world()
            .resource::<SculptingData>()
            .pipeline
            .as_ref()
            .unwrap()
            .history_status()
            .undo_strokes,
        1
    );
}

#[test]
fn autosmooth_customization_survives_real_sculpt_exit_and_reentry() {
    let mut app = entered_history_app();
    let entity = app.world().resource::<SculptState>().target_entity.unwrap();
    apply_sculpt_command(
        app.world_mut(),
        &SculptCommand::SetTool {
            tool: SculptTool::Push,
        },
    );
    apply_sculpt_command(
        app.world_mut(),
        &SculptCommand::SetAutoSmooth { amount: 0.27 },
    );
    app.world_mut().write_message(SculptEvent::Exit);
    app.update();
    assert!(!app.world().resource::<SculptState>().active);
    app.world_mut().write_message(SculptEvent::Enter { entity });
    app.update();
    assert!(app.world().resource::<SculptState>().active);
    assert_eq!(
        sculpt_snapshot(app.world().resource::<SculptState>()).autosmooth,
        0.27
    );
    assert_eq!(
        app.world()
            .resource::<SculptingData>()
            .pipeline
            .as_ref()
            .unwrap()
            .brush_preset()
            .autosmooth,
        0.27
    );
}

#[test]
fn scene_history_commands_roundtrip() {
    let mut app = entered_history_app();
    let before = app
        .world()
        .resource::<SculptingData>()
        .chunked_mesh
        .clone()
        .unwrap();
    move_history_stroke(&mut app);
    app.world_mut().write_message(SculptEvent::StrokeEnd);
    app.update();
    let after = app
        .world()
        .resource::<SculptingData>()
        .chunked_mesh
        .clone()
        .unwrap();
    assert!(!before.same_authoritative_state(&after));
    apply_sculpt_command(app.world_mut(), &SculptCommand::Undo);
    app.update();
    let data = app.world().resource::<SculptingData>();
    assert!(before.same_authoritative_state(data.chunked_mesh.as_ref().unwrap()));
    assert_eq!(
        data.pipeline
            .as_ref()
            .unwrap()
            .history_status()
            .redo_strokes,
        1
    );
    apply_sculpt_command(app.world_mut(), &SculptCommand::Redo);
    app.update();
    assert!(
        after.same_authoritative_state(
            app.world()
                .resource::<SculptingData>()
                .chunked_mesh
                .as_ref()
                .unwrap()
        )
    );
}

#[test]
fn scene_cancel_rolls_back_and_active_history_is_blocked() {
    let mut app = entered_history_app();
    let before = app
        .world()
        .resource::<SculptingData>()
        .chunked_mesh
        .clone()
        .unwrap();
    move_history_stroke(&mut app);
    apply_sculpt_command(app.world_mut(), &SculptCommand::Undo);
    app.update();
    assert!(app.world().resource::<OutboundUiMessages>().messages.iter().any(|message| matches!(message, BevyToUi::Error { code, .. } if code == "sculpt_history_rejected")));
    app.world_mut().write_message(SculptEvent::StrokeCancel);
    app.update();
    let data = app.world().resource::<SculptingData>();
    assert!(before.same_authoritative_state(data.chunked_mesh.as_ref().unwrap()));
    assert_eq!(
        data.pipeline
            .as_ref()
            .unwrap()
            .history_status()
            .undo_strokes,
        0
    );
    assert!(
        app.world()
            .resource::<SculptState>()
            .suppress_left_until_release
    );
}

pub(super) fn batched_input_app() -> (App, Entity) {
    use bevy::camera::{ComputedCameraValues, RenderTargetInfo};
    let mut app = entered_history_app();
    app.init_resource::<ButtonInput<MouseButton>>()
        .init_resource::<StrokeIdGenerator>()
        .init_resource::<FrontendInputBlockState>()
        .add_message::<CursorMoved>()
        .add_message::<bevy::window::WindowEvent>()
        .add_systems(Update, handle_sculpt_input.before(handle_sculpt_events));
    let window = app
        .world_mut()
        .spawn((Window::default(), PrimaryWindow))
        .id();
    app.world_mut().spawn((
        Camera {
            computed: ComputedCameraValues {
                clip_from_view: bevy::math::proj::perspective_infinite_reverse(
                    std::f32::consts::FRAC_PI_4,
                    1.,
                    0.1,
                ),
                target_info: Some(RenderTargetInfo {
                    physical_size: UVec2::splat(1000),
                    scale_factor: 1.,
                }),
                ..default()
            },
            ..default()
        },
        GlobalTransform::from(Transform::from_xyz(0., 0., 4.).looking_at(Vec3::ZERO, Vec3::Y)),
        MainCamera,
    ));
    app.world_mut()
        .resource_mut::<Messages<SculptEvent>>()
        .clear();
    (app, window)
}

pub(super) fn pointer_move(window: Entity, x: f32, y: f32) -> bevy::window::WindowEvent {
    bevy::window::WindowEvent::CursorMoved(CursorMoved {
        window,
        position: Vec2::new(x, y),
        delta: None,
    })
}

pub(super) fn pointer_button(window: Entity, pressed: bool) -> bevy::window::WindowEvent {
    bevy::window::WindowEvent::MouseButtonInput(bevy::input::mouse::MouseButtonInput {
        window,
        button: MouseButton::Left,
        state: if pressed {
            bevy::input::ButtonState::Pressed
        } else {
            bevy::input::ButtonState::Released
        },
    })
}

pub(super) fn run_pointer_batch(
    app: &mut App,
    events: Vec<bevy::window::WindowEvent>,
) -> Vec<SculptEvent> {
    app.world_mut()
        .resource_mut::<Messages<SculptEvent>>()
        .clear();
    app.world_mut()
        .resource_mut::<ButtonInput<MouseButton>>()
        .clear();
    for event in events {
        match &event {
            bevy::window::WindowEvent::CursorMoved(movement) => {
                app.world_mut()
                    .get_mut::<Window>(movement.window)
                    .unwrap()
                    .set_cursor_position(Some(movement.position));
                app.world_mut().write_message(movement.clone());
            }
            bevy::window::WindowEvent::MouseButtonInput(button) => {
                let mut input = app.world_mut().resource_mut::<ButtonInput<MouseButton>>();
                if button.state == bevy::input::ButtonState::Pressed {
                    input.press(button.button);
                } else {
                    input.release(button.button);
                }
            }
            bevy::window::WindowEvent::WindowFocused(focus) => {
                app.world_mut()
                    .get_mut::<Window>(focus.window)
                    .unwrap()
                    .focused = focus.focused;
            }
            _ => {}
        }
        app.world_mut().write_message(event);
    }
    app.update();
    app.world_mut()
        .resource_mut::<Messages<SculptEvent>>()
        .drain()
        .collect()
}

#[test]
fn observed_press_moves_then_moves_release_batches_sculpt_real_geometry() {
    let (mut app, window) = batched_input_app();
    let baseline = app
        .world()
        .resource::<SculptingData>()
        .chunked_mesh
        .clone()
        .unwrap();
    let mut first = vec![
        pointer_move(window, 500., 500.),
        pointer_button(window, true),
    ];
    first.extend((1..=8).map(|step| pointer_move(window, 500. + step as f32, 500.)));
    let emitted = run_pointer_batch(&mut app, first);
    assert!(
        matches!(emitted.first(), Some(SculptEvent::NativePointerPress { position: Some(cursor), .. }) if *cursor == Vec2::splat(500.)),
        "stroke must start at the press origin, not the final frame cursor"
    );
    assert_eq!(
        emitted
            .iter()
            .filter(|event| matches!(event, SculptEvent::NativePointerMove { .. }))
            .count(),
        8,
        "press-frame motion was lost"
    );
    let intermediate = app
        .world()
        .resource::<SculptingData>()
        .chunked_mesh
        .clone()
        .unwrap();
    assert!(!baseline.same_authoritative_state(&intermediate));
    let mut second: Vec<_> = (9..=16)
        .map(|step| pointer_move(window, 500. + step as f32, 500.))
        .collect();
    second.push(pointer_button(window, false));
    second.push(pointer_move(window, 20., 970.));
    let emitted = run_pointer_batch(&mut app, second);
    assert_eq!(
        emitted
            .iter()
            .filter(|event| matches!(event, SculptEvent::NativePointerMove { .. }))
            .count(),
        8,
        "release-frame motion was lost"
    );
    assert!(matches!(
        emitted.last(),
        Some(SculptEvent::NativePointerRelease)
    ));
    let data = app.world().resource::<SculptingData>();
    assert!(!intermediate.same_authoritative_state(data.chunked_mesh.as_ref().unwrap()));
    assert_eq!(
        data.pipeline
            .as_ref()
            .unwrap()
            .history_status()
            .undo_strokes,
        1
    );
    assert!(!data.pipeline.as_ref().unwrap().is_stroke_active());
}

#[test]
fn a_drag_from_beside_the_object_sculpts_from_its_edge() {
    let changed = |app: &App, before: &sculpting::ChunkedMesh| {
        let data = app.world().resource::<SculptingData>();
        let strokes = data.pipeline.as_ref().unwrap().history_status();
        let mesh = data.chunked_mesh.as_ref().unwrap();
        (!before.same_authoritative_state(mesh), strokes.undo_strokes)
    };
    for native in [false, true] {
        let (mut app, window) = batched_input_app();
        let data = app.world().resource::<SculptingData>();
        let before = data.chunked_mesh.clone().unwrap();
        let at = |x: f32| Vec2::new(x, 500.);
        let drag = |app: &mut App, xs: &[f32]| {
            if !native {
                let mut events = vec![pointer_move(window, xs[0], 500.)];
                events.push(pointer_button(window, true));
                events.extend(xs[1..].iter().map(|x| pointer_move(window, *x, 500.)));
                // The wait outlasts the frame of the press.
                let rest = events.split_off(3);
                run_pointer_batch(app, events);
                run_pointer_batch(app, rest);
                run_pointer_batch(app, vec![pointer_button(window, false)]);
                return;
            }
            let press = SculptEvent::NativePointerPress {
                position: Some(at(xs[0])),
                pressure: 1.,
                stroke_id: 7,
            };
            app.world_mut().write_message(press);
            for x in &xs[1..] {
                app.world_mut()
                    .write_message(SculptEvent::NativePointerMove {
                        position: at(*x),
                        pressure: 1.,
                    });
            }
            app.world_mut()
                .write_message(SculptEvent::NativePointerRelease);
            app.update();
        };
        drag(&mut app, &[5., 10., 15.]);
        assert_eq!(changed(&app, &before), (false, 0), "never on the object");
        // Hovering afterwards does nothing.
        run_pointer_batch(&mut app, vec![pointer_move(window, 500., 500.)]);
        assert_eq!(changed(&app, &before), (false, 0));
        drag(&mut app, &[5., 10., 500., 510.]);
        assert_eq!(changed(&app, &before), (true, 1), "native: {native}");
    }
}

#[test]
fn native_dense_sphere_batch_publishes_moved_asset_and_history() {
    use bevy::camera::{ComputedCameraValues, RenderTargetInfo};
    let mut app = sculpt_event_app();
    app.init_resource::<ButtonInput<MouseButton>>()
        .init_resource::<StrokeIdGenerator>()
        .init_resource::<FrontendInputBlockState>()
        .add_message::<CursorMoved>()
        .add_message::<WindowEvent>()
        .add_systems(
            Update,
            update_sculpt_screen_config.before(handle_sculpt_input),
        )
        .add_systems(Update, handle_sculpt_input.before(handle_sculpt_events))
        .add_systems(Update, show_sculpted_surface.after(handle_sculpt_events))
        .add_systems(PostUpdate, crate::brush_ui::sync_brush_ui_state);
    let window = app
        .world_mut()
        .spawn((
            Window {
                resolution: (1920, 1080).into(),
                ..default()
            },
            PrimaryWindow,
        ))
        .id();
    app.world_mut().spawn((
        Camera {
            computed: ComputedCameraValues {
                clip_from_view: bevy::math::proj::perspective_infinite_reverse(
                    std::f32::consts::FRAC_PI_4,
                    1920. / 1080.,
                    0.1,
                ),
                target_info: Some(RenderTargetInfo {
                    physical_size: UVec2::new(1920, 1080),
                    scale_factor: 1.,
                }),
                ..default()
            },
            ..default()
        },
        GlobalTransform::from(
            Transform::from_xyz(5.0015483, 4.996461, 5.0015483).looking_at(Vec3::ZERO, Vec3::Y),
        ),
        MainCamera,
    ));
    let handle = app
        .world_mut()
        .resource_mut::<Assets<Mesh>>()
        .add(Sphere::new(0.5).mesh().uv(32, 18));
    let target = app
        .world_mut()
        .spawn((
            Mesh3d(handle.clone()),
            MeshMaterial3d::<StandardMaterial>::default(),
            GlobalTransform::from_translation(Vec3::new(2., 0.5, 0.)),
        ))
        .id();
    app.world_mut()
        .write_message(SculptEvent::Enter { entity: target });
    app.update();
    apply_sculpt_command(
        app.world_mut(),
        &SculptCommand::SetTool {
            tool: SculptTool::Grab,
        },
    );
    apply_sculpt_command(app.world_mut(), &SculptCommand::SetRadius { radius: 0.8 });
    let before = app
        .world()
        .resource::<SculptingData>()
        .chunked_mesh
        .clone()
        .unwrap();
    let shown_before = shown_surface(&app);
    app.world_mut()
        .resource_mut::<OutboundUiMessages>()
        .messages
        .clear();
    let assets = app.world().resource::<Assets<Mesh>>();
    let written = crate::surface_cache::fingerprint(assets.get(&handle).unwrap());
    let mut batch = vec![
        pointer_move(window, 1215., 614.),
        pointer_button(window, true),
    ];
    batch.extend((1..=16).map(|step| {
        pointer_move(
            window,
            (1215. + 24. * step as f32 / 16.).round(),
            (614. - 12. * step as f32 / 16.).round(),
        )
    }));
    run_pointer_batch(&mut app, batch);
    // Release arrives as the next batch, exactly as in native run 37751926323.
    run_pointer_batch(&mut app, vec![pointer_button(window, false)]);
    let data = app.world().resource::<SculptingData>();
    let chunks = data.chunked_mesh.as_ref().unwrap();
    let farthest = |mesh: &ChunkedMesh| {
        let chunks = mesh.chunks.values();
        let positions = chunks.flat_map(|chunk| chunk.mesh.positions());
        positions.map(|p| p.length()).fold(0., f32::max)
    };
    assert!(
        farthest(chunks) > farthest(&before) + 1e-3,
        "accepted processing must actually move the surface"
    );
    assert_eq!(
        data.pipeline
            .as_ref()
            .unwrap()
            .history_status()
            .undo_strokes,
        1
    );
    assert!(
        chunks.dirty_chunks().is_empty(),
        "asset sync must consume dirty chunks only after export"
    );
    let shown = shown_surface(&app);
    assert_ne!(shown, shown_before);
    assert_eq!(shown, corners([&chunks.to_bevy_mesh()]));
    // The asset itself is written when leaving sculpt mode.
    let asset = app.world().resource::<Assets<Mesh>>().get(&handle).unwrap();
    assert_eq!(crate::surface_cache::fingerprint(asset), written);
    assert!(
        app.world()
            .resource::<OutboundUiMessages>()
            .messages
            .iter()
            .any(|message| matches!(
                message,
                BevyToUi::SculptHistoryChanged {
                    undo_strokes: 1,
                    redo_strokes: 0,
                    active: false,
                    ..
                }
            )),
        "history publication must reflect the completed transaction"
    );
    for (redo, expected) in [(false, shown_before), (true, shown)] {
        app.world_mut()
            .resource_mut::<OutboundUiMessages>()
            .messages
            .clear();
        apply_sculpt_command(
            app.world_mut(),
            if redo {
                &SculptCommand::Redo
            } else {
                &SculptCommand::Undo
            },
        );
        app.update();
        assert_eq!(shown_surface(&app), expected, "after redo={redo}");
        assert!(app.world().resource::<OutboundUiMessages>().messages.iter().any(|message| matches!(message, BevyToUi::SculptHistoryChanged { undo_strokes, redo_strokes, active: false, .. } if *undo_strokes == usize::from(redo) && *redo_strokes == usize::from(!redo))));
    }
}

#[test]
fn release_batch_processes_motion_before_end_and_ignores_later_hover() {
    let (mut app, window) = batched_input_app();
    run_pointer_batch(
        &mut app,
        vec![
            pointer_move(window, 500., 500.),
            pointer_button(window, true),
        ],
    );
    let baseline = app
        .world()
        .resource::<SculptingData>()
        .chunked_mesh
        .clone()
        .unwrap();
    let emitted = run_pointer_batch(
        &mut app,
        vec![
            pointer_move(window, 508., 500.),
            pointer_button(window, false),
            pointer_move(window, 550., 500.),
        ],
    );
    assert!(matches!(
        emitted.as_slice(),
        [
            SculptEvent::NativePointerMove { .. },
            SculptEvent::NativePointerRelease
        ]
    ));
    assert!(
        !baseline.same_authoritative_state(
            app.world()
                .resource::<SculptingData>()
                .chunked_mesh
                .as_ref()
                .unwrap()
        )
    );
}

#[test]
fn same_frame_press_motion_release_is_one_complete_sculpt_stroke() {
    let (mut app, window) = batched_input_app();
    let emitted = run_pointer_batch(
        &mut app,
        vec![
            pointer_move(window, 500., 500.),
            pointer_button(window, true),
            pointer_move(window, 508., 500.),
            pointer_button(window, false),
        ],
    );
    assert!(matches!(
        emitted.as_slice(),
        [
            SculptEvent::NativePointerPress { .. },
            SculptEvent::NativePointerMove { .. },
            SculptEvent::NativePointerRelease
        ]
    ));
    let data = app.world().resource::<SculptingData>();
    assert_eq!(
        data.pipeline
            .as_ref()
            .unwrap()
            .history_status()
            .undo_strokes,
        1
    );
    assert!(!data.pipeline.as_ref().unwrap().is_stroke_active());
}

#[test]
fn blocked_batch_and_a_drag_that_misses_cannot_claim_sculpt_ownership() {
    let (mut app, window) = batched_input_app();
    let baseline = app
        .world()
        .resource::<SculptingData>()
        .chunked_mesh
        .clone()
        .unwrap();
    app.world_mut()
        .resource_mut::<FrontendInputBlockState>()
        .block_pointer = true;
    assert!(
        run_pointer_batch(
            &mut app,
            vec![
                pointer_move(window, 500., 500.),
                pointer_button(window, true),
                pointer_move(window, 508., 500.),
                pointer_button(window, false)
            ]
        )
        .is_empty()
    );
    app.world_mut()
        .resource_mut::<FrontendInputBlockState>()
        .block_pointer = false;
    assert!(run_pointer_batch(&mut app, vec![pointer_move(window, 510., 500.)]).is_empty());
    let missed = run_pointer_batch(
        &mut app,
        vec![
            pointer_move(window, 20., 970.),
            pointer_button(window, true),
            pointer_move(window, 60., 970.),
            pointer_button(window, false),
        ],
    );
    assert!(matches!(
        missed.as_slice(),
        [
            SculptEvent::NativePointerPress { .. },
            SculptEvent::NativePointerMove { .. },
            SculptEvent::NativePointerRelease,
        ]
    ));
    let pipeline = app
        .world()
        .resource::<SculptingData>()
        .pipeline
        .as_ref()
        .unwrap();
    assert!(!pipeline.is_stroke_active());
    assert_eq!(pipeline.history_status().undo_strokes, 0);
    assert!(app.world().resource::<SculptState>().approach.is_none());
    assert!(
        baseline.same_authoritative_state(
            app.world()
                .resource::<SculptingData>()
                .chunked_mesh
                .as_ref()
                .unwrap()
        )
    );
}

#[test]
fn focus_loss_ends_owned_stroke_and_regain_does_not_synthesize_a_press() {
    let (mut app, window) = batched_input_app();
    run_pointer_batch(
        &mut app,
        vec![
            pointer_move(window, 500., 500.),
            pointer_button(window, true),
            pointer_move(window, 508., 500.),
        ],
    );
    let moved = app
        .world()
        .resource::<SculptingData>()
        .chunked_mesh
        .clone()
        .unwrap();
    let lost = bevy::window::WindowEvent::WindowFocused(bevy::window::WindowFocused {
        window,
        focused: false,
    });
    let emitted = run_pointer_batch(&mut app, vec![lost, pointer_move(window, 516., 500.)]);
    assert!(matches!(
        emitted.as_slice(),
        [SculptEvent::NativePointerRelease]
    ));
    assert!(run_pointer_batch(&mut app, vec![pointer_move(window, 520., 500.)]).is_empty());
    let gained = bevy::window::WindowEvent::WindowFocused(bevy::window::WindowFocused {
        window,
        focused: true,
    });
    assert!(run_pointer_batch(&mut app, vec![gained, pointer_move(window, 524., 500.)]).is_empty());
    assert!(
        moved.same_authoritative_state(
            app.world()
                .resource::<SculptingData>()
                .chunked_mesh
                .as_ref()
                .unwrap()
        )
    );
    let emitted = run_pointer_batch(
        &mut app,
        vec![
            pointer_button(window, false),
            pointer_move(window, 500., 500.),
            pointer_button(window, true),
            pointer_move(window, 504., 500.),
            pointer_button(window, false),
        ],
    );
    assert!(matches!(
        emitted.as_slice(),
        [
            SculptEvent::NativePointerPress { .. },
            SculptEvent::NativePointerMove { .. },
            SculptEvent::NativePointerRelease
        ]
    ));
    assert_eq!(
        app.world()
            .resource::<SculptingData>()
            .pipeline
            .as_ref()
            .unwrap()
            .history_status()
            .undo_strokes,
        2
    );
}

fn assert_final_rejection_is_reported(event: SculptEvent, exiting: bool) {
    let mut app = entered_history_app();
    let baseline = app
        .world()
        .resource::<SculptingData>()
        .chunked_mesh
        .clone()
        .unwrap();
    let handle = app
        .world()
        .resource::<SculptingData>()
        .original_mesh_handle
        .clone()
        .unwrap();
    move_history_stroke(&mut app);
    // Damage the surface where the stroke does not look before it ends.
    let mut data = app.world_mut().resource_mut::<SculptingData>();
    let mesh = data.chunked_mesh.as_mut().unwrap();
    let chunk = mesh.chunks.values_mut().next().unwrap();
    let back = chunk.mesh.positions().iter().position(|p| p.z < -0.9);
    chunk.mesh.set_position(back.unwrap() as u32, Vec3::NAN);
    app.world_mut()
        .resource_mut::<OutboundUiMessages>()
        .messages
        .clear();
    app.world_mut().write_message(event);
    app.update();
    let messages = &app.world().resource::<OutboundUiMessages>().messages;
    let errors: Vec<_> = messages.iter().filter(|message| matches!(message, BevyToUi::Error { code, .. } if code == "sculpt_stroke_rejected")).collect();
    assert_eq!(
        errors.len(),
        1,
        "final rejection must emit exactly one user-visible error"
    );
    let BevyToUi::Error { message, .. } = errors[0] else {
        unreachable!()
    };
    assert!(message.contains("rolled back"));
    if exiting {
        assert!(!app.world().resource::<SculptState>().active);
        let restored = app.world().resource::<Assets<Mesh>>().get(&handle).unwrap();
        assert_eq!(corners([restored]), corners([&baseline.to_bevy_mesh()]));
    } else {
        let data = app.world().resource::<SculptingData>();
        assert!(baseline.same_authoritative_state(data.chunked_mesh.as_ref().unwrap()));
        assert_eq!(
            data.pipeline
                .as_ref()
                .unwrap()
                .history_status()
                .undo_strokes,
            0
        );
    }
}

#[test]
fn stroke_end_final_rejection_reports_rollback() {
    assert_final_rejection_is_reported(SculptEvent::StrokeEnd, false);
}

#[test]
fn exit_final_rejection_reports_rollback() {
    assert_final_rejection_is_reported(SculptEvent::Exit, true);
}

#[test]
fn rejected_sculpt_entry_keeps_existing_mode_and_reports_error() {
    let mut app = sculpt_event_app();
    let missing_entity = app.world_mut().spawn_empty().id();
    let missing_asset = app
        .world_mut()
        .spawn((Mesh3d(Handle::default()), GlobalTransform::IDENTITY))
        .id();
    let invalid = Mesh::new(
        PrimitiveTopology::TriangleList,
        bevy::asset::RenderAssetUsages::default(),
    );
    let invalid_handle = app.world_mut().resource_mut::<Assets<Mesh>>().add(invalid);
    let invalid_entity = app
        .world_mut()
        .spawn((Mesh3d(invalid_handle), GlobalTransform::IDENTITY))
        .id();
    let valid_handle = app
        .world_mut()
        .resource_mut::<Assets<Mesh>>()
        .add(Sphere::new(1.).mesh().uv(12, 6));
    let singular_entity = app
        .world_mut()
        .spawn((
            Mesh3d(valid_handle),
            GlobalTransform::from(Transform::from_scale(Vec3::ZERO)),
        ))
        .id();
    {
        let mut paint = app.world_mut().resource_mut::<crate::PaintMode>();
        paint.active = true;
        paint.current_stroke = Some(crate::StrokeState {
            stroke_id: 17,
            space_id: 3,
            start_time: 0,
            last_world_pos: Some(Vec3::ZERO),
            last_time: 0.0,
        });
    }
    app.world_mut()
        .resource_mut::<crate::ActiveCanvasPlane>()
        .camera_locked = true;
    for entity in [
        missing_entity,
        missing_asset,
        invalid_entity,
        singular_entity,
    ] {
        app.world_mut()
            .resource_mut::<OutboundUiMessages>()
            .messages
            .clear();
        app.world_mut().write_message(SculptEvent::Enter { entity });
        app.update();
        assert!(!app.world().resource::<SculptState>().active);
        assert_eq!(app.world().resource::<EditModeState>().mode, EditMode::None);
        let paint = app.world().resource::<crate::PaintMode>();
        assert!(paint.active);
        assert_eq!(paint.current_stroke.as_ref().unwrap().stroke_id, 17);
        assert!(
            app.world()
                .resource::<crate::ActiveCanvasPlane>()
                .camera_locked
        );
        assert!(app.world().resource::<SculptingData>().pipeline.is_none());
        let outbound = &app.world().resource::<OutboundUiMessages>().messages;
        assert!(
            matches!(outbound.as_slice(), [BevyToUi::Error { code, .. }] if code == "sculpt_target_unavailable")
        );
    }
}

#[test]
fn exit_commits_dirty_geometry_and_reentry_preserves_brush_and_uv_corners() {
    let mut app = sculpt_event_app();
    let source = Sphere::new(1.).mesh().uv(12, 6);
    let handle = app.world_mut().resource_mut::<Assets<Mesh>>().add(source);
    let entity = app
        .world_mut()
        .spawn((
            Mesh3d(handle.clone()),
            MeshMaterial3d::<StandardMaterial>::default(),
            GlobalTransform::IDENTITY,
        ))
        .id();
    {
        let mut state = app.world_mut().resource_mut::<SculptState>();
        state.deformation_type = DeformationType::Grab;
        state.brush_radius = 1.25;
        state.brush_strength = 0.4;
        state.brush_hardness = 0.7;
        state.brush_falloff = FalloffCurve::Sharp;
    }
    let settings = sculpt_snapshot(app.world().resource::<SculptState>());
    app.world_mut().write_message(SculptEvent::Enter { entity });
    app.update();
    assert!(app.world().resource::<SculptState>().active);

    // Change chunk geometry without running GPU sync. Exit must commit this
    // final dirty update, and must use the UV-corner-preserving mesh export.
    let expected = {
        let mut data = app.world_mut().resource_mut::<SculptingData>();
        let chunks = data.chunked_mesh.as_mut().unwrap();
        for chunk in chunks.chunks.values_mut() {
            for vertex in 0..chunk.vertex_count() as u32 {
                let position = chunk.mesh.positions()[vertex as usize];
                chunk.mesh.set_position(vertex, position + Vec3::Y * 0.2);
            }
            chunk.mark_moved();
        }
        chunks.to_bevy_mesh()
    };
    app.world_mut().write_message(SculptEvent::Exit);
    app.update();
    {
        let assets = app.world().resource::<Assets<Mesh>>();
        let committed = assets.get(&handle).unwrap();
        for attribute in [
            Mesh::ATTRIBUTE_POSITION,
            Mesh::ATTRIBUTE_NORMAL,
            Mesh::ATTRIBUTE_UV_0,
        ] {
            assert_eq!(
                committed.attribute(attribute),
                expected.attribute(attribute)
            );
        }
        assert_eq!(
            committed.indices().unwrap().iter().collect::<Vec<_>>(),
            expected.indices().unwrap().iter().collect::<Vec<_>>()
        );
    }
    assert!(!app.world().resource::<SculptState>().active);
    assert!(
        app.world()
            .resource::<SculptingData>()
            .chunked_mesh
            .is_none()
    );
    app.world_mut().write_message(SculptEvent::Enter { entity });
    app.update();
    assert_eq!(
        format!(
            "{:?}",
            sculpt_snapshot(app.world().resource::<SculptState>())
        ),
        format!("{settings:?}")
    );
    let data = app.world().resource::<SculptingData>();
    let mesh = data.chunked_mesh.as_ref().unwrap();
    sculpting::validate_sculpt_surface(mesh).unwrap();
    assert_eq!(corners([&mesh.to_bevy_mesh()]), corners([&expected]));
    let mut edges = mesh.chunks.values().flat_map(|chunk| {
        let edges = 0..chunk.face_count() as u32 * 3;
        edges.map(|edge| chunk.mesh.twin(edge))
    });
    assert_eq!(mesh.chunk_count(), 1);
    assert!(edges.all(|twin| twin.is_some()));
    assert_eq!(data.pipeline.as_ref().unwrap().brush_preset().radius, 1.25);
}

/// Position and UV of the corners of every triangle, in an order that does not
/// depend on how vertices and triangles are stored.
fn corners<'a>(meshes: impl IntoIterator<Item = &'a Mesh>) -> Vec<[[u32; 5]; 3]> {
    let mut triangles = Vec::new();
    for mesh in meshes {
        let Some(VertexAttributeValues::Float32x3(positions)) =
            mesh.attribute(Mesh::ATTRIBUTE_POSITION)
        else {
            panic!("no positions")
        };
        let Some(VertexAttributeValues::Float32x2(uvs)) = mesh.attribute(Mesh::ATTRIBUTE_UV_0)
        else {
            panic!("no UVs")
        };
        let indices: Vec<_> = mesh.indices().unwrap().iter().collect();
        for triangle in indices.as_chunks::<3>().0 {
            let mut triangle = triangle.map(|index| {
                let ([x, y, z], [u, v]) = (positions[index], uvs[index]);
                [x, y, z, u, v].map(f32::to_bits)
            });
            let first = (0..3).min_by_key(|&corner| triangle[corner]).unwrap();
            triangle.rotate_left(first);
            triangles.push(triangle);
        }
    }
    triangles.sort_unstable();
    triangles
}

/// What the chunk entities show.
fn shown_surface(app: &App) -> Vec<[[u32; 5]; 3]> {
    let assets = app.world().resource::<Assets<Mesh>>();
    let data = app.world().resource::<SculptingData>();
    let meshes = data.display.meshes();
    corners(meshes.map(|handle| assets.get(handle).unwrap()))
}

/// A sculpt session on a sphere with several chunks, shown in the scene.
fn displayed_app() -> (App, Entity) {
    let mut app = App::new();
    app.init_resource::<Assets<Mesh>>();
    let source = Sphere::new(1.).mesh().uv(24, 12);
    let config = sculpting::ChunkConfig {
        min_faces: 20,
        target_faces: 80,
        max_faces: 120,
    };
    let chunks = sculpting::SurfaceMesh::from_bevy_mesh(&source, true)
        .unwrap()
        .into_chunks(config)
        .unwrap();
    assert!(chunks.chunk_count() > 4);
    let handle = app.world_mut().resource_mut::<Assets<Mesh>>().add(source);
    let target = (
        Mesh3d(handle.clone()),
        MeshMaterial3d::<StandardMaterial>::default(),
    );
    let entity = app.world_mut().spawn(target).id();
    app.insert_resource(SculptState {
        active: true,
        target_entity: Some(entity),
        ..Default::default()
    });
    app.insert_resource(SculptingData {
        chunked_mesh: Some(chunks),
        original_mesh_handle: Some(handle),
        ..Default::default()
    });
    app.add_systems(Update, show_sculpted_surface);
    app.update();
    (app, entity)
}

#[test]
fn only_changed_chunks_are_shown_again() {
    let (mut app, _) = displayed_app();
    let surface = |app: &App| {
        let data = app.world().resource::<SculptingData>();
        corners([&data.chunked_mesh.as_ref().unwrap().to_bevy_mesh()])
    };
    assert_eq!(shown_surface(&app), surface(&app));
    // The pole is on the UV seam: several render copies show it.
    let pole = |mesh: &sculpting::MeshChunk| {
        let positions = mesh.mesh.positions().iter();
        positions
            .enumerate()
            .max_by(|a, b| a.1.y.total_cmp(&b.1.y))
            .unwrap()
            .0 as u32
    };
    for step in 0..2 {
        let mut data = app.world_mut().resource_mut::<SculptingData>();
        let mesh = data.chunked_mesh.as_mut().unwrap();
        let top = mesh
            .chunks
            .values()
            .map(|c| c.bounds.max.y)
            .fold(0., f32::max);
        let mut touched = 0;
        for chunk in mesh.chunks.values_mut() {
            let vertex = pole(chunk);
            if chunk.mesh.positions()[vertex as usize].y == top {
                chunk
                    .mesh
                    .set_position(vertex, Vec3::new(0., 2. + step as f32, 0.));
                chunk.mark_moved();
                chunk.bounds = sculpting::Aabb::around(chunk.mesh.positions());
                touched += 1;
            }
        }
        assert!(touched > 0 && touched < mesh.chunk_count());
        app.world_mut().clear_trackers();
        app.update();
        let data = app.world().resource::<SculptingData>();
        assert!(
            data.chunked_mesh
                .as_ref()
                .unwrap()
                .dirty_chunks()
                .is_empty()
        );
        assert_eq!(shown_surface(&app), surface(&app));
    }
    let revision = app.world().resource::<SculptingData>().geometry_revision;
    app.update();
    let data = app.world().resource::<SculptingData>();
    assert_eq!(data.geometry_revision, revision);
}

#[test]
fn chunks_replace_the_target_and_its_outline_until_the_session_ends() {
    use crate::outline::{EntityIdMaterial, IdBufferMirror};
    use bevy::camera::visibility::RenderLayers;

    let (mut app, target) = displayed_app();
    let count = |app: &mut App, parent: Entity| {
        let mut shown = app
            .world_mut()
            .query_filtered::<&ChildOf, With<SculptChunkDisplay>>();
        let shown = shown.iter(app.world());
        shown.filter(|child| child.parent() == parent).count()
    };
    let chunks = |app: &App| {
        let data = app.world().resource::<SculptingData>();
        data.chunked_mesh.as_ref().unwrap().chunk_count()
    };
    let layers = |app: &App, entity| app.world().get::<RenderLayers>(entity).cloned();
    assert_eq!(count(&mut app, target), chunks(&app));
    assert_eq!(layers(&app, target), Some(RenderLayers::none()));

    let mirror = app
        .world_mut()
        .spawn((
            IdBufferMirror { source: target },
            MeshMaterial3d::<EntityIdMaterial>::default(),
            RenderLayers::layer(1),
        ))
        .id();
    app.update();
    assert_eq!(count(&mut app, mirror), chunks(&app));
    assert_eq!(layers(&app, mirror), Some(RenderLayers::none()));

    // Merged chunks disappear everywhere.
    let mut data = app.world_mut().resource_mut::<SculptingData>();
    let mesh = data.chunked_mesh.as_mut().unwrap();
    mesh.config = sculpting::ChunkConfig {
        min_faces: 1000,
        target_faces: 2000,
        max_faces: 4000,
    };
    sculpting::rebalance_chunks(mesh);
    app.update();
    assert_eq!(chunks(&app), 1);
    assert_eq!(count(&mut app, target), 1);
    assert_eq!(count(&mut app, mirror), 1);

    let world = app.world_mut();
    let mut data = world.remove_resource::<SculptingData>().unwrap();
    data.display.close(Some(target), &mut world.commands());
    world.flush();
    assert_eq!(count(&mut app, target) + count(&mut app, mirror), 0);
    assert_eq!(layers(&app, target), None);
    assert_eq!(layers(&app, mirror), Some(RenderLayers::layer(1)));
}

#[test]
fn an_unchanged_session_keeps_the_asset_and_reuses_the_surface() {
    let mut app = sculpt_event_app();
    let source = Sphere::new(1.).mesh().uv(12, 6);
    let handle = app.world_mut().resource_mut::<Assets<Mesh>>().add(source);
    let target = (
        Mesh3d(handle.clone()),
        MeshMaterial3d::<StandardMaterial>::default(),
        GlobalTransform::IDENTITY,
    );
    let entity = app.world_mut().spawn(target).id();
    let toggle = |app: &mut App, event| {
        app.world_mut().write_message(event);
        app.update();
    };
    let surface = |app: &App| {
        let data = app.world().resource::<SculptingData>();
        data.chunked_mesh.clone().unwrap()
    };
    toggle(&mut app, SculptEvent::Enter { entity });
    let first = surface(&app);
    toggle(&mut app, SculptEvent::Exit);
    let asset = |app: &App| {
        let mesh = app.world().resource::<Assets<Mesh>>().get(&handle);
        crate::surface_cache::fingerprint(mesh.unwrap())
    };
    let written = asset(&app);
    toggle(&mut app, SculptEvent::Enter { entity });
    let second = surface(&app);
    for (first, second) in first.chunks.values().zip(second.chunks.values()) {
        assert!(first.shares_data_with(second));
    }
    toggle(&mut app, SculptEvent::Exit);
    assert_eq!(asset(&app), written);

    // An asset that something else changed is imported again.
    let mut meshes = app.world_mut().resource_mut::<Assets<Mesh>>();
    *meshes.get_mut(&handle).unwrap() = Cuboid::default().into();
    toggle(&mut app, SculptEvent::Enter { entity });
    assert_eq!(surface(&app).total_face_count(), 12);
}

fn click(app: &mut App, window: Entity) {
    run_pointer_batch(
        app,
        vec![
            pointer_move(window, 500., 500.),
            pointer_button(window, true),
            pointer_button(window, false),
        ],
    );
}

fn front_height(app: &App) -> f32 {
    let data = app.world().resource::<SculptingData>();
    data.chunked_mesh
        .as_ref()
        .unwrap()
        .raycast(Vec3::Z * 5., Vec3::NEG_Z)
        .unwrap()
        .position
        .z
}

#[test]
fn a_click_leaves_a_mark_and_modifiers_change_only_that_stroke() {
    let (mut app, window) = batched_input_app();
    app.init_resource::<ButtonInput<KeyCode>>();
    apply_sculpt_command(
        app.world_mut(),
        &SculptCommand::SetTool {
            tool: SculptTool::Push,
        },
    );
    apply_sculpt_command(
        app.world_mut(),
        &SculptCommand::SetAutoSmooth { amount: 0.0 },
    );
    let flat = front_height(&app);
    click(&mut app, window);
    let raised = front_height(&app);
    assert!(raised > flat);

    let press = |app: &mut App, key| {
        let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
        keys.release_all();
        keys.press(key);
    };
    press(&mut app, KeyCode::ControlLeft);
    click(&mut app, window);
    let carved = front_height(&app);
    assert!(carved < raised);
    press(&mut app, KeyCode::ShiftLeft);
    click(&mut app, window);
    assert_ne!(front_height(&app), carved);

    app.world_mut()
        .resource_mut::<ButtonInput<KeyCode>>()
        .release_all();
    let before = front_height(&app);
    click(&mut app, window);
    assert!(front_height(&app) > before);
    let data = app.world().resource::<SculptingData>();
    let pipeline = data.pipeline.as_ref().unwrap();
    assert_eq!(pipeline.history_status().undo_strokes, 4);
    assert_eq!(
        pipeline.brush_preset().deformation_type,
        DeformationType::Push
    );
}

/// Artists may leave a surface crossing itself, so every later owner of the
/// object has to accept it: undo, exit, save, open, re-entry and mesh edit.
#[test]
fn a_self_intersecting_masked_sculpt_survives_undo_exit_save_open_and_mesh_edit() {
    let mut app = project_sculpt_app();
    app.init_resource::<Assets<Image>>()
        .init_resource::<crate::PaintingResource>()
        .init_resource::<crate::project::ProjectState>()
        .init_resource::<crate::ProjectionTargets>();
    let handle = app
        .world_mut()
        .resource_mut::<Assets<Mesh>>()
        .add(Sphere::new(1.).mesh().uv(32, 16));
    let material = app
        .world_mut()
        .resource_mut::<Assets<StandardMaterial>>()
        .add(StandardMaterial::default());
    let entity = app
        .world_mut()
        .spawn((
            Mesh3d(handle),
            MeshMaterial3d(material),
            Transform::default(),
            GlobalTransform::IDENTITY,
            Name::new("Crossed"),
        ))
        .id();
    app.world_mut().write_message(SculptEvent::Enter { entity });
    app.update();

    // Drag the front of the sphere out through its back.
    let drag = |app: &mut App, from: Vec3, to: Vec3| {
        let mut data = app.world_mut().resource_mut::<SculptingData>();
        let SculptingData {
            pipeline,
            chunked_mesh,
            ..
        } = &mut *data;
        let (pipeline, mesh) = (pipeline.as_mut().unwrap(), chunked_mesh.as_mut().unwrap());
        pipeline.set_brush_preset(BrushPreset {
            radius: 0.5,
            strength: 1.,
            ..BrushPreset::grab()
        });
        let input = |position| BrushInput {
            position,
            normal: Vec3::Z,
            pressure: 1.,
            timestamp_ms: 0,
        };
        let before = mesh.clone();
        pipeline.begin_stroke(0, input(from));
        assert!(pipeline.process_input(input(to), mesh).rejected.is_none());
        let end = pipeline.end_stroke(mesh);
        assert!(end.rejected.is_none() && !end.packets.is_empty());
        let after = mesh.clone();
        assert!(pipeline.restore_history(mesh, false).unwrap());
        assert!(mesh.same_authoritative_state(&before));
        assert!(pipeline.restore_history(mesh, true).unwrap());
        assert!(mesh.same_authoritative_state(&after));
        after
    };
    let crossed = drag(&mut app, Vec3::Z, Vec3::NEG_Z * 1.5);
    let behind = crossed.raycast(Vec3::NEG_Z * 5., Vec3::Z).unwrap();
    assert!(behind.position.z < -1.2, "{}", behind.position);

    // A mask takes the same way through the asset and the file.
    let crossed = {
        let mut data = app.world_mut().resource_mut::<SculptingData>();
        let data = &mut *data;
        let pipeline = data.pipeline.as_mut().unwrap();
        let mesh = data.chunked_mesh.as_mut().unwrap();
        pipeline.set_brush_preset(BrushPreset::of(sculpting::DeformationType::Mask));
        let input = BrushInput {
            position: Vec3::Y,
            normal: Vec3::Y,
            pressure: 1.,
            timestamp_ms: 0,
        };
        pipeline.begin_stroke(1, input);
        assert!(pipeline.process_input(input, mesh).rejected.is_none());
        assert!(pipeline.end_stroke(mesh).rejected.is_none());
        assert!(mesh.is_masked());
        mesh.clone()
    };

    app.world_mut().write_message(SculptEvent::Exit);
    app.update();
    assert!(!app.world().resource::<SculptState>().active);
    app.update();
    app.world_mut()
        .resource_mut::<Messages<SculptEvent>>()
        .clear();

    let path = std::env::temp_dir().join(format!(
        "pentimento-crossed-sculpt-{}.pentimento.json",
        std::process::id()
    ));
    let name = path.to_string_lossy().into_owned();
    for command in [
        pentimento_ipc::ProjectCommand::Save { path: name.clone() },
        pentimento_ipc::ProjectCommand::Open { path: name },
    ] {
        app.world_mut()
            .resource_mut::<OutboundUiMessages>()
            .messages
            .clear();
        crate::project::dispatch(app.world_mut(), &command);
        let messages = &app.world().resource::<OutboundUiMessages>().messages;
        assert!(
            messages.iter().any(|message| matches!(
                message,
                BevyToUi::ProjectOperationFinished { success: true, .. }
            )),
            "{messages:?}"
        );
    }
    std::fs::remove_file(&path).unwrap();

    let (entity, handle) = app
        .world_mut()
        .query::<(Entity, &Name, &Mesh3d)>()
        .iter(app.world())
        .find(|(_, name, _)| name.as_str() == "Crossed")
        .map(|(entity, _, mesh)| (entity, mesh.0.clone()))
        .unwrap();
    // Mesh edit builds its own connectivity from the published asset.
    let asset = app.world().resource::<Assets<Mesh>>().get(&handle).unwrap();
    let editable = HalfEdgeMesh::from_bevy_mesh(asset).unwrap();
    assert_eq!(editable.face_count(), crossed.total_face_count());

    app.world_mut().write_message(SculptEvent::Enter { entity });
    app.update();
    let reopened = app.world().resource::<SculptingData>();
    assert!(
        reopened
            .chunked_mesh
            .as_ref()
            .unwrap()
            .same_authoritative_state(&crossed)
    );
    drag(&mut app, Vec3::X, Vec3::X * 1.2);
}

#[test]
fn grab_keeps_dragging_after_the_cursor_leaves_the_mesh() {
    let (mut app, window) = batched_input_app();
    apply_sculpt_command(
        app.world_mut(),
        &SculptCommand::SetStrength { strength: 1. },
    );
    run_pointer_batch(
        &mut app,
        vec![
            pointer_move(window, 800., 500.),
            pointer_button(window, true),
            pointer_move(window, 990., 500.),
            pointer_button(window, false),
        ],
    );
    let farthest = app
        .world()
        .resource::<SculptingData>()
        .chunked_mesh
        .as_ref()
        .unwrap()
        .chunks
        .values()
        .flat_map(|chunk| chunk.mesh.positions())
        .map(|position| position.x)
        .fold(0., f32::max);
    assert!(farthest > 1.2, "{farthest}");
}

pub(super) fn shown_faces(app: &App) -> usize {
    let data = app.world().resource::<SculptingData>();
    data.chunked_mesh.as_ref().unwrap().total_face_count()
}

/// Run frames until the background operation has ended.
pub(super) fn finish_operation(app: &mut App) {
    let started = std::time::Instant::now();
    while app.world().resource::<SculptingData>().running.is_some() {
        assert!(started.elapsed().as_secs() < 60, "the operation hangs");
        std::thread::sleep(std::time::Duration::from_millis(2));
        app.update();
    }
}

fn operation_app() -> App {
    let mut app = entered_history_app();
    app.add_systems(
        Update,
        (
            operations::finish.before(handle_sculpt_events),
            show_sculpted_surface.after(handle_sculpt_events),
            operations::report_mesh.after(show_sculpted_surface),
        ),
    );
    app.update();
    app
}

fn operate(app: &mut App, operation: SculptOperation) {
    apply_sculpt_command(app.world_mut(), &SculptCommand::Operation { operation });
    app.update();
}

/// The latest description of the object sent to the user interfaces.
pub(super) fn reported(app: &mut App) -> Option<pentimento_ipc::SculptMeshInfo> {
    let messages = app.world_mut().resource_mut::<OutboundUiMessages>().drain();
    let mut reports = messages.into_iter().filter_map(|message| match message {
        BevyToUi::SculptMeshChanged { mesh } => Some(mesh),
        _ => None,
    });
    reports.next_back().flatten()
}

#[test]
fn an_operation_is_one_undo_step_and_is_described_to_the_interface() {
    let mut app = operation_app();
    let before = shown_faces(&app);
    assert_eq!(reported(&mut app).unwrap().faces, before);

    operate(&mut app, SculptOperation::Subdivide);
    finish_operation(&mut app);
    app.update();
    assert_eq!(shown_faces(&app), before * 4);
    let info = reported(&mut app).unwrap();
    assert_eq!(
        (info.faces, info.busy, info.masked),
        (before * 4, None, false)
    );

    app.world_mut().write_message(SculptEvent::Undo);
    app.update();
    assert_eq!(shown_faces(&app), before);

    operate(&mut app, SculptOperation::FillMask);
    assert!(reported(&mut app).unwrap().masked);
    app.world_mut().write_message(SculptEvent::Undo);
    app.update();
    assert!(!reported(&mut app).unwrap().masked);
}

#[test]
fn going_to_another_object_in_one_step_describes_that_object() {
    let mut app = operation_app();
    let faces = reported(&mut app).unwrap().faces;
    let mesh = app
        .world_mut()
        .resource_mut::<Assets<Mesh>>()
        .add(Cuboid::from_length(1.0));
    let cube = app
        .world_mut()
        .spawn((
            Mesh3d(mesh),
            Transform::default(),
            GlobalTransform::default(),
        ))
        .id();
    app.world_mut().write_message(SculptEvent::Exit);
    app.world_mut()
        .write_message(SculptEvent::Enter { entity: cube });
    app.update();
    let state = app.world().resource::<SculptState>();
    assert_eq!((state.active, state.target_entity), (true, Some(cube)));
    assert_eq!(reported(&mut app).unwrap().faces, 12);
    assert_ne!(faces, 12);
}

#[test]
fn strokes_and_history_wait_for_a_running_operation() {
    let mut app = operation_app();
    let faces = shown_faces(&app);
    operate(&mut app, SculptOperation::Remesh { faces: 4000 });
    let data = app.world().resource::<SculptingData>();
    if data.running.is_some() {
        assert_eq!(reported(&mut app).unwrap().busy.unwrap(), "Remeshing");
        app.world_mut().write_message(SculptEvent::StrokeStart {
            world_pos: Vec3::Z,
            normal: Vec3::Z,
            pressure: 1.,
            stroke_id: 5,
        });
        app.world_mut().write_message(SculptEvent::Undo);
        app.update();
        assert_eq!(
            app.world().resource::<SculptState>().current_stroke_id,
            None
        );
    }
    finish_operation(&mut app);
    assert_ne!(shown_faces(&app), faces);
    assert!((2000..8000).contains(&shown_faces(&app)));
}

#[test]
fn a_sculpting_look_leaves_the_material_of_the_object_alone() {
    let (mut app, target) = displayed_app();
    app.init_resource::<Assets<shading::SculptLook>>();
    let own = |app: &App| {
        let material = app.world().get::<MeshMaterial3d<StandardMaterial>>(target);
        material.cloned()
    };
    let before = own(&app);
    let count = |app: &mut App| {
        let world = app.world_mut();
        let mut looks = world.query_filtered::<(), (
            With<SculptChunkDisplay>,
            With<MeshMaterial3d<shading::SculptLook>>,
        )>();
        let looks = looks.iter(world).count();
        let mut plain = world.query_filtered::<(), (
            With<SculptChunkDisplay>,
            With<MeshMaterial3d<StandardMaterial>>,
        )>();
        (looks, plain.iter(world).count())
    };
    let (looks, plain) = count(&mut app);
    assert!(looks == 0 && plain > 0);
    let shading = |shading| SculptCommand::SetShading { shading };
    apply_sculpt_command(app.world_mut(), &shading(SculptShading::Clay));
    app.update();
    assert_eq!(count(&mut app), (plain, 0));
    assert_eq!(own(&app), before);
    apply_sculpt_command(app.world_mut(), &shading(SculptShading::Object));
    app.update();
    assert_eq!(count(&mut app), (0, plain));
}

#[test]
fn letters_choose_tools_and_brackets_the_radius_only_while_sculpting() {
    let mut world = World::new();
    world.init_resource::<SculptState>();
    world.init_resource::<ButtonInput<KeyCode>>();
    let press = |world: &mut World, keys: &[KeyCode]| {
        let mut input = world.resource_mut::<ButtonInput<KeyCode>>();
        input.reset_all();
        for key in keys {
            input.press(*key);
        }
        brush::handle_sculpt_shortcuts(world);
        let settings = sculpt_snapshot(world.resource::<SculptState>());
        (settings.tool, settings.radius)
    };
    let idle = press(&mut world, &[KeyCode::KeyG]);
    assert_eq!(idle.0, SculptTool::Push);
    world.resource_mut::<SculptState>().active = true;
    assert_eq!(press(&mut world, &[KeyCode::KeyG]).0, SculptTool::Grab);
    let modified = press(&mut world, &[KeyCode::ControlLeft, KeyCode::KeyC]);
    assert_eq!(modified.0, SculptTool::Grab);
    assert!(press(&mut world, &[KeyCode::BracketRight]).1 > idle.1);

    // Pressed and released again within one frame, it is still Ctrl+C.
    let mut keys = ButtonInput::default();
    keys.press(KeyCode::ControlLeft);
    keys.press(KeyCode::KeyC);
    keys.release(KeyCode::KeyC);
    keys.release(KeyCode::ControlLeft);
    world.insert_resource(keys);
    brush::handle_sculpt_shortcuts(&mut world);
    let state = world.resource::<SculptState>();
    assert_eq!(state.deformation_type, DeformationType::Grab);

    // No letter belongs to two tools or to the history and radius keys.
    let mut letters: Vec<_> = SculptTool::SHELF
        .iter()
        .filter_map(|tool| tool.info().shortcut)
        .collect();
    letters.extend(["F", "Z", "Y"].map(String::from));
    let count = letters.len();
    letters.sort();
    letters.dedup();
    assert_eq!(letters.len(), count);
}

fn change_level(app: &mut App, change: pentimento_ipc::SculptLevelChange) {
    apply_sculpt_command(app.world_mut(), &SculptCommand::Level { change });
    finish_operation(app);
    app.update();
}

fn undo_strokes(app: &App) -> usize {
    let data = app.world().resource::<SculptingData>();
    data.pipeline
        .as_ref()
        .unwrap()
        .history_status()
        .undo_strokes
}

#[test]
fn levels_are_added_shown_and_deleted_by_command_and_by_key() {
    use pentimento_ipc::SculptLevelChange::{Add, DeleteHigher, DeleteLower, Show};
    let mut app = operation_app();
    app.init_resource::<ButtonInput<KeyCode>>();
    let faces = shown_faces(&app);
    let levels = reported(&mut app).unwrap().levels;
    assert_eq!((levels.current, levels.total), (1, 1));
    assert_eq!(levels.next_faces, faces * 4);
    let shown = |app: &mut App| {
        let mesh = reported(app).unwrap();
        (mesh.levels.current, mesh.levels.total, mesh.faces)
    };
    change_level(&mut app, Add);
    change_level(&mut app, Add);
    assert_eq!(shown(&mut app), (3, 3, faces * 16));
    let press = |app: &mut App, key| {
        let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
        keys.reset_all();
        keys.press(key);
        brush::handle_sculpt_shortcuts(app.world_mut());
        finish_operation(app);
        app.update();
    };
    // There is nothing above the highest level.
    press(&mut app, KeyCode::PageUp);
    assert_eq!(undo_strokes(&app), 2);
    press(&mut app, KeyCode::PageDown);
    assert_eq!(shown(&mut app), (2, 3, faces * 4));
    assert_eq!(undo_strokes(&app), 3);
    // Coming straight back needs no further step in the history.
    press(&mut app, KeyCode::PageUp);
    assert_eq!(shown(&mut app), (3, 3, faces * 16));
    assert_eq!(undo_strokes(&app), 2);
    change_level(&mut app, Show { level: 1 });
    move_history_stroke(&mut app);
    app.world_mut().write_message(SculptEvent::StrokeEnd);
    app.update();
    let low = front_height(&app);
    assert_eq!(shown_faces(&app), faces);
    press(&mut app, KeyCode::PageUp);
    assert_eq!(shown(&mut app), (2, 3, faces * 4));
    assert!(low > 0.9);

    // Deleting leaves the surface and reports the levels all the same.
    change_level(&mut app, DeleteHigher);
    assert_eq!(shown(&mut app), (2, 2, faces * 4));
    change_level(&mut app, DeleteLower);
    assert_eq!(shown(&mut app), (1, 1, faces * 4));
    for expected in [(2, 2, faces * 4), (2, 3, faces * 4), (1, 3, faces)] {
        app.world_mut().write_message(SculptEvent::Undo);
        app.update();
        assert_eq!(shown(&mut app), expected);
    }
}

#[test]
fn rebuilding_an_object_with_levels_says_so_and_can_be_undone() {
    use pentimento_ipc::SculptLevelChange;
    let mut app = operation_app();
    change_level(&mut app, SculptLevelChange::Add);
    operate(
        &mut app,
        SculptOperation::Decimate {
            ratio: 0.5,
            quads: false,
            deviation: None,
        },
    );
    finish_operation(&mut app);
    app.update();
    assert_eq!(reported(&mut app).unwrap().levels.total, 1);
    let data = app.world().resource::<SculptingData>();
    let notice = data.pipeline.as_ref().unwrap().history_notice();
    assert!(notice.unwrap().contains("Undo"), "{notice:?}");
    app.world_mut().write_message(SculptEvent::Undo);
    app.update();
    assert_eq!(reported(&mut app).unwrap().levels.total, 2);

    // A level that does not exist is refused with a sentence.
    change_level(&mut app, SculptLevelChange::Show { level: 9 });
    let messages = app.world_mut().resource_mut::<OutboundUiMessages>().drain();
    assert!(messages.iter().any(|message| matches!(
        message,
        BevyToUi::Error { message, .. } if message.contains("no such level")
    )));
}
