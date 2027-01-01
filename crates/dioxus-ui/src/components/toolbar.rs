//! Toolbar component - replicates the Svelte Toolbar.svelte

use dioxus::prelude::*;
use pentimento_frontend_core::editor::{MODES, Menu};
use pentimento_ipc::{EditMode, ProjectCommand, UiToBevy};

use crate::bridge::DioxusBridge;
use crate::components::ChoiceButton;
use crate::components::files::Prompts;

const TOOLBAR_CSS: &str = r#"
.toolbar {
    /* Normal flow layout - no positioning for Blitz hit testing compatibility */
    width: 100%;
    height: 48px;
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: 0 16px;
    background: #1e1e1e;
    flex-shrink: 0;
}

.toolbar-left,
.toolbar-center,
.toolbar-right {
    display: flex;
    align-items: center;
    gap: 16px;
}

/* Equal sides keep the mode buttons in the middle whatever stands beside them. */
.toolbar-left,
.toolbar-right {
    flex: 1;
}

.toolbar-right {
    justify-content: flex-end;
}

.title {
    font-size: 16px;
    font-weight: 600;
    color: white;
    margin: 0;
}

.nav {
    display: flex;
    gap: 4px;
}

.nav-button {
    background: transparent;
    border: none;
    color: rgba(255, 255, 255, 0.8);
    padding: 6px 12px;
    border-radius: 4px;
    font-size: 13px;
    cursor: pointer;
    transition: background 0.15s;
}

.nav-button:hover,
.nav-button.active {
    background: rgba(255, 255, 255, 0.1);
    color: white;
}

.menu-container {
    position: relative;
}

.dropdown {
    position: absolute;
    top: 100%;
    left: 0;
    margin-top: 4px;
    width: 245px;
    background: #1e1e1e;
    border: 1px solid rgba(255, 255, 255, 0.1);
    border-radius: 6px;
    padding: 4px;
    z-index: 200;
}

.dropdown-item {
    display: flex;
    justify-content: space-between;
    width: 100%;
    padding: 8px 12px;
    background: transparent;
    border: none;
    color: rgba(255, 255, 255, 0.9);
    font-size: 13px;
    text-align: left;
    cursor: pointer;
    border-radius: 4px;
    transition: background 0.1s;
}

