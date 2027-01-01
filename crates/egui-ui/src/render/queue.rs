//! The render queue: what is being made, what waits, and baking light.
use crate::{
    asks::Asks,
    egui::{self, Ui},
    file_dialog,
    icons::Mark,
    state::{EguiUiRuntime, EguiUiSnapshot},
    theme::{ACCENT, MUTED, ROW, WELL},
    widgets::{IconButton, Section, hint, wide_action},
};
use pentimento_frontend_core::{files::FileOperation, render::queued};
use pentimento_ipc::{QueuedPhase, RenderQueueCommand, UiToBevy};

pub(super) fn show(
    ui: &mut Ui,
    state: &EguiUiSnapshot,
    runtime: &mut EguiUiRuntime,
    asks: &mut Asks,
) {
    let queue = &state.render_queue;
    let open = queue.jobs.iter().filter(|job| {
        matches!(
            job.phase,
            QueuedPhase::Waiting | QueuedPhase::Running { .. }
        )
    });
    let open = open.count();
    let note = if open > 0 {
        open.to_string()
    } else {
        String::new()
    };
    let mut commands = Vec::new();
    Section::new("Render queue").note(&note).show(ui, |ui| {
        if queue.jobs.is_empty() {
            hint(
                ui,
                "Pictures, animations and light maps are made here while you go on working.",
            );
        }
        for job in &queue.jobs {
            ui.push_id(job.id, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    let room = ui.available_width() - ROW - 2.0;
                    let size = egui::vec2(room, ROW);
                    let line = egui::Layout::left_to_right(egui::Align::Center);
                    ui.allocate_ui_with_layout(size, line, |ui| {
                        ui.add(egui::Label::new(&job.name).truncate());
                    });
                    let running = matches!(job.phase, QueuedPhase::Running { .. });
                    let label = match running {
                        true => format!("Give up {}", job.name),
                        false => format!("Take {} off the list", job.name),
                    };
                    if IconButton::new(Mark::Trash, &label).clicked(ui) {
                        commands.push(RenderQueueCommand::Remove { id: job.id });
                    }
                });
                let told = queued(job, queue.paused);
                if job.phase == QueuedPhase::Failed {
                    hint(ui, told);
                } else {
                    let told = egui::RichText::new(told).color(MUTED);
                    let label = ui.add(egui::Label::new(told).truncate());
                    if let Some(message) = &job.message {
                        label.on_hover_text(message);
                    }
                }
                if let QueuedPhase::Running { share, .. } = job.phase {
                    bar(ui, share);
                }
            });
        }
        if open > 0 {
            let label = if queue.paused {
                "Go on with the queue"
            } else {
                "Pause the queue"
            };
            if wide_action(ui, true, label) {
                commands.push(RenderQueueCommand::Pause(!queue.paused));
            }
        }
        if queue.jobs.len() > open && wide_action(ui, true, "Clear finished jobs") {
            commands.push(RenderQueueCommand::Clear);
        }
        let ready = state.project.available && !state.project.active;
        if wide_action(ui, ready, "Animate the camera\u{2026}") {
            file_dialog::ask_camera(state, runtime);
        }
        if wide_action(ui, ready, "Bake light onto the selection\u{2026}") {
            file_dialog::ask(FileOperation::Bake, state, runtime);
        }
    });
    for command in commands {
        asks.send(UiToBevy::RenderQueue(command));
    }
}

fn bar(ui: &mut Ui, share: f32) {
    let size = egui::vec2(ui.available_width(), 3.0);
    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    ui.painter().rect_filled(rect, 1.5, WELL);
    let mut done = rect;
    done.set_width(rect.width() * share.clamp(0.0, 1.0));
    ui.painter().rect_filled(done, 1.5, ACCENT);
}
