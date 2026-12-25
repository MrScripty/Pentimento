//! The color to paint with, and shades of grey for masks.
use crate::{
    asks::Asks,
    egui::{self, Color32, Rect, Sense, Ui, WidgetInfo, WidgetType},
    icons::Mark,
    widgets::{
        IconButton, Slider, Tip, action_grid, hex_field, hint, hue_field, remember_hsv,
        remembered_hsv, shown,
    },
};
use pentimento_frontend_core::{
    NativePaintState,
    colors::{RecentColors, Rgb, from_hsv, parse_hex, to_hex, to_linear, to_srgb},
    numbers::Range,
};
use pentimento_ipc::PaintCommand;

/// A small working palette: earths and strong pigments, then neutral steps.
const PALETTE: [&str; 18] = [
    "#f4e3c1", "#d9a441", "#c8692e", "#a63a24", "#6e2b1f", "#8f2f58", "#4b3a86", "#24569c",
    "#1f8a9c", "#2f7d4f", "#8a9a3b", "#5b4630", "#ffffff", "#c6c6c6", "#8e8e8e", "#5a5a5a",
    "#2c2c2c", "#000000",
];
const COLUMNS: usize = 9;

fn opaque(srgb: Rgb) -> PaintCommand {
    let [r, g, b] = to_linear(srgb);
    PaintCommand::SetBrushColor {
        color: [r, g, b, 1.0],
    }
}
fn seen([r, g, b, _]: [f32; 4]) -> Rgb {
    to_srgb([r, g, b])
}

pub(super) fn picker(
    ui: &mut Ui,
    paint: &NativePaintState,
    recent: &mut RecentColors,
    asks: &mut Asks,
) {
    ui.add_enabled_ui(!paint.target.active, |ui| {
        let accepted = seen(paint.settings.color);
        let id = ui.make_persistent_id("hsv");
        let hsv = remembered_hsv(ui, id, accepted);
        let color = from_hsv(hsv);
        let (picked, done) = hue_field(ui, hsv);
        if let Some(picked) = picked {
            remember_hsv(ui, id, picked, accepted);
            asks.paint(opaque(from_hsv(picked)));
        }
        if done {
            recent.remember(&to_hex(from_hsv(picked.unwrap_or(hsv))));
        }
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            pair(ui, color, seen(paint.settings.tools.secondary), asks);
            let tip = Tip::new("Swap colors")
                .key("X")
                .hint("Gradients run from the first color to the second.");
            let swap = IconButton::new(Mark::Swap, "Swap colors").tip(tip);
            if swap.clicked(ui) {
                asks.paint(PaintCommand::SwapColors);
            }
            let width = ui.available_width();
            if let Some(color) = hex_field(ui, "Hex color", color, width) {
                recent.remember(&to_hex(color));
                asks.paint(opaque(color));
            }
        });
        let recent_ones: Vec<String> = recent.newest().iter().take(COLUMNS).cloned().collect();
        ui.spacing_mut().item_spacing.y = 2.0;
        let palette = PALETTE.map(|hex| (hex, format!("Use {hex}")));
        let own = recent_ones
            .iter()
            .map(|hex| (&**hex, format!("Use recent {hex}")));
        let all: Vec<_> = palette.into_iter().chain(own).collect();
        for line in all.chunks(COLUMNS) {
            if let Some(hex) = swatches(ui, line) {
                recent.remember(hex);
                if let Some(color) = parse_hex(hex) {
                    asks.paint(opaque(color));
                }
            }
        }
    });
}

/// The first color in front of the second. A click on the second swaps them.
fn pair(ui: &mut Ui, first: Rgb, second: Rgb, asks: &mut Asks) {
    let (_, rect) = ui.allocate_space(egui::vec2(54.0, 32.0));
    let back = Rect::from_min_max(rect.max - egui::vec2(30.0, 22.0), rect.max);
    let front = Rect::from_min_size(rect.min, egui::vec2(34.0, 24.0));
    let id = ui.make_persistent_id("second color");
    let response = ui.interact(back, id, Sense::click());
    let name = format!("Second color {}. Swap", to_hex(second));
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), &name));
    for (area, color) in [(back, second), (front, first)] {
        let painter = ui.painter();
        painter.rect_filled(area, 2.0, Color32::BLACK);
        painter.rect_filled(area.shrink(1.0), 1.0, Color32::from_white_alpha(90));
        painter.rect_filled(area.shrink(2.0), 1.0, shown(color));
    }
    if response.clicked() {
        asks.paint(PaintCommand::SwapColors);
    }
}

fn swatches<'a>(ui: &mut Ui, colors: &[(&'a str, String)]) -> Option<&'a str> {
    let gap = 2.0;
    let width = ui.available_width();
    let side = (width + gap) / COLUMNS as f32 - gap;
    let (_, line) = ui.allocate_space(egui::vec2(width, 18.0));
    let mut pressed = None;
    for (column, (hex, name)) in colors.iter().enumerate() {
        let left = line.left() + column as f32 * (side + gap);
        let rect = Rect::from_min_size(egui::pos2(left, line.top()), egui::vec2(side, 18.0));
        let id = ui.make_persistent_id(name);
        let response = ui.interact(rect, id, Sense::click());
        response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), name));
        let color = parse_hex(hex).map_or(Color32::BLACK, shown);
        let color = if ui.is_enabled() {
            color
        } else {
            color.gamma_multiply(0.45)
        };
        ui.painter().rect_filled(rect, 2.0, color);
        if response.hovered() || response.has_focus() {
            let stroke = egui::Stroke::new(1.0, Color32::WHITE);
            let inside = egui::StrokeKind::Inside;
            ui.painter().rect_stroke(rect, 2.0, stroke, inside);
        }
        if response.clicked() {
            pressed = Some(*hex);
        }
    }
    pressed
}

/// A mask takes shades of grey instead of colors.
pub(super) fn shade(ui: &mut Ui, paint: &NativePaintState, asks: &mut Asks) {
    let [r, g, b, _] = paint.settings.color;
    // The renderer reads a color on a mask as its brightness.
    let shade = (0.2126 * r + 0.7152 * g + 0.0722 * b) * 100.0;
    ui.add_enabled_ui(!paint.target.active, |ui| {
        let pressed = action_grid(ui, 2, &[("Hide", true), ("Show", true)]);
        let pressed = pressed.map(|column| column as f32 * 100.0);
        let slider = Slider::new("Shows the layer", shade, Range::new(0.0, 100.0, 1.0));
        let asked = slider.unit("%").show(ui);
        if let Some(value) = pressed.or(asked) {
            let grey = value / 100.0;
            let color = [grey, grey, grey, 1.0];
            asks.paint(PaintCommand::SetBrushColor { color });
        }
    });
    hint(
        ui,
        "You are painting the mask of the active layer. Click its mask again to paint color.",
    );
}
