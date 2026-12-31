//! Startup, modes, panels, menus of the bar and the keyboard.
use super::*;

#[test]
fn mount_requests_authoritative_brush_and_document_state_once() {
    let mut h = Harness::new();
    let commands = h.frame(vec![]);
    let asked = |commands: &[UiToBevy], what: fn(&UiToBevy) -> bool| {
        commands.iter().filter(|command| what(command)).count()
    };
    let brushes = |c: &UiToBevy| matches!(c, UiToBevy::RequestBrushState);
    let project = |c: &UiToBevy| matches!(c, UiToBevy::ProjectCommand(ProjectCommand::GetState));
    let look = |c: &UiToBevy| matches!(c, UiToBevy::LookCommand(LookCommand::GetState));
    assert_eq!(asked(&commands, brushes), 1);
    assert_eq!(asked(&commands, project), 1);
    assert_eq!(asked(&commands, look), 1);
    let height =
        |c: &UiToBevy| matches!(c, UiToBevy::PaintedHeight(PaintedHeightCommand::GetState));
    assert_eq!(asked(&commands, height), 1);
    assert!(h.frame(vec![]).is_empty());
    assert!(h.snapshot.paint.is_none());
    h.snapshot.edit_mode = EditMode::Sculpt;
    assert_eq!(asked(&h.frame(vec![]), brushes), 1);
}

#[test]
fn modes_change_only_when_the_renderer_says_so() {
    let mut h = Harness::new();
    h.settle();
    for (label, mode) in [
        ("Paint", EditMode::Paint),
        ("Sculpt", EditMode::Sculpt),
        ("Edit mesh", EditMode::MeshEdit),
        ("Render", EditMode::Render),
    ] {
        let commands = h.click(label);
        assert!(
            matches!(commands[..], [UiToBevy::SetEditMode { mode: m }] if m == mode),
            "{commands:?}"
        );
        assert_eq!(h.snapshot.edit_mode, EditMode::None, "never optimistic");
    }
    assert!(h.click("Object").is_empty(), "already in object mode");
}

#[test]
fn a_mode_without_its_state_says_that_it_waits() {
    let mut h = Harness::new();
    for mode in [
        EditMode::Paint,
        EditMode::Sculpt,
        EditMode::MeshEdit,
        EditMode::Render,
    ] {
        h.snapshot.edit_mode = mode;
        h.settle();
        assert!(h.shows("Waiting for the renderer."), "{mode:?}");
    }
    h.snapshot.edit_mode = EditMode::Sculpt;
    h.tell(BevyToUi::SculptBrushStateChanged { settings: None });
    h.settle();
    assert!(h.shows("This build has no sculpting engine."));
}

#[test]
fn the_menu_at_the_pointer_adds_every_kind_of_object() {
    let mut h = Harness::new();
    h.project();
    h.settle();
    for (label, kind) in [
        ("Cube", PrimitiveType::Cube),
        ("Sphere", PrimitiveType::Sphere),
        ("Cylinder", PrimitiveType::Cylinder),
        ("Plane", PrimitiveType::Plane),
        ("Torus", PrimitiveType::Torus),
        ("Cone", PrimitiveType::Cone),
        ("Capsule", PrimitiveType::Capsule),
    ] {
        h.snapshot.show_add_menu = true;
        let commands = h.click(label);
        assert!(
            matches!(&commands[..], [UiToBevy::AddObject(asked)] if asked.primitive_type == kind),
            "{commands:?}"
        );
        assert!(!h.runtime.modal_open());
    }
    h.snapshot.show_add_menu = true;
    h.settle();
    assert!(h.runtime.modal_open(), "the scene takes no input meanwhile");
    let open = h.runtime.ui_regions().to_vec();
    let whole = egui::Rect::from_min_size(egui::Pos2::ZERO, h.size);
    assert!(open.contains(&whole));
    let paint = h.named("Paint").into_iter().map(|c| c.rect);
    let entry = paint.max_by(|a, b| a.top().total_cmp(&b.top())).unwrap();
    assert!(matches!(
        h.press(entry.center())[..],
        [UiToBevy::AddPaintCanvas(AddPaintCanvasRequest {
            width: None,
            height: None
        })]
    ));
    h.snapshot.show_add_menu = true;
    h.settle();
    assert!(h.key(egui::Key::Escape).is_empty());
    assert!(!h.runtime.modal_open());
}

