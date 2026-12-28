//! Brush detail, rebuilding, and live previews. A preview follows only
//! settings of its own operation. The engine retains the original mesh.
use super::{
    Slider,
    dock::{Check, Group, Menu},
    panel::Percent,
};
use dioxus::prelude::*;
use pentimento_frontend_core::{
    numbers::grouped,
    sculpt::{SIDES, Sculpt},
};
use pentimento_ipc::{
    SculptCommand, SculptDetail, SculptFlowCommand, SculptGuideInfo, SculptMeshInfo,
    SculptOperation, SculptPreviewCommand, SculptPreviewInfo, SculptPreviewStage, SculptRebuild,
};

fn choices(
    group: &'static str,
    labels: &'static [&'static str],
    selected: usize,
    enabled: bool,
    mut choose: impl FnMut(usize) + Copy + 'static,
) -> Element {
    rsx! {
        div { class:"segments",role:"group",aria_label:group,
            for (index,label) in labels.iter().enumerate(){
                button {class:if selected==index{"selected"},disabled: (!enabled).then_some(true),aria_label:*label,aria_pressed:"{selected==index}",
                    onclick:move |_| if enabled && selected!=index {choose(index);}, "{label}"}
            }
        }
    }
}

#[component]
fn Preview(
    info: Option<SculptPreviewInfo>,
    rebuild: SculptRebuild,
    free: bool,
    send: EventHandler<SculptCommand>,
) -> Element {
    let mut options = use_context::<Signal<Sculpt>>();
    let slot = usize::from(matches!(rebuild, SculptRebuild::Reduce { .. }));
    let active = info.is_some();
    let applying = info
        .as_ref()
        .is_some_and(|i| i.stage == SculptPreviewStage::Applying);
    let ask = move |command| send.call(SculptCommand::Preview { command });
    let mut show = move |rebuild| {
        options.write().tried[slot] = Some(rebuild);
        ask(SculptPreviewCommand::Show { rebuild });
    };
    let update = (active && !applying && free).then_some(rebuild);
    use_effect(use_reactive((&update,), move |(update,)| {
        if let Some(rebuild) = update {
            let previous = options.peek().tried[slot];
            if previous != Some(rebuild) {
                show(rebuild);
            }
        }
    }));
    rsx! {
        Check {label:"Live preview",value:active, disabled:!free || applying,
            hint:"Try the settings on the original surface. The object changes when you apply the result.",
            change:move |enabled| if enabled {show(rebuild)} else {ask(SculptPreviewCommand::Cancel)}}
        if let Some(info)=info {
            p {role:"status",
                {match info.stage{
                    SculptPreviewStage::Preparing=>"Preparing the object…",
                    SculptPreviewStage::Refining=>"Working out the faces…",
                    SculptPreviewStage::Ready=>info.text.as_deref().unwrap_or_default(),
                    SculptPreviewStage::Applying=>"Applying…",
                }}
            }
            if info.again {p {"Made from the shape before the last rebuild, which this replaces."}}
            else {p {"Made from the object as it is. It changes only when you apply this."}}
            div {class:"row",
                button {disabled: (!free || applying).then_some(true),onclick:move |_|ask(SculptPreviewCommand::Apply),"Apply this result"}
                button {disabled: (!free).then_some(true),onclick:move |_|ask(SculptPreviewCommand::Cancel),"Back to the original"}
            }
        }
    }
}

#[component]
fn Detail(
    detail: SculptDetail,
    free: bool,
    layered: bool,
    send: EventHandler<SculptCommand>,
) -> Element {
    let set = move |detail| send.call(SculptCommand::SetDetail { detail });
    let selected = match detail {
        _ if layered => 0,
        SculptDetail::Fixed => 0,
        SculptDetail::Screen { .. } => 1,
        SculptDetail::Constant { .. } => 2,
    };
    rsx! {
        div {class:"subhead","Detail added by strokes"}
        {choices("Detail",&["None","By view","By size"],selected,free && !layered,move |index| set(match index{
            0=>SculptDetail::Fixed,
            1=>SculptDetail::default(),
            _=>SculptDetail::Constant{size:0.02},
        }))}
        if layered {
            p {"Strokes only move what is there, so that all levels keep fitting together. Add a level for finer detail."}
        }else if let SculptDetail::Screen{pixels}=detail{
            Slider { label:"Triangle size",value:pixels,unit:"px",min:2.,max:40.,step:0.5,disabled:!free,
                on_change:move |pixels|set(SculptDetail::Screen{pixels})}
        }else if let SculptDetail::Constant{size}=detail{
            Slider { label:"Triangle size",value:size,min:0.001,max:1.,step:0.001,power:3.,disabled:!free,
                on_change:move |size|set(SculptDetail::Constant{size})}
        }
    }
}

