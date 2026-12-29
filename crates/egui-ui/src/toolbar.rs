//! The bar along the top: file, edit and view menus, the modes, and the state of the
//! view. Keys that belong to the menus are taken here, too.
use crate::{
    asks::Asks,
    egui::{self, Key, Modifiers, Ui, WidgetInfo, WidgetType},
    file_dialog,
    state::{EguiUiRuntime, EguiUiSnapshot},
    theme::{self, ACCENT, HOVER, MUTED, ON_ACCENT, ROUND, TEXT},
    widgets::{Dropdown, Entry, History, Tip, within},
};
use pentimento_frontend_core::files::FileOperation;
use pentimento_ipc::{CameraCommand, ProjectCommand, UiToBevy};

pub(crate) const HEIGHT: f32 = 48.0;

use pentimento_frontend_core::editor::{Action, Menu, Prompt};

pub(crate) fn show(
    ui: &mut Ui,
    state: &EguiUiSnapshot,
    runtime: &mut EguiUiRuntime,
    asks: &mut Asks,
) {
    let bar = ui.max_rect();
    // Equal sides keep the mode buttons in the middle whatever stands beside them.
    let modes = modes_width(ui);
    let middle = egui::Rect::from_center_size(bar.center(), egui::vec2(modes, 40.0));
    let narrow = bar.width() < 1000.0;
    let side = |left: f32, right: f32| {
        egui::Rect::from_min_max(
            egui::pos2(left, bar.top()),
            egui::pos2(right.max(left), bar.bottom()),
        )
    };
    let left = side(bar.left() + 16.0, middle.left() - 8.0);
    let line = egui::Layout::left_to_right(egui::Align::Center);
    within(ui, left, line, |ui| {
        if !narrow {
            let title = egui::RichText::new("Pentimento").size(17.0);
            let title = ui.label(title.color(theme::STRONG));
            // A little bolder than the font is.
            let at = title.rect.left_center() + egui::vec2(0.5, 0.0);
            let font = egui::FontId::proportional(17.0);
            let start = egui::Align2::LEFT_CENTER;
            ui.painter()
                .text(at, start, "Pentimento", font, theme::STRONG);
            // Reserve the same title width and gap across font backends.
            let navigation = left.left() + 94.0 + 16.0;
            ui.add_space((navigation - ui.cursor().min.x).max(0.0));
        }
        menus(ui, state, runtime, asks);
    });
    within(ui, middle, line, |ui| {
        modes_group(ui, state, asks);
    });
    let right = side(middle.right() + 8.0, bar.right() - 16.0);
    let line = egui::Layout::right_to_left(egui::Align::Center);
    within(ui, right, line, |ui| {
        view_state(ui, state, asks, narrow);
    });
}

fn menus(ui: &mut Ui, state: &EguiUiSnapshot, runtime: &mut EguiUiRuntime, asks: &mut Asks) {
    let entries = |menu: Menu| {
        menu.items(state)
            .into_iter()
            .map(|item| {
                Entry::new(item.action, item.label)
                    .key(item.key)
                    .line(item.divider)
                    .enabled(item.enabled)
            })
            .collect::<Vec<_>>()
    };
    let file = entries(Menu::File);
    ui.spacing_mut().item_spacing.x = 4.0;
    let notice = state.project.notice.as_deref().unwrap_or_default();
    let dropped = Dropdown::plain("File").note(notice).drop(ui, None, &file);
    if dropped.opened {
        asks.send(UiToBevy::ProjectCommand(ProjectCommand::GetState));
    }

    let edit = Dropdown::plain("Edit").show(ui, None, &entries(Menu::Edit));
    let view = Dropdown::plain("View").show(ui, None, &entries(Menu::View));
    let keys = menu_keys(ui.ctx(), runtime);
    for action in [dropped.picked, edit, view, keys].into_iter().flatten() {
        match action.run(state, |message| asks.send(message)) {
            Some(Prompt::File(operation)) => file_dialog::ask(operation, state, runtime),
            Some(Prompt::Images) => runtime.paint.exporting = true,
            None => {}
        }
    }
}

fn menu_keys(ctx: &egui::Context, runtime: &EguiUiRuntime) -> Option<Action> {
    if runtime.modal_open() {
        return None;
    }
    let editing = ctx.egui_wants_keyboard_input();
    ctx.input_mut(|i| {
        let shift = Modifiers::COMMAND | Modifiers::SHIFT;
        if i.consume_key(shift, Key::S) {
            Some(Action::Ask(FileOperation::Save))
        } else if i.consume_key(Modifiers::COMMAND, Key::S) {
            Some(Action::Save)
        } else if !i.modifiers.shift && i.consume_key(Modifiers::COMMAND, Key::O) {
            Some(Action::Ask(FileOperation::Open))
        } else if !editing && i.consume_key(Modifiers::NONE, Key::Period) {
            Some(Action::Frame)
        } else {
            None
        }
    })
}

pub(crate) use pentimento_frontend_core::editor::history;
use pentimento_frontend_core::editor::{MODES, history_step};

pub(crate) fn step(state: &EguiUiSnapshot, step: History, asks: &mut Asks) {
    asks.send(history_step(state.edit_mode, matches!(step, History::Redo)));
}

