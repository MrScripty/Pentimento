//! The layers of the canvas or the object, from the top down.
use super::{gallery::Gallery, held};
use crate::{
    asks::Asks,
    egui::{self, Key, Modifiers, Rect, Sense, Ui, WidgetInfo, WidgetType},
    icons::{self, Mark},
    state::{EguiUiRuntime, EguiUiSnapshot},
    theme::{self, ACCENT, ACTIVE, HOVER, MUTED, RAISED, ROUND, ROW, STRONG, TEXT, WELL},
    widgets::{
        Dropdown, Entry, IconButton, Slider, TextAnswer, Tip, hint, notice, text_field,
        wide_action, within,
    },
};
use pentimento_frontend_core::{
    LayerEdit, LayerRow, NativePaintState, add_layer, layer_command, layer_rows,
};
use pentimento_ipc::UvLayerCommand;

const LINE: f32 = 30.0;
/// Longer lists scroll, so that the buttons below stay near.
const HIGHEST: f32 = 258.0;
const LEAST: f32 = 94.0;

/// What is under way in the list.
#[derive(Default)]
pub(super) struct Layers {
    renaming: Option<u32>,
    dragged: Option<Dragged>,
}
/// A layer that follows the pointer.
struct Dragged {
    layer: u32,
    /// The line it is over, once it has left its own.
    over: Option<usize>,
}

/// Edits of the list, sent for the canvas or the object.
struct Edits<'a> {
    on_object: bool,
    held: bool,
    asks: &'a mut Asks,
}
impl Edits<'_> {
    fn edit(&mut self, layer: u32, edit: LayerEdit) {
        let command = layer_command(self.on_object, layer, edit).filter(|_| !self.held);
        if let Some(command) = command {
            self.asks.paint(command);
        }
    }
}

pub(super) fn show(
    ui: &mut Ui,
    state: &EguiUiSnapshot,
    paint: &NativePaintState,
    runtime: &mut EguiUiRuntime,
    asks: &mut Asks,
) {
    let on_object = paint.on_object();
    let object = paint.target.uv_layers.as_ref();
    let rows = layer_rows(state);
    let held = held(paint);
    if let Some(object) = object.filter(|o| on_object && !o.receivers.is_empty()) {
        let objects: Vec<_> = object
            .receivers
            .iter()
            .map(|r| Entry::new(r.mesh_id, &*r.name))
            .collect();
        ui.add_enabled_ui(!paint.target.active, |ui| {
            let menu = Dropdown::new("Object").placeholder("Click an object to paint it");
            if let Some(mesh_id) = menu.show(ui, object.receiver, &objects) {
                asks.layers(UvLayerCommand::SelectReceiver { mesh_id });
            }
        });
    }
    if rows.is_empty() {
        runtime.paint.choosing = None;
        if !on_object {
            hint(ui, "This canvas has no layers yet.");
        } else if object.is_none_or(|o| o.receiver.is_none()) {
            hint(ui, "Paint on an object to see its layers here.");
        } else if wide_action(ui, !held, "Add layers to this object") {
            asks.layers(UvLayerCommand::Enable);
        }
    } else {
        let mut edits = Edits {
            on_object,
            held,
            asks,
        };
        let active = rows.iter().find(|row| row.active);
        settings(ui, state, active, &mut edits);
        list(ui, &rows, &mut runtime.paint.layers, &mut edits);
        actions(ui, &rows, active, &mut runtime.paint.choosing, &mut edits);
    }
    if object.is_some_and(|o| o.conflicted) {
        notice(
            ui,
            "This object's texture was changed elsewhere. Reopen the project before painting it.",
        );
    }
}

