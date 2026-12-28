//! Painting panel: tools, color, brushes, layers and work on whole layers.

use dioxus::prelude::*;
use pentimento_frontend_core::NativePaintState;
use pentimento_ipc::{
    ColorSampleSource, PaintCommand, PaintDynamics, PaintFillArea, PaintFillSettings,
    PaintMaterial, PaintTarget, PaintTip, PaintTool, UvLayerCommand,
};

use crate::bridge::DioxusBridge;
use crate::components::color_picker::ColorPicker;
use crate::components::layers_panel::LayersPanel;
use crate::components::panel::{Choices, Number, PANEL_CSS, Percent, Section, Toggle};
use crate::components::{
    Slider,
    dock::{Group, Menu},
    paint_actions::PaintActions,
    workspace::{Mirror, current},
};

#[derive(Props, Clone, PartialEq)]
pub struct PaintSidePanelProps {
    pub bridge: DioxusBridge,
}

#[component]
pub fn PaintSidePanel(props: PaintSidePanelProps) -> Element {
    // The backend owns brush settings; shortcuts and presets change them too.
    let state = props.bridge.read();
    let bridge = props.bridge.clone();
    let send = use_callback(move |command: PaintCommand| bridge.paint(command));
    use_hook(move || {
        send(PaintCommand::UvLayers {
            command: pentimento_ipc::UvLayerCommand::Live {
                command: pentimento_ipc::LiveLayerCommand::ShowMaterials,
            },
        })
    });
    let Some(paint) = &state.paint else {
        return rsx! {
            style { {PANEL_CSS} }
            aside { class: "paint-side-panel panel",
                section { class: "section", "Waiting for paint settings…" }
            }
        };
    };
    let settings = paint.settings.clone();
    rsx! {
        style { {PANEL_CSS} }
        aside { class: "paint-side-panel panel",
            for message in [paint.target.notice.clone(), state.error.clone()].into_iter().flatten() {
                p { class: "section swatches-label", role:"status", "{message}" }
            }
            Group { title:if paint.paints_mask() {"Mask"} else {"Color"},
                ColorPicker {
                    color: settings.color,
                    secondary: settings.tools.secondary,
                    mask: paint.paints_mask(),
                    locked: paint.target.active,
                    send,
                }
            }
            Section { title: "Brushes",
                super::brushes::Brushes {bridge:props.bridge.clone(),sculpting:false}
            }
            Group { title:"Brush settings", open:false,
                TipSettings { dynamics: settings.dynamics, hardness: settings.hardness, spacing: settings.spacing, send }
            }
            if paint.on_object() {
                Group { title: "Material",open:false,
                    Material { material: settings.tools.material, send }
                }
            } else {
                Section { title: "Projection",
                    button { class:"selected wide",disabled: (paint.target.active).then_some(true),onclick:move |_|send(PaintCommand::ProjectToScene),"Project onto objects" }
                    if let Some(object)=paint.target.uv_layers.as_ref() {
                        if object.projection_preview {
                            button {class:"wide",onclick:move |_|send(PaintCommand::CancelUvProjection),"Discard preview"}
                        } else if object.can_undo {
                            button {class:"wide",disabled: (paint.target.active || object.active).then_some(true),
                                onclick:move |_|send(PaintCommand::UvLayers{command:UvLayerCommand::Undo}),"Undo last change on the object"}
                        }
                    }
                    if !paint.target.uv_layers.as_ref().is_some_and(|o|o.conflicted) && !paint.target.active {
                        Toggle {label:"Project while painting",on:state.live_projection,on_change:move |enabled|send(PaintCommand::SetLiveProjection{enabled})}
                    }
                    Toggle {
                        label: "Show canvas",
                        on: paint.source_visible,
                        on_change: move |visible| send(PaintCommand::SetSourceVisible { visible }),
                    }
                    button {class:"wide",disabled: (paint.target.active).then_some(true),onclick:{
                        let bridge=props.bridge.clone();
                        move |_| bridge.add_paint_canvas(None,None)
                    },"New canvas in this view"}
                    p {"Projected paint lands on the active layer of each object the canvas covers."}
                }
            }
            LayersPanel { bridge: props.bridge.clone() }
            if let Some(info)=state.painted_height.as_ref().filter(|h|paint.on_object() && h.painted) {
                super::height::PaintedHeight { key:"{info.object}", object:info.clone(), disabled:paint.target.active,send:{let bridge=props.bridge.clone(); move |command| bridge.send(pentimento_ipc::UiToBevy::PaintedHeight(command))} }
            }
        }
    }
}

