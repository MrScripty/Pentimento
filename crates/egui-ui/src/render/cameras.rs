//! Views that the project keeps.
use crate::{
    asks::Asks,
    egui::Ui,
    icons::Mark,
    theme::ROW,
    widgets::{IconButton, Section, TextAnswer, hint, list_name, renames, text_field},
};
use pentimento_ipc::{LookCommand, LookState};

#[derive(Default)]
pub(super) struct Cameras {
    renaming: Option<u32>,
}

pub(super) fn show(ui: &mut Ui, look: &LookState, own: &mut Cameras, asks: &mut Asks) {
    let save = |ui: &mut Ui| {
        if IconButton::new(Mark::Add, "Save this view").clicked(ui) {
            asks.look(LookCommand::SaveCamera);
        }
    };
    let mut commands = Vec::new();
    let contents = |ui: &mut Ui| {
        if look.cameras.is_empty() {
            hint(ui, "Save a view with its lens to come back to it.");
        }
        ui.spacing_mut().item_spacing.y = 1.0;
        for camera in &look.cameras {
            let (id, name) = (camera.id, &*camera.name);
            ui.push_id(id, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    let room = ui.available_width() - 2.0 * (ROW + 2.0);
                    if own.renaming == Some(id) {
                        match text_field(ui, "Name of the camera", name, room, true) {
                            TextAnswer::None => {}
                            TextAnswer::Left => own.renaming = None,
                            TextAnswer::Entered(name) => {
                                own.renaming = None;
                                commands.push(LookCommand::RenameCamera { id, name });
                            }
                        }
                    } else {
                        let about = "Click to look through it, double-click to rename.";
                        let button = list_name(ui, name, false, room, about);
                        if renames(&button) {
                            own.renaming = Some(id);
                        } else if button.clicked() {
                            commands.push(LookCommand::UseCamera { id });
                        }
                    }
                    let update = format!("Give {name} the present view");
                    if IconButton::new(Mark::Camera, &update).clicked(ui) {
                        commands.push(LookCommand::UpdateCamera { id });
                    }
                    let remove = format!("Remove {name}");
                    if IconButton::new(Mark::Trash, &remove).clicked(ui) {
                        commands.push(LookCommand::RemoveCamera { id });
                    }
                });
            });
        }
    };
    Section::new("Saved cameras").show_with(ui, save, contents);
    for command in commands {
        asks.look(command);
    }
}