/// Blending, locks and opacity of the active layer.
fn settings(ui: &mut Ui, state: &EguiUiSnapshot, active: Option<&LayerRow>, edits: &mut Edits) {
    ui.add_enabled_ui(!edits.held && active.is_some(), |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 3.0;
            let modes = state.catalog.blend_modes.iter();
            let modes: Vec<_> = modes.map(|m| Entry::new(m.mode, &*m.label)).collect();
            let menu = Dropdown::new("Blending").width(ui.available_width() - 2.0 * (ROW + 3.0));
            let mode = menu.show(ui, active.map(|a| a.blend), &modes);
            let alpha = active.is_some_and(|a| a.alpha_locked);
            let tip = Tip::new("Lock transparency")
                .hint("Recolor what is painted without adding or removing any.");
            let alpha_button = IconButton::new(Mark::AlphaLock, "Lock transparency")
                .on(alpha)
                .tip(tip);
            let alpha_clicked = alpha_button.clicked(ui);
            let locked = active.is_some_and(|a| a.locked);
            let mark = if locked { Mark::Lock } else { Mark::Unlock };
            let lock_clicked = IconButton::new(mark, "Lock layer").on(locked).clicked(ui);
            if let Some(active) = active {
                if let Some(mode) = mode {
                    edits.edit(active.id, LayerEdit::Blend(mode));
                }
                if alpha_clicked {
                    edits.edit(active.id, LayerEdit::AlphaLock(!alpha));
                }
                if lock_clicked {
                    edits.edit(active.id, LayerEdit::Lock(!locked));
                }
            }
        });
        let opacity = active.map_or(1.0, |a| a.opacity);
        let asked = Slider::percent(ui, "Layer opacity", opacity, "");
        if let (Some(opacity), Some(active)) = (asked, active) {
            edits.edit(active.id, LayerEdit::Opacity(opacity));
        }
    });
}

fn list(ui: &mut Ui, rows: &[LayerRow], layers: &mut Layers, edits: &mut Edits) {
    let margin = egui::Margin::same(1);
    let frame = egui::Frame::NONE.fill(WELL).corner_radius(ROUND);
    frame.inner_margin(margin).show(ui, |ui| {
        ui.set_min_size(egui::vec2(ui.available_width(), LEAST));
        let area = egui::ScrollArea::vertical().max_height(HIGHEST);
        let list = area.auto_shrink([false, true]).id_salt("layers");
        list.show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            let mut lines = Vec::new();
            for (index, row) in rows.iter().enumerate() {
                let (_, line) = ui.allocate_space(egui::vec2(ui.available_width(), LINE));
                lines.push(line);
                ui.push_id(row.id, |ui| {
                    let line = Line {
                        row,
                        index,
                        count: rows.len(),
                        rect: line,
                    };
                    line.show(ui, layers, edits);
                });
            }
            drag(ui, rows, &lines, layers, edits);
        });
    });
}

/// Shows where a dragged layer will land, and moves it there when it is let go.
fn drag(ui: &Ui, rows: &[LayerRow], lines: &[Rect], layers: &mut Layers, edits: &mut Edits) {
    let Some(dragged) = &mut layers.dragged else {
        return;
    };
    let from = rows.iter().position(|row| row.id == dragged.layer);
    let (Some(from), Some(pointer)) = (from, ui.input(|i| i.pointer.latest_pos())) else {
        layers.dragged = None;
        return;
    };
    // Near the ends of a long list, more of it comes into view.
    let (shown, down) = (ui.clip_rect(), ui.input(|i| i.pointer.any_down()));
    if down && dragged.over.is_some() {
        let above = (shown.top() + LINE / 2.0 - pointer.y).clamp(0.0, 8.0);
        let below = (pointer.y - shown.bottom() + LINE / 2.0).clamp(0.0, 8.0);
        if above != below {
            ui.scroll_with_delta(egui::vec2(0.0, above - below));
            ui.ctx().request_repaint();
        }
    }
    let over = lines.iter().position(|line| pointer.y < line.bottom());
    let over = over.unwrap_or(lines.len() - 1);
    if dragged.over.is_some() || over != from {
        dragged.over = Some(over);
    }
    if down {
        if let Some(over) = dragged.over.filter(|over| *over != from) {
            let line = lines[over];
            let y = if over < from {
                line.top()
            } else {
                line.bottom()
            };
            let stroke = egui::Stroke::new(2.0, ACCENT);
            ui.painter().hline(line.x_range(), y, stroke);
            ui.set_cursor_icon(egui::CursorIcon::Grabbing);
        }
        return;
    }
    if let Some(over) = dragged.over.filter(|over| *over != from) {
        // Places count from the bottom.
        let to = rows.len() - 1 - over;
        edits.edit(dragged.layer, LayerEdit::MoveTo(to));
    }
    layers.dragged = None;
}

