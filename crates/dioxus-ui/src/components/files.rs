//! Project and picture prompts. The native editor core owns validation,
//! conflict consent, chooser responses and operation completion.
use crate::bridge::DioxusBridge;
use dioxus::prelude::*;
use pentimento_frontend_core::{
    NativeUiState,
    editor::{Action, Prompt},
    file_dialog::FileDialog,
    files::{FileOperation, PICTURE_SIDE, PICTURE_SIZES, SHAPES},
};
use pentimento_ipc::PaintCommand;

#[derive(Clone, Copy)]
pub(crate) struct Prompts {
    dialog: Signal<Option<FileDialog>>,
    folder: Signal<Option<String>>,
    no_chooser: Signal<bool>,
}

impl Prompts {
    pub(crate) fn new() -> Self {
        Self {
            dialog: Signal::new(None),
            folder: Signal::new(None),
            no_chooser: Signal::new(false),
        }
    }

    pub(crate) fn open(self) -> bool {
        self.dialog.read().is_some() || self.folder.read().is_some()
    }

    pub(crate) fn run(mut self, bridge: &DioxusBridge, action: Action) {
        if self.open() {
            return;
        }
        let state = bridge.read();
        match action.run(&state, |message| bridge.send(message)) {
            Some(Prompt::File(operation)) => self.dialog.set(FileDialog::new(operation, &state)),
            Some(Prompt::Images) => self.folder.set(Some(String::new())),
            None => {}
        }
    }

    pub(crate) fn light_picture(self, bridge: &DioxusBridge, id: u32) {
        if !self.open() {
            self.run(bridge, Action::Ask(FileOperation::LightPicture));
            self.change(|dialog| dialog.options.light = id);
        }
    }

    pub(crate) fn cancel(mut self) {
        if !self.dialog.peek().as_ref().is_some_and(FileDialog::working) {
            self.dialog.set(None);
            self.folder.set(None);
        }
    }

    fn change(mut self, f: impl FnOnce(&mut FileDialog)) {
        if let Some(dialog) = self.dialog.write().as_mut() {
            f(dialog);
        }
    }

    fn submit(mut self, bridge: &DioxusBridge) {
        let state = bridge.read();
        if let Some(path) = (self.folder)() {
            let folder = path.trim().to_owned();
            if !folder.is_empty() && state.paint.as_ref().is_some_and(|p| !p.target.active) {
                bridge.paint(PaintCommand::ExportImages { folder });
                self.folder.set(None);
            }
        } else {
            self.change(|dialog| dialog.send(&state, |message| bridge.send(message)));
        }
    }

    pub(crate) fn update(mut self, state: &NativeUiState, bridge: &DioxusBridge) {
        if let Some(mut dialog) = (self.dialog)() {
            let mut unavailable = (self.no_chooser)();
            let complete = dialog.answers(state, &mut unavailable, |message| bridge.send(message));
            if complete {
                self.dialog.set(None);
            } else if self.dialog.peek().as_ref() != Some(&dialog) {
                self.dialog.set(Some(dialog));
            }
            if unavailable && !(self.no_chooser)() {
                self.no_chooser.set(true);
            }
        }
    }
}