#[test]
fn an_open_menu_takes_the_pointer_where_it_really_is() {
    let mut h = Harness::new();
    h.project();
    h.click("File");
    h.settle();
    let entry = h.control("Open...").rect;
    assert!(entry.top() > crate::toolbar::HEIGHT);
    let regions = h.runtime.ui_regions();
    assert!(regions.iter().any(|r| r.contains_rect(entry)));
}

#[test]
fn menus_of_the_bar_send_what_they_say() {
    let mut h = Harness::new();
    h.tell(BevyToUi::LookStateChanged(Box::new(object::look())));
    assert!(matches!(
        h.choose("Edit", "Duplicate")[..],
        [UiToBevy::LookCommand(LookCommand::Object(
            SceneObjectCommand::Duplicate
        ))]
    ));
    assert!(matches!(
        h.choose("Edit", "Make editable copy")[..],
        [UiToBevy::LookCommand(LookCommand::Object(
            SceneObjectCommand::EditableCopy
        ))]
    ));
    assert!(matches!(
        h.choose("Edit", "Undo")[..],
        [UiToBevy::LookCommand(LookCommand::Object(
            SceneObjectCommand::Undo
        ))]
    ));
    assert!(h.choose("Edit", "Redo").is_empty(), "nothing to redo");
    h.key(egui::Key::Escape);
    assert!(matches!(
        h.choose("View", "Frame Object")[..],
        [UiToBevy::CameraCommand(CameraCommand::Frame)]
    ));
    assert!(matches!(
        h.click("Reset Camera")[..],
        [UiToBevy::CameraCommand(CameraCommand::Reset)]
    ));
    assert!(h.click("Toggle depth view").is_empty(), "not available");
    h.tell(BevyToUi::DepthViewState {
        available: true,
        enabled: false,
        reason: None,
    });
    assert!(matches!(
        h.click("Toggle depth view")[..],
        [UiToBevy::SetDepthView { enabled: true }]
    ));
    assert!(!h.control("Toggle depth view").on, "never optimistic");
}

#[test]
fn the_bar_tells_how_far_the_materials_of_a_project_are() {
    let mut h = Harness::new();
    let line = "Working out materials: 3 of 29";
    h.tell(BevyToUi::MaterialProgress { done: 3, total: 29 });
    h.settle();
    assert!(h.shows(line));
    h.tell(BevyToUi::MaterialProgress { done: 0, total: 0 });
    h.settle();
    assert!(!h.shows(line));
}

#[test]
fn keys_reach_the_scene_until_a_control_is_asked_for() {
    let mut h = Harness::new();
    h.sculpt();
    h.settle();
    for pressed in [egui::Key::Tab, egui::Key::G, egui::Key::Space] {
        assert!(h.key(pressed).is_empty());
        assert!(!h.ctx.egui_wants_keyboard_input(), "{pressed:?}");
    }
    h.click("Reset this tool");
    h.key(egui::Key::Tab);
    assert!(
        !h.ctx.egui_wants_keyboard_input(),
        "a click leaves the keyboard with the scene"
    );
    h.key(egui::Key::F6);
    h.frame(vec![]);
    assert!(h.ctx.memory(|m| m.focused().is_some()));
    let first = h.ctx.memory(|m| m.focused());
    h.key(egui::Key::Tab);
    h.frame(vec![]);
    let second = h.ctx.memory(|m| m.focused());
    assert!(second.is_some() && second != first, "Tab goes on");
    h.key(egui::Key::Escape);
    h.frame(vec![]);
    assert!(h.ctx.memory(|m| m.focused().is_none()));
}

#[test]
fn typing_keeps_the_keyboard_and_leaving_gives_it_back() {
    let mut h = Harness::new();
    h.sculpt();
    h.settle();
    let radius = h.control_as(Role::Slider, "Radius").rect;
    assert!(
        h.press(egui::pos2(radius.right() - 22.0, radius.center().y))
            .is_empty()
    );
    h.frame(vec![]);
    assert!(h.ctx.egui_wants_keyboard_input());
    assert!(
        h.key(egui::Key::Period).is_empty(),
        "decimal belongs to the radius"
    );
    h.key(egui::Key::Escape);
    h.frame(vec![]);
    assert!(!h.ctx.egui_wants_keyboard_input());
    assert!(matches!(
        h.key(egui::Key::Period)[..],
        [UiToBevy::CameraCommand(CameraCommand::Frame)]
    ));
}