fn mode_width(ui: &Ui, label: &str) -> f32 {
    let galley = ui
        .painter()
        .layout_no_wrap(label.into(), theme::font(), TEXT);
    galley.size().x + 29.0
}
fn modes_width(ui: &Ui) -> f32 {
    MODES.map(|m| mode_width(ui, m.1)).iter().sum::<f32>() + 14.0
}
fn modes_group(ui: &mut Ui, state: &EguiUiSnapshot, asks: &mut Asks) {
    let around = ui.max_rect();
    ui.painter().rect_filled(around, 6.0, theme::MODE_GROUP);
    ui.spacing_mut().item_spacing.x = 2.0;
    ui.add_space(4.0);
    for (mode, label, hint) in MODES {
        let (_, rect) = ui.allocate_space(egui::vec2(mode_width(ui, label), 32.0));
        let id = ui.make_persistent_id(("mode", label));
        let response = ui.interact(rect, id, egui::Sense::click());
        let on = state.edit_mode == mode;
        response.widget_info(|| WidgetInfo::selected(WidgetType::Button, true, on, label));
        let (fill, color) = if on {
            (ACCENT, ON_ACCENT)
        } else if response.hovered() || response.has_focus() {
            (HOVER, theme::STRONG)
        } else {
            (egui::Color32::TRANSPARENT, TEXT)
        };
        ui.painter().rect_filled(rect, ROUND + 1, fill);
        let middle = egui::Align2::CENTER_CENTER;
        ui.painter()
            .text(rect.center(), middle, label, theme::font(), color);
        Tip::new(label).hint(hint).on(&response);
        if response.clicked() && !on {
            asks.send(UiToBevy::SetEditMode { mode });
        }
    }
}

/// From the right: speed, camera, the depth view with its reason, and how far the
/// materials of an opened project are.
fn view_state(ui: &mut Ui, state: &EguiUiSnapshot, asks: &mut Asks, narrow: bool) {
    let gap = if narrow { 5.0 } else { 16.0 };
    ui.spacing_mut().item_spacing.x = gap;
    if let Some([rate, time]) = state.render_stats.filter(|s| s[0] > 0.0) {
        let stat = |text: String| {
            egui::RichText::new(text)
                .monospace()
                .size(12.0)
                .color(MUTED)
        };
        let size = egui::vec2(56.0, 20.0);
        ui.add_sized(size, egui::Label::new(stat(format!("{time:.1}ms"))));
        ui.add_sized(size, egui::Label::new(stat(format!("{rate:.0} FPS"))));
    } else {
        ui.add_space(gap);
    }
    let reset = egui::Button::new("Reset Camera").frame_when_inactive(false);
    let width = if narrow { 96.0 } else { 108.0 };
    if ui.add_sized([width, 30.0], reset).clicked() {
        asks.send(UiToBevy::CameraCommand(CameraCommand::Reset));
    }
    let (_, rect) = {
        // The reason takes what is left beside the button.
        let reason = state.depth_view_reason.as_deref();
        let fallback = (!state.depth_view_available).then_some("Depth view is unavailable.");
        if let Some(reason) = reason.or(fallback) {
            let room = (ui.available_width() - 32.0 - gap).clamp(0.0, 220.0);
            if room > 60.0 {
                ui.allocate_ui(egui::vec2(room, HEIGHT - 4.0), |ui| {
                    let text = egui::RichText::new(reason).size(11.0).color(MUTED);
                    ui.add(egui::Label::new(text).wrap()).on_hover_text(reason);
                });
            }
        }
        ui.allocate_space(egui::vec2(32.0, 32.0))
    };
    let on = state.depth_view_enabled;
    let enabled = state.depth_view_available;
    let sense = if enabled {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let response = ui.interact(rect, ui.make_persistent_id("depth view"), sense);
    response
        .widget_info(|| WidgetInfo::selected(WidgetType::Button, enabled, on, "Toggle depth view"));
    let (fill, color) = if on {
        (ACCENT, ON_ACCENT)
    } else if enabled && response.hovered() {
        (HOVER, theme::STRONG)
    } else {
        (egui::Color32::TRANSPARENT, TEXT)
    };
    let color = if enabled {
        color
    } else {
        color.gamma_multiply(0.5)
    };
    ui.painter().rect_filled(rect, ROUND + 1, fill);
    let font = egui::FontId::proportional(16.0);
    let middle = egui::Align2::CENTER_CENTER;
    ui.painter().text(rect.center(), middle, "D", font, color);
    Tip::new("Depth View")
        .hint(state.depth_view_reason.as_deref().unwrap_or_default())
        .on(&response);
    if response.clicked() {
        asks.send(UiToBevy::SetDepthView { enabled: !on });
    }
    material_progress(ui, state.materials);
}

fn material_progress(ui: &mut Ui, [done, total]: [usize; 2]) {
    if done < total {
        let text = format!("Working out materials: {done} of {total}");
        let text = egui::RichText::new(text).size(12.0).color(TEXT);
        ui.add(egui::Label::new(text).truncate())
            .on_hover_text("You can go on working. Pictures wait for the materials.");
    }
}
