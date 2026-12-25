//! Detail levels of the sculpted object: which one is shown, adding and deleting.
use crate::{
    asks::Asks,
    egui::{self, Ui},
    icons::Mark,
    theme::{MUTED, ROW, STRONG},
    widgets::{IconButton, Section, Tip, hint, wide_action},
};
use pentimento_frontend_core::numbers::grouped;
use pentimento_ipc::{SculptCommand, SculptLevelChange, SculptMeshInfo};

pub(super) fn show(ui: &mut Ui, mesh: &SculptMeshInfo, free: bool, asks: &mut Asks) {
    let levels = &mesh.levels;
    let several = levels.exist();
    let note = if several {
        format!("{} of {}", levels.current, levels.total)
    } else {
        String::new()
    };
    let mut change = |change| asks.sculpt(SculptCommand::Level { change });
    Section::new("Levels").note(&note).show(ui, |ui| {
        if several {
            ui.horizontal(|ui| {
                let button = |ui: &mut Ui, mark, label: &str, key: &str, about: &str, can: bool| {
                    let tip = Tip::new(label).key(key).hint(about);
                    let button = IconButton::new(mark, label).tip(tip).enabled(free && can);
                    button.size(36.0, 36.0, 17.0).boxed().clicked(ui)
                };
                let about = "Change large forms here. The detail of the higher levels moves along.";
                let can = levels.current > 1;
                if button(ui, Mark::Down, "Lower level", "Page Down", about, can) {
                    let level = levels.current - 1;
                    change(SculptLevelChange::Show { level });
                }
                let size = egui::vec2(ui.available_width() - 41.0, 36.0);
                let middle = egui::Layout::top_down(egui::Align::Center);
                ui.allocate_ui_with_layout(size, middle, |ui| {
                    ui.set_min_size(size);
                    ui.spacing_mut().item_spacing.y = 0.0;
                    ui.colored_label(STRONG, format!("Level {}", levels.current));
                    ui.colored_label(MUTED, format!("{} faces", grouped(mesh.faces as u64)));
                });
                let about = "Work on finer detail.";
                let can = levels.current < levels.total;
                if button(ui, Mark::Up, "Higher level", "Page Up", about, can) {
                    let level = levels.current + 1;
                    change(SculptLevelChange::Show { level });
                }
            });
        } else {
            hint(
                ui,
                "Levels let you change large forms later, while the fine detail moves along.",
            );
        }
        let add = if several {
            format!("Add level {}", levels.total + 1)
        } else {
            "Add a level".into()
        };
        let next = grouped(levels.next_faces as u64);
        if wide_action(
            ui,
            free && levels.can_add(),
            &format!("{add} with {next} faces"),
        ) {
            change(SculptLevelChange::Add);
        }
        if !levels.can_add() {
            let most = grouped(levels.max_faces as u64);
            let about = format!(
                "The free memory is enough for {most} faces at most. Close other programs or reduce the faces first."
            );
            hint(ui, about);
        }
        if several {
            ui.horizontal(|ui| delete(ui, mesh, free, change));
        }
    });
}

fn delete(
    ui: &mut Ui,
    mesh: &SculptMeshInfo,
    free: bool,
    mut change: impl FnMut(SculptLevelChange),
) {
    let levels = &mesh.levels;
    let (lower, higher) = (levels.current > 1, levels.current < levels.total);
    let gap = ui.spacing().item_spacing.x;
    let width = if lower && higher {
        (ui.available_width() - gap) / 2.0
    } else {
        ui.available_width()
    };
    let button = |ui: &mut Ui, label: &str, title: &str, about: String| {
        let button = egui::Button::new(label).min_size(egui::vec2(width, ROW));
        let response = ui.add_enabled(free, button);
        Tip::new(title).hint(&about).on(&response);
        response.clicked()
    };
    let level = levels.current;
    if lower {
        let about = format!("Level {level} becomes the lowest. The surface stays as it is.");
        if button(ui, "Delete lower", "Delete lower levels", about) {
            change(SculptLevelChange::DeleteLower);
        }
    }
    if higher {
        let about = format!("Level {level} becomes the highest. The finer detail is lost.");
        if button(ui, "Delete higher", "Delete higher levels", about) {
            change(SculptLevelChange::DeleteHigher);
        }
    }
}