#[test]
fn errors_stay_until_they_are_put_away_and_notices_pass() {
    let mut h = Harness::new();
    h.project();
    h.receipt("Save", true, "Saved artwork.pentimento.");
    h.snapshot.error = Some("That object cannot be sculpted.".into());
    h.settle();
    assert!(h.shows("That object cannot be sculpted."));
    assert!(h.shows("Saved artwork.pentimento."));
    h.time += 6.0;
    h.settle();
    assert!(!h.shows("Saved artwork.pentimento."));
    assert!(h.shows("That object cannot be sculpted."));
    assert!(h.click("Dismiss error").is_empty());
    h.settle();
    assert!(!h.shows("That object cannot be sculpted."));
}

fn workspace(h: &mut Harness, sculpt: bool) {
    h.project();
    if sculpt {
        h.sculpt();
    } else {
        h.paint();
        h.snapshot.layers = canvas_layers();
    }
    h.snapshot.saved_brushes.available = true;
}

#[test]
fn narrow_and_wide_workspaces_keep_tools_and_layers_visible_without_overlap() {
    for size in [
        egui::vec2(640.0, 720.0),
        egui::vec2(800.0, 900.0),
        egui::vec2(1440.0, 900.0),
    ] {
        for sculpt in [false, true] {
            let mut h = Harness::new();
            h.size = size;
            workspace(&mut h, sculpt);
            h.settle();
            h.settle();
            // Options scroll sideways on narrow windows; the first ones are in view.
            let names: &[&str] = if sculpt {
                &[
                    "Smooth falloff",
                    "Hardness",
                    "Save this brush",
                    "Grab",
                    "File",
                ]
            } else {
                &[
                    "Swap colors",
                    "Hex color",
                    "Round",
                    "Marker",
                    "Eraser",
                    "File",
                ]
            };
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
            let mut seen: Vec<(&str, egui::Rect)> = Vec::new();
            for name in names {
                let rect = h.control(name).rect;
                assert!(screen.contains_rect(rect), "{name} is outside {size:?}");
                let regions = h.runtime.ui_regions();
                assert!(
                    regions.iter().any(|region| region.contains_rect(rect)),
                    "{name} lets strokes through at {size:?}"
                );
                for (other, other_rect) in &seen {
                    let shared = rect.intersect(*other_rect);
                    assert!(!shared.is_positive(), "{name} covers {other} at {size:?}");
                }
                seen.push((name, rect));
            }
            let regions = h.runtime.ui_regions();
            assert_eq!(regions.len(), 4, "toolbar, tool options, tool strip, dock");
            for (i, rect) in regions.iter().enumerate() {
                for other in &regions[i + 1..] {
                    let shared = rect.intersect(*other);
                    assert!(
                        !shared.is_positive() || shared.area() <= 1.0,
                        "overlapping panels: {regions:?}"
                    );
                }
            }
            let middle = egui::pos2(size.x * 0.4, size.y * 0.6);
            assert!(
                !regions.iter().any(|rect| rect.contains(middle)),
                "the canvas must remain available"
            );
        }
    }
}

#[test]
fn everything_in_a_low_dock_can_be_scrolled_to() {
    let mut h = Harness::new();
    h.size = egui::vec2(800.0, 500.0);
    workspace(&mut h, false);
    h.settle();
    assert!(
        h.control("New layer").rect.top() > h.size.y,
        "below the window"
    );
    let dock = h.runtime.ui_regions()[3];
    for _ in 0..40 {
        let events = vec![
            egui::Event::PointerMoved(dock.center()),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Line,
                delta: egui::vec2(0.0, -10.0),
                phase: egui::TouchPhase::Move,
                modifiers: Default::default(),
            },
        ];
        h.frame(events);
    }
    h.settle();
    let button = h.control("New layer").rect;
    assert!(dock.contains_rect(button), "{button:?} in {dock:?}");
    assert!(matches!(
        painted(h.click("New layer")),
        PaintCommand::AddLayer { .. }
    ));
}

#[test]
fn a_mode_opens_at_the_start_of_its_dock() {
    let mut h = Harness::new();
    h.size = egui::vec2(800.0, 500.0);
    workspace(&mut h, false);
    h.settle();
    let first = h.control("Color").rect.top();
    let dock = h.runtime.ui_regions()[3];
    h.frame(vec![
        egui::Event::PointerMoved(dock.center()),
        egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Line,
            delta: egui::vec2(0.0, -10.0),
            phase: egui::TouchPhase::Move,
            modifiers: Default::default(),
        },
    ]);
    for _ in 0..10 {
        h.frame(vec![]);
    }
    h.settle();
    let scrolled = h.control("Color").rect.top();
    assert!(scrolled < first);
    h.sculpt();
    h.settle();
    assert_eq!(h.control("Brush").rect.top(), first);
    h.snapshot.edit_mode = EditMode::Paint;
    h.settle();
    assert_eq!(h.control("Color").rect.top(), scrolled, "where it was left");
}

