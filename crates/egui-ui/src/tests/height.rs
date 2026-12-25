//! Painted height: how it is shown in three modes, and baking it.
use super::{layers::with_material, *};

pub(super) fn info() -> PaintedHeightInfo {
    PaintedHeightInfo {
        object: "Bust".into(),
        settings: PaintedHeightSettings::default(),
        painted: true,
        faces: vec![20_000, 80_000, 320_000, 1_280_000],
        detailed: 2,
        shown_faces: None,
        busy: None,
    }
}
pub(super) fn report(h: &mut Harness, change: impl FnOnce(&mut PaintedHeightInfo)) {
    let mut object = info();
    change(&mut object);
    let object = Some(object);
    h.tell(BevyToUi::PaintedHeightChanged { object });
    h.settle();
}
fn asked(commands: Vec<UiToBevy>) -> PaintedHeightCommand {
    match <[_; 1]>::try_from(commands) {
        Ok([UiToBevy::PaintedHeight(command)]) => command,
        other => panic!("{other:?}"),
    }
}
fn set(commands: Vec<UiToBevy>) -> PaintedHeightSettings {
    match asked(commands) {
        PaintedHeightCommand::Set(settings) => settings,
        other => panic!("{other:?}"),
    }
}
/// The detail that is baked, and whether the height is kept.
fn baked(commands: Vec<UiToBevy>) -> (u32, bool) {
    match asked(commands) {
        PaintedHeightCommand::Bake {
            splits,
            keep_height,
        } => (splits, keep_height),
        other => panic!("{other:?}"),
    }
}
fn object_mode() -> Harness {
    let mut h = Harness::new();
    h.project();
    h.tell(BevyToUi::LookStateChanged(Box::new(object::look())));
    h.settle();
    h
}
fn displaced(object: &mut PaintedHeightInfo) {
    object.settings.view = PaintedHeightView::Displaced;
}

#[test]
fn only_an_object_with_painted_height_offers_to_show_it() {
    let mut h = object_mode();
    assert!(!h.has("Painted height"));
    report(&mut h, |object| object.painted = false);
    assert!(!h.has("Painted height"));
    report(&mut h, |_| {});
    assert!(h.has("Painted height"));
    h.tell(BevyToUi::PaintedHeightChanged { object: None });
    h.settle();
    assert!(!h.has("Painted height"));
}

#[test]
fn each_way_to_show_height_has_its_own_settings() {
    let mut h = object_mode();
    report(&mut h, |_| {});
    let accepted = info().settings;
    let next = set(h.click("Real shape"));
    assert_eq!(next.view, PaintedHeightView::Displaced);
    assert_eq!((next.amount, next.finer), (accepted.amount, accepted.finer));
    assert!(h.control("Shading").on, "shown until another is reported");
    assert!(!h.has("More triangles on screen"));
    report(&mut h, |object| {
        displaced(object);
        object.shown_faces = Some(1_280_000);
    });
    assert!(h.shows("1,280,000 triangles"));
    assert_eq!(set(h.number("Strength", "-0.5")).amount, -0.5);
    assert_eq!(set(h.number("Strength", "99")).amount, 10.0);
    assert!(!set(h.click("More triangles on screen")).finer);
    report(&mut h, |object| {
        object.settings.view = PaintedHeightView::Hidden;
    });
    assert!(h.shows("Show the height to turn it into geometry."));
    for name in ["Strength", "Bake into geometry", "Keep the painted height"] {
        assert!(!h.has(name), "{name} without shown height");
    }
    assert_eq!(set(h.click("Shading")).view, PaintedHeightView::Relief);
}

#[test]
fn baking_uses_the_suggested_or_chosen_detail_and_waits_while_busy() {
    let mut h = object_mode();
    report(&mut h, displaced);
    assert_eq!(baked(h.click("Bake into geometry")), (2, false));
    let menu = "Detail: Finer: 320,000 triangles, all details";
    let chosen = h.choose(menu, "As it is: 20,000 triangles");
    assert!(chosen.is_empty(), "nothing is baked before the button");
    assert!(h.click("Keep the painted height").is_empty());
    assert_eq!(baked(h.click("Bake into geometry")), (0, true));
    report(&mut h, |object| {
        displaced(object);
        object.busy = Some("Baking the painted height".into());
    });
    assert!(h.shows("Baking the painted height"));
    assert!(h.click("Bake into geometry").is_empty());
    report(&mut h, |object| object.settings.amount = 0.0);
    assert!(h.click("Bake into geometry").is_empty(), "nothing to bake");
    // Another object starts with what suits it, and not with very many triangles.
    report(&mut h, |object| {
        object.object = "Cube".into();
        object.faces = vec![12, 48, 3_145_728, 12_582_912];
        object.detailed = 3;
    });
    assert_eq!(baked(h.click("Bake into geometry")).0, 1);
}

#[test]
fn painting_offers_height_on_objects_and_holds_it_during_a_stroke() {
    let (mut h, _) = with_material("bricks");
    report(&mut h, |_| {});
    let next = set(h.click("Real shape"));
    assert_eq!(next.view, PaintedHeightView::Displaced);
    h.paint_state().target.active = true;
    h.settle();
    assert!(h.click("Real shape").is_empty(), "during a stroke");
    h.paint_state().target.active = false;
    h.paint_state().target.mode = PaintTarget::Canvas;
    h.settle();
    assert!(!h.has("Painted height"), "a canvas has none");
}

#[test]
fn sculpting_switches_painted_height_and_offers_all_its_settings() {
    let mut h = Harness::new();
    h.sculpt();
    report(&mut h, |_| {});
    let shown = |h: &Harness| h.control("Show painted height").on;
    assert!(shown(&h));
    let commands = h.click("Show painted height");
    assert!(
        matches!(
            commands[..],
            [UiToBevy::SculptCommand(SculptCommand::SetPaintedHeight {
                visible: false
            })]
        ),
        "{commands:?}"
    );
    assert!(shown(&h), "until the renderer accepts it");
    h.snapshot.sculpt.as_mut().unwrap().painted_height = false;
    h.settle();
    assert!(!shown(&h));
    assert_eq!(baked(h.click("Bake into geometry")), (2, false));
    h.snapshot.sculpt_history.active = true;
    h.settle();
    assert!(h.click("Bake into geometry").is_empty(), "during a stroke");
}