.dropdown-key, .dropdown-note { color: #a9a9a9; font-size: 12px; }
.dropdown-note { padding: 10px; }
.dropdown-item:disabled { color: #939393; }
.dropdown-item:hover {
    background: rgba(255, 255, 255, 0.1);
}

.dropdown-divider {
    height: 1px;
    background: rgba(255, 255, 255, 0.1);
    margin: 4px 0;
}

.tool-group {
    position: relative;  /* Required for Blitz hit testing */
    display: flex;
    gap: 2px;
    background: rgba(0, 0, 0, 0.3);
    padding: 4px;
    border-radius: 6px;
}

.tool-button {
    background: transparent;
    border: none;
    color: rgba(255, 255, 255, 0.7);
    width: 32px;
    height: 32px;
    border-radius: 4px;
    cursor: pointer;
    display: flex;
    align-items: center;
    justify-content: center;
    transition: background 0.15s;
    font-size: 16px;  /* Icon styling moved here */
}

.tool-button:hover {
    background: rgba(255, 255, 255, 0.15);
    color: white;
}

.tool-button-selected {
    background: #a9bf93;
    border: none;
    color: #161a13;
    width: 32px;
    height: 32px;
    border-radius: 4px;
    cursor: pointer;
    display: flex;
    align-items: center;
    justify-content: center;
    font-size: 16px;
}

.tool-button:disabled,
.tool-button-selected:disabled {
    cursor: not-allowed;
    opacity: 0.5;
}

.depth-view-status {
    max-width: 220px;
    font-size: 11px;
    color: rgba(255, 255, 255, 0.7);
}

.material-progress {
    white-space: nowrap;
    font-size: 12px;
    color: rgba(255, 255, 255, 0.8);
}

.stats {
    display: flex;
    gap: 12px;
    font-size: 12px;
    color: rgba(255, 255, 255, 0.5);
    font-family: monospace;
}

.stat {
    min-width: 60px;
}

/* Backdrop overlay when menu is open - covers entire viewport */
.toolbar-menu-backdrop {
    position: fixed;
    inset: 0;
    z-index: 100;  /* Above normal content, below dropdowns (z-index: 200) */
}

@media (max-width: 999px) {
    .toolbar .title { display: none; }
    .toolbar-left, .toolbar-right { gap: 5px; }
    .nav-button { padding: 6px; }
}
"#;

#[derive(Props, Clone, PartialEq)]
pub struct ToolbarProps {
    pub bridge: DioxusBridge,
    /// Menu state - controlled by parent for cross-component coordination
    pub open_menu: Signal<Option<Menu>>,
}

#[component]
pub fn Toolbar(props: ToolbarProps) -> Element {
    let mut open_menu = props.open_menu;
    let shared_state = props.bridge.read();
    let [done, total] = shared_state.materials;
    let stats = shared_state.render_stats.filter(|[fps, _]| *fps > 0.);
    let depth = shared_state.depth_view_enabled;
    let depth_view_reason = shared_state.depth_view_reason.clone().or_else(|| {
        (!shared_state.depth_view_available).then(|| "Depth view is unavailable.".to_string())
    });
    let depth_view_title = depth_view_reason
        .clone()
        .unwrap_or_else(|| "Depth View".to_string());

    let bridge = props.bridge.clone();
    let bridge_for_reset = bridge.clone();
    let handle_reset_camera = move |_| {
        bridge_for_reset.camera_reset();
    };

    let prompts = use_context::<Prompts>();
    let selected = open_menu();
    rsx! {
        style { {TOOLBAR_CSS} }
        // Backdrop to catch clicks outside menu
        if open_menu().is_some() {
            div {
                class: "toolbar-menu-backdrop",
                onclick: move |_| open_menu.set(None),
            }
        }
        header { class: "toolbar panel",
            div { class: "toolbar-left",
                h1 { class: "title", "Pentimento" }
                nav { class: "nav",
                    for menu in Menu::ALL {
                        div { class: "menu-container",
                            button {
                                class: if selected == Some(menu) { "nav-button active" } else { "nav-button" },
                                aria_expanded: selected == Some(menu),
                                aria_haspopup: "menu",
                                onclick: {
                                    let bridge = bridge.clone();
                                    move |_| {
                                        if selected == Some(menu) {
                                            open_menu.set(None);
                                        } else {
                                            if menu == Menu::File {
                                                bridge.send(UiToBevy::ProjectCommand(ProjectCommand::GetState));
                                            }
                                            open_menu.set(Some(menu));
                                        }
                                    }
                                },
                                {menu.title()}
                            }
                            if selected == Some(menu) {
                                div { class: "dropdown", role: "menu", aria_label: menu.title(),
                                    for item in menu.items(&shared_state) {
                                        if item.divider {
                                            div { class: "dropdown-divider" }
                                        }
                                        button {
                                            role: "menuitem", class: "dropdown-item", disabled: (!item.enabled).then_some(true),
                                            onclick: {
                                                let bridge = bridge.clone();
                                                move |_| {
                                                    if item.enabled {
                                                        open_menu.set(None);
                                                        prompts.run(&bridge, item.action);
                                                    }
                                                }
                                            },
                                            "{item.label}"
                                            span { class: "dropdown-key", "{item.key}" }
                                        }
                                    }
                                    if menu == Menu::File {
                                        if let Some(note) = &shared_state.project.notice {
                                            p { role: "status", class: "dropdown-note", "{note}" }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            div { class: "toolbar-center",
                div { class: "tool-group",
                    // This editor has no Render page yet.
                    for (mode, label, title) in MODES.into_iter().filter(|m| m.0 != EditMode::Render) {
                        {
                            let bridge = props.bridge.clone();
                            rsx! {
                                ChoiceButton {
                                    selected: shared_state.edit_mode == mode,
                                    label: label,
                                    title: title,
                                    on_choose: move |_| bridge.set_edit_mode(mode),
                                }
                            }
                        }
                    }
                }
            }

            div { class: "toolbar-right",
                if done < total {
                    span {
                        class: "material-progress",
                        role: "progressbar",
                        aria_label: "Working out materials",
                        aria_valuemin: "0",
                        aria_valuemax: "{total}",
                        aria_valuenow: "{done}",
                        title: "You can go on working. Pictures wait for the materials.",
                        "Working out materials: {done} of {total}"
                    }
                }
                // State changes only after a backend acknowledgement.
                button {
                    class: if shared_state.depth_view_enabled { "tool-button-selected" } else { "tool-button" },
                    title: depth_view_title,
                    disabled: (!shared_state.depth_view_available).then_some(true),
                    aria_label: "Toggle depth view",
                    aria_pressed: shared_state.depth_view_enabled,
                    aria_describedby: "depth-view-status",
                    onclick: {
                        let bridge = bridge.clone();
                        move |_| bridge.set_depth_view(!depth)
                    },
                    "D"
                }
                span {
                    id: "depth-view-status",
                    class: "depth-view-status",
                    role: "status",
                    hidden: depth_view_reason.is_none(),
                    {depth_view_reason.clone().unwrap_or_default()}
                }
                button {
                    class: "nav-button",
                    onclick: handle_reset_camera,
                    "Reset Camera"
                }
                div { class: "stats",
                    if let Some([fps, ms]) = stats {
                        span { class: "stat", "{fps:.0} FPS" }
                        span { class: "stat", "{ms:.1}ms" }
                    }
                }
            }
        }
    }
}
