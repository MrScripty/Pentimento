//! Main Pentimento application component

use dioxus::prelude::*;

use pentimento_ipc::{BevyToUi, EditMode};

use crate::bridge::DioxusBridge;
use crate::components::files::{FilePrompt, Prompts};
use crate::components::{
    AddObjectMenu, ModelingSidePanel, PaintSidePanel, SculptSidePanel, SidePanel, Toolbar,
};
use pentimento_frontend_core::{
    editor::{Action, Menu},
    files::FileOperation,
};
use pentimento_ipc::{ProjectCommand, UiToBevy};

const APP_CSS: &str = r#"
* {
    margin: 0;
    padding: 0;
    box-sizing: border-box;
}

html {
    width: 100%;
    height: 100%;
    /* Force stacking context on root for position:fixed hit testing */
    position: relative;
    z-index: 0;
}

body {
    width: 100%;
    height: 100%;
}

body {
    font-family: -apple-system, BlinkMacSystemFont, 'Segoe UI', Roboto, sans-serif;
    background: transparent;
    color: white;
    overflow: hidden;
}

main, .app-root {
    width: 100%;
    height: 100%;
    /* Flexbox layout - Blitz hit testing works with normal flow */
    display: flex;
    flex-direction: column;
    position: relative;
    z-index: 0;
}

/* Re-enable pointer events for actual interactive elements */
main > *, .app-root > * {
    pointer-events: auto;
}

/* Main content area below toolbar - fills remaining space */
.main-content {
    flex: 1;
    min-height: 0;
    display: flex;
    flex-direction: row;
    pointer-events: none;
    position: relative;  /* Anchor for absolute-positioned keyboard-focus-trap */
}

/* Spacer pushes side panel to the right, allows click-through */
.content-spacer {
    flex: 1;
    pointer-events: none;
}

/* Focus trap for viewport area - clicking here keeps focus for keyboard events.
   Inside main-content (position: relative parent).
   Uses position: absolute which works with Blitz hit-testing when parent is relative. */
.keyboard-focus-trap {
    position: absolute;
    inset: 0;
    z-index: 0;  /* Behind sibling UI elements */
    pointer-events: auto;
    outline: none;
    background: transparent;
}

.panel {
    background: #303030;
    color: #e2e2e2;
}
"#;

#[derive(Props, Clone, PartialEq)]
pub struct PentimentoAppProps {
    pub bridge: DioxusBridge,
}

