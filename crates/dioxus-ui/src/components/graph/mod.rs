//! The dock below the scene. The renderer owns both the graph and history.
//! Native editors share hit testing, selection and document edits.
mod canvas;
mod fields;
mod input;

use crate::{bridge::DioxusBridge, document::WindowSize};
use dioxus::{html::input_data::MouseButton, prelude::*};
use pentimento_frontend_core::{
    NativeUiState,
    graph_editor::{BAR, Editor, GRIP, Open, SETTINGS, Subject, pane_height},
    graph_layout::Point,
};
use pentimento_ipc::EditMode;
use std::{cell::RefCell, rc::Rc};

pub(crate) use fields::Field;

use input::{Action, Search, shortcut};

#[derive(Default)]
struct Panel {
    editor: Editor,
    window: Point,
    top: f32,
    subject: Option<Subject>,
    menu: Option<Search>,
    resizing: bool,
    space: bool,
}

fn current(state: &NativeUiState) -> Option<Open<'_>> {
    match state.edit_mode {
        EditMode::None => Open::object(state),
        EditMode::Paint => Open::layer(state),
        _ => None,
    }
}

#[component]
pub(crate) fn GraphPane(bridge: DioxusBridge) -> Element {
    let size = use_context::<WindowSize>();
    let local = use_hook(|| Rc::new(RefCell::new(Panel::default())));
    let send = use_callback({
        let local = local.clone();
        let bridge = bridge.clone();
        move |action: Action| local.borrow_mut().dispatch(&bridge, action)
    });
    let capture = super::pointer::use_drag(move |motion| {
        send.call(Action::Move(motion.point, motion.release))
    });
    let mut panel = local.borrow_mut();
    let state = bridge.read();
    let Some(open) = current(&state) else {
        if panel.subject.take().is_some() {
            panel.editor.leave();
            panel.menu = None;
            panel.space = false;
            panel.resizing = false;
            capture.cancel();
        }
        return rsx! {};
    };
    let [w, h] = size.0.get();
    let height = pane_height(panel.editor.height, h);
    let side = SETTINGS.min(w / 2.);
    let canvas_height = height - GRIP - BAR;
    panel.window = [w, h];
    panel.top = h - canvas_height;
    if panel
        .editor
        .follow(&open.shown(), &open.graph, [w - side, canvas_height])
    {
        panel.subject = Some(open.subject.clone());
        panel.resizing = false;
        panel.menu = None;
        panel.space = false;
        capture.cancel();
    }
    let editor = &panel.editor;
    let can_edit = !open.locked
        && open
            .graph
            .nodes
            .iter()
            .any(|n| editor.chosen.contains(&n.id) && !open.catalog.is_end(n));
    let can_delete = can_edit || !open.locked && editor.chosen_link.is_some();
    let notice = if open.locked {
        "Finish the stroke to edit these nodes."
    } else {
        &editor.notice
    };
    rsx! {
        style { {include_str!("graph.css")} }
        section {
            class:"panel graph-pane", aria_label:"Nodes and links", style:"height:{height}px;",
            onkeydown:move |e| {
                if let Some(action)=shortcut(&e) {
                    e.prevent_default();
                    e.stop_propagation();
                    send.call(action);
                }
            },
            onkeyup:move |e| if let Key::Character(s)=e.key() && s==" " { send.call(Action::Pan(false)); },
            div { class:"graph-grip", role:"separator", aria_label:"Height of the graph", aria_valuenow:"{height}", tabindex:0,
                style:"height:{GRIP}px",
                onmousedown:move |_| { capture.start(); send.call(Action::Resize); },
                onkeydown: move |e| {
                    let by = match e.key() { Key::ArrowUp=>24., Key::ArrowDown=>-24., _=>return };
                    e.prevent_default();
                    e.stop_propagation();
                    send.call(Action::Taller(by));
                }
            }
            div { class:"graph-bar", style:"height:{BAR}px",
                button { disabled: (open.locked).then_some(true), title:"Add a node (Shift+A)", onclick:move |_| send.call(Action::Add), "Add node" }
                button { disabled: (!can_edit).then_some(true), aria_label:"Duplicate", title:"Duplicate (Ctrl+D)", onclick:move |_|send.call(Action::Duplicate), "⧉" }
                button { disabled: (!can_delete).then_some(true), aria_label:"Delete", title:"Delete", onclick:move |_|send.call(Action::Delete), "⌫" }
                button { title:"Show everything (Home)", aria_label:"Show everything", onclick:move |_|send.call(Action::Frame(false)), "⌖" }
                button { disabled: (open.locked).then_some(true), title:"Undo (Ctrl+Z)", aria_label:"Undo", onclick:move |_|send.call(Action::History(false)), "↶" }
                button { disabled: (open.locked).then_some(true), title:"Redo (Ctrl+Shift+Z)", aria_label:"Redo", onclick:move |_|send.call(Action::History(true)), "↷" }
                span { role:"status", style:"flex:1", "{notice}" }
                span { "{open.title}" }
                button { aria_label:"Close the graph", title:"Close the graph", onclick:move |_|send.call(Action::Close), "✕" }
            }
            div { class:"graph-interior",
                div {
                    class:"graph-canvas", tabindex:0, role:"application", aria_label:"Graph canvas",
                    onmousedown:move |e| {
                        let p=e.client_coordinates();
                        let button=e.trigger_button().unwrap_or(MouseButton::Primary);
                        if button!=MouseButton::Secondary { capture.start(); }
                        send.call(Action::Press{point:[p.x as f32,p.y as f32],button,modifiers:e.modifiers()});
                    },
                    onwheel:move |e| {
                        e.prevent_default();
                        let p=e.client_coordinates();
                        let delta=e.delta().strip_units();
                        send.call(Action::Zoom([p.x as f32,p.y as f32],delta.x as f32,delta.y as f32));
                    },
                    {canvas::draw(&open,editor,send)}
                }
                div { class:"dock-group graph-settings", style:"width:{side}px",
                    div { class:"dock-body", {settings(&open,editor,send)} }
                }
            }
            if let Some(menu)=&panel.menu {
                {add_menu(&open,menu,editor,send)}
            }
        }
    }
}