#[test]
fn tools_stay_in_reach_at_every_window_size() {
    let mut h = Harness::new();
    workspace(&mut h, true);
    for size in [
        egui::vec2(1440.0, 900.0),
        egui::vec2(800.0, 900.0),
        egui::vec2(1440.0, 900.0),
    ] {
        h.size = size;
        for _ in 0..2 {
            assert!(matches!(
                h.click("Grab")[..],
                [UiToBevy::SculptCommand(SculptCommand::SetTool {
                    tool: SculptTool::Grab
                })]
            ));
            assert_eq!(h.snapshot.sculpt.as_ref().unwrap().tool, SculptTool::Push);
        }
    }
}

/// Everything that takes the pointer or the keyboard has a name in every mode.
#[test]
fn every_control_has_a_name() {
    let mut h = Harness::new();
    h.project();
    h.materials();
    let check = |h: &mut Harness, mode: &str| {
        h.settle();
        let (output, _) = h.output(vec![]);
        let tree = output.platform_output.accesskit_update.unwrap();
        for (_, node) in &tree.nodes {
            let control = matches!(
                node.role(),
                Role::Button
                    | Role::CheckBox
                    | Role::ComboBox
                    | Role::Slider
                    | Role::SpinButton
                    | Role::TextInput
                    | Role::RadioButton
            );
            let named = node.label().is_some_and(|l| !l.trim().is_empty());
            assert!(!control || named, "{mode}: {node:?}");
        }
    };
    h.tell(BevyToUi::LookStateChanged(Box::new(object::look())));
    check(&mut h, "object");
    h.sculpt();
    check(&mut h, "sculpt");
    h.paint();
    h.on_object(object_layers(&["Rust", "Base"], 0));
    check(&mut h, "paint");
    h.tell(BevyToUi::EditModeChanged {
        mode: EditMode::MeshEdit,
    });
    check(&mut h, "mesh");
}

#[test]
fn a_quick_click_hits_the_button_before_returning_to_the_artwork() {
    let mut h = Harness::new();
    h.tell(BevyToUi::DepthViewState {
        available: true,
        enabled: true,
        reason: None,
    });
    h.settle();
    let button = h.control("Toggle depth view").rect.center();
    let scene = h.size.to_pos2() * 0.5;
    h.frame(vec![egui::Event::PointerMoved(button)]);
    let down = h.button(button, egui::PointerButton::Primary, true);
    let up = h.button(button, egui::PointerButton::Primary, false);
    let clicked = h.frame(vec![down, up, egui::Event::PointerMoved(scene)]);
    assert!(
        matches!(clicked[..], [UiToBevy::SetDepthView { enabled: false }]),
        "{clicked:?}"
    );
    assert!(h.frame(vec![]).is_empty());
    assert_eq!(h.ctx.pointer_hover_pos(), Some(scene));
}

#[test]
fn two_fast_clicks_keep_their_targets_and_focus_loss_discards_queued_actions() {
    for blur in [false, true] {
        let mut h = Harness::new();
        h.tell(BevyToUi::DepthViewState {
            available: true,
            enabled: false,
            reason: None,
        });
        h.settle();
        let mut events = Vec::new();
        for name in ["Toggle depth view", "Reset Camera"] {
            let target = h.control(name).rect.center();
            events.push(egui::Event::PointerMoved(target));
            events.push(h.button(target, egui::PointerButton::Primary, true));
            events.push(h.button(target, egui::PointerButton::Primary, false));
        }
        assert!(matches!(
            h.frame(events)[..],
            [UiToBevy::SetDepthView { enabled: true }]
        ));
        if blur {
            assert!(h.frame(vec![egui::Event::WindowFocused(false)]).is_empty());
            assert!(h.frame(vec![egui::Event::WindowFocused(true)]).is_empty());
        } else {
            assert!(matches!(
                h.frame(vec![])[..],
                [UiToBevy::CameraCommand(CameraCommand::Reset)]
            ));
        }
        assert!(h.frame(vec![]).is_empty());
    }
}