struct Line<'a> {
    row: &'a LayerRow,
    index: usize,
    count: usize,
    rect: Rect,
}
impl Line<'_> {
    fn show(self, ui: &mut Ui, layers: &mut Layers, edits: &mut Edits) {
        let Self { row, rect, .. } = self;
        let name = &row.name;
        let moving = layers.dragged.as_ref();
        let moving = moving.is_some_and(|d| d.layer == row.id && d.over.is_some());
        let fill = if row.active { ACTIVE } else { RAISED };
        ui.painter().rect_filled(rect, 0.0, fill);
        let (left, rest) = rect.split_left_right_at_x(rect.left() + LINE);
        let square = |area: Rect| Rect::from_center_size(area.center(), egui::Vec2::splat(ROW));
        let free = !edits.held;
        let mark = if row.visible {
            Mark::Eye
        } else {
            Mark::ClosedEye
        };
        let label = format!("Show {name}");
        let eye = IconButton::new(mark, &label)
            .on(row.visible)
            .quiet()
            .enabled(free);
        let id = ui.make_persistent_id("eye");
        if eye.show_at(ui, square(left), id).clicked() {
            edits.edit(row.id, LayerEdit::Visible(!row.visible));
        }
        let mut middle = rest;
        if let Some(mask) = row.mask {
            let (rest, right) = rest.split_left_right_at_x(rest.right() - LINE);
            middle = rest;
            let painting = row.active && mask.painting;
            let label = format!("Paint mask of {name}");
            let tip = Tip::new("Paint this mask")
                .hint("White shows the layer and black hides it. Click again to paint color.");
            let button = IconButton::new(Mark::Mask, &label)
                .on(painting)
                .enabled(free && mask.enabled)
                .tip(tip);
            let id = ui.make_persistent_id("mask");
            if button.show_at(ui, square(right), id).clicked() {
                if !row.active {
                    edits.edit(row.id, LayerEdit::Select);
                }
                edits.edit(row.id, LayerEdit::PaintMask(!painting));
            }
        }
        if layers.renaming == Some(row.id) {
            let place = middle.shrink2(egui::vec2(0.0, 2.0));
            let line = egui::Layout::left_to_right(egui::Align::Center);
            let (answer, _) = within(ui, place, line, |ui| {
                text_field(ui, "Layer name", name, place.width(), true)
            });
            match answer {
                TextAnswer::None => {}
                TextAnswer::Left => layers.renaming = None,
                TextAnswer::Entered(text) => {
                    layers.renaming = None;
                    let text: String = text.trim().chars().take(256).collect();
                    if !text.is_empty() && text != *name {
                        edits.edit(row.id, LayerEdit::Rename(text));
                    }
                }
            }
            return;
        }
        self.name(ui, middle, moving, layers, edits);
    }

    fn name(&self, ui: &mut Ui, rect: Rect, moving: bool, layers: &mut Layers, edits: &mut Edits) {
        let row = self.row;
        let free = !edits.held;
        let sense = if free {
            Sense::click_and_drag()
        } else {
            Sense::hover()
        };
        let response = ui.interact(rect, ui.make_persistent_id("name"), sense);
        response.widget_info(|| {
            let live = match row.live {
                Some(live) if live.filled => ", filled by a material",
                Some(_) => ", masked by the shape",
                None => "",
            };
            let active = if row.active { ", active layer" } else { "" };
            let label = format!("{}{live}{active}", row.name);
            WidgetInfo::selected(WidgetType::SelectableLabel, free, row.active, label)
        });
        if free && !row.active && (response.hovered() || response.has_focus()) {
            ui.painter().rect_filled(rect, ROUND, HOVER);
        }
        if response.has_focus() {
            let stroke = egui::Stroke::new(1.5, ACCENT);
            let inside = egui::StrokeKind::Inside;
            ui.painter().rect_stroke(rect, ROUND, stroke, inside);
        }
        let color = match (row.visible, row.active) {
            (false, _) => MUTED,
            (_, true) => STRONG,
            _ => TEXT,
        };
        let color = if moving {
            color.gamma_multiply(0.5)
        } else {
            color
        };
        let marks = [
            (row.live.is_some(), Mark::Graph),
            (row.alpha_locked, Mark::AlphaLock),
            (row.locked, Mark::Lock),
        ];
        let shown = marks.iter().filter(|(on, _)| *on).count() as f32;
        let room = rect.width() - 10.0 - shown * 17.0;
        let words = egui::WidgetText::from(&row.name).into_galley(
            ui,
            Some(egui::TextWrapMode::Truncate),
            room,
            theme::font(),
        );
        let at = egui::pos2(rect.left() + 4.0, rect.center().y - words.size().y / 2.0);
        let mut x = at.x + words.size().x + 12.0;
        ui.painter()
            .galley_with_override_text_color(at, words, color);
        for (_, mark) in marks.iter().filter(|(on, _)| *on) {
            let place = egui::pos2(x, rect.center().y);
            let place = Rect::from_center_size(place, egui::Vec2::splat(13.0));
            let stroke = egui::Stroke::new(1.2, color);
            icons::draw(ui.painter(), place, mark.path(), stroke);
            x += 17.0;
        }
        if !free {
            return;
        }
        if response.has_focus() {
            self.keys(ui, layers, edits);
        }
        // A click elsewhere just before makes it the third in a row.
        if response.double_clicked() || response.triple_clicked() {
            layers.renaming = Some(row.id);
        } else if response.clicked() && !row.active {
            edits.edit(row.id, LayerEdit::Select);
        }
        if response.drag_started_by(egui::PointerButton::Primary) && self.count > 1 {
            let (layer, over) = (row.id, None);
            layers.dragged = Some(Dragged { layer, over });
        }
    }

    /// F2 renames, and Alt with an arrow moves a layer that has the keyboard.
    fn keys(&self, ui: &Ui, layers: &mut Layers, edits: &mut Edits) {
        let (rename, up, down) = ui.input_mut(|i| {
            (
                i.consume_key(Modifiers::NONE, Key::F2),
                i.consume_key(Modifiers::ALT, Key::ArrowUp),
                i.consume_key(Modifiers::ALT, Key::ArrowDown),
            )
        });
        let place = self.count - 1 - self.index;
        if rename {
            layers.renaming = Some(self.row.id);
        } else if up && self.index > 0 {
            edits.edit(self.row.id, LayerEdit::MoveTo(place + 1));
        } else if down && place > 0 {
            edits.edit(self.row.id, LayerEdit::MoveTo(place - 1));
        }
    }
}

