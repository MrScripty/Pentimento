//! Camera and presentation settings. Focal length is a display unit only.
use super::super::{
    Slider,
    dock::{Check, Group, Menu, editor},
    files::Prompts,
};
use crate::bridge::DioxusBridge;
use dioxus::prelude::*;
use pentimento_frontend_core::{
    editor::Action,
    files::FileOperation,
    look::{BOUNCE_HINT, SHADE_QUALITIES, TONES, bounce_notice, field_of_view, focal_length},
};
use pentimento_ipc::{
    AmbientOcclusionSettings, BounceChange, BounceSettings, BounceStatus, LookCommand,
    RenderProfile, Renderer, Turntable, ViewSettings,
};

#[component]
pub(super) fn Camera(
    view: ReadSignal<ViewSettings>,
    picking: bool,
    ao: ReadSignal<AmbientOcclusionSettings>,
    bounce: BounceSettings,
    status: BounceStatus,
    bridge: DioxusBridge,
    send: EventHandler<LookCommand>,
) -> Element {
    let value = view();
    let shade = ao();
    let edit = editor(
        view,
        use_callback(move |v| send.call(LookCommand::SetView(v))),
    );
    let corners = editor(
        ao,
        use_callback(move |v| bridge.update_ambient_occlusion(v)),
    );
    rsx! {
        Group { title: "Camera",
            Slider { label: "Exposure value", unit: "EV", value: value.exposure, min:-2., max:20., step:0.1,
                hint: "A higher value makes a darker picture. Daylight needs about 13, a lit room about 6.",
                on_change: move |v| edit(&|view| view.exposure = v) }
            Menu { label:"Colors", compact:true, names: TONES.map(|(_, name)| name.to_owned()).to_vec(),
                selected: TONES.iter().position(|(tone,_)| *tone == value.tone),
                pick: move |i:usize| edit(&|view| view.tone = TONES[i].0) }
            Slider { label:"Focal length", unit:"mm", value:focal_length(value.field_of_view), min:8., max:270., step:1., power:2.,
                on_change:move |v| edit(&|view| view.field_of_view = field_of_view(v)) }
            Slider { label:"Bloom", value:value.bloom, min:0., max:1., hint:"Glow around bright places",
                on_change:move |v| edit(&|view| view.bloom = v) }
            Check { label:"Depth of field", value:value.depth_of_field,
                change:move |v| edit(&|view| view.depth_of_field = v) }
            if value.depth_of_field {
                Slider { label:"Aperture f/", value:value.aperture, min:0.1, max:32., step:0.1, power:3.,
                    on_change:move |v| edit(&|view| view.aperture = v) }
                div { class:"row",
                    button { onclick:move |_| send.call(LookCommand::PickFocus { active: !picking }),
                        if picking { "Click in the scene…" } else { "Pick focus" } }
                    button { disabled: (value.focus.is_none()).then_some(true), onclick:move |_| edit(&|view| view.focus = None), "Automatic" }
                }
                if let Some(focus) = value.focus {
                    Slider { label:"Focus distance", unit:"m", value:focus, min:0.01, max:200., power:3.,
                        on_change:move |v| edit(&|view| view.focus = Some(v)) }
                }
            }
            Check { label:"Motion blur", value:value.shutter > 0.,
                hint:"What moves while the shutter is open is blurred in traced pictures",
                change:move |v| edit(&|view| view.shutter = if v { 1. / 48. } else { 0. }) }
            if value.shutter > 0. {
                Slider { label:"Shutter", unit:"ms", value:value.shutter * 1000., min:0.1, max:1000., step:0.1, power:3.,
                    on_change:move |v: f32| edit(&|view| view.shutter = v / 1000.) }
            }
            Check { label:"Shade corners", value:shade.enabled, change:move |v| corners(&|ao| ao.enabled = v) }
            if shade.enabled {
                Menu { label:"Quality", compact:true, names:SHADE_QUALITIES.map(str::to_owned).to_vec(),
                    selected:Some(shade.quality_level as usize), pick:move |i| corners(&|ao| ao.quality_level = i as u8) }
                Slider { label:"Thickness", unit:"m", value:shade.constant_object_thickness, min:0.0625, max:4., power:2.,
                    on_change:move |v| corners(&|ao| ao.constant_object_thickness = v) }
            }
            Check {label:"Bounced light",value:bounce.enabled,hint:BOUNCE_HINT,
                change:move |enabled|send.call(LookCommand::AdjustBounce(BounceChange::Enabled(enabled)))}
            if bounce.enabled {
                Slider { label:"Grid resolution",value:bounce.resolution as f32,min:4.,max:40.,step:1.,
                    on_change:move |v:f32|send.call(LookCommand::AdjustBounce(BounceChange::Resolution(v.round() as u32))) }
                Slider { label:"Rays per probe",value:bounce.rays as f32,min:8.,max:256.,step:1.,
                    on_change:move |v:f32|send.call(LookCommand::AdjustBounce(BounceChange::Rays(v.round() as u32))) }
                Slider { label:"Bounce strength",value:bounce.strength,min:0.,max:4.,step:0.01,
                    on_change:move |strength|send.call(LookCommand::AdjustBounce(BounceChange::Strength(strength))) }
                if let Some(text)=bounce_notice(status){div {class:"hint",role:"status","{text}"}}
            }
        }
    }
}

