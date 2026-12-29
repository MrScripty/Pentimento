//! Paint in linear light. The palette, text and hue controls use sRGB.
use super::{
    Slider,
    pointer::{Bounds, PressedBox, use_drag},
    workspace::icon,
};
use dioxus::prelude::*;
use pentimento_frontend_core::{
    colors::{
        ColorField, Hsv, PALETTE, RecentColors, Rgb, from_hsv, hsv_after, mask_brightness,
        opaque_paint, parse_hex, to_hex, to_hsv, to_srgb,
    },
    icons::Mark,
};
use pentimento_ipc::PaintCommand;

pub(crate) const CSS: &str = r#"
.dock-group .pick-field { width:100%; position:relative; padding:0; margin:0 0 6px; border-radius:0; min-height:0; flex:none; display:block; cursor:crosshair; }
.dock-group .pick-field span { pointer-events:none; position:absolute; }
.dock-group .pick-field .cursor { transform:translate(-50%,-50%); border:2px solid white; outline:1px solid black; }
.dock-group .brush-colors { position:relative; width:54px; height:32px; }
.dock-group .brush-colors > * { display:block; position:absolute; border:2px solid #181818; border-radius:2px; padding:0; min-height:0; }
.dock-group .brush-swap { padding:0; display:flex; justify-content:center; align-items:center; width:27px; flex:none; }
.dock-group .pigments { display:grid; grid-template-columns:repeat(9,1fr); gap:2px; margin-top:6px; }
.dock-group .pigments button { height:18px; min-height:18px; padding:0; border-radius:2px; }
.dock-group .pigments button:hover { outline:1px solid #fff; }
.dock-group .row.property-color { margin:0; gap:8px; }
.dock-group .property-color button { background:#232323; display:flex;align-items:center;gap:8px;height:26px;justify-content:flex-start; }
.dock-group .property-color button span { width:28px;height:16px;border-radius:2px;border:1px solid #666; }
.dock-group .property-color input.hex-entry { flex:0 0 72px; }
.dock-group .hex-entry[aria-invalid=true] { border-color:#e89a95; }
"#;

#[component]
pub(super) fn Hex(
    label: String,
    color: Rgb,
    #[props(default = false)] locked: bool,
    change: EventHandler<Rgb>,
) -> Element {
    let mut entry = use_signal(|| None::<String>);
    let mut commit = move || {
        let text = entry.write().take();
        if !locked && let Some(rgb) = text.as_deref().and_then(parse_hex) {
            change.call(rgb);
        }
    };
    let invalid = entry().is_some_and(|s| parse_hex(&s).is_none());
    rsx! {
        input { class:"hex-entry", r#type:"text", aria_label: label, disabled: (locked).then_some(true),
            aria_invalid:"{invalid}", title:"Hex color (#rgb or #rrggbb)",
            value: entry().unwrap_or_else(|| to_hex(color)),
            oninput: move |e| entry.set(Some(e.value())),
            onblur: move |_| commit(),
            onkeydown: move |e| {
                e.stop_propagation();
                match e.key() {
                    Key::Enter if !invalid => commit(),
                    Key::Escape => entry.set(None),
                    _ => {}
                }
            }
        }
    }
}

fn arrows(e: &KeyboardData) -> Option<[f32; 2]> {
    let by = if e.modifiers().shift() { 10. } else { 1. };
    match e.key() {
        Key::ArrowUp => Some([0., by]),
        Key::ArrowDown => Some([0., -by]),
        Key::ArrowRight => Some([by, 0.]),
        Key::ArrowLeft => Some([-by, 0.]),
        _ => None,
    }
}

#[component]
pub(super) fn Field(
    field: ColorField,
    color: Hsv,
    locked: bool,
    change: EventHandler<(Hsv, bool)>,
) -> Element {
    let pressed = use_context::<PressedBox>();
    let mut start = use_signal(|| None::<(Bounds, Hsv)>);
    let drag = use_drag(move |motion| {
        let held = *start.peek();
        if let Some((area, before)) = held
            && !locked
        {
            change.call((field.pick(before, area.at(motion.point)), motion.release));
        }
        if motion.release {
            start.set(None);
        }
    });
    let [h, s, v] = color;
    let hue = field == ColorField::Hue;
    let (label, max, now, desc, style) = if hue {
        (
            "Hue",
            360.,
            h,
            format!("{h:.0} degrees"),
            "height:14px; background:linear-gradient(to right,#f00,#ff0,#0f0,#0ff,#00f,#f0f,#f00);"
                .to_owned(),
        )
    } else {
        let pure = to_hex(from_hsv([h, 1., 1.]));
        (
            "Saturation and brightness",
            100.,
            100. * s,
            format!("Saturation {:.0}%, brightness {:.0}%", 100. * s, 100. * v),
            format!("height:132px; background:linear-gradient(to right,#fff,{pure});"),
        )
    };
    let (x, y, mark) = if hue {
        (h / 3.6, 50., "width:9px;height:18px;border-radius:3px;")
    } else {
        (
            s * 100.,
            (1. - v) * 100.,
            "width:14px;height:14px;border-radius:50%;",
        )
    };
    rsx! {
        button { class:"pick-field", style, disabled: (locked).then_some(true), role:"slider", aria_label:label,
            aria_valuemin:"0", aria_valuemax:"{max}", aria_valuenow:"{now}", aria_valuetext:desc.clone(), title:desc,
            onmousedown:move |e| {
                if !locked && let Some(area)=pressed.0.get() {
                    let p=e.client_coordinates();
                    start.set(Some((area,color)));
                    drag.start();
                    change.call((field.pick(color,area.at([p.x as f32,p.y as f32])),false));
                }
            },
            onkeydown:move |e| {
                if !locked && let Some(step)=arrows(&e) {
                    e.stop_propagation();
                    e.prevent_default();
                    change.call((field.nudge(color,step),false));
                }
            },
            if !hue {
                span { style:"inset:0; background:linear-gradient(to bottom,rgba(0,0,0,0),black);" }
            }
            span { class:"cursor",style:"left:{x}%;top:{y}%;{mark}" }
        }
    }
}

fn display([r, g, b, _]: [f32; 4]) -> Rgb {
    to_srgb([r, g, b])
}

#[component]
pub(super) fn ColorPicker(
    color: [f32; 4],
    secondary: [f32; 4],
    mask: bool,
    locked: bool,
    send: EventHandler<PaintCommand>,
) -> Element {
    let mut recent = use_context::<Signal<RecentColors>>();
    let accepted = display(color);
    let mut hsv = use_signal(|| to_hsv(accepted));
    let current = hsv_after(hsv(), accepted);
    let choose = use_callback(move |(picked, done): (Hsv, bool)| {
        if locked {
            return;
        }
        hsv.set(picked);
        let rgb = from_hsv(picked);
        if done {
            recent.write().remember(&to_hex(rgb));
        }
        if rgb != accepted {
            send.call(opaque_paint(rgb));
        }
    });
    let set_rgb = use_callback(move |rgb: Rgb| {
        if !locked {
            hsv.set(hsv_after(current, rgb));
            recent.write().remember(&to_hex(rgb));
            send.call(opaque_paint(rgb));
        }
    });
    if mask {
        let shade = move |v: f32| {
            if !locked {
                send.call(PaintCommand::SetBrushColor {
                    color: [v, v, v, 1.],
                });
            }
        };
        return rsx! {
            div {class:"row",
                button { disabled: (locked).then_some(true),onclick:move |_| shade(0.), "Hide" }
                button { disabled: (locked).then_some(true),onclick:move |_| shade(1.), "Show" }
            }
            Slider { label:"Shows the layer", value:100.*mask_brightness(color), unit:"%",min:0.,max:100.,step:1.,disabled:locked,on_change:move |value|shade(value*0.01) }
            p {"You are painting the mask of the active layer. Click its mask again to paint color."}
        };
    }
    let front = to_hex(accepted);
    let back = to_hex(display(secondary));
    let swap = move |_| {
        if !locked {
            send.call(PaintCommand::SwapColors);
        }
    };
    let used = recent
        .read()
        .newest()
        .iter()
        .take(9)
        .cloned()
        .collect::<Vec<_>>();
    let colors = PALETTE
        .into_iter()
        .map(|hex| (hex, format!("Use {hex}")))
        .chain(
            used.iter()
                .map(|hex| (hex.as_str(), format!("Use recent {hex}"))),
        );
    rsx! {
        Field { field:ColorField::SaturationBrightness,color:current,locked,change:choose }
        Field { field:ColorField::Hue,color:current,locked,change:choose }
        div {class:"row",
            div {class:"brush-colors",
                button { style:"bottom:0;right:0;width:30px;height:22px;background:{back};",
                    disabled: (locked).then_some(true),aria_label:"Second color {back}. Swap", title:"Swap colors (X)",onclick:swap }
                span { style:"top:0;left:0;width:34px;height:24px;background:{front};",title:"First color {front}" }
            }
            button { class:"brush-swap", disabled: (locked).then_some(true), aria_label:"Swap colors", title:"Swap colors (X). Gradients run from the first color to the second.",
                onclick:swap, {icon(Mark::Swap.path(),false,19)}
            }
            Hex { label:"Hex color", color:accepted, locked, change:set_rgb }
        }
        div {class:"pigments",
            for (hex,name) in colors {
                if let Some(rgb)=parse_hex(hex) {
                    button { style:"background:{hex}", disabled: (locked).then_some(true), title:"{name}", aria_label:"{name}", onclick:move |_| set_rgb(rgb) }
                }
            }
        }
    }
}
