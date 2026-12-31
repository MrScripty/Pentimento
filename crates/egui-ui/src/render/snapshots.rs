//! Kept pictures of the traced view, beside the present one or instead of its light.
use crate::{
    asks::Asks,
    egui::{self, Sense, Ui, WidgetInfo},
    icons::Mark,
    theme::{ACCENT, ACTIVE, ON_ACCENT, ROUND, ROW, STRONG},
    widgets::{IconButton, Section, TextAnswer, Tip, hint, list_name, renames, text_field},
};
use pentimento_ipc::{Comparison, RenderPageCommand, RenderPageState, UiToBevy};

#[derive(Default)]
pub(super) struct Snapshots {
    renaming: Option<u32>,
}

fn ask(asks: &mut Asks, command: RenderPageCommand) {
    asks.send(UiToBevy::RenderPage(command));
}

pub(super) fn show(ui: &mut Ui, page: &RenderPageState, own: &mut Snapshots, asks: &mut Asks) {
    if !page.view.traced {
        return;
    }
    let keep = |ui: &mut Ui| {
        if IconButton::new(Mark::Add, "Keep a snapshot").clicked(ui) {
            ask(asks, RenderPageCommand::TakeSnapshot);
        }
    };
    let mut commands = Vec::new();
    let contents = |ui: &mut Ui| {
        if page.snapshots.is_empty() {
            let about = "Keep the picture with its lights to compare it with later ones.";
            hint(ui, about);
        }
        ui.spacing_mut().item_spacing.y = 1.0;
        for kept in &page.snapshots {
            let (id, name) = (kept.id, &*kept.name);
            let shown = page.comparison.filter(|c| c.snapshot == id);
            ui.push_id(id, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    if shown.is_some() {
                        let row = egui::vec2(ui.available_width(), ROW);
                        let row = egui::Rect::from_min_size(ui.cursor().min, row);
                        ui.painter().rect_filled(row, ROUND, ACTIVE);
                    }
                    let room = ui.available_width() - 2.0 * (ROW + 2.0);
                    if own.renaming == Some(id) {
                        match text_field(ui, "Name of the snapshot", name, room, true) {
                            TextAnswer::None => {}
                            TextAnswer::Left => own.renaming = None,
                            TextAnswer::Entered(name) => {
                                own.renaming = None;
                                commands.push(RenderPageCommand::RenameSnapshot { id, name });
                            }
                        }
                    } else {
                        let about =
                            "Click to compare it with the present picture, double-click to rename.";
                        let button = list_name(ui, name, shown.is_some(), room, about);
                        if renames(&button) {
                            own.renaming = Some(id);
                        } else if button.clicked() {
                            let divider = page.comparison.map_or(0.5, |c| c.divider);
                            let with = shown.is_none().then_some(Comparison {
                                snapshot: id,
                                divider,
                            });
                            commands.push(RenderPageCommand::Compare(with));
                        }
                    }
                    let restore = format!("Bring back the light of {name}");
                    let tip = Tip::new(&restore)
                        .hint("Lights, surroundings and exposure are as they were. Undo returns.");
                    let button = IconButton::new(Mark::Reset, &restore).tip(tip);
                    if button.clicked(ui) {
                        commands.push(RenderPageCommand::RestoreSnapshot { id });
                    }
                    let remove = format!("Remove {name}");
                    if IconButton::new(Mark::Trash, &remove).clicked(ui) {
                        commands.push(RenderPageCommand::RemoveSnapshot { id });
                    }
                });
            });
        }
        if page.comparison.is_some() {
            hint(
                ui,
                "The snapshot is at the left of the line. Drag the line to move it.",
            );
        }
    };
    Section::new("Snapshots").show_with(ui, keep, contents);
    for command in commands {
        ask(asks, command);
    }
}

/// The line between the snapshot and the present picture, with a handle to drag.
pub(super) fn divider(ctx: &egui::Context, scene: egui::Rect, now: Comparison, asks: &mut Asks) {
    let window = ctx.viewport_rect();
    let inside = scene.x_range().shrink(14.0);
    if inside.span() <= 0.0 {
        return;
    }
    let x = inside.clamp(window.left() + now.divider * window.width());
    let line = ctx
        .layer_painter(egui::LayerId::background())
        .with_clip_rect(scene);
    line.vline(x, scene.y_range(), egui::Stroke::new(1.5, ACCENT));
    let size = egui::vec2(26.0, 26.0);
    let place = egui::Rect::from_center_size(egui::pos2(x, scene.center().y), size);
    egui::Area::new(egui::Id::new("divider of the comparison"))
        .order(egui::Order::Middle)
        .fixed_pos(place.min)
        .constrain(false)
        .show(ctx, |ui| {
            let (rect, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
            let name = "Divider between snapshot and picture";
            response.widget_info(|| WidgetInfo::slider(true, f64::from(now.divider) * 100.0, name));
            let edge = if response.has_focus() { STRONG } else { ACCENT };
            let painter = ui.painter();
            painter.circle(rect.center(), 11.0, ACCENT, egui::Stroke::new(1.5, edge));
            let arrows = rect.shrink(4.0);
            let stroke = egui::Stroke::new(1.5, ON_ACCENT);
            let path = "M9 7 L4 12 L9 17 M15 7 L20 12 L15 17";
            crate::icons::draw(painter, arrows, path, stroke);
            let mut next = None;
            if response.dragged()
                && let Some(pointer) = response.interact_pointer_pos()
            {
                next = Some(pointer.x);
            }
            if response.has_focus() {
                let step = window.width() / 50.0;
                let pressed = |key| ui.input(|i| i.key_pressed(key));
                ui.memory_mut(|m| {
                    let arrows = egui::EventFilter {
                        horizontal_arrows: true,
                        ..Default::default()
                    };
                    m.set_focus_lock_filter(response.id, arrows);
                });
                if pressed(egui::Key::ArrowLeft) {
                    next = Some(x - step);
                } else if pressed(egui::Key::ArrowRight) {
                    next = Some(x + step);
                }
            }
            response.on_hover_cursor(egui::CursorIcon::ResizeHorizontal);
            if let Some(next) = next {
                let divider = (inside.clamp(next) - window.left()) / window.width();
                let divider = divider.clamp(0.0, 1.0);
                if divider != now.divider {
                    ask(
                        asks,
                        RenderPageCommand::Compare(Some(Comparison { divider, ..now })),
                    );
                }
            }
        });
}
