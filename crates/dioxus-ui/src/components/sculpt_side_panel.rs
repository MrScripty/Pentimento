//! Sculpting panel: tools, brush, mesh, mask and display.

use dioxus::prelude::*;
use pentimento_ipc::{
    SculptAlpha, SculptAxis, SculptCommand, SculptDetail, SculptFalloff, SculptFilter,
    SculptFlowCommand, SculptFlowSettings, SculptLevelChange, SculptLevels, SculptOperation,
    SculptShading, SculptTool,
};

use crate::bridge::DioxusBridge;
use crate::components::ChoiceButton;
use crate::components::panel::{Choices, Mirror, Number, PANEL_CSS, Percent, Section, Toggle};

const FALLOFFS: [(SculptFalloff, &str); 5] = [
    (SculptFalloff::Smooth, "Smooth falloff"),
    (SculptFalloff::Sphere, "Round falloff"),
    (SculptFalloff::Linear, "Straight falloff"),
    (SculptFalloff::Sharp, "Sharp falloff"),
    (SculptFalloff::Constant, "No falloff"),
];
const SHADINGS: [(SculptShading, &str); 5] = [
    (SculptShading::Object, "Own material"),
    (SculptShading::Clay, "Clay"),
    (SculptShading::Wax, "Red wax"),
    (SculptShading::Metal, "Dark metal"),
    (SculptShading::Normals, "Surface direction"),
];
const DETAILS: [(SculptDetail, &str); 5] = [
    (SculptDetail::Fixed, "None"),
    (SculptDetail::Screen { pixels: 4.0 }, "Fine, by view"),
    (SculptDetail::Screen { pixels: 6.0 }, "Medium, by view"),
    (SculptDetail::Screen { pixels: 12.0 }, "Coarse, by view"),
    (SculptDetail::Constant { size: 0.02 }, "Even"),
];
static MESH: [(SculptOperation, &str); 7] = [
    (SculptOperation::Subdivide, "Subdivide"),
    (
        SculptOperation::Remesh { faces: 100_000 },
        "Remesh to 100,000 faces",
    ),
    (
        SculptOperation::Remesh { faces: 1_000_000 },
        "Remesh to 1,000,000 faces",
    ),
    (
        SculptOperation::Remesh { faces: 5_000_000 },
        "Remesh to 5,000,000 faces",
    ),
    (
        SculptOperation::Decimate {
            ratio: 0.5,
            quads: false,
            deviation: None,
        },
        "Halve the faces, triangles",
    ),
    (
        SculptOperation::Decimate {
            ratio: 0.5,
            quads: true,
            deviation: None,
        },
        "Halve the faces, quads",
    ),
    (
        SculptOperation::Symmetrize {
            axis: SculptAxis::X,
            positive: true,
        },
        "Mirror X+ over",
    ),
];
const QUADS: [(u32, &str); 3] = [
    (2_000, "2,000 quads"),
    (10_000, "10,000 quads"),
    (50_000, "50,000 quads"),
];
const MASK: [(SculptOperation, &str); 7] = [
    (SculptOperation::ClearMask, "Clear"),
    (SculptOperation::InvertMask, "Invert"),
    (SculptOperation::FillMask, "Mask all"),
    (SculptOperation::BlurMask, "Soften"),
    (SculptOperation::SharpenMask, "Sharpen"),
    (SculptOperation::GrowMask, "Grow"),
    (SculptOperation::ShrinkMask, "Shrink"),
];
const FILTERS: [(SculptOperation, &str); 5] = [
    (filter(SculptFilter::Smooth), "Smooth all"),
    (filter(SculptFilter::Sharpen), "Sharpen all"),
    (filter(SculptFilter::Inflate), "Inflate all"),
    (filter(SculptFilter::Relax), "Even out triangles"),
    (filter(SculptFilter::Noise), "Roughen"),
];
const fn filter(filter: SculptFilter) -> SculptOperation {
    SculptOperation::Filter {
        filter,
        amount: 0.5,
    }
}

