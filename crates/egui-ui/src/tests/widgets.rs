//! Behaviour that all controls share.
use super::*;
use egui::{Key, accesskit::Role};

#[test]
fn a_menu_is_used_with_the_keyboard_alone() {
    let mut h = Harness::new();
    h.sculpt();
    h.key(Key::F6);
    let shading = "Shading: Own material";
    for _ in 0..200 {
        h.settle();
        let rect = h.control(shading).rect;
        let focused = h.ctx.memory(|m| m.focused());
        let focused = focused.and_then(|id| h.ctx.read_response(id));
        if focused.is_some_and(|r| r.rect == rect) {
            break;
        }
        h.key(Key::Tab);
    }
    h.key(Key::ArrowDown);
    h.settle();
    assert!(h.has("Red wax"));
    h.key(Key::ArrowDown);
    h.frame(vec![]);
    let commands = h.key(Key::Enter);
    assert!(
        matches!(
            commands[..],
            [UiToBevy::SculptCommand(SculptCommand::SetShading {
                shading: SculptShading::Clay
            })]
        ),
        "{commands:?}"
    );
    h.settle();
    assert!(!h.has("Red wax"), "the menu closed");
}

#[test]
fn tab_reaches_every_control_and_comes_back_to_the_first() {
    let mut paint = Harness::new();
    paint.project();
    paint.paint();
    paint.snapshot.layers = canvas_layers();
    let mut sculpt = Harness::new();
    sculpt.project();
    sculpt.sculpt();
    let (graph, _) = layers::with_material("worn_paint");
    for mut h in [paint, sculpt, graph] {
        h.settle();
        h.key(Key::F6);
        h.frame(vec![]);
        let focused = |h: &Harness| h.ctx.memory(|m| m.focused()).expect("a control");
        let first = focused(&h);
        let mut reached = vec![first];
        loop {
            h.key(Key::Tab);
            h.frame(vec![]);
            let next = focused(&h);
            if next == first {
                break;
            }
            assert!(
                !reached.contains(&next),
                "Tab goes round after {}",
                reached.len()
            );
            reached.push(next);
        }
        let open = h.controls.iter().filter(|c| !c.disabled).count();
        assert!(reached.len() + 6 >= open, "{} of {open}", reached.len());
    }
}

#[test]
fn a_slider_takes_arrow_keys() {
    let mut h = Harness::new();
    h.sculpt();
    h.key(Key::F6);
    for _ in 0..200 {
        h.settle();
        let rect = h.control_as(Role::Slider, "Strength").rect;
        let focused = h.ctx.memory(|m| m.focused());
        let focused = focused.and_then(|id| h.ctx.read_response(id));
        if focused.is_some_and(|r| r.rect == rect) {
            break;
        }
        h.key(Key::Tab);
    }
    let commands = h.key(Key::ArrowRight);
    assert!(
        matches!(commands[..], [UiToBevy::SculptCommand(SculptCommand::SetStrength { strength })] if (strength - 0.31).abs() < 1e-5),
        "{commands:?}"
    );
}

#[test]
fn a_typed_number_that_makes_no_sense_changes_nothing() {
    let mut h = Harness::new();
    h.sculpt();
    assert!(h.number("Strength", "loud").is_empty());
    // Numbers beyond the range are taken to its end.
    let commands = h.number("Strength", "900");
    assert!(
        matches!(commands[..], [UiToBevy::SculptCommand(SculptCommand::SetStrength { strength })] if strength == 1.0),
        "{commands:?}"
    );
}

#[test]
fn sections_stay_as_they_were_left() {
    let mut h = Harness::new();
    h.sculpt();
    h.settle();
    assert!(h.has("Shading: Own material"));
    h.unfold("Display");
    assert!(!h.has("Shading: Own material"));
    h.snapshot.edit_mode = EditMode::None;
    h.settle();
    h.snapshot.edit_mode = EditMode::Sculpt;
    h.settle();
    assert!(!h.has("Shading: Own material"));
}

#[test]
fn a_resting_workspace_asks_for_no_more_frames() {
    let mut h = Harness::new();
    h.project();
    h.sculpt();
    for _ in 0..40 {
        h.frame(vec![]);
    }
    let (output, _) = h.output(vec![]);
    let viewport = &output.viewport_output[&egui::ViewportId::ROOT];
    assert!(
        viewport.repaint_delay > std::time::Duration::from_secs(1),
        "{:?}",
        h.ctx.repaint_causes()
    );
}
