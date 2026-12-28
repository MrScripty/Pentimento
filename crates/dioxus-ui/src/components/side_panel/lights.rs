//! Scene light selection, emission, pattern projection and shadows.
use super::super::{
    Slider,
    dock::{Check, Group, Menu, Swatch, editor},
    files::Prompts,
};
use crate::bridge::DioxusBridge;
use dioxus::prelude::*;
use pentimento_frontend_core::look::{LIGHTS, too_many_shadows};
use pentimento_ipc::{
    LightKind, LightPattern, LightPatternKind, LightSettings, LookCommand, SceneLightInfo,
};

#[component]
pub(super) fn Lights(
    lights: Vec<SceneLightInfo>,
    patterns: bool,
    ready: bool,
    bridge: DioxusBridge,
    send: EventHandler<LookCommand>,
) -> Element {
    let mut add = use_signal(|| false);
    let mut selected = lights.iter().filter(|light| light.selected);
    let single = selected.next().filter(|_| selected.next().is_none());
    let warning = too_many_shadows(&lights);
    let tools = rsx! {
        button { aria_expanded:"{add()}", onclick:move |_| add.toggle(), "Add light  ▾" }
    };
    rsx! {
        Group { title:"Lights", tools,
            if add() {
                div { class:"options",
                    for (kind,label) in LIGHTS {
                        button { onclick:move |_| { add.set(false); send.call(LookCommand::AddLight {kind}); }, "{label}" }
                    }
                }
            }
            if lights.is_empty() {
                p { "The surroundings light the scene. Add lights of your own with \"Add light\"." }
            }
            for info in &lights {
                LightRow { key:"{info.id}", info:info.clone(), send }
            }
            if let Some(info) = single {
                LightControls { key:"settings-{info.id}", id:info.id, light:info.light.clone(),
                    picture:info.picture.clone(), patterns, ready, bridge, send }
                if let Some(text) = warning {
                    p { role:"status", "{text}" }
                }
            }
        }
    }
}

#[component]
fn LightRow(info: SceneLightInfo, send: EventHandler<LookCommand>) -> Element {
    let id = info.id;
    let mut draft = use_signal(|| None::<String>);
    let enabled = info.light.enabled;
    let mut finish = move || {
        if let Some(name) = draft.write().take().filter(|s| !s.trim().is_empty()) {
            send.call(LookCommand::RenameLight { id, name });
        }
    };
    rsx! {
        div { class:"row",
            if let Some(typed) = draft() {
                input { r#type:"text", class:"focus-on-open", value:typed, aria_label:"Name the light",
                    oninput:move |e| draft.set(Some(e.value())), onblur:move |_| finish(),
                    onkeydown:move |e| {
                        e.stop_propagation();
                        match e.key() { Key::Enter => finish(), Key::Escape => draft.set(None), _ => {} }
                    }
                }
            } else {
                button { class: if info.selected { "selected" }, aria_pressed:"{info.selected}", style:"flex: 3;",
                    onclick:move |_| send.call(LookCommand::SelectLight { id }), "{info.name}" }
                button { aria_label:"Rename {info.name}", onclick:{
                    let name = info.name.clone();
                    move |_| draft.set(Some(name.clone()))
                }, "Rename" }
                button { aria_label:"Switch {info.name}", aria_pressed:"{enabled}",
                    onclick:move |_| send.call(LookCommand::SetLight {id, light: LightSettings {enabled:!enabled,..info.light.clone()}}),
                    if enabled { "On" } else { "Off" }
                }
            }
        }
    }
}

