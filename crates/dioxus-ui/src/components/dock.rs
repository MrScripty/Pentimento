//! Standard controls for the object dock. Menus stay inside the renderer so
//! they do not rely on a platform window or a browser's native select popup.
use dioxus::prelude::*;

pub(crate) const CSS: &str = r#"
.dock-group { background: #303030; color: #e2e2e2; border-bottom: 1px solid #1b1b1b; font-size: 13px; padding: 0 10px; }
.dock-group button { background: #3a3a3a; border: none; color: #e2e2e2; min-height: 26px; border-radius: 3px; font-size: 13px; padding: 3px 6px; margin: 0; flex: 1; }
.dock-group button:hover { background: #4a4a4a; }
.dock-group button:disabled { color: #909090; }
.dock-head { display:flex; align-items:center; gap: 5px; height:31px; }
.dock-head button { background:transparent; }
.dock-body { padding: 2px 0 11px; display:flex; flex-direction:column; align-items:stretch; gap:5px; }
.dock-body > button, .dock-body > .row, .dock-body > .options { flex:0 0 auto; }
.dock-group .menu-value { display:flex; align-items:center; justify-content:space-between; background:#232323; padding: 3px 8px; }
.dock-group .menu-value:hover { background:#3a3a3a; }
.dock-group .dock-body > p { margin:0; font-size:13px; line-height:15px; }
.dock-group button.fold { display: flex; justify-content: flex-start; align-items: center; font-weight: 600; background: transparent; width: 100%; border: none; text-align: left; padding-left: 0; }
.dock-group .row { display: flex; align-items: center; gap: 5px; margin: 0; }
.dock-group label { display: flex; flex: 1; min-width: 0; gap: 5px; align-items: center; }
.dock-group input { background: #232323; border: 1px solid #5a5a5a; border-radius: 3px; min-width: 0; height: 26px; flex: 1; padding: 4px; color: #e2e2e2; }
.dock-group h3 { font-weight: 600; margin: 8px 0; font-size: 13px; }
.dock-group p { color: #a9a9a9; font-size: 12px; margin: 5px 0; }
.dock-group .options { display: flex; flex-direction: column; }
.dock-group button.check { width: 100%; min-height: 23px; background: transparent; color: #e2e2e2; padding: 3px; border: none; display: flex; align-items: center; justify-content: flex-start; gap: 7px; }
.dock-group .checked, .dock-group .unchecked { display: flex; align-items: center; justify-content: center; width: 15px; height: 15px; background: #232323; border: 1px solid #5a5a5a; border-radius: 3px; }
.dock-group .checked { color: #161a13; background: #a9bf93; }
.dock-group .wide { width: 100%; }
.dock-group .selected { background: #a9bf93; color: #161a13; }
.dock-group :focus-visible { outline: 1px solid #a9bf93; }
.dock-group .slider-track { margin: 0; flex: 0 0 auto; }
.dock-group .slider-track:hover { outline: 1px solid #5a5a5a; }
.dock-group input.focus-on-open { width: 100%; }
"#;

#[component]
pub(super) fn Group(
    title: String,
    #[props(default = true)] open: bool,
    tools: Option<Element>,
    #[props(default)] note: String,
    children: Element,
) -> Element {
    let mut shown = use_signal(|| open);
    let arrow = if shown() { "▾" } else { "▸" };
    rsx! {
        section { class:"dock-group", aria_label: "{title}",
            div { class:"dock-head",
                button { class:"fold", aria_expanded: "{shown()}", aria_label: "{title}", onclick: move |_| shown.toggle(), "{arrow}  {title}" if !note.is_empty(){span {style:"color:#a9a9a9;font-weight:400;margin-left:8px","{note}"}} }
                if shown() { if let Some(actions) = tools { {actions} } }
            }
            if shown() { div { class:"dock-body", {children} } }
        }
    }
}

#[component]
pub(super) fn Menu(
    label: String,
    names: Vec<String>,
    selected: Option<usize>,
    #[props(default)] placeholder: String,
    #[props(default)] compact: bool,
    #[props(default)] disabled: bool,
    pick: EventHandler<usize>,
) -> Element {
    let mut open = use_signal(|| false);
    let name = selected.and_then(|i| names.get(i)).unwrap_or(&placeholder);
    rsx! {
        div { class: "row",
            if !compact { span { "{label}" } }
            button { disabled: (disabled).then_some(true), class:"menu-value", aria_label:"{label}: {name}", aria_expanded:"{open()}", onclick:move |_| open.toggle(), span { "{name}" } span { "▾" } }
        }
        if open() && !disabled {
            div { class:"options", role:"listbox",
                for (index,item) in names.iter().enumerate() {
                    button { role: "option", aria_selected: "{selected==Some(index)}",
                        onclick: move |_| { open.set(false); pick.call(index); }, "{item}"
                    }
                }
            }
        }
    }
}

#[component]
pub(super) fn Decimal(label: String, value: f32, change: EventHandler<f32>) -> Element {
    rsx! {
        label { "{label}"
            input { r#type: "text", aria_label:"{label}", value:"{value}",
                onkeydown: move |event| event.stop_propagation(),
                oninput: move |event| if let Ok(next) = event.value().parse::<f32>() && next.is_finite() { change.call(next); },
            }
        }
    }
}

#[component]
pub(super) fn Text(label: String, value: String, change: EventHandler<String>) -> Element {
    rsx! {
        label { "{label}"
            input { r#type:"text", aria_label:"{label}", value:"{value}",
                onkeydown: move |event| event.stop_propagation(),
                oninput: move |event| change.call(event.value()),
            }
        }
    }
}

/// Derive edits from the most recent renderer snapshot. Each component sends
/// a complete setting to the engine, just like the other native editor.
pub(super) fn editor<T: Clone + 'static>(
    current: ReadSignal<T>,
    change: EventHandler<T>,
) -> impl Fn(&dyn Fn(&mut T)) + Copy {
    move |edit| {
        let mut next = current();
        edit(&mut next);
        change.call(next);
    }
}

#[component]
pub(super) fn Check(
    label: String,
    value: bool,
    change: EventHandler<bool>,
    #[props(default)] hint: String,
    #[props(default)] disabled: bool,
) -> Element {
    rsx! {
        button {
            disabled: (disabled).then_some(true), class: "check", role: "checkbox", aria_checked: "{value}", aria_label: label.as_str(),
            title: hint, onclick: move |_| change.call(!value),
            if value { span { class: "checked", "✓" } } else { span { class: "unchecked" } }
            "{label}"
        }
    }
}

/// Display colors are sRGB. Graph callers convert their linear inputs
/// at the boundary and use a two-dimensional field for node settings.
#[component]
pub(super) fn Swatch(
    label: String,
    color: [f32; 3],
    #[props(default)] field: bool,
    change: EventHandler<[f32; 3]>,
) -> Element {
    use super::{
        Slider,
        color_picker::{Field, Hex},
    };
    use pentimento_frontend_core::colors::{ColorField, from_hsv, hsv_after, to_hex, to_hsv};

    let mut shown = use_signal(|| false);
    let mut hsv = use_signal(|| to_hsv(color));
    let current = hsv_after(hsv(), color);
    let hex = to_hex(color);
    let mut choose = move |(next, _): ([f32; 3], bool)| {
        hsv.set(next);
        change.call(from_hsv(next));
    };
    rsx! {
        div { class: "row property-color",
            button {aria_label:"{label}: {hex}", aria_expanded:"{shown()}", onclick:move |_|shown.toggle(),
                span {style:"background:{hex};"}
                "{label}"
            }
            Hex {label:"{label} as hex",color,change}
        }
        if shown(){
            if field {
                Field {field:ColorField::SaturationBrightness,locked:false,color:current,change:choose}
                Field {field:ColorField::Hue,locked:false,color:current,change:choose}
            }else{
                for (i, (name,max,step,unit)) in [("Hue",359.,1.,"°"), ("Saturation",1.,0.01,""), ("Brightness",1.,0.01,"")].into_iter().enumerate() {
                    Slider { label:name,min:0.,max,step,value:current[i],unit,
                        on_change:move |v|{
                            let mut next=current;
                            next[i]=v;
                            choose((next,true));
                        }
                    }
                }
            }
        }
    }
}