fn actions(
    ui: &mut Ui,
    rows: &[LayerRow],
    active: Option<&LayerRow>,
    gallery: &mut Option<Gallery>,
    edits: &mut Edits,
) {
    let free = !edits.held;
    let last = rows.last().is_some_and(|row| row.active);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        let tool = |ui: &mut Ui, mark, label: &str, enabled: bool, about: &str| {
            let button = IconButton::new(mark, label).enabled(enabled);
            button.tip(Tip::new(label).hint(about)).clicked(ui)
        };
        if tool(ui, Mark::Add, "New layer", free, "") && free {
            edits.asks.paint(add_layer(edits.on_object));
        }
        if edits.on_object {
            let about =
                "A layer that follows the shape of the object, such as worn paint, wood or moss.";
            let tip = Tip::new("New material layer").hint(about);
            let button = IconButton::new(Mark::Graph, "New material layer")
                .on(gallery.is_some())
                .enabled(free)
                .tip(tip);
            if button.clicked(ui) {
                *gallery = match gallery {
                    Some(_) => None,
                    None => Some(Gallery::default()),
                };
            }
        }
        let Some(active) = active else { return };
        let id = active.id;
        if tool(ui, Mark::Duplicate, "Duplicate layer", free, "") {
            edits.edit(id, LayerEdit::Duplicate);
        }
        let about = "Combine this layer with the one below it.";
        if tool(ui, Mark::Merge, "Merge down", free && !last, about) {
            edits.edit(id, LayerEdit::MergeDown);
        }
        match active.mask {
            Some(mask) if edits.on_object => {
                let (mark, label) = if mask.enabled {
                    (Mark::Eye, "Turn mask off")
                } else {
                    (Mark::ClosedEye, "Turn mask on")
                };
                if tool(ui, mark, label, free, "") {
                    edits.edit(id, LayerEdit::MaskEnabled(!mask.enabled));
                }
                if tool(ui, Mark::Close, "Remove mask", free, "") {
                    edits.edit(id, LayerEdit::RemoveMask);
                }
            }
            None if edits.on_object => {
                let about = "Hide parts of the layer by painting, without losing them.";
                if tool(ui, Mark::Mask, "Add mask", free, about) {
                    edits.edit(id, LayerEdit::AddMask);
                }
            }
            _ => {}
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let several = rows.len() > 1;
            if tool(ui, Mark::Trash, "Delete layer", free && several, "") {
                edits.edit(id, LayerEdit::Delete);
            }
        });
    });
}
