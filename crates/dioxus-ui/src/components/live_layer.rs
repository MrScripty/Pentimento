//! Edit a generated layer or the automatic masks on an ordinary layer.
//! Each event is applied to the latest version of that same object and layer.
use crate::{
    bridge::DioxusBridge,
    components::{
        dock::{Group, Menu},
        graph::Field,
    },
};
use dioxus::prelude::*;
use pentimento_frontend_core::{
    LayerEdit, LayerRow, NativeUiState, layer_command, layer_rows,
    live_layers::EditedGraph,
    material_graph::{Catalog, MaskLayer, ParamValue, with_mask, with_mask_at, with_mask_changed},
};
use std::sync::Arc;

enum Action {
    Open(Option<u32>),
    Add(String),
    Switch(u32),
    Move(u32, usize),
    Delete(u32),
    Set(u32, String, ParamValue),
    Paint,
    Bake,
}

fn edit(
    bridge: &DioxusBridge,
    state: &mut NativeUiState,
    mesh: u32,
    layer: u32,
    action: Action,
) -> Option<u32> {
    let paint = state.paint.as_ref()?;
    let row = layer_rows(state)
        .into_iter()
        .find(|r| r.active && r.id == layer)?;
    if row.locked
        || !paint.on_object()
        || paint.layers_held()
        || paint.target.uv_layers.as_ref()?.receiver != Some(mesh)
    {
        return None;
    }
    let live = &mut state.live;
    let known = live.layer(mesh, layer);
    let current = known.map(|l| l.masks.clone()).unwrap_or_default();
    let catalog = live.catalog.as_ref()?;
    let graph = |mask| EditedGraph { mesh, layer, mask };
    let mut run = None;
    let mut added = None;
    let mut open = None;
    let next = match action {
        Action::Open(mask) => {
            let edited = graph(mask);
            if live.editing() == Some(edited) {
                live.close();
            } else {
                live.open(edited);
            }
            return None;
        }
        Action::Add(kind) => {
            let (masks, id) = with_mask(&current, catalog, &kind)?;
            if masks.last().is_some_and(|m| m.graph.is_some()) {
                open = Some(graph(Some(id)));
            }
            added = Some(id);
            masks
        }
        Action::Switch(id) => with_mask_changed(&current, id, |m| m.on = !m.on),
        Action::Move(id, place) => with_mask_at(&current, id, place),
        Action::Delete(id) => current.iter().filter(|m| m.id != id).cloned().collect(),
        Action::Set(id, key, value) => {
            let mask = current.iter().find(|m| m.id == id)?;
            let info = catalog.mask(&mask.kind)?;
            let first = current.first().is_some_and(|m| m.id == id);
            let setting = catalog.mask_settings(info, first).find(|s| s.key == key)?;
            run = Some(format!("{id}:{key}"));
            with_mask_changed(&current, id, |m| setting.put(&mut m.values, value))
        }
        Action::Paint | Action::Bake => {
            let edit = match action {
                Action::Bake if known.is_some_and(|l| !l.working) => LayerEdit::Bake,
                Action::Paint if row.mask.is_some() => LayerEdit::PaintMask(true),
                Action::Paint => LayerEdit::AddMask,
                _ => return None,
            };
            bridge.paint(layer_command(true, layer, edit)?);
            return None;
        }
    };
    if *current != next {
        live.set_masks(mesh, layer, next, run.as_deref(), bridge.elapsed());
        if let Some(edited) = open {
            live.open(edited);
        }
    }
    added
}