const DISTANCE_HINT: &str =
    "Maximum distance from the old surface as a percentage of the longest side of the object.";

#[component]
fn Reduce(
    has_quads: bool,
    preview: Option<SculptPreviewInfo>,
    free: bool,
    send: EventHandler<SculptCommand>,
) -> Element {
    let mut options = use_context::<Signal<Sculpt>>();
    let current = options();
    let goal = current.reduce_goal;
    let rebuild = current.reduction(has_quads);
    let SculptRebuild::Reduce {
        quads,
        ratio,
        deviation,
    } = rebuild
    else {
        unreachable!()
    };
    rsx! {
        {choices("Reduce to",&["Quads","Triangles"],usize::from(!quads),free,move |index|options.write().into_quads=Some(index==0))}
        {choices("Reduce until",&["Share of faces","Distance limit"],usize::from(goal.by_distance),free,
            move |index|options.write().reduce_goal.by_distance=index==1)}
        div {class:"beside",
            if goal.by_distance{
                Slider { label:"Stay within",value:goal.distance,min:0.001,max:5.,step:0.001,power:3.,unit:"%",hint:DISTANCE_HINT,
                    disabled:!free,on_change:move |distance|options.write().reduce_goal.distance=distance}
            }else{
                Percent {label:"Keep",value:ratio,min:0.01,max:0.99,disabled:!free,on_change:move |v|options.write().keep=v}
            }
            if preview.is_none(){
                button {disabled: (!free).then_some(true),onclick:move |_|send.call(SculptCommand::Operation{operation:SculptOperation::Decimate{ratio,quads,deviation}}),"Reduce"}
            }
        }
        Preview {info:preview,rebuild,free,send}
    }
}

#[component]
fn QuadRemesh(
    guides: SculptGuideInfo,
    masked: bool,
    preview: Option<SculptPreviewInfo>,
    free: bool,
    send: EventHandler<SculptCommand>,
) -> Element {
    let mut options = use_context::<Signal<Sculpt>>();
    let current = options();
    let goal = current.flow_goal;
    let settings = goal.flow(current.flow, masked);
    let flow = move |command| {
        if free {
            send.call(SculptCommand::Flow { command });
        }
    };
    let note = match guides.count {
        0 => String::new(),
        1 => "1 guide".into(),
        n => format!("{n} guides"),
    };
    rsx! {
        Group {title:"Quad remesh",note,
            {choices("Decided by",&["Number of quads","Largest distance"],usize::from(goal.by_distance),free,
                move |index|options.write().flow_goal.by_distance=index==1)}
            div {class:"beside",
                if goal.by_distance {
                    Slider {label:"Distance",value:goal.distance,min:0.001,max:5.,step:0.001,power:3.,unit:"%",hint:DISTANCE_HINT,
                        disabled:!free,on_change:move |v|options.write().flow_goal.distance=v}
                }else{
                    Slider {label:"Quads",value:settings.faces as f32,min:50.,max:5_000_000.,step:50.,power:5.,
                        disabled:!free,on_change:move |n|options.write().flow.faces=n as u32}
                }
                if preview.is_none(){
                    button {disabled: (!free).then_some(true),onclick:move |_|flow(SculptFlowCommand::Remesh{settings}),"Remesh to quads"}
                }
            }
            Percent {label:"Follow curvature",value:settings.curvature,disabled:!free,on_change:move |v|options.write().flow.curvature=v}
            if !goal.by_distance{
                Percent {label:"Smaller on bends",value:settings.adapt,disabled:!free,on_change:move |v|options.write().flow.adapt=v}
            }
            if goal.by_distance || settings.adapt>0. {
                Slider {label:"Flat faces up to",value:settings.largest,min:1.,max:30.,step:0.5,unit:"×",disabled:!free,
                    on_change:move |v|options.write().flow.largest=v}
            }
            Check {label:"Keep sharp edges",value:settings.sharp_edges,disabled:!free,
                change:move |v|options.write().flow.sharp_edges=v}
            if settings.sharp_edges {
                Check {label:"Smaller at sharp edges",value:settings.finer_at_edges,disabled:!free,
                    change:move |v|options.write().flow.finer_at_edges=v}
            }
            if masked{
                Check {label:"Smaller on the mask",value:settings.finer_in_mask,disabled:!free,
                    change:move |v|options.write().flow.finer_in_mask=v}
            }
            Preview {info:preview,rebuild:SculptRebuild::Flow{settings},free,send}
            Check {label:"Draw guides",value:guides.drawing,disabled:!free,
                change:move |enabled|flow(SculptFlowCommand::SetDrawing{enabled})}
            if guides.drawing {
                p {"Draw on the object. Ctrl-drag removes lines."}
            }
            if guides.count>0{
                Slider {label:"Guide reach",value:settings.reach,min:0.,max:30.,step:0.5,disabled:!free,
                    on_change:move |v|options.write().flow.reach=v}
                div {class:"row",
                    button {disabled: (!free).then_some(true),onclick:move |_|flow(SculptFlowCommand::RemoveLast),"Remove last guide"}
                    button {disabled: (!free).then_some(true),onclick:move |_|flow(SculptFlowCommand::ClearGuides),"Remove all guides"}
                }
            }
        }
    }
}

