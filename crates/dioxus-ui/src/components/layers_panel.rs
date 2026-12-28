//! Top-to-bottom list of canvas or object layers and the material gallery.
use crate::{
    bridge::DioxusBridge,
    components::{
        dock::{Group, Menu},
        live_layer::LiveLayer,
        panel::Percent,
        workspace::icon,
    },
};
use dioxus::prelude::*;
use pentimento_frontend_core::{
    LayerEdit, LayerRow, add_layer, add_material, icons::Mark, layer_command, layer_rows,
};
use pentimento_ipc::{LiveLayerCommand, PaintCommand, UvLayerCommand};

const CSS: &str = r#"
.layer-list { display:flex; flex-direction:column; min-height:94px;max-height:258px; background:#232323; padding:1px;gap:2px; overflow-y:auto; }
.layer-row { display:flex; align-items:center; gap:3px; height:30px; background:#3a3a3a; flex:none; }
.layer-row.active { background:#485043; }
.layer-row .name { flex:1; color:#e2e2e2; text-align:left; overflow:hidden; white-space:nowrap; background:transparent; }
.layer-row .dim { color:#969696; }
.layer-row small { color:#a9a9a9; padding-right:5px; }
.layer-row button.icon, .layer-toolbar button.icon { background:transparent; display:flex;align-items:center;justify-content:center;flex:0 0 24px; padding:2px; }
.layer-row button.icon:hover, .layer-row button.name:hover { background:#ffffff10; }
.layer-toolbar button.icon:disabled {opacity:0.4;}
.layer-toolbar button.icon[aria-pressed=true] {background:#a9bf93;}
.layer-toolbar .row { margin:0; flex:1; }
.layer-toolbar .selected.icon { color:#a9bf93; }
.material-gallery { display:flex; flex-wrap:wrap; gap:4px; max-height:314px; overflow-y:auto; }
.material-gallery button { flex:0 0 87px; display:flex; flex-direction:column; align-items:center; gap:5px; }
.material-gallery img { width:70px; height:70px; }
"#;

#[component]
pub(super) fn LayersPanel(bridge: DioxusBridge) -> Element {
    let mut gallery = use_signal(|| false);
    let mut moving = use_signal(|| None::<(u32, usize)>);
    let send = use_callback({
        let bridge = bridge.clone();
        move |command: PaintCommand| bridge.paint(command)
    });
    let state = bridge.read();
    let Some(paint) = &state.paint else {
        return rsx! {};
    };
    let on_object = paint.on_object();
    let held = paint.layers_held();
    let object = paint.target.uv_layers.as_ref().filter(|_| on_object);
    let mesh = object.and_then(|o| o.receiver);
    let edit = move |id: u32, edit: LayerEdit| {
        if !held && let Some(command) = layer_command(on_object, id, edit) {
            send.call(command);
        }
    };
    let rows = layer_rows(&state);
    let count = rows.len();
    let active = rows.iter().find(|r| r.active);
    let note = paint
        .target
        .target_name
        .as_deref()
        .filter(|_| on_object)
        .unwrap_or_default();
    rsx! {
        style {{CSS}}
        Group { title:"Layers", note,
            if let Some(o)=object && !o.receivers.is_empty() && !paint.target.active {
                Menu { label:"Object",compact:true, names:o.receivers.iter().map(|r|r.name.clone()).collect::<Vec<_>>(),
                    selected:o.receivers.iter().position(|r| Some(r.mesh_id)==o.receiver),
                    placeholder:"Click an object to paint it",
                    pick:{
                        let ids:Vec<_>=o.receivers.iter().map(|r|r.mesh_id).collect();
                        move |i:usize| if let Some(&mesh_id)=ids.get(i) {
                            send.call(PaintCommand::UvLayers{command:UvLayerCommand::SelectReceiver{mesh_id}});
                        }
                    }
                }
            }
            if object.is_some_and(|o|o.conflicted) {
                p { role:"alert", "This object's texture was changed elsewhere. Reopen the project before painting it." }
            } else if let Some(notice)=object.and_then(|o|o.notice.as_deref()) {
                p { role:"status", "{notice}" }
            }
            if rows.is_empty() {
                if !on_object { p { "This canvas has no layers yet." } }
                else if mesh.is_none() { p { "Paint on an object to see its layers here." } }
                else { button { class:"wide", disabled: (held).then_some(true), onclick:move |_|send.call(PaintCommand::UvLayers{command:UvLayerCommand::Enable}), "Add layers to this object" } }
            } else {
                if let Some(row)=active && !held {
                    {
                        let id=row.id;
                        let (locked,alpha)=(row.locked,row.alpha_locked);
                        let modes=&state.catalog.blend_modes;
                        rsx!{
                            div { class:"row layer-toolbar",
                                Menu { label:"Blending",compact:true, names:modes.iter().map(|m|m.label.clone()).collect::<Vec<_>>(),
                                    selected:modes.iter().position(|m|m.mode==row.blend),
                                    placeholder:row.blend.label(),
                                    pick:{
                                        let all:Vec<_>=modes.iter().map(|m|m.mode).collect();
                                        move |i:usize| if let Some(&mode)=all.get(i) { edit(id,LayerEdit::Blend(mode)); }
                                    }
                                }
                                button { class:if alpha {"selected icon"} else {"icon"}, aria_pressed:"{alpha}", aria_label:"Lock transparency", title:"Lock transparency",
                                    onclick:move |_|edit(id,LayerEdit::AlphaLock(!alpha)), {icon(Mark::AlphaLock.path(),alpha,17)} }
                                button { class:if locked {"selected icon"} else {"icon"}, aria_pressed:"{locked}", aria_label:"Lock layer", title:"Lock layer",
                                    onclick:move |_|edit(id,LayerEdit::Lock(!locked)), {icon(if locked {Mark::Lock}else{Mark::Unlock}.path(),locked,17)} }
                            }
                            Percent { label:"Layer opacity", value:row.opacity, on_change:move |opacity|edit(id,LayerEdit::Opacity(opacity)) }
                        }
                    }
                }
                div { class:"layer-list", aria_label:"Layers",
                    onmouseleave: move |_| { if moving.peek().is_some() {moving.set(None);} },
                    for (index,row) in rows.iter().enumerate() {
                        Layer { key:"{mesh:?}-{row.id}", row:row.clone(),held, index, count,moving,
                            act:{
                                let id=row.id;
                                move |change|edit(id,change)
                            },
                            reorder: move |(id,place)|edit(id,LayerEdit::MoveTo(place)),
                        }
                    }
                }
                div { class:"row layer-toolbar",
                    button { class:"icon", title:"New layer",aria_label:"New layer",disabled: (held).then_some(true), onclick:move |_|send.call(add_layer(on_object)), {icon(Mark::Add.path(),false,17)} }
                    if on_object {
                        button { class:"icon", title:"New material layer",aria_label:"New material layer", disabled: (held).then_some(true), aria_pressed:"{gallery()}",
                            onclick:move |_|{
                                gallery.toggle();
                                if gallery() { send.call(PaintCommand::UvLayers{command:UvLayerCommand::Live{command:LiveLayerCommand::ShowMaterials}}); }
                            }, {icon(Mark::Graph.path(),gallery(),17)} }
                    }
                    if let Some(row)=active {
                        {
                            let id=row.id;
                            let last=rows.last().is_some_and(|l|l.active);
                            rsx!{
                                button { class:"icon", title:"Duplicate layer", aria_label:"Duplicate layer",disabled: (held).then_some(true),onclick:move |_|edit(id,LayerEdit::Duplicate), {icon(Mark::Duplicate.path(),false,17)} }
                                button { class:"icon", title:"Merge down", aria_label:"Merge down",disabled: (held || last).then_some(true),onclick:move |_|edit(id,LayerEdit::MergeDown), {icon(Mark::Merge.path(),false,17)} }
                                if let Some(mask)=row.mask {
                                    button { class:"icon", disabled: (held).then_some(true),title:if mask.enabled{"Turn mask off"}else{"Turn mask on"},aria_label:if mask.enabled{"Turn mask off"}else{"Turn mask on"},aria_pressed:"{mask.enabled}",onclick:move |_|edit(id,LayerEdit::MaskEnabled(!mask.enabled)), {icon(if mask.enabled {Mark::Eye}else{Mark::ClosedEye}.path(),false,17)} }
                                    button { class:"icon", disabled: (held).then_some(true),title:"Remove mask",aria_label:"Remove mask",onclick:move |_|edit(id,LayerEdit::RemoveMask),{icon(Mark::Close.path(),false,17)} }
                                } else if on_object {
                                    button { class:"icon", disabled: (held).then_some(true),title:"Add mask",aria_label:"Add mask",onclick:move |_|edit(id,LayerEdit::AddMask),{icon(Mark::Mask.path(),false,17)} }
                                }
                                span { style:"flex:1" }
                                button { class:"icon", disabled: (held||count<2).then_some(true),title:"Delete layer", aria_label:"Delete layer",onclick:move |_|edit(id,LayerEdit::Delete),{icon(Mark::Trash.path(),false,17)} }
                            }
                        }
                    }
                }
                if on_object && gallery() {
                    h3 {"New material layer"}
                    if state.live.materials.is_empty() { p {role:"status","Waiting for materials…"} }
                    div { class:"material-gallery",
                        for material in &state.live.materials {
                            button { title:material.hint.as_str(),disabled: (held).then_some(true),onclick:{
                                let key=material.key.clone();
                                move |_|{ send.call(add_material(&key)); gallery.set(false); }
                            },
                                if let Some(picture)=state.live.samples.get(&material.key) {
                                    img { src:picture.address.as_ref(), alt:"{material.label} preview" }
                                }
                                "{material.label}" }
                        }
                    }
                }
            }
        }
        if let (Some(mesh),Some(row))=(mesh,active) {
            LiveLayer { key:"{mesh}-{row.id}-{row.live.is_some()}", bridge:bridge.clone(), mesh, row:row.clone() }
        }
    }
}

#[component]
fn Layer(
    row: LayerRow,
    held: bool,
    index: usize,
    count: usize,
    mut moving: Signal<Option<(u32, usize)>>,
    act: EventHandler<LayerEdit>,
    reorder: EventHandler<(u32, usize)>,
) -> Element {
    let id = row.id;
    let at = count - index - 1;
    let active = row.active;
    let mut rename = use_signal(|| None::<String>);
    let mut finish = move || {
        if let Some(text) = rename.write().take()
            && !text.trim().is_empty()
        {
            act.call(LayerEdit::Rename(text.trim().to_owned()));
        }
    };
    let visible = row.visible;
    rsx! {
        div { class:if active {"layer-row active"} else {"layer-row"},
            onmouseup:move |_|{
                let drag=moving.write().take();
                if let Some((other,start))=drag && start!=at {reorder.call((other,at));}
            },
            button { class:"icon",aria_label:"Show {row.name}",aria_pressed:"{visible}",disabled: (held).then_some(true),
                onclick:move |_|act.call(LayerEdit::Visible(!visible)), {icon(if visible {Mark::Eye}else{Mark::ClosedEye}.path(),false,16)} }
            if let Some(text)=rename() {
                input { class:"focus-on-open", aria_label:"Rename layer", value:text,
                    oninput:move |e|rename.set(Some(e.value())),
                    onblur:move |_|finish(),
                    onkeydown:move |e|{
                        e.stop_propagation();
                        match e.key(){ Key::Enter=>finish(), Key::Escape=>rename.set(None),_=>{} }
                    }
                }
            } else {
                button { class:if visible {"name"} else {"name dim"}, aria_pressed:"{active}", disabled: (held).then_some(true),
                    title:"Double click to rename. Drag or use the arrow keys to reorder.",
                    onclick:move |_|if !active {act.call(LayerEdit::Select);},
                    onmousedown:move |_|moving.set(Some((id,at))),
                    ondoubleclick:{ let name=row.name.clone(); move |_|rename.set(Some(name.clone())) },
                    onkeydown:{
                        let name=row.name.clone();
                        move |e| {
                            match e.key() {
                                Key::ArrowUp if index>0=>act.call(LayerEdit::MoveTo(at+1)),
                                Key::ArrowDown if index+1<count=>act.call(LayerEdit::MoveTo(at-1)),
                                Key::F2=>rename.set(Some(name.clone())),
                                _=>return,
                            }
                            e.prevent_default();
                            e.stop_propagation();
                        }
                    },
                    "{row.name}"
                }
                if row.live.is_some() { {icon(Mark::Graph.path(),false,15)} }
                if let Some(mask)=row.mask {
                    button { class:"icon", aria_label:"Paint mask of {row.name}", disabled: (held).then_some(true), aria_pressed:"{active && mask.painting}",
                        onclick:move |_|{
                            if !active {act.call(LayerEdit::Select);}
                            act.call(LayerEdit::PaintMask(!(active && mask.painting)));
                        }, {icon(Mark::Mask.path(),false,17)} }
                }
                if row.alpha_locked { {icon(Mark::AlphaLock.path(),false,15)} }
                if row.locked { {icon(Mark::Lock.path(),false,15)} }
            }
        }
    }
}