fn settings(open: &Open, editor: &Editor, send: EventHandler<Action>) -> Element {
    let graph = &open.graph;
    let chosen = &editor.chosen;
    if chosen.len() != 1 {
        return rsx! {
            if chosen.is_empty() { p { "Choose a node to see its settings." } }
            else { p { "{chosen.len()} nodes chosen." } }
        };
    }
    let Some(node) = chosen.first().and_then(|id| graph.node(*id)) else {
        return rsx! {};
    };
    let Some(info) = open.catalog.node(&node.kind) else {
        return rsx! { p { "This node isn't available." } };
    };
    let id = node.id;
    rsx! {
        div { class:"row",
            h3 { style:"flex:1", "{info.label}" }
            button { style:"flex:0 0 28px", disabled: (open.locked || node.values.is_empty()).then_some(true),
                title:"Back to the first settings", aria_label:"Reset node", onclick:move |_|send.call(Action::Reset(id)), "↻" }
        }
        p { "{info.hint}" }
        if let Some(pic)=open.pictures.get(&id) {
            img { class:"graph-preview", src:pic.address.as_ref(), alt:"{info.label} preview" }
        }
        if !open.locked {
            for setting in &info.inputs {
                if let Some(link)=graph.link_into(id,&setting.key) {
                    button { aria_label:"Unlink {setting.label}", onclick:{
                        let link=link.clone();
                        move |_|send.call(Action::Unlink(link.clone()))
                    }, "{setting.label}   {graph.node(link.from).and_then(|n|open.catalog.node(&n.kind)).map_or(\"\", |n| n.label.as_str())}   ×" }
                } else if setting.applies(&info.inputs,&node.values) {
                    Field { key:"{id}-{setting.key}", setting:setting.clone(), value:setting.value(&node.values),
                        change:{
                            let key=setting.key.clone();
                            move |v| send.call(Action::Set(id,key.clone(),v))
                        } }
                }
            }
        }
        if info.inputs.is_empty() { p { "This node has no settings." } }
    }
}

fn add_menu(open: &Open, menu: &Search, editor: &Editor, send: EventHandler<Action>) -> Element {
    let [x, y] = editor.view.show(menu.at);
    let left = x.clamp(0., (editor.window[0] - 230.).max(0.));
    let top = y.clamp(0., (editor.window[1] - 332.).max(0.));
    let height = editor.window[1].min(332.);
    let found = open.catalog.found(&menu.query);
    rsx! {
        div { class:"graph-add dock-group", role:"dialog", aria_label:"Add a node", style:"left:{left}px; top:{top+GRIP+BAR}px; height:{height}px",
            input { class:"focus-on-open", aria_label:"Search for a node", placeholder:"Search for a node", value:menu.query.as_str(),
                oninput:move |e| send.call(Action::Search(e.value())),
                onkeydown:move |e| {
                    e.stop_propagation();
                    let action=match e.key() {
                        Key::ArrowDown=>Action::Highlight(1),
                        Key::ArrowUp=>Action::Highlight(-1),
                        Key::Enter=>Action::Accept,
                        Key::Escape|Key::Tab=>Action::Escape,
                        _=>return,
                    };
                    e.prevent_default();
                    send.call(action);
                }
            }
            div { class:"graph-suggestions", role:"listbox",
                for (i,n) in found.iter().enumerate() {
                    button { key:"{n.kind}", title:n.hint.as_str(), role:"option", aria_selected:"{i==menu.index}",
                        onclick:{
                            let kind=n.kind.clone();
                            move |_|send.call(Action::Pick(kind.clone()))
                        }, "{n.label}" }
                }
            }
            if let Some(info)=found.get(menu.index) { p { "{info.hint}" } }
            else { p { "No matching nodes." } }
        }
    }
}
