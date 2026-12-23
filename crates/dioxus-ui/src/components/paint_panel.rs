//! Painting panel: tools, color, brushes, layers and work on whole layers.

use dioxus::prelude::*;
use pentimento_frontend_core::NativePaintState;
use pentimento_ipc::{
    ColorSampleSource, PAINT_TEXTURE_SIZES, PaintCommand, PaintDynamics, PaintFillArea,
    PaintFillSettings, PaintFilter, PaintMaterial, PaintOperation, PaintTarget, PaintTip,
    PaintTool, SurfaceMaskKind, SurfaceMaskSettings, UvLayerBlendMode,
};

use crate::bridge::DioxusBridge;
use crate::components::ChoiceButton;
use crate::components::color_picker::ColorPicker;
use crate::components::layers_panel::LayersPanel;
use crate::components::panel::{Choices, Mirror, Number, PANEL_CSS, Percent, Section, Toggle};

#[derive(Props, Clone, PartialEq)]
pub struct PaintSidePanelProps {
    pub bridge: DioxusBridge,
}

#[component]
pub fn PaintSidePanel(props: PaintSidePanelProps) -> Element {
    // The backend owns brush settings; shortcuts and presets change them too.
    let state = props.bridge.get_shared_state();
    let bridge = props.bridge.clone();
    let Some(paint) = state.paint.clone() else {
        return rsx! {
            style { {PANEL_CSS} }
            aside { class: "paint-side-panel panel",
                section { class: "section", "Waiting for paint settings…" }
            }
        };
    };
    let settings = paint.settings.clone();
    let send = use_callback(move |command: PaintCommand| bridge.paint(command));
    let saved = state.saved_brushes.clone();
    rsx! {
        style { {PANEL_CSS} }
        aside { class: "paint-side-panel panel",
            Section { title: "Paint on",
                for (target, label) in [(PaintTarget::DirectUv, "3D surface"), (PaintTarget::Canvas, "Canvas")] {
                    ChoiceButton {
                        selected: paint.target.mode == target,
                        label,
                        on_choose: move |_| send(PaintCommand::SetTarget { target }),
                    }
                }
                ChoiceButton { selected: false, label: "Undo", on_choose: move |_| send(PaintCommand::Undo) }
                ChoiceButton { selected: false, label: "Redo", on_choose: move |_| send(PaintCommand::Redo) }
                for message in [paint.target.notice.clone(), state.error.clone()].into_iter().flatten() {
                    p { class: "swatches-label", "{message}" }
                }
            }
            Section { title: "Tools",
                for tool in PaintTool::STRIP {
                    ChoiceButton {
                        selected: settings.tools.tool == tool,
                        label: tool.info().label,
                        title: tool.info().hint,
                        on_choose: move |_| send(PaintCommand::SelectTool { tool }),
                    }
                }
                ToolOptions { paint: paint.clone(), source: state.color_sampling.source, send }
            }
            Section { title: "Color",
                ColorPicker {
                    color: settings.color,
                    on_change: move |color| send(PaintCommand::SetBrushColor { color }),
                }
                ChoiceButton { selected: false, label: "Swap colors", on_choose: move |_| send(PaintCommand::SwapColors) }
                if paint.paints_mask() {
                    p { class: "swatches-label", "You are painting a mask: white shows the layer, black hides it." }
                }
            }
            Section { title: "Brushes",
                for preset in paint.presets.clone() {
                    ChoiceButton {
                        selected: saved.selected_paint.is_none() && !settings.customized && settings.preset_id == preset.id,
                        label: preset.name,
                        on_choose: move |_| send(PaintCommand::SelectBrushPreset { preset_id: preset.id }),
                    }
                }
                for preset in saved.paint.clone() {
                    ChoiceButton {
                        selected: saved.selected_paint == Some(preset.id),
                        label: preset.name,
                        on_choose: move |_| send(PaintCommand::SelectSavedBrushPreset { preset_id: preset.id }),
                    }
                }
                TipSettings { dynamics: settings.dynamics, hardness: settings.hardness, spacing: settings.spacing, send }
            }
            Section { title: "Layers",
                LayersPanel { bridge: props.bridge.clone() }
            }
            if paint.on_object() {
                Section { title: "Material",
                    Material { material: settings.tools.material, send }
                }
            } else {
                Section { title: "Canvas",
                    ChoiceButton { selected: false, label: "Project onto objects", on_choose: move |_| send(PaintCommand::ProjectToScene) }
                    Toggle {
                        label: "Project while painting",
                        on: state.live_projection,
                        on_change: move |enabled| send(PaintCommand::SetLiveProjection { enabled }),
                    }
                    Toggle {
                        label: "Show canvas",
                        on: paint.source_visible,
                        on_change: move |visible| send(PaintCommand::SetSourceVisible { visible }),
                    }
                }
            }
            Section { title: "Whole layer",
                Operations { on_object: paint.on_object(), send }
            }
        }
    }
}

