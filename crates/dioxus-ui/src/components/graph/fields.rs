//! Renderer-provided controls shared by material nodes and masks.
use crate::components::{
    Slider,
    dock::{Check, Decimal, Menu, Swatch},
};
use dioxus::prelude::*;
use pentimento_frontend_core::{
    colors::{to_hex, to_linear, to_srgb},
    material_graph::{Control, ParamValue, RampStop, Setting, ramp},
};

#[component]
pub(crate) fn Field(
    setting: Setting,
    value: ParamValue,
    change: EventHandler<ParamValue>,
) -> Element {
    let label = setting.label;
    let hint = setting.hint;
    match (setting.control, value) {
        (
            Control::Number {
                min,
                max,
                step,
                power,
                unit,
                ..
            },
            ParamValue::Number(v),
        ) => rsx! {
            Slider { label, hint, min, max, step, power, unit, value: v,
                on_change: move |n| change.call(ParamValue::Number(n)) }
        },
        (Control::Seed, ParamValue::Number(seed)) => rsx! {
            div { class:"row", title: hint,
                Decimal { label, value:seed, change:move |n:f32| change.call(ParamValue::Number(n.round().clamp(0., 16_777_215.))) }
                button { style:"flex:0 0 28px", aria_label:"Another variation", title:"Another variation",
                    onclick:move |_| change.call(ParamValue::Number((seed + 1.) % 16_777_216.)), "↻" }
            }
        },
        (
            Control::Vector {
                min,
                max,
                step,
                unit,
                ..
            },
            ParamValue::Triple(v),
        ) => rsx! {
            for (index, axis) in ["X", "Y", "Z"].into_iter().enumerate() {
                Slider { label: "{label} {axis}", hint: hint.clone(), min, max, step, unit: unit.clone(), value:v[index],
                    on_change:move |n| {
                        let mut next = v;
                        next[index] = n;
                        change.call(ParamValue::Triple(next));
                    }
                }
            }
        },
        (Control::Toggle { .. }, ParamValue::Toggle(on)) => rsx! {
            Check { label, hint, value:on, change:move |value| change.call(ParamValue::Toggle(value)) }
        },
        (Control::Choice { options, .. }, ParamValue::Choice(selected)) => rsx! {
            Menu { label, names:options.iter().map(|o| o.label.clone()).collect::<Vec<_>>(),
                selected:options.iter().position(|o| o.value == selected),
                pick:move |i:usize| if let Some(o) = options.get(i) { change.call(ParamValue::Choice(o.value.clone())); } }
        },
        (Control::Color { .. }, ParamValue::Triple(color)) => rsx! {
            Swatch { field:true,label, color:to_srgb(color),
                change:move |value| change.call(ParamValue::Triple(to_linear(value))) }
        },
        (Control::Ramp { .. }, ParamValue::Ramp(stops)) => rsx! {
            Gradient { label, stops, change }
        },
        (Control::Surface { label: follows } | Control::Link { label: follows }, _) => rsx! {
            p { title:hint, "{label}   {follows}" }
        },
        _ => rsx! { p { role:"alert", "The value for {label} cannot be displayed." } },
    }
}

#[component]
fn Gradient(
    label: String,
    stops: ReadSignal<Vec<RampStop>>,
    change: EventHandler<ParamValue>,
) -> Element {
    let mut chosen = use_signal(|| 0_usize);
    let list = stops.read();
    let index = chosen().min(list.len().saturating_sub(1));
    let Some(&stop) = list.get(index) else {
        return rsx! { p { role:"alert", "A gradient needs a color." } };
    };
    let gradient = list
        .iter()
        .map(|s| format!("{} {}%", to_hex(to_srgb(s.color)), s.at * 100.))
        .collect::<Vec<_>>()
        .join(",");
    let add = move |at| {
        let (next, i) = ramp::added(&stops.read(), at);
        chosen.set(i);
        change.call(ParamValue::Ramp(next));
    };
    let pressed = use_context::<crate::components::PressedBox>();
    rsx! {
        span { "{label}" }
        button { title:"Add a color at this position", aria_label:"Add a color to {label}",
            style:"background:linear-gradient(90deg, {gradient}); height:22px",
            onclick:move |event| {
                let x = event.client_coordinates().x;
                let place = pressed.0.get().map_or(0.5, |bounds| ((x-bounds.left)/bounds.width.max(1.)).clamp(0.,1.));
                let mut insert = add;
                insert(place as f32);
            }
        }
        div { style:"display:flex; flex-wrap:wrap; gap:3px;",
            for (i, s) in list.iter().enumerate() {
                button { style:format!("background:{};flex:0 0 20px;min-height:18px;border:1px solid {}", to_hex(to_srgb(s.color)), if i==index {"white"} else {"#171717"}),
                    aria_label:"Color {i} at {s.at}", aria_pressed:"{i == index}", onclick: move |_| chosen.set(i) }
            }
        }
        Slider { label:"Position", min:0., max:1., step:0.001, value:stop.at,
            on_change:move |at| change.call(ParamValue::Ramp(ramp::moved(&stops.read(), index, at))) }
        Swatch { field:true,label:"Color", color:to_srgb(stop.color),
            change:move |color| {
                let mut next = stops();
                if let Some(item) = next.get_mut(index) {
                    item.color = to_linear(color);
                    change.call(ParamValue::Ramp(next));
                }
            }
        }
        div { class:"row",
            button { onclick:move |_| {
                let mut insert = add;
                let next = stops.read().get(index + 1).map_or(1., |s| s.at);
                insert((stop.at+next)*0.5);
            }, "Add color" }
            button { disabled: (list.len()<2).then_some(true), onclick:move |_| {
                let mut next=stops();
                if next.len() > 1 && index < next.len() {
                    next.remove(index);
                    chosen.set(index.min(next.len()-1));
                    change.call(ParamValue::Ramp(next));
                }
            }, "Remove color" }
        }
    }
}
