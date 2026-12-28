//! Mesh actions, context menu and editable settings of the last operation.
use super::{
    Slider,
    dock::{Check, Group, Menu},
    panel::PANEL_CSS,
};
use crate::{bridge::DioxusBridge, document::WindowSize};
use dioxus::prelude::*;
use pentimento_frontend_core::{
    modeling::{ALONG, RowValue, menu_items, operation_rows, sections},
    numbers::grouped,
};
use pentimento_ipc::{MeshEditCommand, ModelMenu, ModelOperation, ModelingCommand};

const CSS: &str = r#"
.model-actions { display:grid; gap:3px; }
.model-actions button { width:100%; margin:0; padding:3px; }
.model-menu { position:fixed; pointer-events:auto; z-index:98; border-radius:4px; width:176px; background:#3a3a3a; padding:3px; box-shadow:0 4px 10px #0006; overflow-y:auto; }
.model-menu button { width:100%; display:flex; justify-content:space-between; align-items:center; }
.model-menu button span { color:#aaa; }
"#;
#[component]
pub fn ModelingSidePanel(bridge: DioxusBridge) -> Element {
    let send = use_callback({
        let bridge = bridge.clone();
        move |command| bridge.model(command)
    });
    let select = use_callback({
        let bridge = bridge.clone();
        move |command| bridge.mesh_edit(command)
    });
    let state = bridge.read();
    let picked = [
        state.selected_vertex_count,
        state.selected_edge_count,
        state.selected_face_count,
    ];
    let [some, edges, _] = picked.map(|n| n > 0);
    let names = ["Vertices", "Edges", "Faces"];
    let actions = sections(state.mesh_selection_mode, picked);
    rsx! {
        style {{PANEL_CSS}}
        style {{CSS}}
        aside { class:"paint-side-panel panel",
            if let Some(message)=&state.error {p{class:"section swatches-label",role:"alert","{message}"}}
            Group { title:"Selection",
                for ((label,n),total) in names.into_iter().zip(picked).zip(state.modeling.totals) {
                    div { style:"display:flex;justify-content:space-between;line-height:17px;",
                        span {style:"color:#aaa;","{label}"}
                        span {"{grouped(n as u64)} of {grouped(total as u64)}"}
                    }
                }
                div { class:"model-actions",style:"grid-template-columns:repeat(3,1fr);",
                    for (label,enabled,command) in [("All",true,MeshEditCommand::SelectAll),("None",some,MeshEditCommand::DeselectAll),("Invert",true,MeshEditCommand::InvertSelection)] {
                        button {disabled: (!enabled).then_some(true), onclick:move |_|if enabled {select.call(command.clone());},"{label}"}
                    }
                    for (label,enabled,command) in [("Grow",some,ModelingCommand::SelectMore),("Shrink",some,ModelingCommand::SelectLess),
                        ("Linked",some,ModelingCommand::SelectLinked),("Loop",edges,ModelingCommand::SelectLoop)] {
                        button {disabled: (!enabled).then_some(true), onclick:move |_|if enabled{send.call(command);},"{label}"}
                    }
                }
                p { "Alt click picks a loop, L what is linked." }
            }
            for group in actions {
                Group { key:"{group.label}", title:group.label,
                    div { class:"model-actions",style:"grid-template-columns:repeat({group.columns},1fr);",
                        for (label,enabled,command) in group.entries {
                            button {disabled: (!enabled).then_some(true),onclick:move |_| if enabled {send.call(command);},"{label}"}
                        }
                    }
                    if !group.hint.is_empty() {p {"{group.hint}"}}
                }
            }
            if let Some(last)=state.modeling.last { LastOperation {last, send} }
        }
    }
}

#[component]
fn LastOperation(last: ModelOperation, send: EventHandler<ModelingCommand>) -> Element {
    let changed = move |next| {
        if next != last {
            send.call(ModelingCommand::Adjust(next));
        }
    };
    rsx! {
        Group {title:"{last.label()}    last operation",
            for row in operation_rows(&last) {
                match row.value {
                    RowValue::Number{value,range,unit,set}=>rsx!{
                        Slider {label:row.label, value, min:range.min,max:range.max,step:range.step,power:range.power,unit,
                            on_change:move |v|{let mut next=last;set(&mut next,v);changed(next);} }
                    },
                    RowValue::Switch{value,set}=>rsx!{
                        Check {label:row.label,value,change:move |v|{let mut next=last;set(&mut next,v);changed(next);}}
                    },
                    RowValue::Along(current)=>rsx!{
                        Menu {label:row.label, names:ALONG.map(|(_,l)|l.to_string()).to_vec(),
                            selected:ALONG.iter().position(|(a,_)|*a==current),
                            pick:move |i:usize|if let ModelOperation::Extrude{distance,..}=last && let Some(&(along,_))=ALONG.get(i) {
                                changed(ModelOperation::Extrude{distance,along});
                            }
                        }
                    },
                }
            }
        }
    }
}

#[component]
pub(crate) fn CommandMenu(bridge: DioxusBridge, menu: ModelMenu, position: (f32, f32)) -> Element {
    // Hold the location of the opening keystroke while the pointer moves.
    let (x, y) = use_hook(|| position);
    let [w, h] = use_context::<WindowSize>().0.get();
    let items = menu_items(menu, bridge.read().mesh_selection_mode);
    let height = items.len() as f32 * 26. + 6.;
    let top = (y - 14.).clamp(8., (h - height - 8.).max(8.));
    let left = (x - 20.).clamp(8., (w - 184.).max(8.));
    let send = use_callback(move |command| bridge.model(command));
    rsx! {
        div {class:"model-menu panel dock-group",role:"menu",aria_label:"Mesh actions",
            style:"left:{left}px;top:{top}px;max-height:{h-16.}px;",
            for (label,key,command) in items {
                button { role:"menuitem", onclick:move |_|send.call(command),
                    "{label}" span {"{key}"}
                }
            }
        }
    }
}