/// Main Pentimento UI application
#[component]
pub fn PentimentoApp(props: PentimentoAppProps) -> Element {
    let prompts = use_context_provider(Prompts::new);
    use_context_provider(|| Signal::new(pentimento_frontend_core::colors::RecentColors::default()));
    use_context_provider(|| Signal::new(pentimento_frontend_core::sculpt::Sculpt::default()));
    let drag = use_context_provider(crate::components::pointer::Capture::new);
    let bridge = props.bridge.clone();
    use_hook(move || {
        bridge.request_brush_state();
        bridge.send(UiToBevy::ProjectCommand(ProjectCommand::GetState));
        bridge.send(pentimento_ipc::UiToBevy::LookCommand(
            pentimento_ipc::LookCommand::GetState,
        ));
        bridge.send(pentimento_ipc::UiToBevy::PaintedHeight(
            pentimento_ipc::PaintedHeightCommand::GetState,
        ));
    });

    // Reactive state
    props.bridge.flush_graphs();

    // Add object menu state - uses Dioxus signals for reactivity
    // Signals trigger re-renders when changed (unlike SharedUiState which doesn't)
    let mut show_add_menu = use_signal(|| false);
    let mut add_menu_position = use_signal(|| (0.0f32, 0.0f32));

    // Cursor position tracking for menu positioning
    let mut cursor_pos = use_signal(|| (0.0f32, 0.0f32));

    // Edit mode state
    let mut edit_mode = use_signal(|| EditMode::None);

    // Toolbar menu state - lifted from Toolbar for cross-component control
    let mut open_menu = use_signal(|| None::<Menu>);

    // Sync edit mode from shared state (updated immediately by bridge handle)
    // This is more reliable than depending solely on channel messages
    {
        let shared = props.bridge.read();
        prompts.update(&shared, &props.bridge);
        if shared.edit_mode != edit_mode() {
            edit_mode.set(shared.edit_mode);
            props.bridge.request_brush_state();
        }
    }

    // Process messages from channel - update SIGNALS which trigger reactivity
    while let Some(msg) = props.bridge.try_recv_from_bevy() {
        match msg {
            BevyToUi::EditModeChanged { mode } => edit_mode.set(mode),
            BevyToUi::ShowAddObjectMenu { show, position } => {
                show_add_menu.set(show);
                if let Some([x, y]) = position {
                    add_menu_position.set((x, y));
                }
            }
            BevyToUi::CloseMenus => {
                // Close toolbar menus when clicking outside UI (e.g., in viewport)
                open_menu.set(None);
            }
            _ => {
                // Other messages not yet handled
            }
        }
    }

    let model_menu = props.bridge.read().modeling.menu;

    // Handle keyboard events for Shift+A, ESC, and Ctrl+Z
    let bridge_for_keydown = props.bridge.clone();
    let handle_keydown = move |evt: Event<KeyboardData>| {
        let key = evt.data().key();
        let mods = evt.data().modifiers();

        if matches!(&key, Key::Escape) {
            prompts.cancel();
            open_menu.set(None);
            show_add_menu.set(false);
            return;
        }
        if prompts.open() || evt.is_auto_repeating() {
            return;
        }
        let command = mods.ctrl() || (cfg!(target_os = "macos") && mods.meta());
        if let Key::Character(c) = &key {
            if command && !mods.alt() {
                let action = match c.to_ascii_lowercase().as_str() {
                    "o" if !mods.shift() => Some(Action::Ask(FileOperation::Open)),
                    "s" if mods.shift() => Some(Action::Ask(FileOperation::Save)),
                    "s" => Some(Action::Save),
                    // Object and mesh shortcuts are owned by the scene.
                    "z" if matches!(edit_mode(), EditMode::Paint | EditMode::Sculpt) => {
                        Some(if mods.shift() {
                            Action::Redo
                        } else {
                            Action::Undo
                        })
                    }
                    _ => None,
                };
                if let Some(action) = action {
                    evt.prevent_default();
                    open_menu.set(None);
                    prompts.run(&bridge_for_keydown, action);
                }
            } else if mods.is_empty() && c == "." {
                bridge_for_keydown.camera_frame();
            } else if !command && mods.shift() && c.eq_ignore_ascii_case("a") {
                add_menu_position.set(cursor_pos());
                show_add_menu.set(true);
            }
        }
    };

    // Handle mouse move to track cursor position
    let handle_mousemove = move |evt: Event<MouseData>| {
        let coords = evt.client_coordinates();
        let point = [coords.x as f32, coords.y as f32];
        cursor_pos.set((point[0], point[1]));
        drag.pointer(point, false);
    };

    rsx! {
        style { {APP_CSS} }
        style { {crate::components::dock::CSS} }
        style { {crate::components::color_picker::CSS} }

        // Root wrapper for UI elements that need click-through behavior
        // pointer-events: none lets clicks pass through to 3D scene
        // tabindex: 0 makes element focusable so it can receive keyboard events
        // onkeydown on root because Blitz dispatches keyboard events to focused/root element
        div {
            class: "app-root",
            style: "outline: none; pointer-events: none;",
            tabindex: 0,
            onkeydown: handle_keydown,
            onmousemove: handle_mousemove,
            onmouseup: move |evt| {
                let at = evt.client_coordinates();
                drag.pointer([at.x as f32, at.y as f32], true);
            },
            Toolbar {
                bridge: props.bridge.clone(),
                open_menu: open_menu,
            }
            crate::components::files::Notices { bridge:props.bridge.clone() }
            FilePrompt { bridge: props.bridge.clone() }
            AddObjectMenu {
                show: show_add_menu(),
                position: add_menu_position(),
                bridge: props.bridge.clone(),
                on_close: move |_| {
                    show_add_menu.set(false);
                }
            }
            if edit_mode()!=EditMode::None {
                crate::components::workspace::Options { bridge:props.bridge.clone() }
            }
            // Main content area - flexbox row with spacer and side panel
            // Uses normal flow layout so Blitz hit testing works
            // Has position: relative to anchor the keyboard-focus-trap
            div {
                class: "main-content",
                // Focus trap for viewport area - clicking here maintains keyboard focus.
                // tabindex: 0 makes it focusable so keyboard events continue to work.
                // Uses position: absolute which works with Blitz hit-testing.
                div {
                    class: "keyboard-focus-trap",
                    tabindex: 0,
                    onclick: move |_| open_menu.set(None),
                }
                if edit_mode()!=EditMode::None {
                    crate::components::workspace::ToolStrip { bridge:props.bridge.clone() }
                }
                // Spacer fills remaining space, pushes side panel to right
                div { class: "content-spacer" }
                // Side panel in normal flow (no position:absolute)
                if edit_mode() == EditMode::Paint {
                    PaintSidePanel {
                        bridge: props.bridge.clone(),
                    }
                } else if edit_mode() == EditMode::Sculpt {
                    SculptSidePanel { bridge: props.bridge.clone() }
                } else if edit_mode() == EditMode::MeshEdit {
                    ModelingSidePanel { bridge: props.bridge.clone() }
                } else {
                    SidePanel {
                        bridge: props.bridge.clone(),
                    }
                }
            }
            crate::components::graph::GraphPane { bridge:props.bridge.clone() }
            if edit_mode()==EditMode::MeshEdit && let Some(menu)=model_menu {
                crate::components::modeling_side_panel::CommandMenu {key:"{menu:?}",bridge:props.bridge.clone(),menu,position:*cursor_pos.peek()}
            }
        }
    }
}
