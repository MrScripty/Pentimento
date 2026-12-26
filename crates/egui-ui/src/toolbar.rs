//! The bar along the top: file, edit and view menus, the modes, and the state of the
//! view. Keys that belong to the menus are taken here, too.
use crate::{
    asks::Asks,
    egui::{self, Key, Modifiers, Ui, WidgetInfo, WidgetType},
    file_dialog::FileDialog,
    state::{EguiUiRuntime, EguiUiSnapshot},
    theme::{self, ACCENT, HOVER, MUTED, ON_ACCENT, ROUND, TEXT},
    widgets::{Dropdown, Entry, History, Tip, within},
};
use pentimento_frontend_core::files::FileOperation;
use pentimento_ipc::{
    CameraCommand, EditMode, ModelingCommand, PaintCommand, ProjectCommand, SceneObjectCommand,
    SculptCommand, UiToBevy,
};

pub(crate) const HEIGHT: f32 = 48.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Action {
    Ask(FileOperation),
    /// Without a question when the project has a file.
    Save,
    ExportImages,
    Undo,
    Redo,
    Duplicate,
    Delete,
    Zoom(i8),
    Frame,
}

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
    let left = side(bar.left() + 14.0, middle.left() - 8.0);
    let line = egui::Layout::left_to_right(egui::Align::Center);
    within(ui, left, line, |ui| {
        if !narrow {
            let title = egui::RichText::new("Pentimento").size(16.0);
            let title = ui.label(title.color(theme::STRONG));
            // A little bolder than the font is.
            let at = title.rect.left_center() + egui::vec2(0.5, 0.0);
            let font = egui::FontId::proportional(16.0);
            let start = egui::Align2::LEFT_CENTER;
            ui.painter()
                .text(at, start, "Pentimento", font, theme::STRONG);
            ui.add_space(8.0);
        }
        menus(ui, state, runtime, asks);
    });
    within(ui, middle, line, |ui| {
        modes_group(ui, state, asks);
    });
    let right = side(middle.right() + 8.0, bar.right() - 14.0);
    let line = egui::Layout::right_to_left(egui::Align::Center);
    within(ui, right, line, |ui| {
        view_state(ui, state, asks);
    });
}

fn menus(ui: &mut Ui, state: &EguiUiSnapshot, runtime: &mut EguiUiRuntime, asks: &mut Asks) {
    use FileOperation::{Export, Import, New, Open, Render, Save};
    let ready = state.project.available && !state.project.active;
    let mut file = vec![
        Entry::new(Action::Ask(New), "New Project"),
        Entry::new(Action::Ask(Open), "Open...").key("Ctrl O"),
        Entry::new(Action::Save, "Save").key("Ctrl S"),
        Entry::new(Action::Ask(Save), "Save As...").key("Ctrl Shift S"),
        Entry::new(Action::Ask(Import), "Import model...").line(true),
        Entry::new(Action::Ask(Export), "Export model..."),
    ];
    for entry in &mut file {
        entry.enabled = ready;
    }
    let painting = state.edit_mode == EditMode::Paint;
    file.push(Entry::new(Action::ExportImages, "Export images...").enabled(painting));
    if let Some(look) = &state.look {
        let picture = Entry::new(Action::Ask(Render), "Save picture...");
        file.push(picture.enabled(ready && !look.busy));
    }
    ui.spacing_mut().item_spacing.x = 2.0;
    let notice = state.project.notice.as_deref().unwrap_or_default();
    let dropped = Dropdown::plain("File").note(notice).drop(ui, None, &file);
    if dropped.opened {
        asks.send(UiToBevy::ProjectCommand(ProjectCommand::GetState));
    }

    let [can_undo, can_redo] = history(state);
    let chosen = chosen(state);
    let edit = [
        Entry::new(Action::Undo, "Undo")
            .key("Ctrl Z")
            .enabled(can_undo),
        Entry::new(Action::Redo, "Redo")
            .key("Ctrl Shift Z")
            .enabled(can_redo),
        Entry::new(Action::Duplicate, "Duplicate")
            .key("Shift D")
            .enabled(chosen)
            .line(true),
        Entry::new(Action::Delete, "Delete")
            .key("Del")
            .enabled(chosen),
    ];
    let edit = Dropdown::plain("Edit").show(ui, None, &edit);
    let view = [
        Entry::new(Action::Zoom(2), "Zoom In"),
        Entry::new(Action::Zoom(-2), "Zoom Out"),
        Entry::new(Action::Frame, "Frame Object").key("."),
    ];
    let view = Dropdown::plain("View").show(ui, None, &view);
    let keys = file_keys(ui.ctx(), runtime);
    for action in [dropped.picked, edit, view, keys].into_iter().flatten() {
        run(action, state, runtime, asks);
    }
}

fn file_keys(ctx: &egui::Context, runtime: &EguiUiRuntime) -> Option<Action> {
    if runtime.modal_open() {
        return None;
    }
    ctx.input_mut(|i| {
        let shift = Modifiers::COMMAND | Modifiers::SHIFT;
        if i.consume_key(shift, Key::S) {
            Some(Action::Ask(FileOperation::Save))
        } else if i.consume_key(Modifiers::COMMAND, Key::S) {
            Some(Action::Save)
        } else if !i.modifiers.shift && i.consume_key(Modifiers::COMMAND, Key::O) {
            Some(Action::Ask(FileOperation::Open))
        } else {
            None
        }
    })
}

