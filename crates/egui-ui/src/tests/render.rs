//! The Render page: its view, tools and the look of the scene beside it.
use super::*;

pub(super) fn page(view: TracedView) -> BevyToUi {
    BevyToUi::RenderPageChanged(Box::new(RenderPageState {
        view,
        devices: vec![TraceDevice::Cpu, TraceDevice::Gpu],
        ..Default::default()
    }))
}

fn open(view: TracedView) -> Harness {
    let mut h = Harness::new();
    h.project();
    let mode = EditMode::Render;
    h.tell(BevyToUi::EditModeChanged { mode });
    h.tell(BevyToUi::LookStateChanged(Box::new(object::look())));
    h.tell(page(view));
    h.settle();
    h
}

fn viewed(commands: Vec<UiToBevy>) -> TracedView {
    match commands[..] {
        [UiToBevy::RenderPage(RenderPageCommand::SetView(view))] => view,
        ref other => panic!("{other:?}"),
    }
}

#[test]
fn the_page_opens_with_a_key_and_asks_for_its_state() {
    let mut h = Harness::new();
    h.project();
    h.settle();
    let none = egui::Modifiers::NONE;
    let commands = h.frame(vec![key(egui::Key::F12, none)]);
    let mode = EditMode::Render;
    assert!(matches!(commands[..], [UiToBevy::SetEditMode { mode: asked }] if asked == mode));
    h.tell(BevyToUi::EditModeChanged { mode });
    let commands = h.frame(vec![]);
    let asked = |c: &UiToBevy| matches!(c, UiToBevy::RenderPage(RenderPageCommand::GetState));
    assert!(commands.iter().any(asked), "{commands:?}");
    h.tell(page(Default::default()));
    h.settle();
    let commands = h.frame(vec![key(egui::Key::F12, none)]);
    let left = |c: &UiToBevy| {
        matches!(
            c,
            UiToBevy::SetEditMode {
                mode: EditMode::None
            }
        )
    };
    assert!(commands.iter().any(left), "{commands:?}");
}

#[test]
fn the_view_is_switched_paused_and_set() {
    let mut h = open(Default::default());
    assert!(!viewed(h.click("Modeling")).traced);
    let commands = h.frame(vec![key(egui::Key::V, egui::Modifiers::NONE)]);
    assert!(!viewed(commands).traced);
    assert!(viewed(h.click("Pause")).paused);
    assert!(matches!(
        h.click("Restart")[..],
        [UiToBevy::RenderPage(RenderPageCommand::Restart)]
    ));
    assert_eq!(
        viewed(h.choose("Device: Processor", "Graphics card")).device,
        TraceDevice::Gpu
    );
    let samples = h.choose("Samples of the view: 256 samples", "1024 samples");
    assert_eq!(viewed(samples).samples, 1024);
    let size = h.choose("Resolution of the view: Every pixel", "Half resolution");
    assert_eq!(viewed(size).coarseness, 2);
    assert!(!h.has("Trace everything"));
    let region = Some([0.2, 0.2, 0.6, 0.6]);
    let view = TracedView {
        region,
        ..Default::default()
    };
    let mut h = open(view);
    assert_eq!(viewed(h.click("Trace everything")).region, None);
    let traced = false;
    let h = open(TracedView { traced, ..view });
    assert!(!h.has("Pause"), "the modeling view has nothing to pause");
}

#[test]
fn a_tool_is_chosen_and_the_picture_set_up() {
    let mut h = open(Default::default());
    assert!(matches!(
        h.click("Region")[..],
        [UiToBevy::RenderPage(RenderPageCommand::SetTool(
            RenderTool::Region
        ))]
    ));
    match &h.number("Bounces", "7")[..] {
        [UiToBevy::LookCommand(LookCommand::SetRender(output))] => assert_eq!(output.bounces, 7),
        other => panic!("{other:?}"),
    }
    match &h.click("Noise reduction")[..] {
        [UiToBevy::LookCommand(LookCommand::SetRender(output))] => assert!(!output.denoise),
        other => panic!("{other:?}"),
    }
}

#[test]
fn the_object_page_has_only_the_selected_light() {
    let mut h = Harness::new();
    h.project();
    let mut look = object::look();
    look.lights[0].selected = true;
    h.tell(BevyToUi::LookStateChanged(Box::new(look.clone())));
    h.settle();
    assert!(h.has("Add light"));
    assert!(!h.has("Surroundings") && !h.has("Exposure value"));
    look.lights
        .iter_mut()
        .for_each(|light| light.selected = false);
    h.tell(BevyToUi::LookStateChanged(Box::new(look)));
    h.settle();
    assert!(!h.has("Add light"));
}

fn asked(commands: Vec<UiToBevy>) -> RenderPageCommand {
    match &commands[..] {
        [UiToBevy::RenderPage(command)] => command.clone(),
        other => panic!("{other:?}"),
    }
}
fn look_asked(commands: Vec<UiToBevy>) -> LookCommand {
    match &commands[..] {
        [UiToBevy::LookCommand(command)] => command.clone(),
        other => panic!("{other:?}"),
    }
}