#[component]
pub(super) fn LiveLayer(bridge: DioxusBridge, mesh: u32, row: LayerRow) -> Element {
    let layer = row.id;
    let mut expanded = use_signal(|| None::<u32>);
    let send = use_callback({
        let bridge = bridge.clone();
        move |action: Action| {
            bridge.edit_graphs(|state| {
                if let Some(id) = edit(&bridge, state, mesh, layer, action) {
                    expanded.set(Some(id));
                }
            })
        }
    });
    let state = bridge.read();
    let Some(paint) = &state.paint else {
        return rsx! {};
    };
    let known = state.live.layer(mesh, layer);
    let masks = known.map(|l| l.masks.clone()).unwrap_or_default();
    let filled = row.live.is_some_and(|l| l.filled);
    let title = if filled {
        "Layer material"
    } else {
        "Automatic masks"
    };
    let editing = state.live.editing();
    let open = editing
        == Some(EditedGraph {
            mesh,
            layer,
            mask: None,
        });
    let busy = known.is_some_and(|l| l.working);
    rsx! {
        Group { title:title, open:row.live.is_some(),
            if row.locked {
                p {"Unlock this layer to edit its material and masks."}
            } else if paint.layers_held() {
                p {"Finish the current operation to edit this layer."}
            } else if let Some(catalog)=&state.live.catalog {
                if filled {
                    button { class:if open {"selected wide"} else {"wide"}, disabled: (known.is_none()).then_some(true), aria_pressed:"{open}",
                        onclick:move |_| send.call(Action::Open(None)), "Edit material" }
                }
                if catalog.max_masks.is_none_or(|max|masks.len()<max) {
                    Menu { label:"Add mask", placeholder:"Add mask", compact:true, selected:None,
                        names:catalog.masks.iter().map(|m|m.label.clone()).collect::<Vec<_>>(),
                        pick:{
                            let catalog=catalog.clone();
                            move |i:usize| if let Some(m)=catalog.masks.get(i) { send.call(Action::Add(m.kind.clone())); }
                        }
                    }
                }
                if masks.is_empty() { p { "Without a mask the layer covers the whole object." } }
                for (index,mask) in masks.iter().enumerate().rev() {
                    Mask { key:"{mask.id}", mask:mask.clone(), catalog:catalog.clone(), index, count:masks.len(),
                        expanded, editing:editing.and_then(|e|e.mask)==Some(mask.id), send }
                }
                if filled && !row.mask.is_some_and(|m|m.painting) {
                    button { class:"wide", onclick:move |_|send.call(Action::Paint), "Paint where it shows" }
                }
                if row.live.is_some() {
                    button { class:"wide", disabled: (busy || known.is_none()).then_some(true), title:"Convert the material and masks to editable paint.",
                        onclick:move |_|send.call(Action::Bake), "Bake to paint" }
                }
                if busy { p { role:"status", "Working it out…" } }
            } else {
                p { role:"status", "Waiting for the renderer." }
            }
        }
    }
}