#[component]
fn ToolOptions(
    paint: NativePaintState,
    source: ColorSampleSource,
    send: Callback<PaintCommand>,
) -> Element {
    let settings = paint.settings.clone();
    let tools = settings.tools.clone();
    let tool = tools.tool;
    let flat = !paint.on_object();
    let fill = tools.fill;
    let set_fill = move |fill: PaintFillSettings| send(PaintCommand::SetFill { fill });
    let areas: Vec<_> = PaintFillArea::ALL
        .into_iter()
        .filter(|a| !flat || a.on_canvas())
        .collect();
    rsx! {
        if tool.is_brush() {
            Number {
                label: "Size",
                value: settings.size,
                min: 1.0,
                max: 200.0,
                unit: if flat { "px" } else { "cm" },
                on_change: move |size| send(PaintCommand::SetBrushSize { size }),
            }
        }
        if tool != PaintTool::Picker {
            Percent {
                label: "Opacity",
                value: settings.opacity,
                on_change: move |opacity| send(PaintCommand::SetBrushOpacity { opacity }),
            }
        }
        if tool.is_brush() {
            Percent {
                label: "Steady",
                value: tools.stabilizer,
                on_change: move |amount| send(PaintCommand::SetStabilizer { amount }),
            }
            Mirror {
                axes: tools.symmetry,
                flat,
                on_change: move |axes| send(PaintCommand::SetSymmetry { axes }),
            }
        }
        if tool == PaintTool::Fill {
            Choices {
                label: "Fill",
                options: areas.iter().map(|a| a.label().to_string()).collect::<Vec<_>>(),
                current: areas.iter().position(|a| *a == fill.area),
                on_choose: move |index: usize| set_fill(PaintFillSettings { area: areas[index], ..fill }),
            }
            Percent {
                label: "Tolerance",
                value: fill.tolerance,
                on_change: move |tolerance| set_fill(PaintFillSettings { tolerance, ..fill }),
            }
            Toggle {
                label: "Judge all layers",
                on: fill.sample_all,
                on_change: move |sample_all| set_fill(PaintFillSettings { sample_all, ..fill }),
            }
        }
        if tool == PaintTool::Gradient {
            Toggle {
                label: "Round",
                on: fill.radial,
                on_change: move |radial| set_fill(PaintFillSettings { radial, ..fill }),
            }
            Toggle {
                label: "Fade out",
                on: fill.fade,
                on_change: move |fade| set_fill(PaintFillSettings { fade, ..fill }),
            }
        }
        if tool == PaintTool::Picker {
            for (choice, label) in [(ColorSampleSource::VisibleLayers, "All layers"), (ColorSampleSource::ActiveLayer, "Active layer")] {
                ChoiceButton {
                    selected: source == choice,
                    label,
                    on_choose: move |_| send(PaintCommand::SetColorSampleSource { source: choice }),
                }
            }
        }
        if tool == PaintTool::Clone && !tools.clone_source {
            p { class: "swatches-label", "Ctrl-click where to copy from." }
        }
        if tool.uses_color() {
            Choices {
                label: "Mix",
                options: UvLayerBlendMode::ALL.map(|m| m.label().to_string()).to_vec(),
                current: UvLayerBlendMode::ALL.iter().position(|m| *m == tools.blend),
                on_choose: move |index: usize| send(PaintCommand::SetBrushBlend { mode: UvLayerBlendMode::ALL[index] }),
            }
        }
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
        Percent { label: "Flow", value: d.flow, min: 0.01, on_change: move |flow| set(PaintDynamics { flow, ..d }) }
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
    }
}

/// Adjustments at a useful fixed strength; the other frontends offer sliders.
const FILTERS: [(&str, PaintFilter); 9] = [
    ("Invert", PaintFilter::Invert),
    (
        "Brighter",
        PaintFilter::BrightnessContrast {
            brightness: 0.1,
            contrast: 0.0,
        },
    ),
    (
        "Darker",
        PaintFilter::BrightnessContrast {
            brightness: -0.1,
            contrast: 0.0,
        },
    ),
    (
        "More contrast",
        PaintFilter::BrightnessContrast {
            brightness: 0.0,
            contrast: 0.2,
        },
    ),
    (
        "More color",
        PaintFilter::HueSaturation {
            hue: 0.0,
            saturation: 0.2,
            lightness: 0.0,
        },
    ),
    (
        "Less color",
        PaintFilter::HueSaturation {
            hue: 0.0,
            saturation: -0.2,
            lightness: 0.0,
        },
    ),
    ("Blur", PaintFilter::Blur { radius: 4.0 }),
    (
        "Sharpen",
        PaintFilter::Sharpen {
            amount: 1.0,
            radius: 2.0,
        },
    ),
    (
        "Add noise",
        PaintFilter::Noise {
            amount: 0.2,
            size: 1.0,
        },
    ),
];

#[component]
fn Operations(on_object: bool, send: Callback<PaintCommand>) -> Element {
    let operate = move |operation: PaintOperation| send(PaintCommand::Operation { operation });
    let shape = |index: usize| SurfaceMaskSettings {
        kind: SurfaceMaskKind::ALL[index],
        ..Default::default()
    };
    let shapes = SurfaceMaskKind::ALL.map(|k| k.label().to_string()).to_vec();
    rsx! {
        ChoiceButton { selected: false, label: "Fill layer", on_choose: move |_| operate(PaintOperation::FillLayer) }
        ChoiceButton { selected: false, label: "Clear layer", on_choose: move |_| operate(PaintOperation::Clear) }
        Choices {
            label: "Adjust",
            options: FILTERS.map(|(name, _)| name.to_string()).to_vec(),
            current: None,
            on_choose: move |index: usize| operate(PaintOperation::Filter { filter: FILTERS[index].1 }),
        }
        if on_object {
            Choices {
                label: "Paint by shape",
                options: shapes.clone(),
                current: None,
                on_choose: move |index| operate(PaintOperation::FillSurface { mask: shape(index) }),
            }
            Choices {
                label: "Mask by shape",
                options: shapes,
                current: None,
                on_choose: move |index| operate(PaintOperation::MaskSurface { mask: shape(index) }),
            }
            Choices {
                label: "Texture size",
                options: PAINT_TEXTURE_SIZES.map(|size| size.to_string()).to_vec(),
                current: None,
                on_choose: move |index: usize| operate(PaintOperation::Resize { size: PAINT_TEXTURE_SIZES[index] }),
            }
        }
    }
}