#[component]
pub(crate) fn FilePrompt(bridge: DioxusBridge) -> Element {
    let mut prompts = use_context::<Prompts>();
    let state = bridge.read();
    let dialog = (prompts.dialog)();
    let folder = (prompts.folder)();
    let working = dialog.as_ref().is_some_and(FileDialog::working);
    let (title, about, action, example, path, ready) = if let Some(d) = &dialog {
        let words = d.operation.words();
        (
            words.title,
            words.about,
            words.action,
            words.example,
            d.path.clone(),
            d.ready(&state) && d.complete(),
        )
    } else if let Some(path) = folder {
        let ready =
            !path.trim().is_empty() && state.paint.as_ref().is_some_and(|p| !p.target.active);
        (
            "Export images",
            "Save the finished textures or canvas as PNG files in a folder. Existing files are kept.",
            "Export",
            "/home/me/Pictures",
            path,
            ready,
        )
    } else {
        return rsx! {};
    };
    let browse = bridge.clone();
    let enter = bridge.clone();
    let choosing = dialog.as_ref().is_some_and(FileDialog::choosing);
    let file = dialog.is_some();
    let new = dialog
        .as_ref()
        .is_some_and(|d| d.operation == FileOperation::New);
    let path_label = if file {
        "Absolute local file path"
    } else {
        "Folder"
    };

    rsx! {
        style { {include_str!("files.css")} }
        div { class: "file-backdrop",
            section { class: "file-prompt panel", role: "dialog", aria_modal: "true", aria_label: title,
                h2 { "{title}" }
                p { "{about}" }
                if !new {
                    label { r#for: "project-path", "{path_label}" }
                    div { class: "file-row",
                        input {
                            id: "project-path", class: "focus-on-open", r#type: "text",
                            aria_label: path_label, placeholder: example, value: "{path}",
                            disabled: (working || choosing).then_some(true),
                            oninput: move |evt| {
                                if file {
                                    prompts.change(|d| d.path = evt.value());
                                } else {
                                    prompts.folder.set(Some(evt.value()));
                                }
                            },
                            onkeydown: move |evt| {
                                if evt.key() == Key::Enter {
                                    evt.prevent_default();
                                    prompts.submit(&enter);
                                }
                            }
                        }
                        if file && !(prompts.no_chooser)() {
                            button {
                                disabled: (working || choosing).then_some(true),
                                onclick: move |_| prompts.change(|d| {
                                    if let Some(request) = d.browse(&browse.read()) {
                                        browse.send(request);
                                    }
                                }),
                                if choosing { "Choosing…" } else { "Browse…" }
                            }
                        }
                    }
                }
                if let Some(d) = dialog {
                    if d.operation == FileOperation::Export {
                        label {
                            input { r#type: "checkbox", disabled: (working).then_some(true), checked: d.options.selected_only,
                                onchange: move |e| prompts.change(|d| d.options.selected_only = e.checked()) }
                            " Only selected objects"
                        }
                        if state.displaced.matter(&d.options) {
                            p { "Shape of displaced objects" }
                            div { class: "file-row",
                                for (own, label, about) in SHAPES {
                                    button { disabled: (working).then_some(true), title: about,
                                        class: if own == d.options.own_geometry { "selected" },
                                        onclick: move |_| prompts.change(|d| d.options.own_geometry = own),
                                        "{label}"
                                    }
                                }
                            }
                        }
                    }
                    if d.operation == FileOperation::Render {
                        div { class: "file-row",
                            for (index, side) in ["Width","Height"].into_iter().enumerate() {
                                label { "{side}" }
                                input { r#type: "number", value: "{d.options.size[index]}", aria_label: side,
                                    disabled: (working).then_some(true), min: "{PICTURE_SIDE[0]}", max: "{PICTURE_SIDE[1]}",
                                    oninput: move |event| {
                                        if let Ok(px) = event.value().parse::<u32>() {
                                            prompts.change(|d| d.options.size[index] = px.clamp(PICTURE_SIDE[0], PICTURE_SIDE[1]));
                                        }
                                    }
                                }
                            }
                        }
                        div { class: "file-row wrap",
                            for size in PICTURE_SIZES {
                                button { disabled: (working).then_some(true), class: if d.options.size == size { "selected" },
                                    onclick: move |_| prompts.change(|d| d.options.size = size),
                                    "{size[0]} × {size[1]}" }
                            }
                        }
                        label {
                            input { r#type: "checkbox", disabled: (working).then_some(true), checked: d.options.transparent,
                                onchange: move |e| prompts.change(|d| d.options.transparent = e.checked()) }
                            " Transparent background, without the ground"
                        }
                    }
                    if matches!(d.operation, FileOperation::Export | FileOperation::Render) {
                        label {
                            input { r#type: "checkbox", disabled: (working).then_some(true), checked: d.options.replace,
                                onchange: move |e| prompts.change(|d| d.options.replace = e.checked()) }
                            " Replace existing files"
                        }
                    }
                    if let Some(error) = d.error {
                        p { class: "file-error", role: "alert", "{error}" }
                    }
                }
                if working {
                    p { role: "status", {state.project.notice.as_deref().unwrap_or_default()} }
                }
                div { class: "file-row end",
                    button { class: if new { "focus-on-open" }, disabled: (working).then_some(true), onclick: move |_| prompts.cancel(), "Cancel" }
                    button { class: "selected", disabled: (!ready).then_some(true),
                        onclick: {let bridge=bridge.clone();move |_| prompts.submit(&bridge)},
                        if working { "Working…" } else { "{action}" }
                    }
                }
            }
        }
    }
}

/// Present feedback independently of the dock, including while sculpting or
/// painting. Only the visible bar participates in viewport input routing.
#[component]
pub(crate) fn Notices(bridge: DioxusBridge) -> Element {
    const STYLE: &str = r#"
    .app-root > .notice-holder {
        display:flex; position:absolute; left:0; right:0; justify-content:center;
        pointer-events:none; z-index:22;
    }
    .notice-holder .notice-bar {
        display:flex; align-items:center; max-width:60%; gap:12px; padding:7px 12px;
        background:#303030; color:#e2e2e2; font-size:13px; border-radius:6px;
        box-shadow:0 4px 14px #0007; pointer-events:auto;
    }
    .notice-holder .notice-bar button {
        height:26px; padding:3px 8px; border:none; color:#e2e2e2; background:#3a3a3a;
        border-radius:3px; font-size:13px; flex-shrink:0;
    }
    .notice-holder .notice-bar button:hover {background:#4a4a4a;}
    .notice-holder .notice-bar[role=alert] {color:#ffb0a8;}
    "#;
    let state = bridge.read();
    let success = bridge.clone();
    let failure = bridge.clone();
    rsx! {
        style {{STYLE}}
        if let Some(message)=state.project_notice(){
            div {class:"notice-holder",style:"top:100px",
                div {class:"notice-bar panel",role:"status",
                    span {"{message}"}
                    button {aria_label:"Dismiss project notice",onclick:move |_|{
                        success.read().dismiss_notice();
                        dioxus_core::needs_update_any(ScopeId::APP);
                    }, "Dismiss"}
                }
            }
        }
        if let Some(error)=&state.error {
            div {class:"notice-holder",style:"bottom:16px",
                div {class:"notice-bar panel",role:"alert",
                    span {"{error}"}
                    button {aria_label:"Dismiss error",onclick:move |_|{
                        failure.read().error=None;
                        dioxus_core::needs_update_any(ScopeId::APP);
                    }, "Dismiss"}
                }
            }
        }
    }
}
