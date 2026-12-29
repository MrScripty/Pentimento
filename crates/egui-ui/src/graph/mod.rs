//! The graph of a material or mask, below the object it is for.
use crate::{
    asks::{Asks, SurfaceEdit},
    egui::{self, Key, Panel, Rect, Sense, Ui, WidgetInfo},
    icons::Mark,
    state::{EguiUiRuntime, EguiUiSnapshot},
    theme::{ACCENT, MUTED, PANEL},
    widgets::IconButton,
};
pub(crate) use pentimento_frontend_core::graph_editor::BAR;
use pentimento_frontend_core::graph_editor::{GRIP, LEAST, Open, SETTINGS, Subject, pane_height};
mod add_node;
mod canvas;
mod editor;
mod field;
pub(crate) mod masks;
mod node;
mod ramp;
mod settings;

pub(crate) use editor::Editor;
/// The nodes of the selected object's own material.
pub(crate) fn object_pane(
    ui: &mut Ui,
    state: &EguiUiSnapshot,
    runtime: &mut EguiUiRuntime,
    asks: &mut Asks,
) {
    if let Some(open) = Open::object(state) {
        show(ui, open, runtime, asks);
    }
}

/// The graph of the layer that is being worked on.
pub(crate) fn pane(
    ui: &mut Ui,
    state: &EguiUiSnapshot,
    runtime: &mut EguiUiRuntime,
    asks: &mut Asks,
) {
    if let Some(open) = Open::layer(state) {
        show(ui, open, runtime, asks);
    } else if state.live.editing().is_some()
        && state.live.graph().is_some()
        && state.live.catalog.is_some()
    {
        asks.close_graph();
    }
}

fn show(ui: &mut Ui, open: Open, runtime: &mut EguiUiRuntime, asks: &mut Asks) {
    let window = ui.ctx().content_rect().height();
    let most = (window - 200.0).max(LEAST);
    let height = pane_height(runtime.graph.state.height, window);
    let shown = Panel::bottom("graph")
        .exact_size(height)
        .resizable(false)
        .frame(egui::Frame::NONE.fill(PANEL))
        .show(ui, |ui| {
            let whole = ui.max_rect();
            let (grip, rest) = whole.split_top_bottom_at_y(whole.top() + GRIP);
            if let Some(height) = resize(ui, grip, height, most) {
                runtime.graph.state.height = Some(height);
            }
            let (bar, rest) = rest.split_top_bottom_at_y(rest.top() + BAR);
            let side = SETTINGS.min(rest.width() * 0.5);
            let (canvas, aside) = rest.split_left_right_at_x(rest.right() - side);
            let of_object = matches!(open.subject, Subject::Object(_));
            let shown = open.shown();
            let close = |ui: &mut Ui| {
                if IconButton::new(Mark::Close, "Close the graph").clicked(ui) {
                    if of_object {
                        asks.surface(SurfaceEdit::Close);
                    } else {
                        asks.close_graph();
                    }
                }
                let title = egui::RichText::new(&open.title).color(MUTED);
                ui.add(egui::Label::new(title).truncate());
            };
            let mut graph = open.graph;
            // The bar is drawn last but keeps the buttons of the owner at its end.
            let areas = editor::Areas { bar, canvas, aside };
            let mut edits = Vec::new();
            runtime.graph.show(
                ui,
                areas,
                &shown,
                &mut graph,
                &mut runtime.pictures,
                &mut edits,
                close,
            );
            for edit in edits {
                editor::send(edit, of_object, asks);
            }
            let line = egui::Stroke::new(1.0, crate::theme::LINE);
            let painter = ui.painter();
            painter.hline(whole.x_range(), whole.top(), line);
            painter.hline(whole.x_range(), bar.bottom(), line);
            painter.vline(aside.left(), aside.y_range(), line);
        });
    runtime.ui_regions.push(shown.response.rect);
}

/// The upper edge, which sets the height. Gives a new one.
fn resize(ui: &mut Ui, grip: Rect, height: f32, most: f32) -> Option<f32> {
    let id = ui.make_persistent_id("height");
    let response = ui.interact(grip, id, Sense::drag());
    response.widget_info(|| WidgetInfo::slider(true, height.into(), "Height of the graph"));
    if response.hovered() || response.dragged() || response.has_focus() {
        ui.set_cursor_icon(egui::CursorIcon::ResizeVertical);
        ui.painter().rect_filled(grip, 0.0, ACCENT);
    }
    let mut by = 0.0;
    if response.has_focus() {
        let filter = egui::EventFilter {
            vertical_arrows: true,
            ..Default::default()
        };
        ui.memory_mut(|m| m.set_focus_lock_filter(id, filter));
        let presses = |key| ui.input(|i| i.num_presses(key)) as f32;
        by = 24.0 * (presses(Key::ArrowUp) - presses(Key::ArrowDown));
    }
    if response.dragged() {
        by -= response.drag_delta().y;
    }
    (by != 0.0).then(|| (height + by).clamp(LEAST, most))
}
