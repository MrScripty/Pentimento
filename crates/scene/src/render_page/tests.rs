use super::*;
use bevy::ecs::system::RunSystemOnce;
use bevy::input::ButtonState;
use bevy::input::mouse::MouseButtonInput;
use bevy::window::{CursorMoved, WindowEvent, WindowResolution};

fn world() -> World {
    let mut world = World::new();
    world.init_resource::<RenderPage>();
    world.init_resource::<EditModeState>();
    world.init_resource::<OutboundUiMessages>();
    world
}

#[test]
fn a_view_that_cannot_be_traced_changes_nothing_and_is_told() {
    let mut world = world();
    let samples = 0;
    let wrong = TracedView {
        samples,
        ..Default::default()
    };
    dispatch(&mut world, &RenderPageCommand::SetView(wrong));
    let page = world.resource::<RenderPage>();
    assert_eq!(page.view, TracedView::default());
    let told = world.resource_mut::<OutboundUiMessages>().drain();
    assert!(
        matches!(&told[..], [BevyToUi::Error { code, .. }] if code == "render_page_rejected"),
        "{told:?}"
    );
}

#[test]
fn the_state_is_told_once_it_was_asked_for_and_when_it_changes() {
    let mut world = world();
    let told = |world: &mut World| {
        world.run_system_once(publish).unwrap();
        world.resource_mut::<OutboundUiMessages>().drain().len()
    };
    assert_eq!(told(&mut world), 0);
    dispatch(&mut world, &RenderPageCommand::GetState);
    assert_eq!(told(&mut world), 1);
    assert_eq!(told(&mut world), 0);
    dispatch(&mut world, &RenderPageCommand::SetTool(RenderTool::Region));
    assert!(world.resource::<RenderPage>().takes_drags());
    assert_eq!(told(&mut world), 1);
}

#[test]
fn a_region_is_dragged_and_a_click_takes_it_away() {
    let mut app = App::new();
    app.init_resource::<RenderPage>()
        .add_message::<WindowEvent>()
        .add_message::<crate::picking::clicks::SceneClick>()
        .insert_resource(EditModeState {
            mode: EditMode::Render,
            ..Default::default()
        })
        .add_systems(Update, area::drag_region);
    let resolution = WindowResolution::new(400, 200);
    let window = app
        .world_mut()
        .spawn((
            Window {
                resolution,
                ..default()
            },
            PrimaryWindow,
        ))
        .id();
    app.world_mut().resource_mut::<RenderPage>().tool = RenderTool::Region;
    let moved = |x: f32, y: f32| {
        WindowEvent::from(CursorMoved {
            window,
            position: Vec2::new(x, y),
            delta: None,
        })
    };
    let button = |state| {
        WindowEvent::from(MouseButtonInput {
            button: MouseButton::Left,
            state,
            window,
        })
    };
    let mut send = |events: Vec<WindowEvent>| {
        app.world_mut().write_message_batch(events);
        app.update();
        let page = app.world().resource::<RenderPage>();
        (page.dragged, page.view.region)
    };
    let region = Some([0.25, 0.25, 0.5, 0.75]);
    let start = vec![moved(100., 50.), button(ButtonState::Pressed)];
    assert_eq!(send(start), (None, None));
    assert_eq!(send(vec![moved(200., 150.)]), (region, None));
    assert_eq!(send(vec![button(ButtonState::Released)]), (None, region));
    let click = vec![button(ButtonState::Pressed), button(ButtonState::Released)];
    assert_eq!(send(click), (None, None));
}
