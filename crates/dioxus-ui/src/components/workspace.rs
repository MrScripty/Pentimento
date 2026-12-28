//! Renderer-supplied tool strip and context-sensitive controls for all edit modes.
use super::{Slider, dock::Check, paint_panel::PaintOptions, panel::Percent};
use crate::{bridge::DioxusBridge, document::WindowSize};
use dioxus::prelude::*;
use pentimento_frontend_core::{
    editor::{history, history_step},
    workspace::{OPTIONS_HEIGHT, STRIP_WIDTH, Tool, directions, narrow, option_width, tool_height},
};
use pentimento_ipc::{
    EditMode, MeshEditCommand, MeshSelectionMode, ModelingCommand, PaintCommand,
    SculptBrushSettings, SculptCommand, SculptTool, SculptToolGroup, UiToBevy,
};

pub(super) fn icon(path: &str, selected: bool, size: usize) -> Element {
    let ink = if selected { "#161a13" } else { "#e2e2e2" };
    rsx! {
        svg { xmlns:"http://www.w3.org/2000/svg", view_box:"0 0 24 24", width:"{size}", height:"{size}", "aria-hidden":"true",
            path { d:path, stroke:ink, stroke_linecap:"round", stroke_linejoin:"round", stroke_width:"1.6", fill:"none" }
        }
    }
}

fn buttons<T: Copy + PartialEq + 'static>(
    tools: &[Tool<T>],
    current: T,
    height: f32,
    locked: bool,
    select: impl Fn(T) + Copy + 'static,
) -> Element {
    rsx! {
        for (i,entry) in tools.iter().enumerate() {
            if i>0 && tools[i-1].group!=entry.group { div { class:"tool-gap" } }
            {
                let choice=entry.tool;
                let on=choice==current;
                let key=entry.key.map_or_else(String::new,|key|format!(" ({key})"));
                rsx! {
                    button { class:if on {"selected"}, disabled: (locked).then_some(true), style:"height:{height}px", aria_pressed:"{on}", aria_label:entry.label,
                        title:"{entry.label}{key}   {entry.hint}", onclick:move |_| if !on && !locked {select(choice);},
                        {icon(entry.icon,on,22)}
                    }
                }
            }
        }
    }
}

#[component]
pub(crate) fn ToolStrip(bridge: DioxusBridge) -> Element {
    let height = tool_height(use_context::<WindowSize>().0.get()[1]);
    let send = use_callback({
        let bridge = bridge.clone();
        move |command| bridge.send(command)
    });
    let state = bridge.read();
    let tools = &state.catalog;
    let choices = match state.edit_mode {
        EditMode::Paint => state.paint.as_ref().map(|p| {
            buttons(
                &tools.paint_strip(),
                p.settings.tools.tool,
                height,
                p.target.active,
                move |tool| send.call(UiToBevy::PaintCommand(PaintCommand::SelectTool { tool })),
            )
        }),
        EditMode::Sculpt => state.sculpt.as_ref().map(|s| {
            buttons(
                &tools.sculpt_strip(),
                s.tool,
                height,
                state.sculpt_locked(),
                move |tool| send.call(UiToBevy::SculptCommand(SculptCommand::SetTool { tool })),
            )
        }),
        EditMode::MeshEdit if state.mesh_edit_active => Some(buttons(
            &tools.modeling_strip(),
            state.mesh_edit_tool,
            height,
            false,
            move |tool| send.call(UiToBevy::MeshEditCommand(MeshEditCommand::SetTool(tool))),
        )),
        _ => None,
    };
    rsx! {
        if let Some(controls)=choices {
            aside { class:"tool-strip panel", style:"width:{STRIP_WIDTH}px", role:"toolbar", aria_label:"Tools", {controls} }
        }
    }
}

pub(super) fn current<T: PartialEq>(tools: &[Tool<T>], active: T, narrow: bool) -> Element {
    let Some(entry) = tools.iter().find(|t| t.tool == active) else {
        return rsx! {};
    };
    rsx! {
        div { class:"current-tool", title:entry.label,
            {icon(entry.icon,false,18)}
            if !narrow {span {style:"min-width:68px","{entry.label}"}}
        }
    }
}

#[component]
pub(super) fn Mirror(
    axes: [bool; 3],
    flat: bool,
    short: bool,
    change: EventHandler<[bool; 3]>,
) -> Element {
    rsx! {
        if !short {span { "Mirror" }}
        div { class:"choice",
            for (i,label) in ["X","Y","Z"].into_iter().take(if flat {2} else {3}).enumerate() {
                button { class:if axes[i] {"selected"}, aria_label:"Mirror {label}", aria_pressed:"{axes[i]}",
                    onclick:move |_|{let mut next=axes;next[i]=!next[i];change.call(next);}, "{label}" }
            }
        }
    }
}

