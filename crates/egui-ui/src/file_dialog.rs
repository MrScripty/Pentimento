//! One dialog for all file work: a path that can be typed or chosen, what else there
//! is to choose, and what the renderer says about it.
use crate::{
    asks::Asks,
    egui::{self, Key, Ui},
    state::{EguiUiRuntime, EguiUiSnapshot},
    theme::{self, ERROR, MUTED, STRONG},
    widgets::{check, hint, name_field, toggle_action},
};
use pentimento_frontend_core::files::{
    DisplacedObjects, FileOperation, FileOptions, PICTURE_SIDE, PICTURE_SIZES, SHAPES,
};
use pentimento_ipc::{ModelCommand, UiToBevy};

const NO_CHOOSER: &str = "This desktop offers no file chooser. Type the path instead.";

#[derive(Debug, Clone)]
pub(crate) struct FileDialog {
    operation: FileOperation,
    /// The project that the user is asked about; later ones are not discarded.
    generation: String,
    path: String,
    options: FileOptions,
    /// A path whose replacement the user agreed to in the chooser.
    agreed: Option<String>,
    /// Number of the last receipt before the command that is being worked on.
    pending: Option<u64>,
    /// Number of the last answer of the chooser before it was opened.
    choosing: Option<u64>,
    error: Option<String>,
    /// Gives the keyboard to the first control.
    start: bool,
    /// Whether the renderer still has to be asked what there is to choose.
    unasked: bool,
}

impl FileDialog {
    /// Opens the dialog unless other file work is under way.
    pub(crate) fn ask(
        operation: FileOperation,
        state: &EguiUiSnapshot,
        runtime: &mut EguiUiRuntime,
    ) {
        if !state.project.available || state.project.active || runtime.file_dialog.is_some() {
            return;
        }
        let known = matches!(operation, FileOperation::Save | FileOperation::Open);
        let path = state.project.path.clone().filter(|_| known);
        runtime.file_dialog = Some(Self {
            operation,
            generation: state.project.generation.clone(),
            path: path.unwrap_or_default(),
            options: FileOptions::default(),
            agreed: None,
            pending: None,
            choosing: None,
            error: None,
            start: true,
            unasked: operation == FileOperation::Export,
        });
    }

    /// Opens the dialog for a picture that a light shines through.
    pub(crate) fn ask_picture_of(light: u32, state: &EguiUiSnapshot, runtime: &mut EguiUiRuntime) {
        let open = runtime.file_dialog.is_some();
        Self::ask(FileOperation::LightPicture, state, runtime);
        if let Some(dialog) = runtime.file_dialog.as_mut().filter(|_| !open) {
            dialog.options.light = light;
        }
    }

    fn ready(&self, state: &EguiUiSnapshot) -> bool {
        let idle = self.pending.is_none() && self.choosing.is_none();
        idle && state.project.available && !state.project.active
    }
    fn complete(&self) -> bool {
        self.operation == FileOperation::New || !self.path.trim().is_empty()
    }
    fn send(&mut self, state: &EguiUiSnapshot, asks: &mut Asks) {
        if !self.ready(state) || !self.complete() {
            return;
        }
        self.pending = Some(self.last_receipt(state));
        self.error = None;
        let agreed = self.agreed.as_ref() == Some(&self.path);
        asks.send(
            self.operation
                .command(&self.path, &self.generation, &self.options, agreed),
        );
    }
    fn last_receipt(&self, state: &EguiUiSnapshot) -> u64 {
        let receipt = state.project_receipts.get(&self.operation);
        receipt.map_or(0, |r| r.sequence)
    }

    /// Takes the answers of the renderer. Gives whether the work is done.
    fn answers(&mut self, state: &EguiUiSnapshot, no_chooser: &mut bool, asks: &mut Asks) -> bool {
        if let Some(before) = self.pending
            && let Some(receipt) = state.project_receipts.get(&self.operation)
            && receipt.sequence > before
        {
            if receipt.success {
                return true;
            }
            self.pending = None;
            self.error = Some(receipt.message.clone());
        }
        if let (Some(before), Some((number, choice))) = (self.choosing, &state.file_choice)
            && *number > before
            && Some(choice.purpose) == self.operation.chooser()
        {
            self.choosing = None;
            if !choice.available {
                *no_chooser = true;
                self.error = Some(NO_CHOOSER.into());
                self.start = true;
            } else if let Some(path) = &choice.path {
                self.path = path.clone();
                self.agreed = choice.replace.then(|| path.clone());
                self.send(state, asks);
            }
        }
        false
    }
}

pub(crate) fn show(
    ctx: &egui::Context,
    state: &EguiUiSnapshot,
    runtime: &mut EguiUiRuntime,
    asks: &mut Asks,
) {
    let Some(dialog) = runtime.file_dialog.as_mut() else {
        return;
    };
    if std::mem::take(&mut dialog.unasked) {
        asks.send(UiToBevy::ModelCommand(ModelCommand::GetDisplaced));
    }
    let mut close = dialog.answers(state, &mut runtime.no_file_chooser, asks);
    let window = ctx.content_rect();
    let frame = egui::Frame::window(&ctx.global_style())
        .fill(theme::PANEL)
        .inner_margin(24);
    egui::Modal::new(egui::Id::new("file_dialog"))
        .frame(frame)
        .show(ctx, |ui| {
            ui.set_width((window.width() * 0.9 - 50.0).min(510.0));
            // An area is only given the room it had in the last frame.
            ui.set_max_height(window.height() - 82.0);
            egui::ScrollArea::vertical()
                .max_height(window.height() - 82.0)
                .show(ui, |ui| {
                    close |= contents(ui, dialog, state, !runtime.no_file_chooser, asks)
                });
        });
    let working = dialog.pending.is_some();
    close |= !working && ctx.input(|i| i.key_pressed(Key::Escape));
    if close {
        runtime.file_dialog = None;
    }
}

