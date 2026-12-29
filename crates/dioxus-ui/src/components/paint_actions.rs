//! Whole-layer work. Numeric ranges and construction of the final renderer
//! command are shared with egui, including the height adjustments.
use super::{
    Slider,
    dock::{Check, Menu},
    panel::Percent,
};
use dioxus::prelude::*;
use pentimento_frontend_core::{NativeToolCatalog, adjustments::ADJUSTMENTS};
use pentimento_ipc::{
    PaintCommand, PaintFilter, PaintHeightEdit, PaintOperation, SurfaceMaskKind,
    SurfaceMaskSettings,
};
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq)]
enum Card {
    Fill,
    Adjust,
    Texture,
    Resize,
    Shape,
    Numbers(usize),
    Export,
}
impl Card {
    fn title(self) -> &'static str {
        match self {
            Self::Fill => "Fill layer",
            Self::Adjust => "Adjust",
            Self::Texture => "Texture",
            Self::Resize => "Resize texture",
            Self::Shape => "Follow the shape",
            Self::Numbers(i) => ADJUSTMENTS[i].label,
            Self::Export => "Export images",
        }
    }
}

#[component]
pub(super) fn PaintActions(
    catalog: Arc<NativeToolCatalog>,
    on_object: bool,
    finer: bool,
    size: Option<[u32; 2]>,
    send: EventHandler<PaintCommand>,
) -> Element {
    let mut card = use_signal(|| None::<Card>);
    let mut values = use_signal(Vec::<f32>::new);
    let mut shape = use_signal(SurfaceMaskSettings::default);
    let mut mask = use_signal(|| false);
    let mut folder = use_signal(String::new);
    let mut edge = use_signal(String::new);
    let dimensions = size.unwrap_or([0; 2]);
    let custom = size.and_then(|d| PaintOperation::custom_size(&edge(), d));
    let current = shape();
    let mut apply = move |operation| {
        send.call(PaintCommand::Operation { operation });
        card.set(None);
    };
    let mut resize = move || {
        if let Some(size) = custom {
            apply(PaintOperation::Resize { size });
        }
    };
    let mut export = move || {
        let folder = folder().trim().to_owned();
        if !folder.is_empty() {
            send.call(PaintCommand::ExportImages { folder });
            card.set(None);
        }
    };
    let where_label = if current.kind == SurfaceMaskKind::Noise {
        "Patch size"
    } else {
        "Reach"
    };
    rsx! {
        for item in [Card::Fill,Card::Adjust,Card::Texture] {
            button { class:if card()==Some(item) {"selected"},aria_expanded:"{card()==Some(item)}",
                onclick: move |_|{
                    let show=card()!=Some(item);
                    card.set(show.then_some(item));
                }, "{item.title()} ▾" }
        }
        if let Some(item)=card() {
            div { class:"dialog-backdrop", style:"position:fixed;inset:0;z-index:22;pointer-events:auto;", onclick:move |_|card.set(None) }
            div { class:"dock-group card panel", role:"dialog", aria_label:"{item.title()}",
                onkeydown:move |e| if e.key()==Key::Escape {e.stop_propagation();card.set(None);},
                div { class:"dock-body",
                    div { class:"row",
                        h3 { style:"flex:1", "{item.title()}" }
                        button {style:"flex:0 0 25px",aria_label:"Close",onclick:move |_|card.set(None),"×"}
                    }
                    match item {
                        Card::Fill=>rsx!{
                            button { onclick:move |_|apply(PaintOperation::FillLayer), "With the color" }
                            button { onclick:move |_|apply(PaintOperation::Clear), "Clear it" }
                            if on_object {
                                for kind in &catalog.surface_masks {
                                    button { onclick:{
                                        let kind=kind.kind;
                                        move |_|{shape.write().kind=kind;card.set(Some(Card::Shape));}
                                    }, "{kind.label}…" }
                                }
                            }
                        },
                        Card::Adjust=>rsx!{
                            for (i,a) in ADJUSTMENTS.iter().enumerate().filter(|(_,a)|on_object || !a.height) {
                                button { onclick:move |_|{values.set(ADJUSTMENTS[i].starts());card.set(Some(Card::Numbers(i)));}, "{a.label}…" }
                            }
                            button { onclick:move |_|apply(PaintOperation::Filter{filter:PaintFilter::Invert}), "Invert" }
                            if on_object {
                                if finer {button { onclick:move |_|apply(PaintOperation::Height{edit:PaintHeightEdit::FromSculpt}), "Height from sculpted detail" }}
                                button { onclick:move |_|apply(PaintOperation::Height{edit:PaintHeightEdit::Clear}), "Flatten height" }
                            }
                        },
                        Card::Texture=>rsx!{
                            button { onclick:move |_|card.set(Some(Card::Export)), "Export images…" }
                            if on_object {
                                for side in catalog.texture_sizes.iter().copied() {
                                    {let [w,h]=PaintOperation::texture_size(dimensions,side);
                                    let same=dimensions==[w,h];
                                    rsx!{button { disabled: (size.is_none() || same).then_some(true), aria_pressed:"{same}",
                                        onclick:move |_|apply(PaintOperation::Resize{size:side}), "{w} × {h} pixels" }}}
                                }
                                button {disabled:size.is_none().then_some(true),onclick:move |_|{
                                    edge.set(dimensions[0].max(dimensions[1]).to_string());card.set(Some(Card::Resize));
                                }, "Custom size..." }
                            }
                        },
                        Card::Resize=>rsx!{
                            p { "Longest side in pixels. Keeps the aspect ratio." }
                            input { r#type:"text", inputmode:"numeric",class:"focus-on-open",aria_label:"Longest side",value:edge(),
                                oninput:move |e|edge.set(e.value()),
                                onkeydown:move |e|{e.stop_propagation();match e.key(){Key::Enter=>resize(),Key::Escape=>card.set(None),_=>{}}}
                            }
                            if let Some(side)=custom {
                                {let [w,h]=PaintOperation::texture_size(dimensions,side);rsx!{p{"{w} × {h} pixels"}}}
                            }
                            button {class:"selected",disabled:custom.is_none().then_some(true),onclick:move |_|resize(),"Resize"}
                        },
                        Card::Numbers(index)=>rsx!{
                            for (i,number) in ADJUSTMENTS[index].numbers.iter().enumerate() {
                                Slider { label:number.label, value:values.read()[i],power:number.range.power,unit:number.unit,
                                    min:number.range.min,max:number.range.max,step:number.range.step,
                                    on_change:move |n|values.write()[i]=n }
                            }
                            button { class:"selected",onclick:move |_|{
                                if let Some(operation)=ADJUSTMENTS[index].operation(&values.read()) {apply(operation);}
                            },"Apply" }
                        },
                        Card::Shape=>rsx!{
                            Menu {label:"Where",names:catalog.surface_masks.iter().map(|m|m.label.clone()).collect::<Vec<_>>(),
                                selected:catalog.surface_masks.iter().position(|m|m.kind==current.kind),
                                pick:{let catalog=catalog.clone();move |i:usize|if let Some(info)=catalog.surface_masks.get(i) {shape.write().kind=info.kind;}} }
                            Slider { label:where_label,min:0.1,max:200.,step:0.1,power:3.,unit:"cm",value:current.size,on_change:move |v|shape.write().size=v }
                            Percent {label:"Amount",value:current.amount,on_change:move |v|shape.write().amount=v}
                            Percent {label:"Contrast",value:current.contrast,on_change:move |v|shape.write().contrast=v}
                            Percent {label:"Breakup",value:current.breakup,on_change:move |v|shape.write().breakup=v}
                            Check {label:"Everywhere else instead",value:current.invert,change:move |v|shape.write().invert=v}
                            div {class:"row",
                                for (to_mask,label) in [(false,"Fill the layer"),(true,"Mask the layer")] {
                                    button { class:if to_mask==mask() {"selected"},aria_pressed:"{to_mask==mask()}",onclick:move |_|mask.set(to_mask),"{label}" }
                                }
                            }
                            button {class:"selected",onclick:move |_|apply(if mask(){ PaintOperation::MaskSurface{mask:shape()} } else {PaintOperation::FillSurface{mask:shape()}}),"Apply"}
                        },
                        Card::Export=>rsx!{
                            p { "Save finished PNG images in a folder. Existing files are preserved." }
                            input { r#type:"text",class:"focus-on-open",aria_label:"Folder",placeholder:"Folder",value:folder(),
                                oninput:move |e|folder.set(e.value()),
                                onkeydown:move |e|{e.stop_propagation();match e.key(){Key::Enter=>export(),Key::Escape=>card.set(None),_=>{}}}
                            }
                            button {class:"selected",disabled: (folder().trim().is_empty()).then_some(true),onclick:move |_|export(),"Export"}
                        },
                    }
                }
            }
        }
    }
}
