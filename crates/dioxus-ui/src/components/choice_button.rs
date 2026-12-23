//! A button that shows whether its choice is the current one.

use dioxus::prelude::*;

#[derive(Props, Clone, PartialEq)]
pub(crate) struct ChoiceButtonProps {
    pub selected: bool,
    pub label: String,
    #[props(default)]
    pub title: String,
    pub on_choose: EventHandler<()>,
}

const BASE: &str = "border: none; border-radius: 4px; padding: 6px 12px; font-size: 12px; cursor: pointer; margin: 0 2px 2px 0;";

#[component]
pub(crate) fn ChoiceButton(props: ChoiceButtonProps) -> Element {
    let on_choose = props.on_choose;
    // Blitz applies added and removed nodes, not changed attributes, so the two
    // states are separate elements.
    rsx! {
        if props.selected {
            button {
                style: "{BASE} background: rgba(100, 150, 255, 0.35); color: white;",
                title: "{props.title}",
                "{props.label}"
            }
        } else {
            button {
                style: "{BASE} background: rgba(255, 255, 255, 0.08); color: rgba(255, 255, 255, 0.75);",
                title: "{props.title}",
                onclick: move |_| on_choose.call(()),
                "{props.label}"
            }
        }
    }
}