#[component]
pub(super) fn PaintOptions(
    paint: NativePaintState,
    source: ColorSampleSource,
    catalog: std::sync::Arc<pentimento_frontend_core::NativeToolCatalog>,
    short: bool,
    send: Callback<PaintCommand>,
) -> Element {
    let settings = paint.settings.clone();
    let tools = settings.tools.clone();
    let tool = tools.tool;
    let flat = !paint.on_object();
    let fill = tools.fill;
    let set_fill = move |fill: PaintFillSettings| send(PaintCommand::SetFill { fill });
    let object = paint.target.uv_layers.as_ref();
    let direct = paint.target.direct_available && !object.is_some_and(|o| o.projection_preview);
    let areas: Vec<_> = catalog
        .fill_areas
        .iter()
        .filter(|a| !flat || a.on_canvas)
        .collect();
    let opacity_label = if tool.is_brush() && !tool.uses_color() && tool != PaintTool::Eraser {
        "Strength"
    } else {
        "Opacity"
    };
    let dynamics = settings.dynamics;
    rsx! {
        div {class:"choice",role:"group",aria_label:"Paint on",
            for (target,label) in [(PaintTarget::DirectUv,"3D surface"),(PaintTarget::Canvas,"Canvas")] {
                button {class:if paint.target.mode==target {"selected"},disabled: (target==PaintTarget::DirectUv && !direct).then_some(true),
                    aria_pressed:"{paint.target.mode==target}",onclick:move |_|send(PaintCommand::SetTarget{target}),"{label}"}
            }
        }
        {current(&catalog.paint_strip(),tool,short)}
        if tool.is_brush() {
            Slider { label:"Size",value:settings.size,min:1.,max:512.,step:if settings.size<10. {0.1} else {1.},power:2.5,
                unit:if flat {"px"} else {"cm"},on_change:move |size|send(PaintCommand::SetBrushSize{size}) }
        }
        if tool!=PaintTool::Picker {
            Percent {label:opacity_label,value:settings.opacity,on_change:move |opacity|send(PaintCommand::SetBrushOpacity{opacity})}
        }
        if tool.is_brush() {
            Percent {label:"Flow",value:dynamics.flow,min:0.01,
                on_change:move |flow|send(PaintCommand::SetDynamics{dynamics:PaintDynamics{flow,..dynamics}})}
        }
        if tool==PaintTool::Fill {
            div { class:"option-select",
                Menu {label:"Fill area",compact:true,names:areas.iter().map(|a|a.label.clone()).collect::<Vec<_>>(),
                    selected:areas.iter().position(|a|a.area==fill.area),pick:{
                        let areas:Vec<_>=areas.iter().map(|a|a.area).collect();
                        move |i:usize|if let Some(&area)=areas.get(i){set_fill(PaintFillSettings{area,..fill});}
                    }}
            }
            if fill.area==PaintFillArea::Similar {
                Percent {label:"Tolerance",value:fill.tolerance,on_change:move |tolerance|set_fill(PaintFillSettings{tolerance,..fill})}
                Toggle {label:"Judge all layers",on:fill.sample_all,on_change:move |sample_all|set_fill(PaintFillSettings{sample_all,..fill})}
            }
        }
        if tool==PaintTool::Gradient {
            div { class:"choice",role:"group",aria_label:"Gradient shape",
                for (radial,label) in [(false,"Straight"),(true,"Round")] {
                    button {class:if radial==fill.radial {"selected"},aria_pressed:"{radial==fill.radial}",onclick:move |_|set_fill(PaintFillSettings{radial,..fill}),"{label}"}
                }
            }
            Toggle {label:"Fade out",on:fill.fade,on_change:move |fade|set_fill(PaintFillSettings{fade,..fill})}
        }
        if tool==PaintTool::Picker {
            div {class:"choice",role:"group",aria_label:"Pick from",
                for (choice,label) in [(ColorSampleSource::VisibleLayers,"All layers"),(ColorSampleSource::ActiveLayer,"Active layer")] {
                    button {class:if source==choice {"selected"},aria_pressed:"{source==choice}",onclick:move |_|send(PaintCommand::SetColorSampleSource{source:choice}),"{label}"}
                }
            }
        }
        if tool.uses_color() {
            div {class:"option-select",
                Menu {label:"Brush blending",compact:true,names:catalog.blend_modes.iter().map(|m|m.label.clone()).collect::<Vec<_>>(),
                    selected:catalog.blend_modes.iter().position(|m|m.mode==tools.blend),pick:{
                        let catalog=catalog.clone();
                        move |i:usize| if let Some(info)=catalog.blend_modes.get(i){send(PaintCommand::SetBrushBlend{mode:info.mode});}
                    }}
            }
        }
        if tool.is_brush() {
            Percent {label:"Steady",value:tools.stabilizer,on_change:move |amount|send(PaintCommand::SetStabilizer{amount})}
            Mirror {axes:tools.symmetry,flat,short,change:move |axes|send(PaintCommand::SetSymmetry{axes})}
        }
        if tool==PaintTool::Clone && !tools.clone_source {span{class:"tool-note","Ctrl-click where to copy from."}}
        span {class:"gap"}
        {rsx!{PaintActions {key:"{flat}",catalog:catalog.clone(),on_object:!flat, finer:object.is_some_and(|o|o.finer_levels),
            size:object.filter(|o|o.enabled).map(|o|o.size),send}}}
    }
}

