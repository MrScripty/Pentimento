//! Sculpt side panel: tool choice, brush settings and stroke history.

use dioxus::prelude::*;
use pentimento_ipc::{SculptCommand, SculptTool};

use crate::bridge::DioxusBridge;
use crate::components::{ChoiceButton, Slider};

const TOOLS: [(SculptTool, &str); 8] = [
    (SculptTool::Push, "Push"),
    (SculptTool::Pull, "Pull"),
    (SculptTool::Grab, "Grab"),
    (SculptTool::Smooth, "Smooth"),
    (SculptTool::Flatten, "Flatten"),
    (SculptTool::Inflate, "Inflate"),
    (SculptTool::Pinch, "Pinch"),
    (SculptTool::Crease, "Crease"),
];

#[derive(Props, Clone, PartialEq)]
pub struct SculptSidePanelProps {
    pub bridge: DioxusBridge,
}

#[component]
pub fn SculptSidePanel(props: SculptSidePanelProps) -> Element {
    let state = props.bridge.get_shared_state();
    let history = state.sculpt_history.clone();
    let send = |command: fn(f32) -> SculptCommand, scale: f32| {
        let bridge = props.bridge.clone();
        move |value: f32| bridge.sculpt(command(value * scale))
    };
    let undo = props.bridge.clone();
    let redo = props.bridge.clone();
    rsx! {
        style { {crate::components::paint_side_panel::PAINT_SIDE_PANEL_CSS} }
        aside { class: "paint-side-panel panel",
            if let Some(settings) = state.sculpt.clone() {
                section { class: "section",
                    h2 { class: "section-title", "Sculpt brush" }
                    for (tool, label) in TOOLS {
                        {
                            let bridge = props.bridge.clone();
                            rsx! {
                                ChoiceButton {
                                    selected: settings.tool == tool,
                                    label: label,
                                    on_choose: move |_| bridge.sculpt(SculptCommand::SetTool { tool }),
                                }
                            }
                        }
                    }
                    p { class: "swatches-label", "Ctrl reverses the brush, Shift smooths" }
                }
                section { class: "section",
                    h2 { class: "section-title", "Brush settings" }
                    div { class: "property",
                        label { class: "property-label", "Radius" }
                        Slider {
                            value: settings.radius,
                            min: 0.01,
                            max: 3.0,
                            step: 0.01,
                            on_change: send(|radius| SculptCommand::SetRadius { radius }, 1.0)
                        }
                        span { class: "property-value", "{settings.radius:.2}" }
                    }
                    div { class: "property",
                        label { class: "property-label", "Strength" }
                        Slider {
                            value: settings.strength * 100.0,
                            min: 0.0,
                            max: 100.0,
                            step: 1.0,
                            on_change: send(|strength| SculptCommand::SetStrength { strength }, 0.01)
                        }
                        span { class: "property-value", "{settings.strength * 100.0:.0}%" }
                    }
                    div { class: "property",
                        label { class: "property-label", "Hardness" }
                        Slider {
                            value: settings.hardness * 100.0,
                            min: 0.0,
                            max: 100.0,
                            step: 1.0,
                            on_change: send(|hardness| SculptCommand::SetHardness { hardness }, 0.01)
                        }
                        span { class: "property-value", "{settings.hardness * 100.0:.0}%" }
                    }
                }
                section { class: "section",
                    h2 { class: "section-title", "History" }
                    ChoiceButton {
                        selected: false,
                        label: "Undo ({history.undo_strokes})",
                        title: "Ctrl+Z",
                        on_choose: move |_| undo.sculpt(SculptCommand::Undo),
                    }
                    ChoiceButton {
                        selected: false,
                        label: "Redo ({history.redo_strokes})",
                        title: "Ctrl+Shift+Z",
                        on_choose: move |_| redo.sculpt(SculptCommand::Redo),
                    }
                    if let Some(notice) = history.notice.clone() {
                        p { class: "swatches-label", "{notice}" }
                    }
                }
            } else {
                section { class: "section", "Waiting for sculpt settings…" }
            }
            if let Some(error) = state.error.clone() {
                section { class: "section", "{error}" }
            }
        }
    }
}
