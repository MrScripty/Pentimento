//! Work on the whole layer: adjustments, fills that follow the shape, texture size and
//! export.
use crate::{
    asks::Asks,
    egui::{self, Key, Ui},
    state::{EguiUiRuntime, EguiUiSnapshot},
    widgets::{
        Alternative, Card, Dropdown, Entry, Slider, check, choice, hint, name_field, strong_action,
    },
};
use pentimento_frontend_core::{NativePaintState, adjustments::ADJUSTMENTS, numbers::Range};
use pentimento_ipc::{
    PaintCommand, PaintFilter, PaintHeightEdit, PaintOperation, SurfaceMaskKind,
    SurfaceMaskSettings,
};

const WIDTH: f32 = 242.0;

#[derive(Clone, PartialEq)]
enum Open {
    /// Which adjustment, and its numbers as they are shown.
    Adjustment(usize, Vec<f32>),
    Shape,
    Export {
        started: bool,
    },
}
/// The open card, and what is remembered between uses.
#[derive(Default)]
pub(super) struct Operations {
    open: Option<Open>,
    shape: SurfaceMaskSettings,
    /// The shape masks the layer instead of being painted on it.
    masks: bool,
    folder: String,
}

#[derive(Clone, Copy, PartialEq)]
enum Fill {
    Color,
    Clear,
    Shape(SurfaceMaskKind),
}
#[derive(Clone, Copy, PartialEq)]
enum Adjust {
    With(usize),
    Invert,
    FromSculpt,
    Flatten,
}

pub(super) fn menus(
    ui: &mut Ui,
    state: &EguiUiSnapshot,
    paint: &NativePaintState,
    runtime: &mut EguiUiRuntime,
    asks: &mut Asks,
) {
    let on_object = paint.on_object();
    let object = paint.target.uv_layers.as_ref();
    let operations = &mut runtime.paint.operations;

    let mut fills = vec![
        Entry::new(Fill::Color, "With the color"),
        Entry::new(Fill::Clear, "Clear it"),
    ];
    if on_object {
        for (index, mask) in state.catalog.surface_masks.iter().enumerate() {
            let label = format!("{}...", mask.label);
            fills.push(Entry::new(Fill::Shape(mask.kind), label).line(index == 0));
        }
    }
    match Dropdown::actions("Fill layer").show(ui, None, &fills) {
        Some(Fill::Color) => asks.paint_operation(PaintOperation::FillLayer),
        Some(Fill::Clear) => asks.paint_operation(PaintOperation::Clear),
        Some(Fill::Shape(kind)) => {
            operations.shape.kind = kind;
            operations.open = Some(Open::Shape);
        }
        None => {}
    }

    let shown = |height: bool| {
        let all = ADJUSTMENTS.iter().enumerate();
        let all = all.filter(move |(_, a)| a.height == height);
        all.map(|(index, a)| Entry::new(Adjust::With(index), format!("{}...", a.label)))
    };
    let mut adjust: Vec<_> = shown(false).collect();
    adjust.push(Entry::new(Adjust::Invert, "Invert").line(true));
    if on_object {
        let first = adjust.len();
        adjust.extend(shown(true));
        adjust[first].line = true;
        if object.is_some_and(|o| o.finer_levels) {
            adjust.push(Entry::new(
                Adjust::FromSculpt,
                "Height from sculpted detail",
            ));
        }
        adjust.push(Entry::new(Adjust::Flatten, "Flatten height"));
    }
    let height = |edit| PaintOperation::Height { edit };
    match Dropdown::actions("Adjust").show(ui, None, &adjust) {
        Some(Adjust::Invert) => asks.paint_operation(PaintOperation::Filter {
            filter: PaintFilter::Invert,
        }),
        Some(Adjust::FromSculpt) => asks.paint_operation(height(PaintHeightEdit::FromSculpt)),
        Some(Adjust::Flatten) => asks.paint_operation(height(PaintHeightEdit::Clear)),
        Some(Adjust::With(index)) => {
            let starts = ADJUSTMENTS[index].starts();
            operations.open = Some(Open::Adjustment(index, starts));
        }
        None => {}
    }

    // No size stands for the export.
    let mut texture = vec![Entry::new(None, "Export images...")];
    if on_object {
        let size = object.map_or(0, |o| o.size[0]);
        let enabled = object.is_some_and(|o| o.enabled);
        for (index, side) in state.catalog.texture_sizes.iter().enumerate() {
            let mark = if size == *side { "✓ " } else { "" };
            let label = format!("{mark}{side} × {side} pixels");
            let entry = Entry::new(Some(*side), label).line(index == 0);
            texture.push(entry.enabled(enabled && size != *side));
        }
    }
    match Dropdown::actions("Texture").show(ui, None, &texture) {
        Some(Some(size)) => asks.paint_operation(PaintOperation::Resize { size }),
        Some(None) => operations.open = Some(Open::Export { started: false }),
        None => {}
    }
}

