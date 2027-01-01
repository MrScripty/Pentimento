//! The arrangement: menus along the top, options below them, tools at the left, the
//! dock at the right, a graph below the object, and what floats above all of that.
use crate::{
    asks::{Asks, SurfaceEdit},
    egui::{self, Panel, Ui},
    graph, modeling, notices, object, paint, render, sculpt,
    state::{EguiUiRuntime, EguiUiSnapshot},
    theme::{self, LINE, PANEL},
    toolbar,
    widgets::hint,
};
use pentimento_ipc::{
    EditMode, LookCommand, PaintedHeightCommand, ProjectCommand, RenderPageCommand,
    RenderQueueCommand, UiToBevy,
};

use pentimento_frontend_core::workspace::{
    DOCK_WIDTH, OPTIONS_HEIGHT, STRIP_WIDTH, Tool, tool_height,
};

/// Commands and the space left for the host's scene in logical egui points.
pub struct WorkspaceOutput {
    pub commands: Vec<UiToBevy>,
    pub scene: egui::Rect,
}

/// Use the full viewport and configure the context with Pentimento's theme.
pub fn show_root_ui(
    ctx: &egui::Context,
    snapshot: &mut EguiUiSnapshot,
    runtime: &mut EguiUiRuntime,
) -> Vec<UiToBevy> {
    if !runtime.started {
        theme::apply(ctx);
    }
    let ui = Ui::new(
        ctx.clone(),
        egui::Id::new("pentimento_viewport"),
        egui::UiBuilder::new()
            .layer_id(egui::LayerId::background())
            .max_rect(ctx.viewport_rect()),
    );
    workspace_panels(ui, snapshot, runtime).commands
}

/// Occupy the remaining area of an existing UI, leaving the host's theme
/// and input preferences intact. Mount one editor per context. Menus, modal
/// dialogs and shortcuts belong to the whole viewport. The host can consume
/// its own shortcuts before calling this function. Use [EguiUiRuntime::ui_regions]
/// to keep scene input out of the controls and floating windows.
pub fn show_workspace(
    parent: &mut Ui,
    snapshot: &mut EguiUiSnapshot,
    runtime: &mut EguiUiRuntime,
) -> WorkspaceOutput {
    let area = parent.available_rect_before_wrap();
    let mut child = parent.new_child(
        egui::UiBuilder::new()
            .id_salt("pentimento_workspace")
            .layout(egui::Layout::top_down(egui::Align::Min))
            .max_rect(area),
    );
    child.shrink_clip_rect(area);
    parent.advance_cursor_after_rect(area);
    workspace_panels(child, snapshot, runtime)
}

fn workspace_panels(
    mut ui: Ui,
    snapshot: &mut EguiUiSnapshot,
    runtime: &mut EguiUiRuntime,
) -> WorkspaceOutput {
    let context = ui.ctx().clone();
    let ctx = &context;
    let mut asks = Asks::default();
    if runtime.has_deferred_input() {
        ctx.request_repaint();
    }
    runtime.start_frame(ctx, snapshot, &mut asks);
    keyboard(ctx, runtime);
    render::keys(ctx, snapshot, runtime, &mut asks);
    let state = &*snapshot;
    let bar = Panel::top("toolbar")
        .exact_size(toolbar::HEIGHT)
        .frame(egui::Frame::NONE.fill(theme::TOOLBAR));
    region(bar, &mut ui, runtime, |ui, runtime| {
        toolbar::show(ui, state, runtime, &mut asks)
    });
    if state.edit_mode != EditMode::None {
        workspace(&mut ui, state, runtime, &mut asks);
    } else {
        dock(&mut ui, EditMode::None, runtime, |ui, runtime| {
            object::show(ui, state, runtime, &mut asks)
        });
        graph::object_pane(&mut ui, state, runtime, &mut asks);
    }
    // What is left shows the scene.
    let scene = ui.available_rect_before_wrap();
    if state.edit_mode == EditMode::Paint {
        paint::cards(ctx, scene, state, runtime, &mut asks);
    }
    if state.edit_mode == EditMode::MeshEdit {
        modeling::menu(ctx, state, runtime, &mut asks);
    }
    if state.edit_mode == EditMode::Render
        && let Some(page) = &state.render_page
    {
        render::overlay(ctx, scene, state, page, runtime, &mut asks);
    }
    crate::add_menu::show(ctx, state, runtime, &mut asks);
    let dismissed = notices::show(ctx, state, runtime);
    crate::file_dialog::show(ctx, state, runtime, &mut asks);

    if runtime.modal_open() {
        runtime.ui_regions.push(ctx.viewport_rect());
    }
    // Menus and cards extend beyond the fixed panels. Include their actual areas in the
    // same native hit-test contract.
    let floating = ctx.memory(|memory| {
        let areas = memory.areas();
        areas
            .visible_layer_ids()
            .into_iter()
            .filter(|layer| matches!(layer.order, egui::Order::Middle | egui::Order::Foreground))
            .filter_map(|layer| memory.area_rect(layer.id))
            .collect::<Vec<_>>()
    });
    runtime.ui_regions.extend(floating);
    if dismissed {
        snapshot.error = None;
    }
    runtime.object.browser.end_frame(snapshot, &mut asks);
    let now = ctx.input(|i| i.time);
    let commands = asks.finish(&mut snapshot.live, &mut snapshot.surface, now);
    WorkspaceOutput { commands, scene }
}

