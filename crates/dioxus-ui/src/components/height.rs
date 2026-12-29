//! Preview and bake the editable height on the selected object.
use super::{
    Slider,
    dock::{Check, Group, Menu},
};
use dioxus::prelude::*;
use pentimento_frontend_core::{
    numbers::grouped,
    painted_height::{VIEWS, detail, details},
};
use pentimento_ipc::{
    PaintedHeightCommand, PaintedHeightInfo, PaintedHeightSettings, PaintedHeightView,
};

#[component]
pub(super) fn PaintedHeight(
    object: PaintedHeightInfo,
    send: EventHandler<PaintedHeightCommand>,
    #[props(default)] disabled: bool,
) -> Element {
    let mut selected = use_signal(|| None);
    let mut keep = use_signal(|| false);
    let splits = detail(&object, selected());
    let value = object.settings;
    let limit = PaintedHeightSettings::MOST;
    let idle = object.busy.is_none();
    rsx! {
        Group { title:"Painted height",
            if let Some(faces) = object.shown_faces {
                p { "{grouped(faces as u64)} triangles" }
            }
            if let Some(text) = &object.busy {
                p { role:"status", "{text}" }
            }
            div { class:"row",
                for (view,label,hint) in VIEWS {
                    button { disabled: (disabled).then_some(true), class: if view == value.view { "selected" }, title: hint, aria_pressed:"{view==value.view}",
                        onclick:move |_| send.call(PaintedHeightCommand::Set(PaintedHeightSettings {view,..value})), "{label}" }
                }
            }
            if value.view == PaintedHeightView::Hidden {
                p { "Show the height to turn it into geometry." }
            } else {
                Slider { disabled, label:"Strength", unit:"×", min:-limit, max:limit, step:0.05, value:value.amount,
                    on_change:move |amount| send.call(PaintedHeightCommand::Set(PaintedHeightSettings {amount,..value})) }
                if value.view == PaintedHeightView::Displaced {
                    Check { disabled, label:"More triangles on screen", value:value.finer,
                        change:move |finer| send.call(PaintedHeightCommand::Set(PaintedHeightSettings {finer,..value})) }
                }
                h3 { "Turn into geometry" }
                Menu { disabled, label:"Detail", selected:Some(splits as usize), names:details(&object).map(|(_,s)|s).collect::<Vec<_>>(),
                    pick:move |i| selected.set(Some(i as u32)) }
                Check { disabled, label:"Keep the painted height", value:keep(), change:move |v| keep.set(v) }
                button { class:"wide", disabled: (disabled || !idle || value.amount == 0.).then_some(true),
                    onclick:move |_| send.call(PaintedHeightCommand::Bake {splits, keep_height:keep()}), "Bake into geometry" }
            }
        }
    }
}
