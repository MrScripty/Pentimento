//! Native, keyboard-operable number bars. Measure the pressed control after
//! layout so the same input works after resizing and scrolling.
use super::pointer::{Bounds, PressedBox, use_drag};
use dioxus::prelude::*;
use pentimento_frontend_core::numbers::Range;

#[derive(Props, Clone, PartialEq)]
pub struct SliderProps {
    pub value: f32,
    pub min: f32,
    pub max: f32,
    #[props(default = 0.01)]
    pub step: f32,
    #[props(default = 1.0)]
    pub power: f32,
    #[props(default)]
    pub label: String,
    #[props(default)]
    pub unit: String,
    #[props(default)]
    pub detail: String,
    #[props(default)]
    pub hint: String,
    #[props(default = false)]
    pub compact: bool,
    #[props(default)]
    pub disabled: bool,
    pub on_change: EventHandler<f32>,
}

#[component]
pub fn Slider(props: SliderProps) -> Element {
    let pressed = use_context::<PressedBox>();
    let range = Range::new(props.min, props.max, props.step).power(props.power);
    let percent = range.travel(props.value) * 100.0;
    let value = props.value;
    let on_change = props.on_change;
    let change = use_callback(move |value| {
        if !props.disabled {
            on_change.call(value);
        }
    });
    let mut start = use_signal(|| None::<(Bounds, Range)>);
    let drag = use_drag(move |motion| {
        let capture = *start.peek();
        if let Some((bounds, range)) = capture
            && !motion.release
        {
            change.call(range.at(bounds.at(motion.point)[0]));
        }
        if motion.release {
            start.set(None);
        }
    });
    let mut entry = use_signal(|| None::<String>);
    let mut commit = move || {
        let text = entry.write().take();
        if let Some(number) = text.and_then(|s| range.typed(&s)) {
            change.call(number);
        }
    };
    let label = &props.label;
    let display = format!("{} {}", range.text(value), props.unit);
    let height = if props.compact { 16 } else { 26 };
    rsx! {
        if let Some(typed) = entry() {
            input {
                class: "focus-on-open", disabled: (props.disabled).then_some(true), r#type: "text", aria_label: label.as_str(), value: typed,
                oninput: move |e| entry.set(Some(e.value())),
                onblur: move |_| commit(),
                onkeydown: move |e| {
                    e.stop_propagation();
                    match e.key() {
                        Key::Enter => commit(),
                        Key::Escape => entry.set(None),
                        _ => {}
                    }
                }
            }
        } else {
            button {
                role: "slider", disabled: (props.disabled).then_some(true), class: "slider-track", title: props.hint,
                aria_valuemin: "{range.min}", aria_valuemax: "{range.max}",
                aria_valuenow: "{value}", aria_valuetext: display.as_str(), aria_label: label.as_str(),
                style: "display: flex; align-items: center; justify-content: space-between; position: relative; width: 100%; min-height: {height}px; height: {height}px; background: #232323; color: #e2e2e2; border: none; border-radius: 3px; cursor: ew-resize; padding: 0; font-size: 13px; overflow: hidden;",
                onmousedown: move |e| {
                    if let Some(bounds) = pressed.0.get().filter(|b|b.width>0.) {
                        let x=e.client_coordinates().x;
                        start.set(Some((bounds,range)));
                        drag.start();
                        change.call(range.at(((x-bounds.left)/bounds.width) as f32));
                    }
                },
                ondoubleclick: move |_| entry.set(Some(range.text(value))),
                onkeydown: move |e| {
                    let next = match e.key() {
                        Key::ArrowLeft | Key::ArrowDown => range.nudge(value, -1.0),
                        Key::ArrowRight | Key::ArrowUp => range.nudge(value, 1.0),
                        Key::PageUp => range.nudge(value, 10.0),
                        Key::PageDown => range.nudge(value, -10.0),
                        Key::Home => range.min,
                        Key::End => range.max,
                        Key::Enter => {
                            e.prevent_default();
                            entry.set(Some(range.text(value)));
                            return;
                        }
                        _ => return,
                    };
                    e.prevent_default();
                    e.stop_propagation();
                    change.call(next);
                },
                span { style:"position: absolute; background: #565c51; top: 0; bottom: 0; left: 0; width: {percent}%; pointer-events: none;" }
                if !props.compact {
                    span { style:"position: relative; padding-left: 7px; pointer-events: none;", "{label} {props.detail}" }
                    span { style:"position: relative; padding-right: 7px; pointer-events: none;", "{display}" }
                }
            }
        }
    }
}