/// The level changes that apply, with their labels.
fn level_changes(levels: SculptLevels) -> Vec<(SculptLevelChange, String)> {
    use SculptLevelChange::*;
    let SculptLevels { current, total, .. } = levels;
    let mut changes = Vec::new();
    if current > 1 {
        changes.push((Show { level: current - 1 }, "Lower level".into()));
    }
    if current < total {
        changes.push((Show { level: current + 1 }, "Higher level".into()));
    }
    if levels.can_add() {
        let label = format!("Add a level with {} faces", levels.next_faces);
        changes.push((Add, label));
    }
    if current > 1 {
        changes.push((DeleteLower, "Delete lower levels".into()));
    }
    if current < total {
        changes.push((DeleteHigher, "Delete higher levels".into()));
    }
    changes
}

fn names<T>(options: &[(T, &str)]) -> Vec<String> {
    options.iter().map(|(_, name)| name.to_string()).collect()
}

#[derive(Props, Clone, PartialEq)]
pub struct SculptSidePanelProps {
    pub bridge: DioxusBridge,
}

#[component]
pub fn SculptSidePanel(props: SculptSidePanelProps) -> Element {
    let state = props.bridge.get_shared_state();
    let history = state.sculpt_history.clone();
    let mesh = state.sculpt_mesh.clone();
    let levels = mesh.as_ref().map(|mesh| mesh.levels).unwrap_or_default();
    // Subdividing adds a level instead while there are some.
    let rebuilds = if levels.exist() {
        &MESH[1..]
    } else {
        &MESH[..]
    };
    let bridge = props.bridge.clone();
    let send = use_callback(move |command: SculptCommand| bridge.sculpt(command));
    let operate = move |operation: SculptOperation| send(SculptCommand::Operation { operation });
    let flow = move |command: SculptFlowCommand| send(SculptCommand::Flow { command });
    let guides = mesh.as_ref().map(|m| m.guides).unwrap_or_default();
    let Some(s) = state.sculpt.clone() else {
        let message = if state.sculpt_received {
            "This build has no sculpting engine."
        } else {
            "Waiting for sculpt settings…"
        };
        return rsx! {
            style { {PANEL_CSS} }
            aside { class: "paint-side-panel panel",
                section { class: "section", "{message}" }
            }
        };
    };
    let (size, strength) = (s.pressure_size, s.pressure_strength);
    rsx! {
        style { {PANEL_CSS} }
        aside { class: "paint-side-panel panel",
            Section { title: "Tools",
                for tool in SculptTool::SHELF {
                    ChoiceButton {
                        selected: s.tool == tool,
                        label: tool.info().label,
                        title: tool.info().hint,
                        on_choose: move |_| send(SculptCommand::SetTool { tool }),
                    }
                }
                p { class: "swatches-label", "Ctrl reverses the tool, Shift smooths" }
                ChoiceButton {
                    selected: false,
                    label: "Undo ({history.undo_strokes})",
                    title: "Ctrl+Z",
                    on_choose: move |_| send(SculptCommand::Undo),
                }
                ChoiceButton {
                    selected: false,
                    label: "Redo ({history.redo_strokes})",
                    title: "Ctrl+Shift+Z",
                    on_choose: move |_| send(SculptCommand::Redo),
                }
                for message in [history.notice.clone(), state.error.clone()].into_iter().flatten() {
                    p { class: "swatches-label", "{message}" }
                }
            }
            Section { title: "Brush",
                Number {
                    label: "Radius", value: s.radius, min: 0.01, max: 3.0, step: 0.01,
                    on_change: move |radius| send(SculptCommand::SetRadius { radius }),
                }
                Percent { label: "Strength", value: s.strength, on_change: move |strength| send(SculptCommand::SetStrength { strength }) }
                Percent { label: "Hardness", value: s.hardness, on_change: move |hardness| send(SculptCommand::SetHardness { hardness }) }
                Percent { label: "Smoothing", value: s.autosmooth, on_change: move |amount| send(SculptCommand::SetAutoSmooth { amount }) }
                Percent { label: "Spacing", value: s.spacing, min: 0.01, on_change: move |spacing| send(SculptCommand::SetSpacing { spacing }) }
                Percent { label: "Steady", value: s.stabilizer, on_change: move |amount| send(SculptCommand::SetStabilizer { amount }) }
                Toggle { label: if s.tool == SculptTool::Crease { "Ridge" } else { "Carve" }, on: s.subtract, on_change: move |subtract| send(SculptCommand::SetSubtract { subtract }) }
                Mirror { axes: s.symmetry, on_change: move |axes| send(SculptCommand::SetSymmetry { axes }) }
                Choices {
                    label: "Falloff",
                    options: names(&FALLOFFS),
                    current: FALLOFFS.iter().position(|(f, _)| *f == s.falloff),
                    on_choose: move |index: usize| send(SculptCommand::SetFalloff { falloff: FALLOFFS[index].0 }),
                }
                Choices {
                    label: "Relief",
                    options: SculptAlpha::ALL.map(|a| a.label().to_string()).to_vec(),
                    current: SculptAlpha::ALL.iter().position(|a| *a == s.alpha),
                    on_choose: move |index: usize| send(SculptCommand::SetAlpha { alpha: SculptAlpha::ALL[index] }),
                }
                Toggle { label: "Only the side facing me", on: s.front_faces_only, on_change: move |enabled| send(SculptCommand::SetFrontFacesOnly { enabled }) }
                Toggle { label: "Pressure changes size", on: size, on_change: move |size| send(SculptCommand::SetPressure { size, strength }) }
                Toggle { label: "Pressure changes strength", on: strength, on_change: move |strength| send(SculptCommand::SetPressure { size, strength }) }
                ChoiceButton { selected: false, label: "Reset this tool", on_choose: move |_| send(SculptCommand::ResetTool) }
                for preset in state.saved_brushes.sculpt.clone() {
                    ChoiceButton {
                        selected: state.saved_brushes.selected_sculpt == Some(preset.id),
                        label: preset.name,
                        on_choose: move |_| send(SculptCommand::SelectSavedBrushPreset { preset_id: preset.id }),
                    }
                }
            }
            Section { title: "Mesh",
                if let Some(mesh) = mesh {
                    p { class: "swatches-label", "{mesh.faces} faces" }
                    if let Some(busy) = mesh.busy {
                        p { class: "swatches-label", "{busy}" }
                    }
                    if let Some(outcome) = mesh.outcome {
                        p { class: "swatches-label", "{outcome}" }
                    }
                }
                if state.sculpt_mesh.is_some() {
                    for (change, label) in level_changes(levels) {
                        ChoiceButton { selected: false, label, on_choose: move |_| send(SculptCommand::Level { change }) }
                    }
                }
                if levels.exist() {
                    p { class: "swatches-label", "Level {levels.current} of {levels.total}. Strokes add no triangles while there are levels. Rebuilding removes them; Undo brings them back." }
                } else {
                    Choices {
                        label: "Added detail",
                        options: names(&DETAILS),
                        current: DETAILS.iter().position(|(d, _)| *d == s.detail),
                        on_choose: move |index: usize| send(SculptCommand::SetDetail { detail: DETAILS[index].0 }),
                    }
                }
                Choices { label: "Rebuild", options: names(rebuilds), current: None, on_choose: move |index: usize| operate(rebuilds[index].0) }
                Choices {
                    label: "Remesh to quads",
                    options: names(&QUADS),
                    current: None,
                    on_choose: move |index: usize| {
                        let settings = SculptFlowSettings { faces: QUADS[index].0, ..Default::default() };
                        flow(SculptFlowCommand::Remesh { settings })
                    },
                }
                Toggle { label: "Draw guides for quads", on: guides.drawing, on_change: move |enabled| flow(SculptFlowCommand::SetDrawing { enabled }) }
                if guides.count > 0 {
                    ChoiceButton { selected: false, label: "Remove all guides", on_choose: move |_| flow(SculptFlowCommand::ClearGuides) }
                }
                Choices { label: "Whole object", options: names(&FILTERS), current: None, on_choose: move |index: usize| operate(FILTERS[index].0) }
            }
            Section { title: "Mask",
                for (operation, label) in MASK {
                    ChoiceButton { selected: false, label, on_choose: move |_| operate(operation) }
                }
            }
            Section { title: "Display",
                Choices {
                    label: "Shading",
                    options: names(&SHADINGS),
                    current: SHADINGS.iter().position(|(v, _)| *v == s.shading),
                    on_choose: move |index: usize| send(SculptCommand::SetShading { shading: SHADINGS[index].0 }),
                }
                Toggle { label: "Show edges", on: s.wireframe, on_change: move |visible| send(SculptCommand::SetWireframe { visible }) }
            }
        }
    }
}