/// Tab belongs to the scene as long as no control has the keyboard: the renderer enters
/// and leaves mesh editing with it. F6 brings the keyboard to the controls, from where
/// Tab goes on and Escape leads back.
fn keyboard(ctx: &egui::Context, runtime: &EguiUiRuntime) {
    let wanted = ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::F6));
    ctx.memory_mut(|memory| {
        if memory.focused().is_none() {
            if wanted {
                memory.move_focus(egui::FocusDirection::Next);
            } else if !runtime.modal_open() {
                memory.move_focus(egui::FocusDirection::None);
            }
        }
    });
}

/// Adds a panel and remembers that strokes do not start on it.
fn region(
    panel: Panel,
    ui: &mut Ui,
    runtime: &mut EguiUiRuntime,
    contents: impl FnOnce(&mut Ui, &mut EguiUiRuntime),
) {
    let shown = panel
        .resizable(false)
        .show_separator_line(true)
        .show(ui, |ui| contents(ui, runtime));
    runtime.ui_regions.push(shown.response.rect);
}

/// Each mode keeps for itself how far it is scrolled and what is folded.
fn dock(
    ui: &mut Ui,
    mode: EditMode,
    runtime: &mut EguiUiRuntime,
    contents: impl FnOnce(&mut Ui, &mut EguiUiRuntime),
) {
    let width = DOCK_WIDTH.min(ui.available_width() * 0.6);
    let panel = Panel::right("dock")
        .exact_size(width)
        .frame(egui::Frame::NONE.fill(PANEL));
    region(panel, ui, runtime, |ui, runtime| {
        egui::ScrollArea::vertical()
            .id_salt(format!("{mode:?}"))
            .auto_shrink([false; 2])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                contents(ui, runtime);
            });
    });
}

fn workspace(ui: &mut Ui, state: &EguiUiSnapshot, runtime: &mut EguiUiRuntime, asks: &mut Asks) {
    let mode = state.edit_mode;
    let ready = match mode {
        EditMode::Paint => state.paint.is_some(),
        EditMode::Sculpt => state.sculpt.is_some(),
        EditMode::Render => state.render_page.is_some(),
        _ => state.mesh_edit_active,
    };
    let options = Panel::top("tool options")
        .exact_size(OPTIONS_HEIGHT)
        .frame(egui::Frame::NONE.fill(PANEL));
    region(options, ui, runtime, |ui, runtime| {
        options_line(ui, |ui| match mode {
            _ if !ready => {
                let missing = mode == EditMode::Sculpt && state.sculpt_received;
                hint(
                    ui,
                    if missing {
                        "This build has no sculpting engine."
                    } else {
                        "Waiting for the renderer."
                    },
                );
            }
            EditMode::Paint => paint::options(ui, state, runtime, asks),
            EditMode::Sculpt => sculpt::options(ui, state, runtime, asks),
            EditMode::Render => {
                if let Some(page) = &state.render_page {
                    render::options(ui, state, page, asks);
                }
            }
            _ => modeling::options(ui, state, asks),
        });
    });
    if !ready {
        return;
    }
    let strip = Panel::left("tool strip")
        .exact_size(STRIP_WIDTH)
        .frame(egui::Frame::NONE.fill(PANEL));
    region(strip, ui, runtime, |ui, _| match mode {
        EditMode::Paint => paint::strip(ui, state, asks),
        EditMode::Sculpt => sculpt::strip(ui, state, asks),
        EditMode::Render => {
            if let Some(page) = &state.render_page {
                render::strip(ui, page, asks);
            }
        }
        _ => modeling::strip(ui, state, asks),
    });
    dock(ui, mode, runtime, |ui, runtime| match mode {
        EditMode::Paint => paint::dock(ui, state, runtime, asks),
        EditMode::Sculpt => sculpt::dock(ui, state, runtime, asks),
        EditMode::Render => render::dock(ui, state, runtime, asks),
        _ => modeling::dock(ui, state, asks),
    });
    match mode {
        EditMode::Paint => graph::pane(ui, state, runtime, asks),
        EditMode::Render => graph::object_pane(ui, state, runtime, asks),
        _ => {}
    }
}