#[component]
fn Mask(
    mask: MaskLayer,
    catalog: Arc<Catalog>,
    index: usize,
    count: usize,
    mut expanded: Signal<Option<u32>>,
    editing: bool,
    send: EventHandler<Action>,
) -> Element {
    let Some(info) = catalog.mask(&mask.kind) else {
        return rsx! {p {role:"alert","Unknown mask {mask.kind}"}};
    };
    let id = mask.id;
    let label = &info.label;
    let open = expanded() == Some(id);
    let toggle = if mask.on { "Turn off" } else { "Turn on" };
    let arrow = if open { "▾" } else { "▸" };
    let tools = [
        ("↑", "Move up", index + 1, index + 1 < count),
        ("↓", "Move down", index.saturating_sub(1), index > 0),
    ];
    rsx! {
        div { class:"row",
            button { style:"flex:0 0 24px", aria_label:"{toggle} {label}", aria_pressed:"{mask.on}",
                onclick:move |_|send.call(Action::Switch(id)), if mask.on {"●"} else {"○"} }
            button { style:"text-align:left;", title:info.hint.as_str(), aria_expanded:"{open}",
                onclick:move |_|expanded.set((!open).then_some(id)),
                onkeydown:move |e| {
                    let to=match e.key() {
                        Key::ArrowUp if index+1<count => index+1,
                        Key::ArrowDown if index>0 => index-1,
                        _=>return
                    };
                    e.prevent_default();
                    e.stop_propagation();
                    send.call(Action::Move(id,to));
                },
                "{arrow} {label}" }
            for (mark,text,to,enabled) in tools {
                button { style:"flex:0 0 23px", disabled: (!enabled).then_some(true), aria_label:"{text} {label}", title:text, onclick:move |_|send.call(Action::Move(id,to)), "{mark}" }
            }
            button { style:"flex:0 0 23px", aria_label:"Delete {label}", title:"Delete mask", onclick:move |_|send.call(Action::Delete(id)), "×" }
        }
        if open {
            div { style:"display:flex;flex-direction:column;gap:5px;padding:7px;background:#252525;",
                if mask.graph.is_some() {
                    button { aria_pressed:"{editing}", class:if editing {"selected"}, onclick:move |_|send.call(Action::Open(Some(id))), "Edit graph" }
                }
                for setting in catalog.mask_settings(info,index==0) {
                    if setting.applies(info.settings.iter().chain(&catalog.mask_shape),&mask.values) {
                        Field { key:"{setting.key}", setting:setting.clone(), value:setting.value(&mask.values),
                            change:{
                                let key=setting.key.clone();
                                move |v|send.call(Action::Set(id,key.clone(),v))
                            } }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pentimento_frontend_core::NativePaintState;
    use pentimento_ipc::{PaintTarget, PaintTargetState, UvLayerInfo, UvLayerState};

    fn painting() -> NativeUiState {
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../tests/ui/fixtures/material-catalog.json"
        ))
        .unwrap();
        let mut state = NativeUiState::default();
        state.live.catalog = Some(Arc::new(
            serde_json::from_value(fixture["catalog"].clone()).unwrap(),
        ));
        state.paint = Some(NativePaintState {
            target: PaintTargetState {
                mode: PaintTarget::DirectUv,
                uv_layers: Some(UvLayerState {
                    receiver: Some(9),
                    layers: vec![UvLayerInfo {
                        id: 1,
                        is_active: true,
                        ..Default::default()
                    }],
                    ..Default::default()
                }),
                ..Default::default()
            },
            ..Default::default()
        });
        state
    }
    #[test]
    fn automatic_masks_follow_active_unlocked_receiver_and_close_removed_graph() {
        let (bridge, _handle) = DioxusBridge::new();
        let mut state = painting();
        let add = |state: &mut NativeUiState, kind: &str| {
            edit(&bridge, state, 9, 1, Action::Add(kind.into()))
        };
        let edges = add(&mut state, "Edges").unwrap();
        let graph = add(&mut state, "Graph").unwrap();
        assert_eq!(state.live.editing().unwrap().mask, Some(graph));
        assert!(state.live.graph().is_some());
        edit(&bridge, &mut state, 9, 1, Action::Move(graph, 0));
        edit(&bridge, &mut state, 9, 1, Action::Switch(edges));
        let masks = &state.live.layer(9, 1).unwrap().masks;
        assert_eq!(masks[0].id, graph);
        assert!(!masks[1].on);
        state.live.take_commands();
        fn layers(state: &mut NativeUiState) -> &mut UvLayerState {
            state
                .paint
                .as_mut()
                .unwrap()
                .target
                .uv_layers
                .as_mut()
                .unwrap()
        }
        layers(&mut state).receiver = Some(17);
        edit(&bridge, &mut state, 9, 1, Action::Delete(graph));
        layers(&mut state).receiver = Some(9);
        layers(&mut state).layers[0].locked = true;
        edit(&bridge, &mut state, 9, 1, Action::Delete(graph));
        layers(&mut state).layers[0].locked = false;
        layers(&mut state).active = true;
        edit(&bridge, &mut state, 9, 1, Action::Delete(graph));
        assert!(state.live.take_commands().is_empty());
        assert!(state.live.graph().is_some());
        layers(&mut state).active = false;
        edit(&bridge, &mut state, 9, 1, Action::Delete(graph));
        assert!(state.live.editing().is_none());
        assert_eq!(state.live.layer(9, 1).unwrap().masks.len(), 1);
    }
}
