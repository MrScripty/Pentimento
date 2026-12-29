//! Form state and curve operations shared with the egui host.
use super::dock::{Decimal, Group, Menu, Text};
use crate::bridge::DioxusBridge;
use crate::components::Slider;
use dioxus::prelude::*;
use pentimento_frontend_core::timeline::{INTERPOLATIONS, TimelineEditor, channels};
use pentimento_ipc::{AnimationEdit, TimelineAction, TimelineState, UiToBevy};

#[component]
pub(super) fn Timeline(bridge: DioxusBridge, state: TimelineState) -> Element {
    let mut editor = use_signal(TimelineEditor::default);
    let mut form = editor();
    form.sync(&state);
    if form != *editor.peek() {
        editor.set(form.clone());
    }
    let id = state.object.clone();
    let send = use_callback(move |action| {
        bridge.send(UiToBevy::Timeline {
            object: id.clone(),
            action,
        })
    });
    let edit = use_callback(move |edit| send(TimelineAction::Edit { edit }));
    let active = form.active(&state);
    let keys = active.map_or(&[][..], |c| c.keys.as_slice());
    let before = keys.iter().copied().rev().find(|s| *s < form.seconds);
    let after = keys.iter().copied().find(|s| *s > form.seconds);
    let end = keys.last().copied().unwrap_or(0.);
    let playing = state.playing;
    let play = if playing { "Pause" } else { "Play" };
    let clip = state.clip.clone();
    let removing = clip.clone();
    let joint = form.add_joint(&state);
    let shape = form.add_shape(&state);
    let root = if state.bones.is_empty() {
        "Add root joint"
    } else {
        "Add child joint"
    };
    let choices = channels(&state, form.joint);
    let clip_index = state
        .clips
        .iter()
        .position(|c| Some(&c.name) == state.clip.as_ref());
    let reported = state.clone();
    let select = use_callback(move |(i, target)| editor.write().select(&reported, i, target));
    let clips = state.clips.clone();
    let seek = use_callback(move |time| send(editor.peek().seek(time)));
    let time_change = state.clone();
    let change_time = use_callback(move |value: f32| {
        let time = value.max(0.);
        editor.write().seconds = time;
        if editor.peek().active(&time_change).is_some() {
            seek(time);
        }
    });
    let channel = choices
        .iter()
        .position(|(target, _)| Some(*target) == form.target);
    let selected_curve = INTERPOLATIONS.iter().position(|(m, _)| *m == form.mode);
    let current = form.joint;
    let target = form.target;
    rsx! {
        Group { title:"Animation", open:false,
            if let Some(reason) = &state.unavailable {
                p { "{reason}" }
            } else {
                if !state.clips.is_empty() {
                    Menu { label:"Clip", placeholder:"Rest pose", names: state.clips.iter().map(|c| c.name.clone()).collect::<Vec<_>>(),
                        selected:clip_index, pick:move |i:usize| send(TimelineAction::Seek { clip:clips[i].name.clone(), seconds:0. }) }
                    if active.is_some() {
                        if end>0. {
                            div { class:"row", "Playhead"
                                Slider { compact:true, label:"Time in seconds", min:0., max:end, step:0.001, value:state.seconds.min(end), on_change:move |t| seek(t) }
                            }
                        }
                        div { class:"row",
                            button { disabled: (before.is_none()).then_some(true), onclick:move |_| if let Some(t)=before { seek(t) }, "Previous key" }
                            button { disabled: (end<=0.).then_some(true), onclick: move |_| send(if playing { TimelineAction::Pause } else {TimelineAction::Play {clip:editor.peek().clip.clone()}}), "{play}" }
                            button { disabled: (after.is_none()).then_some(true), onclick:move |_| if let Some(t)=after { seek(t) }, "Next key" }
                        }
                    }
                }
                if !state.bones.is_empty() {
                    Menu { label:"Joint", names:state.bones.iter().map(|b| b.name.clone()).collect::<Vec<_>>(),
                        selected:Some(current), pick:move |i| select((i,target)) }
                }
                if form.target.is_some() {
                    h3 { "Keyframe" }
                    Text { label:"Clip name", value:form.clip.clone(), change:move |v| editor.write().clip=v }
                    Decimal { label:"Time (s)", value:form.seconds, change:move |t| change_time(t) }
                    Menu { label:"Channel", names:choices.iter().map(|c| c.1.to_owned()).collect::<Vec<_>>(), selected:channel,
                        pick: move |i:usize| select((current,Some(choices[i].0))) }
                    for (i,v) in form.values.iter().enumerate() {
                        Decimal { label:form.channel_label(&state,i), value:*v, change:move |v| if let Some(value)=editor.write().values.get_mut(i) { *value=v; } }
                    }
                    Menu { label:"Interpolation", names:INTERPOLATIONS.iter().map(|m|m.1.to_owned()).collect::<Vec<_>>(),
                        selected:selected_curve, pick:move |i:usize| editor.write().mode=INTERPOLATIONS[i].0 }
                    div { class:"row",
                        button { disabled: (form.clip.trim().is_empty()).then_some(true), onclick: move |_| if let Some(key)=editor.peek().key() { edit(key) }, "Set key" }
                        button { disabled: (!keys.contains(&form.seconds)).then_some(true), onclick: move |_| edit(editor.peek().delete_keys()), "Delete keys" }
                    }
                    div { class:"row",
                        button { disabled: (state.clip.is_none()).then_some(true), onclick: move |_| send(TimelineAction::Rest), "Rest pose" }
                        button { onclick: move |_| edit(AnimationEdit::Freeze), "Freeze pose" }
                    }
                    if state.clip.is_some() {
                        div { class:"row",
                            button { disabled: (form.clip.trim().is_empty() || active.is_some()).then_some(true), onclick: move |_| if let Some(clip)=clip.clone() {
                                edit(AnimationEdit::RenameClip { clip,name:editor.peek().clip.clone() })
                            }, "Rename clip" }
                            button { onclick:move |_| if let Some(clip)=removing.clone() {edit(AnimationEdit::RemoveClip {clip})}, "Delete clip" }
                        }
                    }
                }
                h3 { "Rig and shapes" }
                p { "Use local XYZ in metres. A child takes weight from the selected joint inside the radius." }
                Text { label:"Name", value:form.name.clone(), change:move |v| editor.write().name=v }
                div { class:"row", "Center"
                    for (i,axis) in ["X","Y","Z"].into_iter().enumerate() {
                        Decimal { label:axis, value:form.center[i], change: move |v| editor.write().center[i]=v }
                    }
                }
                Decimal { label:"Radius", value:form.radius, change:move |v| editor.write().radius=v }
                div { class:"row", button { disabled: (form.radius<=0.).then_some(true), onclick:move |_| edit(joint.clone()), "{root}" } }
                div { class:"row", "Offset"
                    for (i,axis) in ["X","Y","Z"].into_iter().enumerate() {
                        Decimal { label:axis, value:form.offset[i], change:move |v| editor.write().offset[i]=v }
                    }
                }
                div { class:"row", button { disabled: (form.radius<=0.).then_some(true), onclick:move |_| edit(shape.clone()), "Add shape key" } }
            }
        }
    }
}