/// One line of controls that scrolls sideways when the window is too narrow.
fn options_line(ui: &mut Ui, contents: impl FnOnce(&mut Ui)) {
    let width = ui.available_width();
    egui::ScrollArea::horizontal()
        .auto_shrink([false; 2])
        .show(ui, |ui| {
            let line = egui::Layout::left_to_right(egui::Align::Center);
            ui.allocate_ui_with_layout(egui::vec2(width, OPTIONS_HEIGHT), line, |ui| {
                ui.set_min_height(OPTIONS_HEIGHT);
                ui.spacing_mut().item_spacing.x = 8.0;
                ui.add_space(10.0);
                contents(ui);
                ui.add_space(8.0);
            });
        });
}

/// Pushes what follows in a line of options to its right end. `width` is what comes.
pub(crate) fn spring(ui: &mut Ui, name: &str, contents: impl FnOnce(&mut Ui)) {
    let id = ui.id().with(name);
    let width: f32 = ui.data(|d| d.get_temp(id)).unwrap_or(0.0);
    let gap = ui.spacing().item_spacing.x;
    let free = ui.max_rect().right() - ui.cursor().left() - width - gap - 12.0;
    ui.add_space(free.max(0.0));
    let line = egui::Layout::left_to_right(egui::Align::Center);
    let shown = ui.with_layout(line, contents);
    let now = shown.response.rect.width();
    if (now - width).abs() > 0.5 {
        ui.data_mut(|d| d.insert_temp(id, now));
        ui.ctx().request_repaint();
    }
}

pub(crate) fn tool_strip<T: Copy + PartialEq>(
    ui: &mut Ui,
    current: T,
    enabled: bool,
    tools: &[Tool<T>],
) -> Option<T> {
    let mut chosen = None;
    let height = tool_height(ui.ctx().content_rect().height());
    egui::ScrollArea::vertical()
        .auto_shrink([false; 2])
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            ui.add_space(4.0);
            let mut group = None;
            for tool in tools {
                if group.is_some_and(|g| g != tool.group) {
                    let (_, rect) = ui.allocate_space(egui::vec2(STRIP_WIDTH, 7.0));
                    let line = egui::Stroke::new(1.0, LINE);
                    ui.painter().hline(rect.x_range(), rect.center().y, line);
                }
                group = Some(tool.group);
                ui.horizontal(|ui| {
                    ui.add_space(5.0);
                    let tip = crate::widgets::Tip::new(tool.label)
                        .key(tool.key.unwrap_or_default())
                        .hint(tool.hint);
                    let on = tool.tool == current;
                    let button = crate::widgets::IconButton::of(tool.icon, tool.label)
                        .on(on)
                        .enabled(enabled)
                        .size(34.0, height, 22.0)
                        .tip(tip);
                    if button.clicked(ui) && !on {
                        chosen = Some(tool.tool);
                    }
                });
            }
        });
    chosen
}

impl EguiUiRuntime {
    /// Asks once for what is only sent on request, and follows what the renderer did.
    fn start_frame(&mut self, ctx: &egui::Context, snapshot: &mut EguiUiSnapshot, asks: &mut Asks) {
        if !self.started {
            asks.send(UiToBevy::GetDepthViewState);
            asks.look(LookCommand::GetState);
            asks.send(UiToBevy::ProjectCommand(ProjectCommand::GetState));
            self.started = true;
        }
        if self.last_mode != Some(snapshot.edit_mode) {
            asks.send(UiToBevy::RequestBrushState);
            asks.height(PaintedHeightCommand::GetState);
            if snapshot.edit_mode == EditMode::Render {
                asks.send(UiToBevy::RenderPage(RenderPageCommand::GetState));
                asks.send(UiToBevy::RenderQueue(RenderQueueCommand::GetState));
            }
        }
        self.sync_from_snapshot(ctx, snapshot);
        self.last_mode = Some(snapshot.edit_mode);
        self.ui_regions.clear();
        if snapshot.live.editing().is_some() && snapshot.edit_mode != EditMode::Paint {
            asks.close_graph();
        }
        if !snapshot.edit_mode.on_objects() {
            asks.surface(SurfaceEdit::Close);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn depth_view_queries_on_first_frame_without_optimistic_enable() {
        let ctx = egui::Context::default();
        let mut snapshot = EguiUiSnapshot::default();
        let mut runtime = EguiUiRuntime::default();
        let mut first_commands = Vec::new();
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            first_commands.extend(show_root_ui(ui.ctx(), &mut snapshot, &mut runtime));
        });
        // This CPU-only harness consumes UI state without a texture renderer.
        output.textures_delta.clear();
        assert_eq!(
            first_commands
                .iter()
                .filter(|command| matches!(command, UiToBevy::GetDepthViewState))
                .count(),
            1
        );
        assert!(!snapshot.depth_view_available);
        assert!(!snapshot.depth_view_enabled);

        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let commands = show_root_ui(ui.ctx(), &mut snapshot, &mut runtime);
            assert!(!commands.iter().any(|command| matches!(
                command,
                UiToBevy::GetDepthViewState | UiToBevy::SetDepthView { .. }
            )));
        });
        output.textures_delta.clear();
    }
}