#[component]
fn TipSettings(
    dynamics: PaintDynamics,
    hardness: f32,
    spacing: f32,
    send: Callback<PaintCommand>,
) -> Element {
    let set = move |dynamics: PaintDynamics| send(PaintCommand::SetDynamics { dynamics });
    let d = dynamics;
    rsx! {
        Choices {
            label: "Tip",
            options: PaintTip::ALL.map(|t| t.name().to_string()).to_vec(),
            current: PaintTip::ALL.iter().position(|t| *t == d.tip),
            on_choose: move |index: usize| set(PaintDynamics { tip: PaintTip::ALL[index], ..d }),
        }
        Percent { label: "Hardness", value: hardness, on_change: move |hardness| send(PaintCommand::SetBrushHardness { hardness }) }
        Percent { label: "Spacing", value: spacing, min: 0.01, on_change: move |spacing| send(PaintCommand::SetBrushSpacing { spacing }) }
        Percent { label: "Roundness", value: d.roundness, min: 0.05, on_change: move |roundness| set(PaintDynamics { roundness, ..d }) }
        Number { label: "Angle", value: d.angle, min: -180.0, max: 180.0, unit: "°", on_change: move |angle| set(PaintDynamics { angle, ..d }) }
        Percent { label: "Scatter", value: d.scatter, max: 4.0, on_change: move |scatter| set(PaintDynamics { scatter, ..d }) }
        Percent { label: "Size jitter", value: d.size_jitter, on_change: move |size_jitter| set(PaintDynamics { size_jitter, ..d }) }
        Percent { label: "Color jitter", value: d.color_jitter, on_change: move |color_jitter| set(PaintDynamics { color_jitter, ..d }) }
        Percent { label: "Grain", value: d.grain, on_change: move |grain| set(PaintDynamics { grain, ..d }) }
        Toggle { label: "Turn with the stroke", on: d.follow_path, on_change: move |follow_path| set(PaintDynamics { follow_path, ..d }) }
        Toggle { label: "Pressure changes size", on: d.pressure_size, on_change: move |pressure_size| set(PaintDynamics { pressure_size, ..d }) }
        Toggle { label: "Pressure changes flow", on: d.pressure_flow, on_change: move |pressure_flow| set(PaintDynamics { pressure_flow, ..d }) }
    }
}

#[component]
fn Material(material: PaintMaterial, send: Callback<PaintCommand>) -> Element {
    let m = material;
    let set = move |material: PaintMaterial| send(PaintCommand::SetMaterial { material });
    rsx! {
        Toggle { label: "Paint color", on: m.color, on_change: move |color| set(PaintMaterial { color, ..m }) }
        Toggle {
            label: "Paint roughness",
            on: m.roughness.is_some(),
            on_change: move |on: bool| set(PaintMaterial { roughness: on.then_some(0.5), ..m }),
        }
        if let Some(value) = m.roughness {
            Percent { label: "Roughness", value, on_change: move |v| set(PaintMaterial { roughness: Some(v), ..m }) }
        }
        Toggle {
            label: "Paint metal",
            on: m.metallic.is_some(),
            on_change: move |on: bool| set(PaintMaterial { metallic: on.then_some(1.0), ..m }),
        }
        if let Some(value) = m.metallic {
            Percent { label: "Metal", value, on_change: move |v| set(PaintMaterial { metallic: Some(v), ..m }) }
        }
        Toggle {label:"Paint height",on:m.height.is_some(),on_change:move |on:bool|set(PaintMaterial{height:on.then_some(0.5),..m})}
        if let Some(height)=m.height {
            Slider {label:"Height",value:height*10.,min:-100.,max:100.,unit:"mm",step:0.1,on_change:move |n|set(PaintMaterial{height:Some(n/10.),..m})}
            div {class:"row",
                for (level,label) in [(false,"Add up"),(true,"Make level")] {
                    button {class:if level==m.level {"selected"},aria_pressed:"{level==m.level}",onclick:move |_|set(PaintMaterial{level,..m}),"{label}"}
                }
            }
            p {"Smudge, Blur, Sharpen and Clone work on height too."}
        }
    }
}
