//! Colors and sizes of the workspace.
//!
//! Neutral greys keep the interface from tinting how colors are judged. The one
//! accent is verdaccio, the green underpainting of the old masters. The values are
//! those of `ui/src/styles/global.css`.
use crate::egui::{self, Color32, CornerRadius, FontFamily, FontId, Stroke, TextStyle};

pub(crate) const LINE: Color32 = Color32::from_rgb(0x1b, 0x1b, 0x1b);
pub(crate) const WELL: Color32 = Color32::from_rgb(0x23, 0x23, 0x23);
pub(crate) const PANEL: Color32 = Color32::from_rgb(0x30, 0x30, 0x30);
pub(crate) const RAISED: Color32 = Color32::from_rgb(0x3a, 0x3a, 0x3a);
pub(crate) const HOVER: Color32 = Color32::from_rgb(0x4a, 0x4a, 0x4a);
pub(crate) const EDGE: Color32 = Color32::from_rgb(0x5a, 0x5a, 0x5a);
pub(crate) const ACTIVE: Color32 = Color32::from_rgb(0x4b, 0x52, 0x47);
pub(crate) const FILL: Color32 = Color32::from_rgb(0x56, 0x5c, 0x51);
pub(crate) const ACCENT: Color32 = Color32::from_rgb(0xa9, 0xbf, 0x93);
pub(crate) const ON_ACCENT: Color32 = Color32::from_rgb(0x16, 0x1a, 0x13);
pub(crate) const TEXT: Color32 = Color32::from_rgb(0xe2, 0xe2, 0xe2);
pub(crate) const STRONG: Color32 = Color32::WHITE;
pub(crate) const MUTED: Color32 = Color32::from_rgb(0xa9, 0xa9, 0xa9);
pub(crate) const TOOLTIP: Color32 = Color32::from_rgb(0x1f, 0x1f, 0x1f);
pub(crate) const MODE_GROUP: Color32 = Color32::from_gray(0x15);
pub(crate) const TOOLBAR: Color32 = Color32::from_rgb(0x1e, 0x1e, 0x1e);
pub(crate) const ERROR: Color32 = Color32::from_rgb(0xff, 0xb0, 0xa8);

/// Height of a control.
pub(crate) const ROW: f32 = 26.0;
pub(crate) const ROUND: u8 = 3;
pub(crate) const FONT: f32 = 13.0;

pub(crate) fn font() -> FontId {
    FontId::proportional(FONT)
}

/// Text that stands out. The font has one weight, so the letters are drawn twice.
pub(crate) fn bold(
    painter: &egui::Painter,
    at: egui::Pos2,
    anchor: egui::Align2,
    text: &str,
    color: Color32,
) -> egui::Rect {
    painter.text(at + egui::vec2(0.5, 0.0), anchor, text, font(), color);
    painter.text(at, anchor, text, font(), color)
}

/// Set up a context once.
pub(crate) fn apply(ctx: &egui::Context) {
    ctx.set_theme(egui::Theme::Dark);
    ctx.options_mut(|options| {
        // Sliders follow a short drag and still take clicks.
        options.input_options.max_click_dist = 3.0;
    });
    ctx.all_styles_mut(|style| {
        let sizes = [
            (TextStyle::Small, 11.5),
            (TextStyle::Body, FONT),
            (TextStyle::Button, FONT),
            (TextStyle::Heading, 16.0),
        ];
        for (name, size) in sizes {
            let font = FontId::new(size, FontFamily::Proportional);
            style.text_styles.insert(name, font);
        }
        style.interaction.selectable_labels = false;
        style.interaction.tooltip_delay = 0.45;
        let spacing = &mut style.spacing;
        spacing.item_spacing = egui::vec2(5.0, 5.0);
        spacing.button_padding = egui::vec2(10.0, 3.0);
        spacing.interact_size = egui::vec2(24.0, ROW);
        spacing.menu_margin = egui::Margin::same(3);
        spacing.tooltip_width = 240.0;
        spacing.scroll = egui::style::ScrollStyle {
            bar_width: 8.0,
            floating: true,
            ..egui::style::ScrollStyle::floating()
        };
        let visuals = &mut style.visuals;
        visuals.panel_fill = PANEL;
        visuals.window_fill = RAISED;
        visuals.window_stroke = Stroke::new(1.0, LINE);
        visuals.window_corner_radius = CornerRadius::same(5);
        visuals.menu_corner_radius = CornerRadius::same(4);
        visuals.extreme_bg_color = WELL;
        visuals.text_edit_bg_color = Some(WELL);
        visuals.faint_bg_color = RAISED;
        visuals.weak_text_color = Some(MUTED);
        visuals.error_fg_color = ERROR;
        visuals.selection.bg_fill = ACCENT;
        visuals.selection.stroke = Stroke::new(1.0, ON_ACCENT);
        visuals.disabled_alpha = DISABLED;
        let widgets = &mut visuals.widgets;
        for (state, fill, text) in [
            (&mut widgets.noninteractive, PANEL, TEXT),
            (&mut widgets.inactive, RAISED, TEXT),
            (&mut widgets.hovered, HOVER, STRONG),
            (&mut widgets.active, FILL, STRONG),
            (&mut widgets.open, HOVER, STRONG),
        ] {
            state.bg_fill = fill;
            state.weak_bg_fill = fill;
            state.bg_stroke = Stroke::NONE;
            state.fg_stroke = Stroke::new(1.0, text);
            state.corner_radius = CornerRadius::same(ROUND);
            state.expansion = 0.0;
        }
        visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, LINE);
    });
}

/// How much is left of what cannot be used now.
const DISABLED: f32 = 0.45;

/// The color of a part that may be disabled on its own. When everything around it is
/// disabled, egui fades all that is drawn there, and twice would hide it.
pub(crate) fn faded(ui: &egui::Ui, enabled: bool, color: Color32) -> Color32 {
    if enabled || !ui.is_enabled() {
        color
    } else {
        color.gamma_multiply(DISABLED)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_disabled_is_faded_once() {
        let mut output = egui::Context::default().run_ui(Default::default(), |ui| {
            assert_eq!(faded(ui, true, TEXT), TEXT);
            assert_eq!(faded(ui, false, TEXT), TEXT.gamma_multiply(DISABLED));
            ui.disable();
            assert_eq!(faded(ui, false, TEXT), TEXT, "the painter does it");
        });
        output.textures_delta.clear();
    }
}
