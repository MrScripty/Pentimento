//! Base and surface-node properties for the selected object.
use super::super::{
    Slider,
    dock::{Check, Group, Menu, Swatch, editor},
};
use crate::bridge::DioxusBridge;
use dioxus::prelude::*;
use pentimento_ipc::{
    LiveLayerCommand, LookCommand, ObjectMaterial, PaintCommand, SelectedMaterial, UvLayerCommand,
};

#[component]
pub(super) fn Material(
    material: Option<SelectedMaterial>,
    multiple: bool,
    bridge: DioxusBridge,
    send: EventHandler<LookCommand>,
) -> Element {
    rsx! {
        Group { title:"Material",note:material.as_ref().map(|m|m.name.clone()).unwrap_or_default(),
            if let Some(selected) = material {
                Properties { value:selected.material, nodes:selected.surface.is_some(), bridge,
                    change:move |m| send.call(LookCommand::SetMaterial(m)) }
            } else if multiple {
                p { "Select a single object to change its material." }
            } else {
                p { "Select an object to change its material." }
            }
        }
    }
}

#[component]
fn Properties(
    value: ReadSignal<ObjectMaterial>,
    nodes: bool,
    bridge: DioxusBridge,
    change: EventHandler<ObjectMaterial>,
) -> Element {
    let ask = bridge.clone();
    use_hook(move || {
        if ask.read().live.catalog.is_none() {
            ask.paint(PaintCommand::UvLayers {
                command: UvLayerCommand::Live {
                    command: LiveLayerCommand::ShowMaterials,
                },
            });
        }
    });
    let edit = editor(value, change);
    let (open, catalog) = {
        let state = bridge.read();
        (state.surface.shown().is_some(), state.live.catalog.clone())
    };
    let now = value();
    rsx! {
        if nodes {
            p { "Color, roughness and reflections come from nodes." }
            button { class:"wide", disabled: (catalog.is_none()).then_some(true), aria_pressed:"{open}",
                onclick:{
                    let bridge = bridge.clone();
                    move |_| bridge.edit_graphs(|s| if open { s.surface.close(); } else { s.surface.open(); })
                },
                if open { "Close the nodes" } else { "Edit the nodes" }
            }
            button { class:"wide", onclick:{
                let bridge = bridge.clone();
                move |_| bridge.edit_graphs(|s| s.surface.remove())
            }, "Remove the nodes" }
        } else {
            Swatch { label:"Color", color:now.color, change:move |v| edit(&|m| m.color = v) }
            Slider { label:"Metallic", min:0., max:1., value:now.metallic, on_change:move |v| edit(&|m| m.metallic = v) }
            Slider { label:"Roughness", min:0., max:1., value:now.roughness, on_change:move |v| edit(&|m| m.roughness = v) }
            Slider { label:"Reflections", min:0., max:1., value:now.reflectance, on_change:move |v| edit(&|m| m.reflectance = v) }
            if let Some(catalog) = catalog {
                Menu { label:"Make it of nodes", compact:true, placeholder:"Make it of nodes", selected:None,
                    names:catalog.surfaces().map(|s| s.label.clone()).collect::<Vec<_>>(),
                    pick:move |i:usize| {
                        if let Some(node) = catalog.surfaces().nth(i)
                            && let Some(graph) = catalog.from_material(&node.kind, &value()) {
                            bridge.edit_graphs(|s| s.surface.start(&graph));
                        }
                    }
                }
            }
        }
        Slider { label:"Opacity", min:0., max:1., value:now.opacity, on_change:move |v| edit(&|m| m.opacity = v) }
        Slider { label:"Coat", min:0., max:1., value:now.clearcoat, on_change:move |v| edit(&|m| m.clearcoat = v) }
        if now.clearcoat > 0. {
            Slider { label:"Coat roughness", min:0., max:1., value:now.clearcoat_roughness, on_change:move |v| edit(&|m| m.clearcoat_roughness = v) }
        }
        Slider { label:"Glow", min:0., max:1000., step:0.1, power:4., value:now.emissive_strength, on_change:move |v| edit(&|m| m.emissive_strength = v) }
        if now.emissive_strength > 0. {
            Swatch { label:"Glow color", color:now.emissive, change:move |v| edit(&|m| m.emissive = v) }
        }
        Check { label:"Visible from both sides", value:now.double_sided, change:move |v| edit(&|m| m.double_sided = v) }
    }
}