#[component]
fn LightControls(
    id: u32,
    light: ReadSignal<LightSettings>,
    picture: Option<String>,
    patterns: bool,
    ready: bool,
    bridge: DioxusBridge,
    send: EventHandler<LookCommand>,
) -> Element {
    let prompts = use_context::<Prompts>();
    let edit = editor(
        light,
        use_callback(move |light| send.call(LookCommand::SetLight { id, light })),
    );
    let now = light();
    let directional = now.kind == LightKind::Directional;
    let mut names = vec![
        "Pattern: none".to_owned(),
        "Pattern: light under water".to_owned(),
    ];
    if let Some(name) = &picture {
        names.push(format!("Pattern: {name}"));
    }
    let kinds = [
        None,
        Some(LightPatternKind::Caustics),
        Some(LightPatternKind::Picture),
    ];
    let index = kinds
        .iter()
        .position(|kind| *kind == now.pattern.as_ref().map(|p| p.kind));
    rsx! {
        Swatch { label:"Color", color:now.color, change: move |v| edit(&|s| s.color = v) }
        Check { label:"Color by temperature", value:now.temperature.is_some(),
            change:move |on:bool| edit(&|s| s.temperature = on.then_some(5000.)) }
        if let Some(kelvin) = now.temperature {
            Slider { label:"Temperature", unit:"K", min:1000., max:20000., step:50., power:2., value:kelvin,
                on_change:move |v| edit(&|s| s.temperature = Some(v)) }
        }
        if directional {
            Slider { label:"Intensity", unit:"lx", min:0., max:200000., step:10., power:3., value:now.intensity,
                on_change:move |v| edit(&|s| s.intensity = v) }
        } else {
            Slider { label:"Intensity", unit:"klm", min:0., max:100000., power:5., value:now.intensity / 1000.,
                on_change:move |v| edit(&|s| s.intensity = v * 1000.) }
        }
        if matches!(now.kind, LightKind::Point | LightKind::Spot) {
            Slider { label:"Size", unit:"m", min:0., max:2., power:2., value:now.radius,
                on_change:move |v| edit(&|s| s.radius = v) }
        }
        if now.kind == LightKind::Area {
            for (side,name) in ["Width","Height"].into_iter().enumerate() {
                Slider { label:name, unit:"m", min:0.01, max:100., power:3., value:now.size[side],
                    on_change:move |v| edit(&|s| s.size[side] = v) }
            }
        }
        if now.kind == LightKind::Spot {
            Slider { label:"Cone", unit:"°", min:1., max:160., step:1., value:now.cone,
                on_change:move |v| edit(&|s| s.cone = v) }
            Slider { label:"Soft edge", min:0., max:1., value:now.blend, on_change:move |v| edit(&|s| s.blend = v) }
        }
        if directional || now.kind == LightKind::Spot {
            if patterns {
                Menu { label:"Pattern", compact:true, names, selected:index, pick:move |i:usize| edit(&|s| {
                    s.pattern = kinds[i].map(|kind| match s.pattern.take() {
                        Some(pattern) => LightPattern {kind, ..pattern},
                        None => LightPattern::new(kind,s.kind),
                    });
                }) }
                button { class:"wide", disabled: (!ready).then_some(true), onclick:move |_| prompts.light_picture(&bridge,id),
                    if picture.is_some() { "Choose another picture…" } else { "Choose a picture…" }
                }
                if let Some(pattern) = now.pattern {
                    Pattern { pattern, directional, change:move |p:LightPattern| edit(&|s| s.pattern = Some(p.clone())) }
                }
            } else {
                p { "Patterns such as light under water need a graphics card that can use many textures at once." }
            }
        }
        Check { label:"Shadows", value:now.shadows, change:move |v| edit(&|s| s.shadows = v) }
    }
}

#[component]
fn Pattern(
    pattern: ReadSignal<LightPattern>,
    directional: bool,
    change: EventHandler<LightPattern>,
) -> Element {
    let edit = editor(pattern, change);
    let p = pattern();
    let net = p.kind == LightPatternKind::Caustics;
    rsx! {
        if directional {
            Slider { label:"Pattern size", unit:"m", min:0.05, max:50., power:3., value:p.size,
                on_change:move |v| edit(&|p| p.size = v) }
        } else {
            Slider { label:"Pattern size", unit:"%", min:5., max:400., step:1., power:2., value:p.size*100.,
                on_change:move |v| edit(&|p| p.size = v/100.) }
        }
        Slider { label:"Pattern strength", unit:"%", min:0., max:100., step:1., value:p.strength*100.,
            on_change:move |v| edit(&|p| p.strength = v/100.) }
        if net {
            Slider { label:"Pattern sharpness", unit:"%", min:0., max:100., step:5., value:p.sharpness*100.,
                on_change:move |v| edit(&|p| p.sharpness = v/100.) }
        }
        Slider { label:"Pattern turn", unit:"°", min:-180., max:180., step:1., value:p.turn,
            on_change:move |v| edit(&|p| p.turn = v) }
        if !net {
            Check { label:"Repeat the picture", value:p.repeat, change:move |v| edit(&|p| p.repeat = v) }
        }
        if net || p.repeat {
            Slider { label:"Pattern drift", min:0., max:10., step:0.05, power:2., value:p.drift,
                on_change:move |v| edit(&|p| p.drift = v) }
        }
    }
}
