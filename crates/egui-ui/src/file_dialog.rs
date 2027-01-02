//! One dialog for all file work: a path that can be typed or chosen, what else there
//! is to choose, and what the renderer says about it.
use crate::{
    asks::Asks,
    egui::{self, Key, Ui},
    state::{EguiUiRuntime, EguiUiSnapshot},
    theme::{self, ERROR, MUTED, STRONG},
    widgets::{Dropdown, Entry, Slider, check, hint, name_field, toggle_action},
};
use pentimento_frontend_core::file_dialog::FileDialog;
use pentimento_frontend_core::files::{
    BAKE_COORDINATES, BakeOptions, FileOperation, PICTURE_SIDE, PICTURE_SIZES, SHAPES,
};
use pentimento_frontend_core::numbers::Range;
use pentimento_ipc::{BakeRequest, CameraMove};

use crate::companions;

pub(crate) fn ask(operation: FileOperation, state: &EguiUiSnapshot, runtime: &mut EguiUiRuntime) {
    if runtime.file_dialog.is_none() {
        runtime.file_dialog = FileDialog::new(operation, state);
    }
}

/// Frames in which only the camera moves.
pub(crate) fn ask_camera(state: &EguiUiSnapshot, runtime: &mut EguiUiRuntime) {
    if runtime.file_dialog.is_none() {
        runtime.file_dialog = FileDialog::for_camera(state);
    }
}

pub(crate) fn ask_picture_of(light: u32, state: &EguiUiSnapshot, runtime: &mut EguiUiRuntime) {
    if runtime.file_dialog.is_none()
        && let Some(mut dialog) = FileDialog::new(FileOperation::LightPicture, state)
    {
        dialog.options.light = light;
        runtime.file_dialog = Some(dialog);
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
    let mut close = dialog.answers(state, &mut runtime.no_file_chooser, |message| {
        asks.send(message)
    });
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
    let working = dialog.working();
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
    let sequence = dialog.options.sequence.is_some();
    let words = if sequence {
        pentimento_frontend_core::files::FileWords {
            title: "Render animation",
            about: "The CPU path tracer saves a numbered sequence. A name like lift.png writes lift-000001.png and onward. Choose .exr for linear light.",
            example: "/home/me/lift.png",
            action: "Render frames",
        }
    } else {
        dialog.operation.words()
    };
    let working = dialog.working();
    let mut send = false;
    let start = std::mem::take(&mut dialog.start);
    ui.spacing_mut().item_spacing.y = 10.0;
    ui.label(egui::RichText::new(words.title).size(20.0).color(STRONG));
    ui.label(words.about);
    if dialog.operation.chooser().is_some() {
        ui.label("Absolute local file path");
        ui.horizontal(|ui| {
            let room = if chooser { 93.0 } else { 0.0 };
            let id = ui.make_persistent_id("path");
            let free = !working && !dialog.choosing();
            let field = egui::TextEdit::singleline(&mut dialog.path)
                .id(id)
                .hint_text(words.example)
                .margin(egui::Margin::symmetric(8, 7))
                .desired_width(ui.available_width() - room);
            let response = ui.add_enabled(free, field);
            name_field(ui, id, "Absolute local file path");
            if start {
                response.request_focus();
            }
            send |= response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            if chooser {
                let label = if dialog.choosing() {
                    "Choosing…"
                } else {
                    "Browse…"
                };
                let button = egui::Button::new(label).min_size(egui::vec2(88.0, 30.0));
                let browse = ui.add_enabled(dialog.ready(state), button);
                let browse = browse.on_hover_text("Choose the file in a window of the desktop");
                if browse.clicked()
                    && let Some(command) = dialog.browse(state)
                {
                    asks.send(command);
                }
            }
        });
    }
    ui.add_enabled_ui(!working, |ui| options(ui, dialog, state));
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
        let stop = working && sequence;
        let label = if stop { "Stop rendering" } else { "Cancel" };
        let cancel = ui.add_enabled(!working || stop, egui::Button::new(label).min_size(size));
        if start && dialog.operation == FileOperation::New {
            cancel.request_focus();
        }
        if cancel.clicked() {
            if stop {
                asks.send(pentimento_ipc::UiToBevy::CancelSequence);
            } else {
                close = true;
            }
        }
    });
    if send {
        dialog.send(state, |message| asks.send(message));
    }
    close
}

fn options(ui: &mut Ui, dialog: &mut FileDialog, state: &EguiUiSnapshot) {
    let displaced = state.displaced;
    let actors = dialog.other_actors(state);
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
            if let Some(sequence) = &mut options.sequence {
                frames(ui, sequence, actors);
            }
            ui.horizontal_wrapped(|ui| {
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
            if options.sequence.is_none() {
                set(ui, "Replace an existing file", &mut options.replace);
            }
            if let Some(queue) = &mut options.queue {
                let about = "The picture is made in the background, and you go on working. The Render page shows how far it is.";
                *queue = check(ui, "Add it to the render queue", *queue, about).unwrap_or(*queue);
            }
        }
        FileOperation::Bake => {
            bake(ui, &mut options.bake);
            set(ui, "Replace existing files", &mut options.replace);
        }
        _ => {}
    }
}

