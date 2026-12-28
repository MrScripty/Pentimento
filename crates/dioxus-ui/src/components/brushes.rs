//! Brush previews come from the rendering engine, including saved strokes.
//! Names, selection and availability follow the latest engine receipt.
use crate::bridge::DioxusBridge;
use dioxus::prelude::*;
use pentimento_frontend_core::pictures::brush_sample;
use pentimento_ipc::{PaintBrushPresetInfo, PaintCommand, SculptCommand, UiToBevy};
use std::sync::Arc;

const CSS: &str = r#"
.brush-grid { display:grid; grid-template-columns:repeat(3,1fr); gap:3px; max-height:214px; overflow-y:auto; }
.brush-grid.sculpt { grid-template-columns:repeat(2,1fr); }
.brush-grid button { color:#aaa; background:#232323; display:flex; flex-direction:column; align-items:center; justify-content:center; font-size:11.5px; height:44px; overflow:hidden; white-space:nowrap; padding:3px 4px; border-radius:3px; }
.brush-grid.sculpt button { height:26px; }
.brush-grid img { width:100%; height:24px; }
.brush-grid button:hover { color:#e2e2e2; outline:1px solid #5a5a5a; }
.brush-grid button[aria-pressed=true] { color:#e2e2e2; border:2px solid #a9bf93; padding:1px 2px; }
"#;

#[component]
fn Stroke(size: ReadSignal<[u32; 2]>, coverage: ReadSignal<Arc<[u8]>>) -> Element {
    let address = use_memo(move || brush_sample(size(), &coverage.read()));
    rsx! { if let Some(src)=address.read().as_deref() {img {src,alt:""}} }
}

type Samples<'a> = ([u32; 2], &'a [(u32, Arc<[u8]>)]);
fn tiles(
    presets: &[PaintBrushPresetInfo],
    samples: Option<Samples>,
    selected: Option<u32>,
    free: bool,
    choose: impl Fn(u32) + Copy + 'static,
) -> Element {
    rsx! {
        div {class:if samples.is_some() {"brush-grid"}else{"brush-grid sculpt"},
            for preset in presets {
                {
                    let id=preset.id;
                    let sample=samples.and_then(|(size,s)|Some((size,s.iter().find(|p|p.0==id)?.1.clone())));
                    rsx!{
                        button { key:"{id}", disabled: (!free).then_some(true), aria_pressed:"{selected==Some(id)}",aria_label:preset.name.as_str(),title:preset.name.as_str(),
                            onclick:move |_| if free {choose(id);},
                            if let Some((size,coverage))=sample {Stroke {size,coverage}}
                            "{preset.name}"
                        }
                    }
                }
            }
        }
    }
}

#[component]
pub(super) fn Brushes(bridge: DioxusBridge, sculpting: bool) -> Element {
    let send = use_callback({
        let bridge = bridge.clone();
        move |command| bridge.send(command)
    });
    let mut entry = use_signal(|| None::<String>);
    let state = bridge.read();
    let saved = &state.saved_brushes;
    let previews = &state.brush_previews;
    let free = !saved.active
        && if sculpting {
            !state.sculpt_locked()
        } else {
            state.paint.as_ref().is_some_and(|p| !p.target.active)
        };
    let can_save = free && saved.available;
    let mut commit = move || {
        if !can_save {
            return;
        }
        let Some(name) = entry()
            .map(|s| s.trim().to_owned())
            .filter(|n| !n.is_empty())
        else {
            return;
        };
        send.call(if sculpting {
            UiToBevy::SculptCommand(SculptCommand::SaveBrushPreset { name })
        } else {
            UiToBevy::PaintCommand(PaintCommand::SaveBrushPreset { name })
        });
        entry.set(None);
    };
    let (own, selected) = if sculpting {
        (&saved.sculpt, saved.selected_sculpt)
    } else {
        (&saved.paint, saved.selected_paint)
    };
    rsx! {
        style{{CSS}}
        if let Some(paint)=state.paint.as_ref().filter(|_|!sculpting) {
            {
                let id=(selected.is_none() && !paint.settings.customized).then_some(paint.settings.preset_id);
                let samples=Some((previews.size,previews.built_in.as_slice()));
                tiles(&paint.presets,samples,id,free,move |preset_id|send.call(UiToBevy::PaintCommand(PaintCommand::SelectBrushPreset{preset_id})))
            }
        }
        if !own.is_empty() {
            {
                let samples=(!sculpting).then_some((previews.size,previews.saved.as_slice()));
                tiles(own,samples,selected,free,move |preset_id|send.call(if sculpting {
                    UiToBevy::SculptCommand(SculptCommand::SelectSavedBrushPreset{preset_id})
                } else {
                    UiToBevy::PaintCommand(PaintCommand::SelectSavedBrushPreset{preset_id})
                }))
            }
        }
        if let Some(name)=entry() {
            div {class:"row",
                input { class:"focus-on-open", aria_label:"Brush name", placeholder:"Name", value:name.as_str(), maxlength:"64",
                    oninput:move |e|entry.set(Some(e.value().chars().take(64).collect())),
                    onkeydown:move |e|{
                        e.stop_propagation();
                        match e.key(){ Key::Enter=>commit(), Key::Escape=>entry.set(None),_=>{} }
                    }
                }
                button { style:"flex:0 0 55px",disabled: (!can_save || name.trim().is_empty()).then_some(true),onclick:move |_|commit(),"Save" }
                button { style:"flex:0 0 25px",aria_label:"Cancel",onclick:move |_|entry.set(None),"×" }
            }
            p {"A saved brush with this name will be replaced."}
        } else {
            button {class:"wide",disabled: (!can_save).then_some(true),
                title:"Keep the brush settings on this computer. Using a name again replaces that brush.",
                onclick:move |_|if can_save {entry.set(Some(String::new()));},"Save this brush" }
        }
        if let Some(text)=&saved.notice {p {role:"status","{text}"}}
    }
}
