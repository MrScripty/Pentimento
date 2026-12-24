//! Modeling panel: tools, selection, actions and the numbers of the last operation.

use dioxus::prelude::*;
use pentimento_ipc::{
    MeshEditCommand, MeshEditTool, ModelAction, ModelMenu, ModelOperation, ModelingCommand,
};

use crate::bridge::DioxusBridge;
use crate::components::ChoiceButton;
use crate::components::panel::{Number, PANEL_CSS, Section, Toggle};

const SELECT: [(MeshEditCommand, &str); 3] = [
    (MeshEditCommand::SelectAll, "All"),
    (MeshEditCommand::DeselectAll, "None"),
    (MeshEditCommand::InvertSelection, "Invert"),
];
const BUILD: [(ModelingCommand, &str); 6] = [
    (
        ModelingCommand::Run(ModelOperation::Subdivide { cuts: 1 }),
        "Subdivide",
    ),
    (
        ModelingCommand::Run(ModelOperation::Bridge {
            segments: 1,
            twist: 0,
        }),
        "Bridge",
    ),
    (ModelingCommand::Act(ModelAction::Fill), "Fill"),
    (ModelingCommand::Act(ModelAction::Connect), "Connect"),
    (
        ModelingCommand::Act(ModelAction::ShadeSmooth),
        "Smooth shading",
    ),
    (ModelingCommand::Act(ModelAction::ShadeFlat), "Flat shading"),
];
const REMOVE: [(ModelAction, &str); 6] = [
    (ModelAction::DeleteVertices, "Delete vertices"),
    (ModelAction::DeleteEdges, "Delete edges"),
    (ModelAction::DeleteFaces, "Delete faces"),
    (ModelAction::DissolveVertices, "Dissolve vertices"),
    (ModelAction::DissolveEdges, "Dissolve edges"),
    (ModelAction::DissolveFaces, "Dissolve faces"),
];
const MERGE: [(ModelAction, &str); 4] = [
    (ModelAction::MergeAtCenter, "Merge at center"),
    (ModelAction::MergeAtFirst, "Merge at first"),
    (ModelAction::MergeAtLast, "Merge at last"),
    (ModelAction::Collapse, "Collapse parts"),
];

#[derive(Props, Clone, PartialEq)]
pub struct ModelingSidePanelProps {
    pub bridge: DioxusBridge,
}

#[component]
pub fn ModelingSidePanel(props: ModelingSidePanelProps) -> Element {
    let state = props.bridge.get_shared_state();
    let modeling = state.modeling.clone();
    let bridge = props.bridge.clone();
    let send = use_callback(move |command: ModelingCommand| bridge.model(command));
    let bridge = props.bridge.clone();
    let select = use_callback(move |command: MeshEditCommand| bridge.mesh_edit(command));
    let counts = format!(
        "{} vertices, {} edges and {} faces selected",
        state.selected_vertex_count, state.selected_edge_count, state.selected_face_count
    );
    let open = |menu| modeling.menu.is_none() || modeling.menu == Some(menu);
    rsx! {
        style { {PANEL_CSS} }
        aside { class: "paint-side-panel panel",
            Section { title: "Tools",
                for tool in MeshEditTool::SHELF {
                    ChoiceButton {
                        selected: state.mesh_edit_tool == tool,
                        label: tool.info().label,
                        title: tool.info().hint,
                        on_choose: move |_| select(MeshEditCommand::SetTool(tool)),
                    }
                }
                if let Some(running) = modeling.running.clone() {
                    p { class: "property-label", "{running}" }
                }
                if let Some(message) = state.error.clone() {
                    p { class: "property-label", "{message}" }
                }
                if modeling.can_undo {
                    ChoiceButton { selected: false, label: "Undo", on_choose: move |_| send(ModelingCommand::Undo) }
                }
                if modeling.can_redo {
                    ChoiceButton { selected: false, label: "Redo", on_choose: move |_| send(ModelingCommand::Redo) }
                }
            }
            if let Some(last) = modeling.last {
                Section { title: last.label(),
                    for (index, number) in numbers(last).into_iter().enumerate() {
                        Number {
                            label: number.label,
                            value: number.value,
                            min: number.min,
                            max: number.max,
                            step: number.step,
                            on_change: move |value| send(ModelingCommand::Adjust(with(last, index, value))),
                        }
                    }
                }
            }
            Section { title: "Selection",
                p { class: "property-label", "{counts}" }
                for (command, label) in SELECT {
                    ChoiceButton { selected: false, label, on_choose: move |_| select(command.clone()) }
                }
                for (command, label) in [
                    (ModelingCommand::SelectMore, "Grow"),
                    (ModelingCommand::SelectLess, "Shrink"),
                    (ModelingCommand::SelectLinked, "Linked"),
                    (ModelingCommand::SelectLoop, "Loop"),
                ] {
                    ChoiceButton { selected: false, label, on_choose: move |_| send(command) }
                }
                Toggle {
                    label: "See through",
                    on: modeling.see_through,
                    on_change: move |on| send(ModelingCommand::SetSeeThrough(on)),
                }
            }
            Section { title: "Build",
                for (command, label) in BUILD {
                    ChoiceButton { selected: false, label, on_choose: move |_| send(command) }
                }
            }
            if open(ModelMenu::Merge) {
                Section { title: "Merge",
                    for (action, label) in MERGE {
                        ChoiceButton { selected: false, label, on_choose: move |_| send(ModelingCommand::Act(action)) }
                    }
                }
            }
            if open(ModelMenu::Delete) {
                Section { title: "Remove",
                    for (action, label) in REMOVE {
                        ChoiceButton { selected: false, label, on_choose: move |_| send(ModelingCommand::Act(action)) }
                    }
                }
            }
        }
    }
}