fn bake(ui: &mut Ui, bake: &mut BakeOptions) {
    ui.label("Texture coordinates");
    ui.horizontal(|ui| {
        for (value, label, _) in BAKE_COORDINATES {
            if toggle_action(ui, bake.coordinates == value, label) {
                bake.coordinates = value;
            }
        }
    });
    let chosen = BAKE_COORDINATES.iter().find(|c| c.0 == bake.coordinates);
    if let Some((.., about)) = chosen {
        hint(ui, *about);
    }
    ui.label("Pixels along each side");
    ui.horizontal_wrapped(|ui| {
        for size in BakeRequest::SIZES {
            if toggle_action(ui, bake.size == size, &size.to_string()) {
                bake.size = size;
            }
        }
    });
    ui.horizontal_wrapped(|ui| {
        for (name, value, range) in [
            ("Samples", &mut bake.samples, 1..=65_536),
            ("Padding", &mut bake.padding, 0..=64),
        ] {
            ui.label(name);
            let number = egui::DragValue::new(value)
                .range(range)
                .update_while_editing(false);
            let response = ui.add_sized([90.0, 30.0], number);
            name_field(ui, response.id, name);
        }
    });
    let about = "Keeps how light changes with direction, for surfaces with normal maps.";
    if let Some(on) = check(ui, "Directions of light", bake.directional, about) {
        bake.directional = on;
    }
    let about = "Adds how open the surroundings of each place are, up to one metre away.";
    if let Some(on) = check(ui, "Openness", bake.openness.is_some(), about) {
        bake.openness = on.then_some(1.0);
    }
}

/// What the camera does, and how far. It has to move where no clip is played.
fn camera(
    ui: &mut Ui,
    sequence: &mut pentimento_frontend_core::files::SequenceOptions,
    clip: bool,
) {
    let turn = Some(CameraMove::Turn { degrees: 360.0 });
    let mut ways = vec![Entry::new(turn, "Turns around")];
    if clip {
        ways.insert(0, Entry::new(None, "Stays"));
    }
    for (id, name) in &sequence.cameras {
        let way = Some(CameraMove::To { camera: *id });
        ways.push(Entry::new(way, name));
    }
    let now = match sequence.camera {
        Some(CameraMove::Turn { .. }) => turn,
        other => other,
    };
    if let Some(next) = Dropdown::new("Camera").show(ui, Some(now), &ways) {
        sequence.camera = next;
    }
    if let Some(CameraMove::Turn { degrees }) = &mut sequence.camera {
        let range = Range::new(-720.0, 720.0, 1.0);
        let slider = Slider::new("Turn by", *degrees, range).unit("\u{b0}").hint(
            "Around what the camera looks at. Two numbers with opposite signs go opposite ways.",
        );
        *degrees = slider.show(ui).unwrap_or(*degrees);
    }
}

fn frames(
    ui: &mut Ui,
    sequence: &mut pentimento_frontend_core::files::SequenceOptions,
    actors: &[pentimento_ipc::AnimatedObject],
) {
    let clip = !sequence.clip.is_empty();
    if clip {
        let text = format!("{}  ·  {:.3} s", sequence.clip, sequence.end);
        ui.label(egui::RichText::new(text).color(STRONG));
    }
    camera(ui, sequence, clip);
    if !actors.is_empty()
        && companions::render(ui, &mut sequence.additional, actors)
        && sequence.follow_last_key
    {
        sequence.range.frames = sequence.through_end();
    }
    let field = |ui: &mut Ui, name: &str, value: egui::DragValue<'_>| {
        ui.label(name);
        let r = ui.add_sized([85., 30.], value.update_while_editing(false));
        name_field(ui, r.id, name);
        r.changed()
    };
    ui.horizontal_wrapped(|ui| {
        let start = field(
            ui,
            "Start (s)",
            egui::DragValue::new(&mut sequence.range.start_seconds)
                .range(0.0..=f32::MAX as f64)
                .speed(0.01)
                .max_decimals(6),
        );
        let fps = field(
            ui,
            "FPS",
            egui::DragValue::new(&mut sequence.range.fps)
                .range(f64::MIN_POSITIVE..=f64::MAX)
                .speed(0.1)
                .max_decimals(6),
        );
        if sequence.follow_last_key && (start || fps) {
            sequence.range.frames = sequence.through_end();
        }
        if field(
            ui,
            "Frames",
            egui::DragValue::new(&mut sequence.range.frames).range(1..=u32::MAX),
        ) {
            sequence.follow_last_key = false;
        }
    });
    ui.horizontal_wrapped(|ui| {
        if clip
            && ui
                .button("Through last key")
                .on_hover_text(
                    "Keep the frame count in sync with clip lengths, start time and frame rate",
                )
                .clicked()
        {
            sequence.follow_last_key = true;
            sequence.range.frames = sequence.through_end();
        }
        match sequence.range.validate() {
            Ok(()) => {
                let last = sequence.range.time_at(sequence.range.frames - 1);
                ui.colored_label(MUTED, format!("Last sample at {last:.3} s"));
            }
            Err(message) => {
                ui.colored_label(ERROR, message);
            }
        }
    });
    ui.horizontal_wrapped(|ui| {
        field(
            ui,
            "Samples",
            egui::DragValue::new(&mut sequence.samples).range(1..=u32::MAX),
        );
        field(ui, "Bounces", egui::DragValue::new(&mut sequence.bounces));
        field(ui, "Seed", egui::DragValue::new(&mut sequence.seed));
        ui.checkbox(&mut sequence.denoise, "Noise reduction");
    });
}
