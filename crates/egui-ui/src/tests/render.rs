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