fn about(kind: SurfaceMaskKind) -> &'static str {
    match kind {
        SurfaceMaskKind::Edges => "Worn paint along edges and ridges.",
        SurfaceMaskKind::Cavities => "Dirt gathered in creases and corners.",
        SurfaceMaskKind::Top => "Dust or snow on sides that face up.",
        SurfaceMaskKind::Height => "From the bottom of the object to its top.",
        SurfaceMaskKind::Noise => "Scattered patches, for rust or stains.",
    }
}

/// The settings of the chosen operation.
pub(super) fn card(
    ctx: &egui::Context,
    at: egui::Pos2,
    state: &EguiUiSnapshot,
    paint: &NativePaintState,
    runtime: &mut EguiUiRuntime,
    asks: &mut Asks,
) {
    let exporting = std::mem::take(&mut runtime.paint.exporting);
    let operations = &mut runtime.paint.operations;
    if exporting {
        operations.open = Some(Open::Export { started: false });
    }
    let Some(mut open) = operations.open.take() else {
        return;
    };
    let title = match &open {
        Open::Adjustment(index, _) => ADJUSTMENTS[*index].label,
        Open::Shape => "Follow the shape",
        Open::Export { .. } => "Export images",
    };
    let free = !paint.target.active;
    let width = WIDTH;
    let mut done = false;
    let stays = Card { title, at, width }.show(ctx, |ui| match &mut open {
        Open::Adjustment(index, numbers) => {
            let adjustment = &ADJUSTMENTS[*index];
            for (number, value) in adjustment.numbers.iter().zip(&mut *numbers) {
                let slider = Slider::new(number.label, *value, number.range).unit(number.unit);
                *value = slider.show(ui).unwrap_or(*value);
            }
            if strong_action(ui, free, "Apply") {
                let operation = adjustment.operation(numbers);
                operation
                    .into_iter()
                    .for_each(|operation| asks.paint_operation(operation));
            }
        }
        Open::Shape => {
            shape(ui, state, operations);
            if strong_action(ui, free, "Apply") {
                let mask = operations.shape;
                asks.paint_operation(if operations.masks {
                    PaintOperation::MaskSurface { mask }
                } else {
                    PaintOperation::FillSurface { mask }
                });
            }
        }
        Open::Export { started } => {
            let start = !std::mem::replace(started, true);
            done = export(ui, paint, &mut operations.folder, start, asks);
        }
    });
    if stays && !done {
        operations.open = Some(open);
    }
}

fn shape(ui: &mut Ui, state: &EguiUiSnapshot, operations: &mut Operations) {
    let shape = &mut operations.shape;
    let masks = state.catalog.surface_masks.iter();
    let kinds: Vec<_> = masks.map(|m| Entry::new(m.kind, &*m.label)).collect();
    if let Some(kind) = Dropdown::new("Where").show(ui, Some(shape.kind), &kinds) {
        shape.kind = kind;
    }
    hint(ui, about(shape.kind));
    let size = if shape.kind == SurfaceMaskKind::Noise {
        "Patch size"
    } else {
        "Reach"
    };
    let range = Range::new(0.1, 200.0, 0.1).power(3.0);
    let slider = Slider::new(size, shape.size, range).unit("cm");
    shape.size = slider.show(ui).unwrap_or(shape.size);
    let share = |ui: &mut Ui, value: &mut f32, label: &str, hint: &str| {
        *value = Slider::percent(ui, label, *value, hint).unwrap_or(*value);
    };
    share(ui, &mut shape.amount, "Amount", "");
    share(ui, &mut shape.contrast, "Contrast", "");
    let about = "Makes the border irregular.";
    share(ui, &mut shape.breakup, "Breakup", about);
    let elsewhere = check(ui, "Everywhere else instead", shape.invert, "");
    shape.invert = elsewhere.unwrap_or(shape.invert);
    let uses = [
        Alternative::new(false, "Paint the color"),
        Alternative::new(true, "Mask the layer"),
    ];
    let masks = choice(ui, "Use it to", Some(operations.masks), &uses);
    operations.masks = masks.unwrap_or(operations.masks);
}

/// Gives whether the images are being saved.
fn export(
    ui: &mut Ui,
    paint: &NativePaintState,
    folder: &mut String,
    start: bool,
    asks: &mut Asks,
) -> bool {
    let about = if paint.on_object() {
        "Saves the finished textures of the object as PNG files. Nothing is overwritten."
    } else {
        "Saves the finished picture as a PNG file. Nothing is overwritten."
    };
    hint(ui, about);
    let id = ui.make_persistent_id("folder");
    let field = egui::TextEdit::singleline(folder)
        .id(id)
        .hint_text("Folder, for example /home/me/Pictures")
        .margin(egui::Margin::symmetric(6, 5))
        .desired_width(ui.available_width());
    let response = ui.add(field);
    name_field(ui, id, "Folder");
    if start {
        response.request_focus();
    }
    let entered = response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
    let ready = !paint.target.active && !folder.trim().is_empty();
    let send = strong_action(ui, ready, "Export") || entered && ready;
    if send {
        let folder = folder.trim().to_owned();
        asks.paint(PaintCommand::ExportImages { folder });
    }
    send
}
