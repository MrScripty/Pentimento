//! The real object picker must see the cursor at the click, even if both
//! button edges arrive between two draws and the pointer has moved on.
use super::*;
use crate::FrontendInputBlockState;
use bevy::camera::{ComputedCameraValues, RenderTargetInfo};
use bevy::input::{ButtonState, mouse::MouseButtonInput};
use bevy::picking::backend::{PointerHits, ray::RayMap};
use bevy::picking::prelude::PointerClick;
use bevy::window::{CursorMoved, PrimaryWindow, WindowEvent};

fn fixture() -> (App, Entity, Entity) {
    let mut app = App::new();
    app.init_resource::<Assets<Mesh>>()
        .init_resource::<RayMap>()
        .init_resource::<ButtonInput<KeyCode>>()
        .init_resource::<PaintMode>()
        .init_resource::<FrontendInputBlockState>()
        .init_resource::<crate::EditModeState>()
        .add_message::<PointerHits>()
        .add_message::<PointerClick>()
        .add_message::<WindowEvent>()
        .add_plugins(SelectionPlugin);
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
                    physical_size: UVec2::splat(1500),
                    scale_factor: 1.5,
                }),
                ..default()
            },
            ..default()
        },
        GlobalTransform::from_xyz(0.0, 0.0, 4.0),
        crate::camera::MainCamera,
    ));
    let mesh = Sphere::new(0.5).mesh().uv(16, 8);
    let sculpt = sculpting::ChunkedMesh::from_bevy_mesh(&mesh).unwrap();
    let surface = crate::sculpt_mode::SculptSurface::new(sculpt, &mesh);
    let handle = app.world_mut().resource_mut::<Assets<Mesh>>().add(mesh);
    let object = app
        .world_mut()
        .spawn((
            Mesh3d(handle),
            surface,
            GlobalTransform::IDENTITY,
            ViewVisibility::VISIBLE,
            Selectable {
                id: "sphere".into(),
            },
        ))
        .id();
    (app, window, object)
}

fn movement(window: Entity, x: f32) -> WindowEvent {
    WindowEvent::CursorMoved(CursorMoved {
        window,
        position: Vec2::new(x, 500.),
        delta: None,
    })
}

fn button(window: Entity, state: ButtonState) -> WindowEvent {
    WindowEvent::MouseButtonInput(MouseButtonInput {
        window,
        button: MouseButton::Left,
        state,
    })
}

fn click(window: Entity) -> Vec<WindowEvent> {
    vec![
        movement(window, 500.),
        button(window, ButtonState::Pressed),
        button(window, ButtonState::Released),
    ]
}

#[test]
fn a_click_followed_by_motion_in_one_frame_hits_the_sphere() {
    let (mut app, window, object) = fixture();
    let mut events = click(window);
    events.push(movement(window, 100.));
    app.world_mut().write_message_batch(events);
    app.update();
    assert_eq!(
        app.world().resource::<SelectionState>().selected_ids,
        ["sphere"]
    );
    assert!(app.world().get::<Selected>(object).is_some());
}

#[test]
fn admitted_selection_survives_a_later_hover_but_a_drag_into_a_panel_cancels() {
    let (mut app, window, object) = fixture();
    app.init_resource::<crate::FrontendScenePointerInput>();
    app.world_mut()
        .resource_mut::<FrontendInputBlockState>()
        .block_pointer = true;
    let mut submit = |events| {
        app.world_mut()
            .resource_mut::<crate::FrontendScenePointerInput>()
            .publish(window, events);
        app.update();
        app.world().get::<Selected>(object).is_some()
    };
    let mut over_panel = click(window);
    over_panel.insert(
        2,
        WindowEvent::CursorLeft(bevy::window::CursorLeft { window }),
    );
    assert!(!submit(over_panel));
    assert!(submit(click(window)));
    assert!(submit(Vec::new()));
}

#[test]
fn held_press_only_selects_when_released_on_the_same_object() {
    let (mut app, window, object) = fixture();
    for end in [100., 500.] {
        app.world_mut()
            .write_message_batch([movement(window, 500.), button(window, ButtonState::Pressed)]);
        app.update();
        app.world_mut().write_message_batch([
            movement(window, end),
            button(window, ButtonState::Released),
            movement(window, 100.),
        ]);
        app.update();
        assert_eq!(app.world().get::<Selected>(object).is_some(), end == 500.);
    }
}

#[test]
fn two_shift_clicks_between_frames_toggle_twice() {
    use bevy::input::keyboard::{Key, KeyboardInput};
    let (mut app, window, object) = fixture();
    let shift = |state| {
        WindowEvent::KeyboardInput(KeyboardInput {
            window,
            key_code: KeyCode::ShiftLeft,
            logical_key: Key::Shift,
            state,
            repeat: false,
            text: None,
        })
    };
    let mut events = vec![shift(ButtonState::Pressed)];
    events.extend(click(window));
    events.extend(click(window));
    events.push(shift(ButtonState::Released));
    app.world_mut().write_message_batch(events);
    app.update();
    assert!(app.world().get::<Selected>(object).is_none());
    assert!(
        app.world()
            .resource::<SelectionState>()
            .selected_ids
            .is_empty()
    );
}

#[test]
fn pen_tap_ignores_a_second_finger_and_skips_cancelled_contacts() {
    use bevy::input::touch::{TouchInput, TouchPhase};
    let (mut app, window, object) = fixture();
    let pen = |id, phase| {
        WindowEvent::TouchInput(TouchInput {
            window,
            id,
            phase,
            position: Vec2::splat(500.),
            force: None,
        })
    };
    for end in [TouchPhase::Canceled, TouchPhase::Ended] {
        app.world_mut().write_message_batch([
            pen(3, TouchPhase::Started),
            pen(4, TouchPhase::Started),
            pen(4, TouchPhase::Ended),
            pen(3, end),
        ]);
        app.update();
        assert_eq!(
            app.world().get::<Selected>(object).is_some(),
            end == TouchPhase::Ended
        );
    }
}
