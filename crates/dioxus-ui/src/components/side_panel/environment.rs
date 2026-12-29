//! The surroundings, sky, and light scattered in the space in front of the camera.
use super::super::{
    Slider,
    dock::{Check, Group, Menu, Swatch, editor},
    files::Prompts,
};
use crate::bridge::DioxusBridge;
use dioxus::prelude::*;
use pentimento_frontend_core::{
    editor::Action,
    files::FileOperation,
    look::{MEDIUMS, SURROUNDINGS, clock},
};
use pentimento_ipc::{LightingSettings, LookCommand, Medium, Surroundings, SurroundingsKind};

#[component]
pub(super) fn Environment(
    surroundings: ReadSignal<Surroundings>,
    sky: ReadSignal<LightingSettings>,
    panorama: Option<String>,
    ground: bool,
    ready: bool,
    bridge: DioxusBridge,
    send: EventHandler<LookCommand>,
) -> Element {
    let prompts = use_context::<Prompts>();
    let value = surroundings();
    let weather = sky();
    let edit = editor(
        surroundings,
        use_callback(move |next| send.call(LookCommand::SetSurroundings(next))),
    );
    let update_sky = bridge.clone();
    let sun = editor(
        sky,
        use_callback(move |mut next: LightingSettings| {
            next.use_time_of_day = true;
            update_sky.update_lighting(next);
        }),
    );
    let mut kinds = SURROUNDINGS
        .map(|(kind, label)| (kind, label.to_owned()))
        .to_vec();
    if let Some(name) = &panorama {
        kinds.push((SurroundingsKind::Image, format!("Panorama: {name}")));
    }
    let selected = kinds.iter().position(|(kind, _)| *kind == value.kind);
    let names = kinds
        .iter()
        .map(|(_, label)| label.clone())
        .collect::<Vec<_>>();
    rsx! {
        Group { title:"Surroundings",
            Menu { label:"Surroundings", compact:true, names, selected,
                pick:move |i: usize| edit(&|s| s.kind = kinds[i].0) }
            button { class:"wide", disabled: (!ready).then_some(true), onclick:move |_| prompts.run(&bridge, Action::Ask(FileOperation::Surroundings)),
                if panorama.is_some() { "Choose another panorama…" } else { "Choose a panorama…" }
            }
            if value.kind == SurroundingsKind::Sky {
                Slider { label:"Time of day", unit:"h", detail:clock(weather.time_of_day), min:0., max:24., step:0.1,
                    value:weather.time_of_day, on_change:move |v| sun(&|sky| sky.time_of_day = v) }
                Slider { label:"Sun angle", unit:"°", min:0., max:360., step:1., value:weather.azimuth_angle,
                    on_change:move |v| sun(&|sky| sky.azimuth_angle = v) }
                Slider { label:"Clouds", unit:"%", min:0., max:100., step:1., value:weather.cloudiness*100.,
                    on_change:move |v| sun(&|sky| sky.cloudiness = v/100.) }
                Slider { label:"Haze", unit:"%", min:0., max:100., step:1., value:weather.pollution*100.,
                    on_change:move |v| sun(&|sky| sky.pollution = v/100.) }
            } else {
                Slider { label:"Rotation", unit:"°", min:-180., max:180., step:1., value:value.rotation,
                    on_change:move |v| edit(&|s| s.rotation = v) }
                Slider { label:"Brightness", min:0., max:20., power:3., value:value.brightness,
                    on_change:move |v| edit(&|s| s.brightness = v) }
                Check { label:"Show behind the objects", value:value.background,
                    change:move |v| edit(&|s| s.background = v) }
                if value.background {
                    Slider { label:"Blur", min:0., max:1., value:value.blur, on_change:move |v| edit(&|s| s.blur = v) }
                } else {
                    Swatch { label:"Background", color:value.background_color, change:move |v| edit(&|s| s.background_color = v) }
                }
            }
            Check { label:"Ground", value:ground, change:move |visible| send.call(LookCommand::ShowGround { visible }) }
        }
    }
}

#[component]
pub(super) fn Water(medium: Option<Medium>, send: EventHandler<LookCommand>) -> Element {
    let selected = MEDIUMS
        .iter()
        .position(|(kind, _)| *kind == medium.as_ref().map(|m| m.kind));
    rsx! {
        Group { title:"Water and haze",
            Menu { label:"Water and haze", compact:true, names:MEDIUMS.map(|(_,s)| s.to_owned()).to_vec(), selected,
                pick:move |i:usize| send.call(match MEDIUMS[i].0 {
                    Some(kind) => LookCommand::StartMedium(kind),
                    None => LookCommand::SetMedium(None),
                })
            }
            if let Some(m) = medium {
                MediumControls { medium:m, change:move |v| send.call(LookCommand::SetMedium(Some(v))) }
            }
        }
    }
}

#[component]
fn MediumControls(medium: ReadSignal<Medium>, change: EventHandler<Medium>) -> Element {
    let edit = editor(medium, change);
    let m = medium();
    rsx! {
        Slider { label:"Visibility", unit:"m", min:0.1, max:1000., step:0.1, power:4., value:m.visibility,
            on_change:move |v| edit(&|m| m.visibility = v) }
        Slider { label:"Starts at", unit:"m", min:0., max:1000., step:0.1, power:4., value:m.start,
            on_change:move |v| edit(&|m| m.start = v) }
        Swatch { label:"Color that remains", color:m.tint, change:move |v| edit(&|m| m.tint = v) }
        Slider { label:"Scattering", unit:"%", min:0., max:400., step:1., power:2., value:m.scattering*100.,
            on_change:move |v| edit(&|m| m.scattering = v/100.) }
        Check { label:"Light of the surroundings", value:m.color.is_none(),
            change:move |on:bool| edit(&|m| m.color = (!on).then_some(m.tint)) }
        if let Some(color) = m.color {
            Swatch { label:"Its own color", color, change:move |v| edit(&|m| m.color = Some(v)) }
        }
        Slider { label:"Glow toward lights", unit:"%", min:0., max:100., step:1., value:m.glow*100.,
            on_change:move |v| edit(&|m| m.glow = v/100.) }
        Slider { label:"Light shafts", unit:"%", min:0., max:100., step:1., value:m.shafts*100.,
            on_change:move |v| edit(&|m| m.shafts = v/100.) }
        Slider { label:"Particles", unit:"%", min:0., max:100., step:1., value:m.specks*100.,
            on_change:move |v| edit(&|m| m.specks = v/100.) }
        if m.specks > 0. {
            Slider { label:"Particle size", unit:"mm", min:0.1, max:50., step:0.1, power:3., value:m.speck_size,
                on_change:move |v| edit(&|m| m.speck_size = v) }
            Slider { label:"Particle drift", min:0., max:10., step:0.05, power:2., value:m.drift,
                on_change:move |v| edit(&|m| m.drift = v) }
        }
    }
}