/// Gives whether to close the dialog.
fn contents(
    ui: &mut Ui,
    dialog: &mut FileDialog,
    state: &EguiUiSnapshot,
    chooser: bool,
    asks: &mut Asks,
) -> bool {
    let words = dialog.operation.words();
    let working = dialog.pending.is_some();
    let mut send = false;
    let start = std::mem::take(&mut dialog.start);
    ui.spacing_mut().item_spacing.y = 10.0;
    ui.label(egui::RichText::new(words.title).size(20.0).color(STRONG));
    ui.label(words.about);
    if let Some(purpose) = dialog.operation.chooser() {
        ui.label("Absolute local file path");
        ui.horizontal(|ui| {
            let room = if chooser { 93.0 } else { 0.0 };
            let id = ui.make_persistent_id("path");
            let field = egui::TextEdit::singleline(&mut dialog.path)
                .id(id)
                .hint_text(words.example)
                .margin(egui::Margin::symmetric(8, 7))
                .desired_width(ui.available_width() - room);
            let free = !working && dialog.choosing.is_none();
            let response = ui.add_enabled(free, field);
            name_field(ui, id, "Absolute local file path");
            if start {
                response.request_focus();
            }
            send |= response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            if chooser {
                let label = if dialog.choosing.is_some() {
                    "Choosing…"
                } else {
                    "Browse…"
                };
                let button = egui::Button::new(label).min_size(egui::vec2(88.0, 30.0));
                let browse = ui.add_enabled(dialog.ready(state), button);
                let browse = browse.on_hover_text("Choose the file in a window of the desktop");
                if browse.clicked() {
                    dialog.choosing = Some(state.file_choice.as_ref().map_or(0, |c| c.0));
                    dialog.error = None;
                    let current = dialog.path.clone();
                    asks.send(UiToBevy::ChooseFile { purpose, current });
                }
            }
        });
    }
    ui.add_enabled_ui(!working, |ui| options(ui, dialog, state.displaced));
    if let Some(notice) = state.project.notice.as_ref().filter(|_| working) {
        ui.colored_label(MUTED, notice);
    }
    if let Some(error) = &dialog.error {
        ui.colored_label(ERROR, error);
    }
    let mut close = false;
    let line = egui::Layout::right_to_left(egui::Align::Center);
    ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 32.0), line, |ui| {
        ui.spacing_mut().item_spacing.x = 10.0;
        ui.spacing_mut().button_padding.x = 16.0;
        let size = egui::vec2(0.0, 32.0);
        let label = if working { "Working…" } else { words.action };
        let ready = dialog.ready(state) && dialog.complete();
        let go = egui::Button::new(label).min_size(size);
        let go = ui.add_enabled(ready, go).clicked();
        send |= go;
        let cancel = ui.add_enabled(!working, egui::Button::new("Cancel").min_size(size));
        if start && dialog.operation == FileOperation::New {
            cancel.request_focus();
        }
        close = cancel.clicked();
    });
    if send {
        dialog.send(state, asks);
    }
    close
}

fn options(ui: &mut Ui, dialog: &mut FileDialog, displaced: DisplacedObjects) {
    let options = &mut dialog.options;
    let set = |ui: &mut Ui, label, on: &mut bool| {
        *on = check(ui, label, *on, "").unwrap_or(*on);
    };
    match dialog.operation {
        FileOperation::Export => {
            set(ui, "Only selected objects", &mut options.selected_only);
            if displaced.matter(options) {
                ui.label("Shape of displaced objects");
                ui.horizontal(|ui| {
                    for (own, label, _) in SHAPES {
                        if toggle_action(ui, options.own_geometry == own, label) {
                            options.own_geometry = own;
                        }
                    }
                });
                let chosen = SHAPES.iter().find(|shape| shape.0 == options.own_geometry);
                if let Some((.., about)) = chosen {
                    hint(ui, *about);
                }
            }
            set(ui, "Replace existing files", &mut options.replace);
        }
        FileOperation::Render => {
            ui.spacing_mut().interact_size.y = 30.0;
            ui.horizontal(|ui| {
                for (side, name) in ["Width", "Height"].into_iter().enumerate() {
                    ui.label(name);
                    let value = &mut options.size[side];
                    let number = egui::DragValue::new(value)
                        .range(PICTURE_SIDE[0]..=PICTURE_SIDE[1])
                        .update_while_editing(false);
                    let response = ui.add_sized([90.0, 30.0], number);
                    name_field(ui, response.id, name);
                }
            });
            ui.horizontal_wrapped(|ui| {
                for size in PICTURE_SIZES {
                    let label = format!("{} × {}", size[0], size[1]);
                    if toggle_action(ui, options.size == size, &label) {
                        options.size = size;
                    }
                }
            });
            let ground = "Transparent background, without the ground";
            set(ui, ground, &mut options.transparent);
            set(ui, "Replace an existing file", &mut options.replace);
        }
        _ => {}
    }
}
