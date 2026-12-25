//! Mesh editing: tools, selection, actions, the last operation and menus of keys.
use super::*;
use pentimento_ipc::{ModelAction, ModelMenu, ModelOperation, ModelingCommand, ModelingState};

fn modeling() -> (Harness, ModelingState) {
    let mut h = Harness::new();
    let mode = EditMode::MeshEdit;
    h.tell(BevyToUi::EditModeChanged { mode });
    h.tell(BevyToUi::MeshEditModeChanged {
        active: true,
        selection_mode: MeshSelectionMode::Vertex,
        tool: MeshEditTool::Select,
    });
    let state = ModelingState {
        totals: [8, 12, 6],
        can_undo: true,
        running: Some("Extrude 0.5.".into()),
        ..Default::default()
    };
    h.tell(BevyToUi::ModelingStateChanged(state.clone()));
    (h, state)
}
fn select(h: &mut Harness) {
    h.tell(BevyToUi::MeshEditSelectionChanged {
        vertex_count: 4,
        edge_count: 4,
        face_count: 1,
    });
}
fn asked(commands: Vec<UiToBevy>) -> ModelingCommand {
    match <[_; 1]>::try_from(commands) {
        Ok([UiToBevy::Modeling(command)]) => command,
        other => panic!("{other:?}"),
    }
}

#[test]
fn modeling_offers_every_tool_and_acts_on_a_selection() {
    let (mut h, _) = modeling();
    for tool in MeshEditTool::SHELF {
        let commands = h.click(&tool.info().label);
        if tool == MeshEditTool::Select {
            assert!(commands.is_empty(), "chosen already");
        } else {
            assert!(
                matches!(commands[..], [UiToBevy::MeshEditCommand(MeshEditCommand::SetTool(sent))] if sent == tool)
            );
        }
    }
    assert!(h.shows("Extrude 0.5."), "what is under way");
    assert_eq!(asked(h.click("Undo")), ModelingCommand::Undo);
    assert!(h.click("Redo").is_empty(), "nothing to redo");
    assert!(h.shows("0 of 12"));
    assert!(h.click("Subdivide").is_empty(), "nothing is selected");
    select(&mut h);
    assert_eq!(
        asked(h.click("Subdivide")),
        ModelingCommand::Run(ModelOperation::Subdivide { cuts: 1 })
    );
    assert_eq!(
        asked(h.click("Delete faces")),
        ModelingCommand::Act(ModelAction::DeleteFaces)
    );
    assert_eq!(
        asked(h.click("Flat shading")),
        ModelingCommand::Act(ModelAction::ShadeFlat)
    );
    assert_eq!(asked(h.click("Grow")), ModelingCommand::SelectMore);
    assert!(matches!(
        h.click("All")[..],
        [UiToBevy::MeshEditCommand(MeshEditCommand::SelectAll)]
    ));
    assert!(matches!(
        h.click("Faces")[..],
        [UiToBevy::MeshEditCommand(
            MeshEditCommand::SetSelectionMode(MeshSelectionMode::Face)
        )]
    ));
    assert_eq!(
        asked(h.click("See through")),
        ModelingCommand::SetSeeThrough(true)
    );
}

#[test]
fn the_last_operation_is_repeated_with_other_numbers() {
    let (mut h, mut state) = modeling();
    state.last = Some(ModelOperation::Inset {
        width: 0.1,
        depth: 0.0,
        each: false,
    });
    h.tell(BevyToUi::ModelingStateChanged(state.clone()));
    assert_eq!(
        asked(h.click("Each face alone")),
        ModelingCommand::Adjust(ModelOperation::Inset {
            width: 0.1,
            depth: 0.0,
            each: true
        })
    );
    assert_eq!(
        asked(h.number("Width", "0.25")),
        ModelingCommand::Adjust(ModelOperation::Inset {
            width: 0.25,
            depth: 0.0,
            each: false
        })
    );
}

#[test]
fn a_menu_of_a_key_stays_where_it_opened_and_leaves_the_keyboard_alone() {
    let (mut h, mut state) = modeling();
    select(&mut h);
    let at = egui::pos2(500.0, 600.0);
    h.frame(vec![egui::Event::PointerMoved(at)]);
    state.menu = Some(ModelMenu::Merge);
    h.tell(BevyToUi::ModelingStateChanged(state.clone()));
    h.settle();
    // The dock has a button of the same name.
    let entry = |h: &Harness| {
        let rects = h.named("Collapse").into_iter().map(|c| c.rect);
        rects.min_by(|a, b| a.left().total_cmp(&b.left())).unwrap()
    };
    let place = entry(&h);
    assert!((place.left() - at.x).abs() < 60.0 && place.top() > at.y - 30.0);
    assert!(
        !h.ctx.egui_wants_keyboard_input() && !egui::Popup::is_any_open(&h.ctx),
        "the letters belong to the renderer"
    );
    let regions = h.runtime.ui_regions();
    assert!(regions.iter().any(|r| r.contains_rect(place)));
    h.frame(vec![egui::Event::PointerMoved(egui::pos2(700.0, 900.0))]);
    h.settle();
    assert_eq!(entry(&h), place);
    assert_eq!(
        asked(h.press(place.center())),
        ModelingCommand::Act(ModelAction::Collapse)
    );
    let cancel = h.control("Cancel").rect.center();
    assert_eq!(asked(h.press(cancel)), ModelingCommand::SetMenu(None));
    state.menu = None;
    h.tell(BevyToUi::ModelingStateChanged(state));
    h.settle();
    assert_eq!(h.named("Collapse").len(), 1);
}