#[component]
pub(super) fn Rebuild(
    mesh: Option<SculptMeshInfo>,
    detail: SculptDetail,
    free: bool,
    notice: Option<String>,
    send: EventHandler<SculptCommand>,
) -> Element {
    let mut options = use_context::<Signal<Sculpt>>();
    let current = options();
    let mesh = mesh.as_ref();
    let layered = mesh.is_some_and(|m| m.levels.exist());
    let preview = |reduces| {
        mesh.and_then(|m| m.preview.as_ref())
            .filter(|p| p.reduces == reduces)
            .cloned()
    };
    let operate = move |operation| {
        if free {
            send.call(SculptCommand::Operation { operation });
        }
    };
    let note = mesh.map_or(String::new(), |m| {
        let faces = format!("{} faces", grouped(m.faces as u64));
        if m.quads > 0 {
            format!("{faces}, {} quads", grouped(m.quads as u64))
        } else {
            faces
        }
    });
    rsx! {
        Group {title:"Mesh",note,
            if let Some(status)=mesh.and_then(|m|m.busy.as_ref()){p {role:"status","{status}"}}
            if let Some(message)=notice{p{role:"status","{message}"}}
            Detail {detail,free,layered,send}
            div {class:"subhead","Rebuild"}
            if layered{
                p {"These remove all levels except the shown one. Undo brings them back."}
            }else{
                button {class:"wide",disabled: (!free).then_some(true),onclick:move |_|operate(SculptOperation::Subdivide),
                    "Subdivide" if let Some(m)=mesh {" to {grouped(m.faces as u64 * 4)} faces"}}
            }
            div {class:"beside",
                Slider {label:"Faces",value:current.faces,min:1_000.,max:100_000_000.,step:1_000.,power:5.,disabled:!free,
                    on_change:move |v|options.write().faces=v}
                button {disabled: (!free).then_some(true),onclick:move |_|operate(SculptOperation::Remesh{faces:current.faces as u32}),"Remesh"}
            }
            Reduce {has_quads:mesh.is_some_and(|m|m.quads>0),preview:preview(true),free,send}
            div {class:"beside",
                div {
                    Menu {label:"Side to copy",compact:true,disabled:!free,names:SIDES.map(|(_,s)|s.to_string()).to_vec(),
                        selected:SIDES.iter().position(|(side,_)|*side==current.side),pick:move |i:usize|options.write().side=SIDES[i].0}
                }
                button {disabled: (!free).then_some(true),onclick:move |_|operate(SculptOperation::Symmetrize{axis:current.side.0,positive:current.side.1}),"Mirror"}
            }
            if let Some(outcome)=mesh.and_then(|m|m.outcome.as_ref()){p{role:"status","{outcome}"}}
        }
        QuadRemesh {guides:mesh.map(|m|m.guides).unwrap_or_default(),masked:mesh.is_some_and(|m|m.masked),preview:preview(false),free,send}
    }
}
