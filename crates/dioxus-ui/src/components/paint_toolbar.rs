//! Paint toolbar component - shows brush tools when in paint mode

use dioxus::prelude::*;
use pentimento_ipc::{BlendMode, PaintTarget};

use crate::bridge::DioxusBridge;
use crate::components::ChoiceButton;

const PAINT_TOOLBAR_CSS: &str = r#"
.paint-toolbar {
    /* position: absolute within main-content (which has position: relative) */
    /* Blitz doesn't support position: fixed for hit-testing */
    position: absolute;
    left: 50%;
    bottom: 20px;
    transform: translateX(-50%);
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 12px 20px;
    background: rgba(30, 30, 30, 0.95);
    backdrop-filter: blur(10px);
    border: 1px solid rgba(255, 255, 255, 0.1);
    border-radius: 24px;
    z-index: 100;
    pointer-events: auto;
}

.tool-group {
    display: flex;
    gap: 4px;
    padding-right: 12px;
    border-right: 1px solid rgba(255, 255, 255, 0.1);
}

.action-group {
    display: flex;
    gap: 4px;
    padding-right: 12px;
    border-right: 1px solid rgba(255, 255, 255, 0.1);
}

.toolbar-hint {
    font-size: 11px;
    color: rgba(255, 255, 255, 0.5);
    margin-left: 4px;
}

.projection-group {
    display: flex;
    gap: 4px;
    padding-left: 4px;
}
"#;

#[derive(Props, Clone, PartialEq)]
pub struct PaintToolbarProps {
    pub visible: bool,
    pub bridge: DioxusBridge,
}

#[component]
pub fn PaintToolbar(props: PaintToolbarProps) -> Element {
    if !props.visible {
        return rsx! {};
    }

    let state = props.bridge.get_shared_state();
    let Some(paint) = state.paint.clone() else {
        return rsx! {};
    };
    let direct = paint.target.mode == PaintTarget::DirectUv;
    let live = state.live_projection;
    let bridge = move || props.bridge.clone();
    let (brush, eraser, undo, redo, live_toggle, project) =
        (bridge(), bridge(), bridge(), bridge(), bridge(), bridge());

    rsx! {
        style { {PAINT_TOOLBAR_CSS} }
        div { class: "paint-toolbar panel",
            div { class: "tool-group",
                ChoiceButton {
                    selected: paint.settings.blend_mode == BlendMode::Normal,
                    label: "Brush",
                    on_choose: move |_| brush.set_blend_mode(BlendMode::Normal),
                }
                ChoiceButton {
                    selected: paint.settings.blend_mode == BlendMode::Erase,
                    label: "Eraser",
                    title: "E",
                    on_choose: move |_| eraser.set_blend_mode(BlendMode::Erase),
                }
            }
            div { class: "action-group",
                ChoiceButton {
                    selected: false,
                    label: "Undo",
                    title: "Ctrl+Z",
                    on_choose: move |_| undo.paint_undo(),
                }
                ChoiceButton {
                    selected: false,
                    label: "Redo",
                    title: "Ctrl+Shift+Z",
                    on_choose: move |_| redo.paint_redo(),
                }
            }
            // Projection only applies to a canvas.
            if !direct {
                div { class: "projection-group",
                    if live {
                        ChoiceButton {
                            selected: false,
                            label: "Stop live projection",
                            on_choose: move |_| live_toggle.set_live_projection(false),
                        }
                    } else {
                        ChoiceButton {
                            selected: false,
                            label: "Live projection",
                            title: "Project onto objects while painting",
                            on_choose: move |_| live_toggle.set_live_projection(true),
                        }
                    }
                    ChoiceButton {
                        selected: false,
                        label: "Project onto objects",
                        on_choose: move |_| project.project_to_scene(),
                    }
                }
            }
            span { class: "toolbar-hint", "[ and ]: brush size" }
        }
    }
}
