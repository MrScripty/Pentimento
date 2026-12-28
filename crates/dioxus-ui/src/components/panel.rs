//! Pieces shared by the painting and sculpting panels.

use dioxus::prelude::*;

use crate::components::{
    Slider,
    dock::{Check, Group, Menu},
};

pub(crate) const PANEL_CSS: &str = r#"
.paint-side-panel {
    width:min(304px,60%);
    background:#303030;
    color:#e2e2e2;
    font-size:13px;
    overflow-y:auto;
    min-height:0;
    flex-shrink:0;
    pointer-events:auto;
    position:relative;
    z-index:10;
}
.paint-side-panel .dock-body { display:block; padding-bottom:6px; }
.paint-side-panel .dock-body > * { margin-bottom:5px; }
.paint-side-panel .dock-body > .row { margin:0 0 5px; }
.paint-side-panel .dock-body > .slider-track { margin-bottom:5px; }
.section { padding:10px; }
.property-group {
    margin-bottom: 16px;
}

.property-group:last-child {
    margin-bottom: 0;
}

.property {
    display: grid;
    grid-template-columns: 92px 1fr 48px;
    align-items: center;
    gap: 8px;
    margin-bottom: 8px;
}

.property:last-child {
    margin-bottom: 0;
}

.property-label {
    font-size: 12px;
    color: rgba(255, 255, 255, 0.6);
}

.property-value {
    font-size: 11px;
    font-family: monospace;
    color: rgba(255, 255, 255, 0.5);
    text-align: right;
}

.color-swatches-row {
    display: flex;
    flex-wrap: wrap;
    gap: 4px;
    margin-top: 8px;
}

.color-swatch-btn {
    width: 20px;
    height: 20px;
    border-radius: 4px;
    border: 1px solid rgba(255, 255, 255, 0.15);
    cursor: pointer;
    padding: 0;
}

.color-swatch-btn:hover {
    border-color: rgba(255, 255, 255, 0.5);
}

.swatches-label {
    font-size:12px;
    color:#a9a9a9;
    margin-top: 8px;
    margin-bottom: 4px;
}
"#;

#[derive(Props, Clone, PartialEq)]
pub(crate) struct SectionProps {
    pub title: String,
    pub children: Element,
}

#[component]
pub(crate) fn Section(props: SectionProps) -> Element {
    rsx! {
        Group { title:props.title, {props.children} }
    }
}

#[derive(Props, Clone, PartialEq)]
pub(crate) struct NumberProps {
    pub label: String,
    pub value: f32,
    pub min: f32,
    pub max: f32,
    #[props(default = 1.0)]
    pub step: f32,
    #[props(default)]
    pub unit: String,
    #[props(default)]
    pub disabled: bool,
    pub on_change: EventHandler<f32>,
}

/// A labelled slider with its value.
#[component]
pub(crate) fn Number(props: NumberProps) -> Element {
    rsx! {
        Slider {
            label:props.label, value:props.value, min:props.min, max:props.max, step:props.step,
            unit:props.unit, disabled:props.disabled, on_change:props.on_change,
        }
    }
}

#[derive(Props, Clone, PartialEq)]
pub(crate) struct PercentProps {
    pub label: String,
    /// A share, where 1 is 100%.
    pub value: f32,
    #[props(default = 0.0)]
    pub min: f32,
    #[props(default = 1.0)]
    pub max: f32,
    #[props(default)]
    pub disabled: bool,
    pub on_change: EventHandler<f32>,
}

#[component]
pub(crate) fn Percent(props: PercentProps) -> Element {
    let on_change = props.on_change;
    rsx! {
        Number {
            label: props.label,
            value: props.value * 100.0,
            min: props.min * 100.0,
            max: props.max * 100.0,
            unit: "%", disabled:props.disabled,
            on_change: move |value: f32| on_change.call(value / 100.0),
        }
    }
}

#[derive(Props, Clone, PartialEq)]
pub(crate) struct ToggleProps {
    pub label: String,
    pub on: bool,
    pub on_change: EventHandler<bool>,
}

#[component]
pub(crate) fn Toggle(props: ToggleProps) -> Element {
    rsx! { Check { label:props.label, value:props.on, change:props.on_change } }
}

#[derive(Props, Clone, PartialEq)]
pub(crate) struct ChoicesProps {
    pub label: String,
    pub options: Vec<String>,
    pub current: Option<usize>,
    pub on_choose: EventHandler<usize>,
}

/// A list that unfolds in place, because Blitz has no native menus.
#[component]
pub(crate) fn Choices(props: ChoicesProps) -> Element {
    rsx! { Menu { label:props.label, names:props.options, selected:props.current, pick:props.on_choose } }
}