#[component]
pub(super) fn Present(
    bridge: DioxusBridge,
    table: Option<Turntable>,
    output: RenderProfile,
    ready: bool,
    busy: bool,
    send: EventHandler<LookCommand>,
) -> Element {
    let prompts = use_context::<Prompts>();
    let mut local = use_signal(|| Turntable {
        lights: false,
        seconds: 20.,
    });
    let enabled = table.is_some();
    let value = table.unwrap_or_else(|| local());
    let mut update = move |next| {
        local.set(next);
        if enabled {
            send.call(LookCommand::SetTurntable(Some(next)));
        }
    };
    rsx! {
        Group { title:"Present", open:false,
            Check { label:"Turntable", value:enabled,
                change:move |on: bool| send.call(LookCommand::SetTurntable(on.then_some(value))) }
            div { class:"row", span { "What turns" }
                for (lights, name) in [(false,"Camera"), (true,"Lights")] {
                    button { class: if lights == value.lights { "selected" }, aria_pressed:"{lights==value.lights}",
                        onclick:move |_| update(Turntable {lights,..value}), "{name}" }
                }
            }
            Slider { label:"One turn takes", unit:"s", min:2., max:120., step:1., power:2., value:value.seconds,
                on_change:move |seconds| update(Turntable {seconds,..value}) }
            div {class:"row",role:"group",aria_label:"Renderer",
                for (renderer,label) in [(Renderer::Viewport,"Viewport"),(Renderer::PathTracer,"Path tracer")] {
                    button {class:if renderer==output.renderer {"selected"},aria_pressed:"{renderer==output.renderer}",
                        onclick:move |_| send.call(LookCommand::SetRender(RenderProfile{renderer,..output})), "{label}"}
                }
            }
            if output.renderer==Renderer::PathTracer {
                Slider {label:"Samples",min:1.,max:1024.,power:3.,step:1.,value:output.samples as f32,
                    on_change:move |v:f32| send.call(LookCommand::SetRender(RenderProfile{samples:v.round() as u32,..output}))}
                Slider {label:"Bounces",min:0.,max:32.,step:1.,value:output.bounces as f32,
                    on_change:move |v:f32| send.call(LookCommand::SetRender(RenderProfile{bounces:v.round() as u32,..output}))}
                Slider {label:"Seed",min:0.,max:65535.,step:1.,value:output.seed as f32,
                    on_change:move |v:f32| send.call(LookCommand::SetRender(RenderProfile{seed:v.round() as u32,..output}))}
                Check {label:"Noise reduction",value:output.denoise,
                    change:move |denoise: bool| send.call(LookCommand::SetRender(RenderProfile{denoise,..output}))}
            }
            button { class:"wide", disabled: (!ready || busy).then_some(true),
                onclick:move |_| prompts.run(&bridge, Action::Ask(FileOperation::Render)),
                if busy { "Making the picture…" } else { "Save picture…" }
            }
        }
    }
}
