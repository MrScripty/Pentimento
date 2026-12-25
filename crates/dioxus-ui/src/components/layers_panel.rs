//! Layers panel component - the stack of the canvas or of the painted object

use dioxus::prelude::*;
use pentimento_frontend_core::{LayerEdit, add_layer, add_material, layer_command, layer_rows};
use pentimento_ipc::{PaintCommand, UvLayerBlendMode, UvLayerCommand};

use crate::bridge::DioxusBridge;
use crate::components::ChoiceButton;
use crate::components::panel::{Choices, Percent, Toggle};

const LAYERS_PANEL_CSS: &str = r#"
.layer-list {
    display: flex;
    flex-direction: column;
    gap: 2px;
}

.layer-row {
    display: flex;
    align-items: center;
    gap: 6px;
    padding: 6px 8px;
    border-radius: 4px;
    cursor: pointer;
    background: rgba(255, 255, 255, 0.03);
}

.layer-row:hover {
    background: rgba(255, 255, 255, 0.08);
}

.layer-row-active {
    background: rgba(100, 150, 255, 0.2);
}

.layer-row-active:hover {
    background: rgba(100, 150, 255, 0.25);
}

.layer-visibility {
    width: 20px;
    height: 20px;
    border-radius: 3px;
    border: 1px solid rgba(255, 255, 255, 0.15);
    background: transparent;
    color: rgba(255, 255, 255, 0.6);
    cursor: pointer;
    font-size: 10px;
    display: flex;
    align-items: center;
    justify-content: center;
    padding: 0;
    flex-shrink: 0;
}

.layer-visibility:hover {
    background: rgba(255, 255, 255, 0.1);
}

.layer-visibility-hidden {
    color: rgba(255, 255, 255, 0.2);
}

.layer-name {
    flex: 1;
    font-size: 12px;
    color: rgba(255, 255, 255, 0.8);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
}

.layer-opacity {
    font-size: 10px;
    font-family: monospace;
    color: rgba(255, 255, 255, 0.4);
    flex-shrink: 0;
}

.layers-empty {
    font-size: 11px;
    color: rgba(255, 255, 255, 0.3);
    text-align: center;
    padding: 12px 0;
}
"#;

#[derive(Props, Clone, PartialEq)]
pub struct LayersPanelProps {
    pub bridge: DioxusBridge,
}

#[component]
pub fn LayersPanel(props: LayersPanelProps) -> Element {
    let state = props.bridge.get_shared_state();
    let Some(paint) = &state.paint else {
        return rsx! {};
    };
    let on_object = paint.on_object();
    let bridge = props.bridge.clone();
    let send = use_callback(move |command: PaintCommand| bridge.paint(command));
    let edit = move |id: u32, edit: LayerEdit| {
        if let Some(command) = layer_command(on_object, id, edit) {
            send(command);
        }
    };
    let object = paint.target.uv_layers.as_ref().filter(|_| on_object);
    let receivers = object.map(|o| o.receivers.clone()).unwrap_or_default();
    let materials = if on_object {
        state.live.materials.clone()
    } else {
        Vec::new()
    };
    let rows = layer_rows(&state);
    let count = rows.len();
    let active = rows.iter().position(|row| row.active);
    let active = active.map(|index| (index, rows[index].clone()));
    rsx! {
        style { {LAYERS_PANEL_CSS} }
        if !receivers.is_empty() {
            Choices {
                label: "Object",
                options: receivers.iter().map(|r| r.name.clone()).collect::<Vec<_>>(),
                current: receivers.iter().position(|r| Some(r.mesh_id) == object.and_then(|o| o.receiver)),
                on_choose: move |index: usize| {
                    let mesh_id = receivers[index].mesh_id;
                    send(PaintCommand::UvLayers { command: UvLayerCommand::SelectReceiver { mesh_id } });
                },
            }
        }
        if rows.is_empty() {
            div { class: "layers-empty", "No layers" }
        }
        div { class: "layer-list",
            for row in rows {
                div {
                    class: if row.active { "layer-row layer-row-active" } else { "layer-row" },
                    onclick: move |_| edit(row.id, LayerEdit::Select),
                    button {
                        class: if row.visible { "layer-visibility" } else { "layer-visibility layer-visibility-hidden" },
                        title: if row.visible { "Hide layer" } else { "Show layer" },
                        onclick: move |evt| {
                            evt.stop_propagation();
                            edit(row.id, LayerEdit::Visible(!row.visible));
                        },
                        if row.visible { "V" } else { "H" }
                    }
                    span { class: "layer-name", "{row.name}" }
                    span { class: "layer-opacity", "{row.opacity * 100.0:.0}%" }
                }
            }
        }
        ChoiceButton { selected: false, label: "New layer", on_choose: move |_| send(add_layer(on_object)) }
        if !materials.is_empty() {
            Choices {
                label: "New material layer",
                options: materials.iter().map(|m| m.label.clone()).collect::<Vec<_>>(),
                current: None,
                on_choose: move |index: usize| send(add_material(&materials[index].key)),
            }
        }
        if let Some((index, layer)) = active {
            for (label, change) in [("Duplicate", LayerEdit::Duplicate), ("Merge down", LayerEdit::MergeDown), ("Delete", LayerEdit::Delete)] {
                ChoiceButton { selected: false, label, on_choose: move |_| edit(layer.id, change.clone()) }
            }
            // Rows run from the top, places in the stack from the bottom.
            if index > 0 {
                ChoiceButton { selected: false, label: "Up", on_choose: move |_| edit(layer.id, LayerEdit::MoveTo(count - index)) }
            }
            if index + 1 < count {
                ChoiceButton { selected: false, label: "Down", on_choose: move |_| edit(layer.id, LayerEdit::MoveTo(count - index - 2)) }
            }
            Percent { label: "Opacity", value: layer.opacity, on_change: move |opacity| edit(layer.id, LayerEdit::Opacity(opacity)) }
            Choices {
                label: "Blending",
                options: UvLayerBlendMode::ALL.map(|m| m.label().to_string()).to_vec(),
                current: UvLayerBlendMode::ALL.iter().position(|m| *m == layer.blend),
                on_choose: move |index: usize| edit(layer.id, LayerEdit::Blend(UvLayerBlendMode::ALL[index])),
            }
            Toggle { label: "Lock layer", on: layer.locked, on_change: move |on| edit(layer.id, LayerEdit::Lock(on)) }
            Toggle { label: "Lock transparency", on: layer.alpha_locked, on_change: move |on| edit(layer.id, LayerEdit::AlphaLock(on)) }
            if layer.live.is_some() {
                ChoiceButton { selected: false, label: "Bake to paint", on_choose: move |_| edit(layer.id, LayerEdit::Bake) }
            }
            if let Some(mask) = layer.mask {
                Toggle { label: "Use mask", on: mask.enabled, on_change: move |on| edit(layer.id, LayerEdit::MaskEnabled(on)) }
                Toggle { label: "Paint mask", on: mask.painting, on_change: move |on| edit(layer.id, LayerEdit::PaintMask(on)) }
                ChoiceButton { selected: false, label: "Remove mask", on_choose: move |_| edit(layer.id, LayerEdit::RemoveMask) }
            } else if on_object {
                ChoiceButton { selected: false, label: "Add mask", on_choose: move |_| edit(layer.id, LayerEdit::AddMask) }
            }
        }
    }
}
