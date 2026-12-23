//! Pieces shared by the painting and sculpting panels.

use dioxus::prelude::*;

use crate::components::{ChoiceButton, Slider};

pub(crate) const PANEL_CSS: &str = r#"
.paint-side-panel {
    /* Normal flow layout - Blitz hit testing doesn't work with position:fixed */
    /* Use flexbox layout from parent to position on right side */
    width: 300px;
    margin: 8px;
    border-radius: 8px;
    overflow-y: auto;
    background: rgba(30, 30, 30, 0.95);
    backdrop-filter: blur(10px);
    border: 1px solid rgba(255, 255, 255, 0.1);
    pointer-events: auto;
    /* position:relative + z-index ensures this is above the keyboard-focus-trap overlay */
    position: relative;
    z-index: 10;
}

.section {
    padding: 16px;
    border-bottom: 1px solid rgba(255, 255, 255, 0.1);
}

.section:last-child {
    border-bottom: none;
}

.section-title {
    font-size: 12px;
    font-weight: 600;
    color: rgba(255, 255, 255, 0.75);
    margin: 0 0 12px 0;
}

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
    font-size: 10px;
    color: rgba(255, 255, 255, 0.35);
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
        section { class: "section",
            h2 { class: "section-title", "{props.title}" }
            {props.children}
        }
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
    pub on_change: EventHandler<f32>,
}

/// A labelled slider with its value.
#[component]
pub(crate) fn Number(props: NumberProps) -> Element {
    let places = if props.step < 0.1 {
        2
    } else {
        usize::from(props.step < 1.0)
    };
    rsx! {
        div { class: "property",
            label { class: "property-label", "{props.label}" }
            Slider {
                value: props.value,
                min: props.min,
                max: props.max,
                step: props.step,
                on_change: props.on_change,
            }
            span { class: "property-value", "{props.value:.places$}{props.unit}" }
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
            unit: "%",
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
    let ToggleProps { on, on_change, .. } = props;
    let state = if on { "on" } else { "off" };
    rsx! {
        ChoiceButton {
            selected: false,
            label: "{props.label}: {state}",
            on_choose: move |_| on_change.call(!on),
        }
    }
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
    let mut open = use_signal(|| false);
    let on_choose = props.on_choose;
    let current = props.current.and_then(|i| props.options.get(i).cloned());
    let current = current.unwrap_or_default();
    rsx! {
        div {
            ChoiceButton {
                selected: false,
                label: "{props.label}: {current}",
                on_choose: move |_| open.toggle(),
            }
            if open() {
                div {
                    for (index, option) in props.options.iter().cloned().enumerate() {
                        ChoiceButton {
                            selected: props.current == Some(index),
                            label: option,
                            on_choose: move |_| {
                                open.set(false);
                                on_choose.call(index);
                            },
                        }
                    }
                }
            }
        }
    }
}

#[derive(Props, Clone, PartialEq)]
pub(crate) struct MirrorProps {
    pub axes: [bool; 3],
    /// A canvas has no depth to mirror across.
    #[props(default)]
    pub flat: bool,
    pub on_change: EventHandler<[bool; 3]>,
}

#[component]
pub(crate) fn Mirror(props: MirrorProps) -> Element {
    let MirrorProps {
        axes,
        flat,
        on_change,
    } = props;
    rsx! {
        for (axis, name) in ["X", "Y", "Z"].into_iter().enumerate().take(if flat { 2 } else { 3 }) {
            Toggle {
                label: "Mirror {name}",
                on: axes[axis],
                on_change: move |on| {
                    let mut axes = axes;
                    axes[axis] = on;
                    on_change.call(axes);
                },
            }
        }
    }
}