/// A number of the last operation.
struct Shown {
    label: &'static str,
    value: f32,
    min: f32,
    max: f32,
    step: f32,
}

fn numbers(operation: ModelOperation) -> Vec<Shown> {
    let length = |label, value: f32| Shown {
        label,
        value,
        min: value.min(-2.0),
        max: value.max(2.0),
        step: 0.01,
    };
    let count = |label, value: u32, max: u32| Shown {
        label,
        value: value as f32,
        min: 1.0,
        max: value.max(max) as f32,
        step: 1.0,
    };
    let axes = |[x, y, z]: [f32; 3]| vec![length("X", x), length("Y", y), length("Z", z)];
    match operation {
        ModelOperation::Move { offset, .. } | ModelOperation::ExtrudeEdges { offset } => {
            axes(offset)
        }
        ModelOperation::Scale { factors, .. } => axes(factors),
        ModelOperation::Rotate { angle, .. } => vec![Shown {
            label: "Degrees",
            value: angle,
            min: angle.min(-180.0),
            max: angle.max(180.0),
            step: 1.0,
        }],
        ModelOperation::Extrude { distance, .. } => vec![length("Distance", distance)],
        ModelOperation::Inset { width, depth, .. } => {
            vec![length("Width", width), length("Depth", depth)]
        }
        ModelOperation::Bevel { width, segments } => {
            vec![length("Width", width), count("Segments", segments, 16)]
        }
        ModelOperation::LoopCut { cuts, slide } => vec![
            count("Cuts", cuts, 32),
            Shown {
                min: -1.0,
                max: 1.0,
                ..length("Slide", slide)
            },
        ],
        ModelOperation::Subdivide { cuts } => vec![count("Cuts", cuts, 10)],
        ModelOperation::MergeByDistance { distance } => vec![Shown {
            min: 0.0,
            max: distance.max(0.5),
            ..length("Distance", distance)
        }],
        ModelOperation::Bridge { segments, .. } => vec![count("Segments", segments, 32)],
    }
}

/// The operation with another value for one of its [`numbers`].
fn with(mut operation: ModelOperation, index: usize, new: f32) -> ModelOperation {
    let whole = new.round().max(1.0) as u32;
    match &mut operation {
        ModelOperation::Move { offset, .. } | ModelOperation::ExtrudeEdges { offset } => {
            offset[index] = new;
        }
        ModelOperation::Scale { factors, .. } => factors[index] = new,
        ModelOperation::Rotate { angle, .. } => *angle = new,
        ModelOperation::Extrude { distance, .. } | ModelOperation::MergeByDistance { distance } => {
            *distance = new;
        }
        ModelOperation::Inset { width, depth, .. } => {
            *(if index == 0 { width } else { depth }) = new;
        }
        ModelOperation::Bevel { width, segments } => match index {
            0 => *width = new,
            _ => *segments = whole,
        },
        ModelOperation::LoopCut { cuts, slide } => match index {
            0 => *cuts = whole,
            _ => *slide = new,
        },
        ModelOperation::Subdivide { cuts } => *cuts = whole,
        ModelOperation::Bridge { segments, .. } => *segments = whole,
    }
    operation
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_shown_number_changes_its_own_part_of_the_operation() {
        for operation in [
            ModelOperation::Move {
                offset: [1.0, 2.0, 3.0],
                soft: 0.0,
            },
            ModelOperation::Inset {
                width: 0.1,
                depth: 0.2,
                each: true,
            },
            ModelOperation::Bevel {
                width: 0.1,
                segments: 3,
            },
            ModelOperation::LoopCut {
                cuts: 2,
                slide: 0.5,
            },
        ] {
            let before = numbers(operation);
            for index in 0..before.len() {
                let after = numbers(with(operation, index, 1.0));
                for (i, (before, after)) in before.iter().zip(&after).enumerate() {
                    let expected = if i == index { 1.0 } else { before.value };
                    assert_eq!(after.value, expected, "{operation:?} {}", before.label);
                }
            }
        }
    }
}