fn chosen(state: &EguiUiSnapshot) -> bool {
    state.edit_mode == EditMode::None && state.look.as_ref().is_some_and(|l| l.selected > 0)
}

/// Whether the mode at hand can undo and redo.
pub(crate) fn history(state: &EguiUiSnapshot) -> [bool; 2] {
    match state.edit_mode {
        EditMode::None => state
            .look
            .as_ref()
            .map_or([false; 2], |l| [l.can_undo, l.can_redo]),
        EditMode::MeshEdit => [state.modeling.can_undo, state.modeling.can_redo],
        EditMode::Paint => state
            .paint
            .as_ref()
            .map_or([false; 2], |p| [p.can_undo, p.can_redo]),
        EditMode::Sculpt => {
            let steps = &state.sculpt_history;
            [steps.undo_strokes, steps.redo_strokes].map(|s| s > 0 && !steps.active)
        }
    }
}

/// Undoes or redoes a step of the mode at hand.
pub(crate) fn step(state: &EguiUiSnapshot, step: History, asks: &mut Asks) {
    let undo = matches!(step, History::Undo);
    match (state.edit_mode, undo) {
        (EditMode::None, true) => asks.objects(SceneObjectCommand::Undo),
        (EditMode::None, false) => asks.objects(SceneObjectCommand::Redo),
        (EditMode::MeshEdit, true) => asks.modeling(ModelingCommand::Undo),
        (EditMode::MeshEdit, false) => asks.modeling(ModelingCommand::Redo),
        (EditMode::Paint, true) => asks.paint(PaintCommand::Undo),
        (EditMode::Paint, false) => asks.paint(PaintCommand::Redo),
        (EditMode::Sculpt, true) => asks.sculpt(SculptCommand::Undo),
        (EditMode::Sculpt, false) => asks.sculpt(SculptCommand::Redo),
    }
}

fn run(action: Action, state: &EguiUiSnapshot, runtime: &mut EguiUiRuntime, asks: &mut Asks) {
    let project = &state.project;
    match action {
        Action::Save => match &project.path {
            // Right after a stroke the editor may still be busy; it saves as soon as
            // it can.
            Some(path) if project.available && !project.blocked => {
                let path = path.clone();
                asks.send(UiToBevy::ProjectCommand(ProjectCommand::Save { path }));
            }
            _ => FileDialog::ask(FileOperation::Save, state, runtime),
        },
        Action::Ask(operation) => FileDialog::ask(operation, state, runtime),
        Action::ExportImages => runtime.paint.exporting = true,
        Action::Undo => step(state, History::Undo, asks),
        Action::Redo => step(state, History::Redo, asks),
        Action::Duplicate => asks.objects(SceneObjectCommand::Duplicate),
        Action::Delete => asks.objects(SceneObjectCommand::Delete),
        Action::Zoom(steps) => {
            let delta = steps.into();
            asks.send(UiToBevy::CameraCommand(CameraCommand::Zoom { delta }));
        }
        Action::Frame => asks.send(UiToBevy::CameraCommand(CameraCommand::Frame)),
    }
}

const MODES: [(EditMode, &str, &str); 4] = [
    (EditMode::None, "Object", "Select, move and add objects"),
    (
        EditMode::Paint,
        "Paint",
        "Paint on objects or a canvas (Shift+Tab)",
    ),
    (
        EditMode::Sculpt,
        "Sculpt",
        "Shape the selected object (Ctrl+Tab)",
    ),
    (
        EditMode::MeshEdit,
        "Edit mesh",
        "Model the selected object from vertices, edges and faces (Tab)",
    ),
];
fn mode_width(ui: &Ui, label: &str) -> f32 {
    let galley = ui
        .painter()
        .layout_no_wrap(label.into(), theme::font(), TEXT);
    galley.size().x + 28.0
}
fn modes_width(ui: &Ui) -> f32 {
    MODES.map(|m| mode_width(ui, m.1)).iter().sum::<f32>() + 14.0
}
fn modes_group(ui: &mut Ui, state: &EguiUiSnapshot, asks: &mut Asks) {
    let around = ui.max_rect();
    ui.painter().rect_filled(around, 6.0, theme::LINE);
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
fn view_state(ui: &mut Ui, state: &EguiUiSnapshot, asks: &mut Asks) {
    ui.spacing_mut().item_spacing.x = 10.0;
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
    }
    let reset = egui::Button::new("Reset Camera").frame_when_inactive(false);
    if ui.add(reset).clicked() {
        asks.send(UiToBevy::CameraCommand(CameraCommand::Reset));
    }
    let (_, rect) = {
        // The reason takes what is left beside the button.
        let reason = state.depth_view_reason.as_deref();
        let fallback = (!state.depth_view_available).then_some("Depth view is unavailable.");
        if let Some(reason) = reason.or(fallback) {
            let room = (ui.available_width() - 42.0).clamp(0.0, 220.0);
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