/// The page with a changed scene and state.
fn with(change: impl FnOnce(&mut LookState, &mut RenderPageState)) -> Harness {
    let mut h = open(Default::default());
    let (mut look, mut state) = (object::look(), RenderPageState::default());
    change(&mut look, &mut state);
    h.tell(BevyToUi::LookStateChanged(Box::new(look)));
    h.tell(BevyToUi::RenderPageChanged(Box::new(state)));
    h.settle();
    h
}

#[test]
fn lights_are_grouped_switched_and_shown_alone() {
    let mut h = open(Default::default());
    let group = |ids: &[u32], name: &str| LookCommand::GroupLights {
        ids: ids.to_vec(),
        group: Some(name.into()),
    };
    let new = look_asked(h.choose("Group: Group: none", "New group"));
    assert_eq!(new, group(&[4], "Group 1"));
    let solo = |lights: &[u32], surroundings| {
        RenderPageCommand::SetSolo(Some(Solo {
            lights: lights.to_vec(),
            surroundings,
        }))
    };
    assert_eq!(asked(h.click("Show only Window")), solo(&[5], false));

    let grouped = |look: &mut LookState, page: &mut RenderPageState| {
        for light in &mut look.lights {
            light.light.group = Some("Rims".into());
        }
        page.solo = Some(Solo {
            lights: vec![4],
            surroundings: false,
        });
    };
    let mut h = with(grouped);
    let ids = vec![4, 5];
    let enabled = false;
    let off = LookCommand::SwitchLights { ids, enabled };
    assert_eq!(look_asked(h.click("Switch off Rims")), off);
    assert_eq!(asked(h.click("Show only Rims")), solo(&[4, 5], false));
    assert_eq!(asked(h.click("Show them too")), solo(&[4], true));
    let all = asked(h.click("Show all lights"));
    assert_eq!(all, RenderPageCommand::SetSolo(None));
    // The modeling view always has all lights.
    let h = with(|look, page| {
        grouped(look, page);
        page.view.traced = false;
    });
    assert!(!h.has("Show only Rims") && !h.has("Show all lights"));
}

#[test]
fn snapshots_are_kept_compared_and_restored() {
    let mut h = open(Default::default());
    let kept = asked(h.click("Keep a snapshot"));
    assert_eq!(kept, RenderPageCommand::TakeSnapshot);
    let comparison = Comparison {
        snapshot: 2,
        divider: 0.5,
    };
    let info = SnapshotInfo {
        id: 2,
        name: "Warm".into(),
        size: [640, 360],
        samples: 8,
    };
    let mut h = with(|_, page| page.snapshots = vec![info.clone()]);
    let compare = RenderPageCommand::Compare(Some(comparison));
    assert_eq!(asked(h.click("Warm")), compare);
    let restore = RenderPageCommand::RestoreSnapshot { id: 2 };
    assert_eq!(asked(h.click("Bring back the light of Warm")), restore);
    let mut h = with(|_, page| {
        page.snapshots = vec![info];
        page.comparison = Some(comparison);
    });
    let handle = h.control("Divider between snapshot and picture");
    let from = handle.rect.center();
    let to = from - egui::vec2(144.0, 0.0);
    match &h.drag(from, to)[..] {
        [
            ..,
            UiToBevy::RenderPage(RenderPageCommand::Compare(Some(moved))),
        ] => {
            assert!((moved.divider - 0.4).abs() < 0.01, "{moved:?}");
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(asked(h.click("Warm")), RenderPageCommand::Compare(None));
}

#[test]
fn views_are_saved_and_the_picture_gets_its_size() {
    let mut h = open(Default::default());
    assert_eq!(
        look_asked(h.click("Save this view")),
        LookCommand::SaveCamera
    );
    match look_asked(h.choose(
        "Size of the picture: 1920 \u{d7} 1080, wide",
        "2048 \u{d7} 2048, square",
    )) {
        LookCommand::SetRender(output) => assert_eq!([output.width, output.height], [2048; 2]),
        other => panic!("{other:?}"),
    }
    let commands = h.click("Show the frame");
    assert!(commands.is_empty(), "the frame belongs to the window");
    let mut h = with(|look, _| {
        look.cameras = vec![SavedCamera {
            id: 3,
            name: "Close".into(),
            target: [0.0; 3],
            yaw: 0.0,
            pitch: 0.0,
            distance: 1.0,
            field_of_view: 30.0,
            depth_of_field: false,
            focus: None,
            aperture: 2.8,
        }];
    });
    assert_eq!(
        look_asked(h.click("Close")),
        LookCommand::UseCamera { id: 3 }
    );
    let update = look_asked(h.click("Give Close the present view"));
    assert_eq!(update, LookCommand::UpdateCamera { id: 3 });
    let remove = look_asked(h.click("Remove Close"));
    assert_eq!(remove, LookCommand::RemoveCamera { id: 3 });
}