#[component]
pub(crate) fn Options(bridge: DioxusBridge) -> Element {
    let width = use_context::<WindowSize>().0.get()[0];
    let short = narrow(width);
    let slider = option_width(width);
    let send = use_callback({
        let bridge = bridge.clone();
        move |command| bridge.send(command)
    });
    let state = bridge.read();
    let mode = state.edit_mode;
    let locked = match mode {
        EditMode::Paint => state.paint.as_ref().is_none_or(|p| p.target.active),
        EditMode::Sculpt => state.sculpt_locked(),
        _ => false,
    };
    let [undo, redo] = history(&state);
    let selection = state.mesh_selection_mode;
    let model = &state.modeling;
    let choose = [
        (MeshSelectionMode::Vertex, "Vertices"),
        (MeshSelectionMode::Edge, "Edges"),
        (MeshSelectionMode::Face, "Faces"),
    ];
    let disabled = if locked {
        "pointer-events:none;opacity:0.6;"
    } else {
        ""
    };
    rsx! {
        style { {include_str!("workspace.css")} }
        style { {format!(".tool-options .slider-track {{max-width:{slider}px;}} .tool-options .card .slider-track {{max-width:100%;}}")} }
        div { class:"tool-options panel dock-group", style:"height:{OPTIONS_HEIGHT}px;",
            div { style:"display:flex;align-items:center;gap:8px;flex:1;min-width:0;{disabled}",aria_disabled:"{locked}",
                if mode==EditMode::Paint && let Some(paint)=&state.paint {
                    PaintOptions { paint:paint.clone(), source:state.color_sampling.source, catalog:state.catalog.clone(), short,
                        send:move |command|send.call(UiToBevy::PaintCommand(command)) }
                } else if mode==EditMode::Sculpt && let Some(brush)=&state.sculpt {
                    {current(&state.catalog.sculpt_strip(),brush.tool,short)}
                    SculptOptions { brush:brush.clone(), short, moves:state.catalog.sculpt_tools.iter().any(|t| t.tool==brush.tool && t.group==SculptToolGroup::Move),
                        send:move |command|send.call(UiToBevy::SculptCommand(command)) }
                } else if mode==EditMode::MeshEdit && state.mesh_edit_active {
                    {current(&state.catalog.modeling_strip(),state.mesh_edit_tool,short)}
                    div { class:"choice", role:"group", aria_label:"Select",
                        for (target,label) in choose {
                            button { class:if selection==target {"selected"}, aria_pressed:"{selection==target}",
                                onclick:move |_|send.call(UiToBevy::MeshEditCommand(MeshEditCommand::SetSelectionMode(target))), "{label}" }
                        }
                    }
                    Check { label:"See through", hint:"Select what lies behind the surface (Alt Z)", value:model.see_through,
                        change:move |v|send.call(UiToBevy::Modeling(ModelingCommand::SetSeeThrough(v))) }
                    Slider { label:"Soft radius",min:0.,max:10.,power:3.,value:model.soft_radius,
                        on_change:move |v|send.call(UiToBevy::Modeling(ModelingCommand::SetSoftRadius(v))) }
                    if let Some(message)=&model.running { span { class:"tool-note", "{message}" } }
                } else if mode==EditMode::Sculpt && state.sculpt_received {
                    span {role:"alert","This build has no sculpting engine."}
                } else {
                    span { role:"status", "Waiting for the renderer." }
                }
            }
            div { class:"history",
                button { aria_label:"Undo",title:"Undo (Ctrl+Z)",disabled: (locked || !undo).then_some(true),onclick:move |_|if !locked && undo {send.call(history_step(mode,false));},"↶" }
                button { aria_label:"Redo",title:"Redo (Ctrl+Shift+Z)",disabled: (locked || !redo).then_some(true),onclick:move |_|if !locked && redo {send.call(history_step(mode,true));},"↷" }
            }
        }
    }
}

#[component]
fn SculptOptions(
    brush: SculptBrushSettings,
    short: bool,
    moves: bool,
    send: EventHandler<SculptCommand>,
) -> Element {
    rsx! {
        Slider { label:"Radius",value:brush.radius,min:0.01,max:10.,step:0.01,power:3.,
            on_change:move |radius| send.call(SculptCommand::SetRadius{radius}) }
        Percent {label:"Strength",value:brush.strength,on_change:move |strength|send.call(SculptCommand::SetStrength{strength})}
        if !moves && brush.tool!=SculptTool::Mask {
            Percent {label:"Smoothing",value:brush.autosmooth,on_change:move |amount|send.call(SculptCommand::SetAutoSmooth{amount})}
        }
        if let Some(ways)=directions(&brush,moves) {
            div {class:"choice",role:"group",aria_label:"Direction",
                for (subtract,label) in [false,true].into_iter().zip(ways) {
                    button { class:if brush.subtract==subtract {"selected"},aria_pressed:"{brush.subtract==subtract}",title:"Hold Ctrl for the opposite",
                        onclick:move |_|send.call(SculptCommand::SetSubtract{subtract}),"{label}" }
                }
            }
        }
        Percent {label:"Steady",value:brush.stabilizer,on_change:move |amount|send.call(SculptCommand::SetStabilizer{amount})}
        Mirror {axes:brush.symmetry,flat:false,short,change:move |axes|send.call(SculptCommand::SetSymmetry{axes})}
        span {class:"gap"}
        if !short {span {class:"tool-note","Shift smooths, Ctrl reverses"}}
    }
}
