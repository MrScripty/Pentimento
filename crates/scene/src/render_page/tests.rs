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
        .init_resource::<drag::Drag>()
        .add_systems(Update, (drag::read, area::drag_region).chain());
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

#[test]
fn snapshots_need_a_picture_and_comparisons_a_snapshot() {
    let mut world = world();
    let compare =
        |snapshot, divider| RenderPageCommand::Compare(Some(Comparison { snapshot, divider }));
    world.init_resource::<show::Shown>();
    for command in [
        RenderPageCommand::TakeSnapshot,
        RenderPageCommand::RestoreSnapshot { id: 1 },
        RenderPageCommand::RemoveSnapshot { id: 1 },
        compare(1, 0.5),
    ] {
        dispatch(&mut world, &command);
        let told = world.resource_mut::<OutboundUiMessages>().drain();
        assert!(matches!(told[..], [BevyToUi::Error { .. }]), "{command:?}");
    }
    let page = world.resource::<RenderPage>();
    assert!(page.snapshots.is_empty() && page.comparison.is_none());
}

#[test]
fn a_kept_picture_stays_while_the_view_goes_on() {
    let mut world = world();
    world.init_resource::<show::Shown>();
    world.init_resource::<Assets<Image>>();
    world.init_resource::<SceneLook>();
    world.spawn((Window::default(), PrimaryWindow));
    let whole = [0., 0., 1., 1.];
    show::show(&mut world, [1, 1], vec![1; 4], whole);
    let mut page = world.resource_mut::<RenderPage>();
    page.progress.phase = TracePhase::Tracing;
    dispatch(&mut world, &RenderPageCommand::TakeSnapshot);
    assert!(
        world
            .resource_mut::<OutboundUiMessages>()
            .drain()
            .is_empty()
    );
    show::show(&mut world, [1, 1], vec![2; 4], whole);
    show::show(&mut world, [1, 1], vec![3; 4], whole);
    let data = |world: &World, image: &Handle<Image>| {
        let images = world.resource::<Assets<Image>>();
        images.get(image).and_then(|i| i.data.clone())
    };
    let page = world.resource::<RenderPage>();
    let kept = page.snapshots[0].image.clone();
    let shown = world.resource::<show::Shown>().0.clone().unwrap().image;
    assert_eq!(data(&world, &kept), Some(vec![1; 4]));
    assert_eq!(data(&world, &shown), Some(vec![3; 4]));
    show::hide(&mut world);
    assert!(data(&world, &kept).is_some() && data(&world, &shown).is_none());
    forget(&mut world);
    assert!(world.resource::<RenderPage>().snapshots.is_empty());
}

#[test]
fn the_mixer_is_opened_balanced_and_closed() {
    let mut world = world();
    let refused = |world: &mut World, command: &RenderPageCommand| {
        dispatch(world, command);
        let told = world.resource_mut::<OutboundUiMessages>().drain();
        matches!(told[..], [BevyToUi::Error { .. }])
    };
    let mut mix = pentimento_ipc::LightMix::default();
    let set = |mix: &pentimento_ipc::LightMix| RenderPageCommand::SetMix(mix.clone());
    assert!(refused(&mut world, &set(&mix)));
    let open = |samples| RenderPageCommand::CaptureLights { samples };
    assert!(refused(&mut world, &open(0)));
    let solo = Solo {
        lights: vec![1],
        surroundings: false,
    };
    world.resource_mut::<RenderPage>().solo = Some(solo);
    assert!(!refused(&mut world, &open(16)));
    mix.surroundings = 2.0;
    assert!(!refused(&mut world, &set(&mix)));
    mix.surroundings = f32::NAN;
    assert!(refused(&mut world, &set(&mix)));
    // Nothing was captured yet, and a snapshot would not have these lights.
    assert!(refused(&mut world, &RenderPageCommand::ApplyMix));
    assert!(refused(&mut world, &RenderPageCommand::TakeSnapshot));
    let page = world.resource::<RenderPage>();
    assert!(page.solo.is_none() && page.stale.light);
    // Another capture keeps the balance.
    assert!(!refused(&mut world, &open(32)));
    let kept = |world: &World| {
        let mixer = world.resource::<RenderPage>().mixer.as_ref();
        mixer.map(|m| m.state.mix.surroundings)
    };
    assert_eq!(kept(&world), Some(2.0));
    assert!(!refused(&mut world, &RenderPageCommand::CloseMixer));
    assert_eq!(kept(&world), None);
}
