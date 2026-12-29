//! Sculpt brush, protected areas, levels, whole-object filters and display.
use super::{
    brushes::Brushes,
    dock::{Check, Group, Menu},
    height::PaintedHeight,
    panel::{PANEL_CSS, Percent},
    sculpt_rebuild::Rebuild,
    workspace::icon,
};
use crate::bridge::DioxusBridge;
use dioxus::prelude::*;
use pentimento_frontend_core::{
    icons::Mark,
    numbers::grouped,
    sculpt::{FALLOFFS, FILTERS, SHADINGS, Sculpt, mask_actions},
};
use pentimento_ipc::{
    SculptAlpha, SculptCommand, SculptLevelChange, SculptLevels, SculptOperation, UiToBevy,
};

const CSS: &str = r#"
.sculpt-dock .segments { display:flex; background:#232323; border-radius:3px; height:26px; }
.sculpt-dock .segments button { display:flex; align-items:center; justify-content:center; background:transparent; color:#aaa; padding:0; min-width:0; }
.sculpt-dock .segments button.selected {background:#a9bf93;color:#161a13;}
.sculpt-dock .segments button:hover:not(.selected) {background:#444;}
.sculpt-dock .segments button:disabled {opacity:0.55;}
.sculpt-dock .beside { display:flex; align-items:center; gap:5px; }
.sculpt-dock .beside > :first-child {flex:1;min-width:0;margin:0;}
.sculpt-dock .beside > button:not(:first-child) {flex:none;min-width:64px;white-space:nowrap;}
.sculpt-dock .beside .row {margin:0;}
.sculpt-dock .level {display:flex;flex:1;flex-direction:column;align-items:center;line-height:17px;}
.sculpt-dock .level small {color:#aaa;font-size:13px;}
.sculpt-dock .level-action {display:flex;justify-content:center;align-items:center;width:36px;height:36px;flex:none;}
.sculpt-dock .mask-actions {display:grid;grid-template-columns:repeat(3,1fr);gap:3px;}
.sculpt-dock .subhead {margin:8px 0 5px;color:#aaa;}
.sculpt-dock .dock-body > p {line-height:15px;}
.sculpt-dock .dock-body {padding-bottom:6px;}
.sculpt-dock .dock-body > .row {margin:0 0 5px;}
"#;

#[component]
fn Levels(
    levels: SculptLevels,
    faces: usize,
    free: bool,
    send: EventHandler<SculptCommand>,
) -> Element {
    use SculptLevelChange::*;
    let change = move |change| {
        if free {
            send.call(SculptCommand::Level { change });
        }
    };
    let lower = levels.current > 1;
    let higher = levels.current < levels.total;
    let note = if levels.exist() {
        format!("{} of {}", levels.current, levels.total)
    } else {
        String::new()
    };
    let add = if levels.exist() {
        format!("Add level {}", u64::from(levels.total) + 1)
    } else {
        "Add a level".into()
    };
    let next = grouped(levels.next_faces as u64);
    rsx! {
        Group {title:"Levels",note,
            if levels.exist(){
                div {class:"row",
                    button {class:"level-action", disabled: (!free || !lower).then_some(true),aria_label:"Lower level",title:"Lower level (Page Down)",
                        onclick:move |_| if lower {change(Show{level:levels.current-1});}, {icon(Mark::Down.path(),false,17)} }
                    div {class:"level",span {"Level {levels.current}"} small {"{grouped(faces as u64)} faces"}}
                    button {class:"level-action", disabled: (!free || !higher).then_some(true),aria_label:"Higher level",title:"Higher level (Page Up)",
                        onclick:move |_| if higher {change(Show{level:levels.current+1});}, {icon(Mark::Up.path(),false,17)} }
                }
            }else{
                p {"Levels let you change large forms later, while the fine detail moves along."}
            }
            button {class:"wide", disabled: (!free || !levels.can_add()).then_some(true), onclick:move |_| if levels.can_add(){change(Add);},"{add} with {next} faces"}
            if !levels.can_add(){
                p {"The free memory is enough for {grouped(levels.max_faces as u64)} faces at most. Close other programs or reduce the faces first."}
            }
            if levels.exist(){
                div{class:"row",
                    if lower{ button{ disabled: (!free).then_some(true),title:"The shown level becomes the lowest.", onclick:move |_|change(DeleteLower),"Delete lower"} }
                    if higher{ button{ disabled: (!free).then_some(true),title:"The shown level becomes the highest. The finer detail is lost.", onclick:move |_|change(DeleteHigher),"Delete higher"} }
                }
            }
        }
    }
}

#[component]
pub fn SculptSidePanel(bridge: DioxusBridge) -> Element {
    let send = use_callback({
        let bridge = bridge.clone();
        move |command| bridge.sculpt(command)
    });
    let mut options = use_context::<Signal<Sculpt>>();
    let state = bridge.read();
    let Some(brush) = &state.sculpt else {
        let message = if state.sculpt_received {
            "This build has no sculpting engine."
        } else {
            "Waiting for sculpt settings…"
        };
        return rsx! {style{{PANEL_CSS}} aside{class:"paint-side-panel panel",section{class:"section","{message}"}}};
    };
    let free = !state.sculpt_locked();
    let current = options();
    let mesh = state.sculpt_mesh.as_ref();
    let masked = mesh.is_some_and(|m| m.masked);
    let reliefs = state
        .catalog
        .sculpt_alphas
        .iter()
        .map(|a| {
            (
                a.alpha,
                match a.alpha {
                    SculptAlpha::None => "No relief".to_string(),
                    _ => format!("{} relief", a.label),
                },
            )
        })
        .collect::<Vec<_>>();
    let (size, strength) = (brush.pressure_size, brush.pressure_strength);
    let operate = move |operation| {
        if free {
            send.call(SculptCommand::Operation { operation });
        }
    };
    rsx! {
        style{{PANEL_CSS}{CSS}}
        aside { class:"paint-side-panel panel sculpt-dock",
            if let Some(message)=&state.error {p {class:"section swatches-label",role:"alert","{message}"}}
            Group {title:"Brush",
                div {class:"segments",role:"group",aria_label:"Falloff",
                    for (falloff,label,path) in FALLOFFS {
                        {
                            let on=falloff==brush.falloff;
                            let ink=if on{"#161a13"}else{"#aaa"};
                            rsx! {
                                button { disabled: (!free).then_some(true), class:if on{"selected"},aria_label:label,aria_pressed:"{on}",title:label,
                                    onclick:move |_| if free {send.call(SculptCommand::SetFalloff{falloff});},
                                    svg {width:"30",height:"20",view_box:"0 0 30 20","aria-hidden":"true",
                                        path {d:path,stroke:ink,stroke_width:"1.5",fill:"none"}
                                    }
                                }
                            }
                        }
                    }
                }
                Percent {label:"Hardness",disabled:!free,value:brush.hardness,on_change:move |hardness|send.call(SculptCommand::SetHardness{hardness})}
                Percent {label:"Spacing",disabled:!free,value:brush.spacing,min:0.01,on_change:move |spacing|send.call(SculptCommand::SetSpacing{spacing})}
                Menu {label:"Relief",compact:true,disabled:!free,
                    selected:reliefs.iter().position(|(a,_)|*a==brush.alpha),
                    names:reliefs.iter().map(|(_,label)|label.clone()).collect::<Vec<_>>(),
                    pick:move |i:usize| if let Some((alpha,_))=reliefs.get(i){send.call(SculptCommand::SetAlpha{alpha:*alpha});}}
                Check {label:"Only the side facing me",disabled:!free,value:brush.front_faces_only,hint:"Leaves the back of thin parts alone.",change:move |enabled|send.call(SculptCommand::SetFrontFacesOnly{enabled})}
                Check {label:"Pen pressure changes size",disabled:!free,value:size,change:move |size|send.call(SculptCommand::SetPressure{size,strength})}
                Check {label:"Pen pressure changes strength",disabled:!free,value:strength,change:move |strength|send.call(SculptCommand::SetPressure{size,strength})}
                button {class:"wide",disabled: (!free).then_some(true),onclick:move |_|if free{send.call(SculptCommand::ResetTool);},"Reset this tool"}
                Brushes {bridge:bridge.clone(),sculpting:true}
            }
            if let Some(mesh)=mesh { Levels {levels:mesh.levels,faces:mesh.faces,free,send} }
            Rebuild {mesh:state.sculpt_mesh.clone(),detail:brush.detail,free,notice:state.sculpt_history.notice.clone(),send}
            Group {title:"Mask",note:if masked{"part of the object is protected"}else{""},
                div {class:"mask-actions",
                    for (label,available,operation) in mask_actions(masked){
                        button {disabled: (!free || !available).then_some(true),onclick:move |_|if available {operate(operation);},"{label}"}
                    }
                }
            }
            Group {title:"Whole object",
                Menu {label:"Filter",compact:true,disabled:!free,names:FILTERS.map(|(_,s)|s.into()).to_vec(),
                    selected:FILTERS.iter().position(|(filter,_)|*filter==current.filter),
                    pick:move |i:usize| options.write().filter=FILTERS[i].0}
                div {class:"beside",
                    Percent {label:"Amount",value:current.amount,disabled:!free,on_change:move |amount|options.write().amount=amount}
                    button {disabled: (!free).then_some(true),onclick:move |_|operate(SculptOperation::Filter{filter:current.filter,amount:current.amount}),"Apply"}
                }
                p {"Masked areas stay as they are."}
            }
            Group {title:"Display",
                Menu {label:"Shading",compact:true,names:SHADINGS.map(|(_,s)|s.into()).to_vec(),
                    selected:SHADINGS.iter().position(|(s,_)|*s==brush.shading),
                    pick:move |i:usize|send.call(SculptCommand::SetShading{shading:SHADINGS[i].0})}
                Check {label:"Show edges",value:brush.wireframe,change:move |visible|send.call(SculptCommand::SetWireframe{visible})}
                Check {label:"Show painted height",value:brush.painted_height,
                    hint:"Strokes work on the geometry below the painted height.",
                    change:move |visible|send.call(SculptCommand::SetPaintedHeight{visible})}
            }
            if let Some(info)=state.painted_height.as_ref().filter(|h|h.painted){
                PaintedHeight {key:"{info.object}",object:info.clone(),disabled:!free,
                    send:{let bridge=bridge.clone();move |c|bridge.send(UiToBevy::PaintedHeight(c))}}
            }
        }
    }
}
