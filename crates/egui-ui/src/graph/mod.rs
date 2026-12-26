//! The graph of a material or mask, below the object it is for.
use crate::{
    asks::{Asks, SurfaceEdit},
    egui::{self, Key, Panel, Rect, Sense, Ui, WidgetInfo},
    icons::Mark,
    state::{EguiUiRuntime, EguiUiSnapshot},
    theme::{ACCENT, MUTED, PANEL},
    widgets::IconButton,
};
use pentimento_frontend_core::{
    layer_rows,
    material_graph::{Catalog, MaterialGraph},
    pictures::Picture,
};
use std::{collections::HashMap, sync::Arc};

mod add_node;
mod canvas;
mod editor;
mod field;
pub(crate) mod masks;
mod node;
mod ramp;
mod settings;

pub(crate) use editor::Editor;
use editor::Subject;

const LEAST: f32 = 200.0;
const GRIP: f32 = 6.0;
pub(crate) const BAR: f32 = 36.0;
const SETTINGS: f32 = 264.0;

/// The graph that a pane shows, and whose it is.
struct Open<'a> {
    subject: Subject,
    title: String,
    catalog: &'a Catalog,
    graph: Arc<MaterialGraph>,
    pictures: &'a HashMap<u32, Picture>,
    /// A stroke is under way, and nothing may change.
    locked: bool,
}

/// The nodes of the selected object's own material.
pub(crate) fn object_pane(
    ui: &mut Ui,
    state: &EguiUiSnapshot,
    runtime: &mut EguiUiRuntime,
    asks: &mut Asks,
) {
    let (Some(graph), Some(catalog)) = (state.surface.shown(), &state.live.catalog) else {
        return;
    };
    let name = state.surface.object();
    let open = Open {
        subject: Subject::Object(name.into()),
        title: format!("Material of {name}"),
        catalog,
        graph,
        pictures: &state.surface.pictures,
        locked: false,
    };
    show(ui, open, runtime, asks);
}

/// The graph of the layer that is being worked on.
pub(crate) fn pane(
    ui: &mut Ui,
    state: &EguiUiSnapshot,
    runtime: &mut EguiUiRuntime,
    asks: &mut Asks,
) {
    let live = &state.live;
    let (Some(edited), Some(graph), Some(catalog)) = (live.editing(), live.graph(), &live.catalog)
    else {
        return;
    };
    // A graph belongs to the layer that is being worked on.
    let layers = state.paint.as_ref().filter(|p| p.on_object());
    let object = layers.and_then(|p| p.target.uv_layers.as_ref()?.receiver);
    let row = layer_rows(state).into_iter().find(|row| row.active);
    let row = row.filter(|row| row.id == edited.layer && object == Some(edited.mesh));
    let Some(row) = row else {
        return asks.close_graph();
    };
    let what = if edited.mask.is_none() {
        "Material"
    } else {
        "Mask"
    };
    let open = Open {
        subject: Subject::Layer(edited),
        title: format!("{what} of {}", row.name),
        catalog,
        graph,
        pictures: &live.pictures,
        locked: layers.is_some_and(|p| p.target.active),
    };
    show(ui, open, runtime, asks);
}

fn show(ui: &mut Ui, open: Open, runtime: &mut EguiUiRuntime, asks: &mut Asks) {
    let window = ui.ctx().content_rect().height();
    let most = (window - 200.0).max(LEAST);
    let wanted = runtime.graph.height.unwrap_or(window * 0.46);
    let height = wanted.clamp(LEAST, most).round();
    let shown = Panel::bottom("graph")
        .exact_size(height)
        .resizable(false)
        .frame(egui::Frame::NONE.fill(PANEL))
        .show(ui, |ui| {
            let whole = ui.max_rect();
            let (grip, rest) = whole.split_top_bottom_at_y(whole.top() + GRIP);
            if let Some(height) = resize(ui, grip, height, most) {
                runtime.graph.height = Some(height);
            }
            let (bar, rest) = rest.split_top_bottom_at_y(rest.top() + BAR);
            let side = SETTINGS.min(rest.width() * 0.5);
            let (canvas, aside) = rest.split_left_right_at_x(rest.right() - side);
            let of_object = matches!(open.subject, Subject::Object(_));
            let shown = editor::Shown {
                catalog: open.catalog,
                subject: open.subject,
                pictures: open.pictures,
                locked: open.locked,
            };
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
                if of_object {
                    edit.send_for_object(asks);
                } else {
                    edit.send(asks);
                }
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
