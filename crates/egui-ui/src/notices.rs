//! What the renderer refused, and what became of file work.
use crate::{
    egui::{self, WidgetInfo, WidgetType},
    state::{EguiUiRuntime, EguiUiSnapshot},
    theme::{self, ERROR, TEXT},
    toolbar,
};

/// How long the end of file work is told, in seconds.
const NOTICE_TIME: f64 = pentimento_frontend_core::NativeUiState::NOTICE_DURATION.as_secs_f64();

/// The receipt that is on the screen, and since when.
#[derive(Debug, Clone, Default)]
pub(crate) struct ShownReceipt {
    sequence: u64,
    since: f64,
    dismissed: bool,
}

/// Gives whether the user put the error away.
pub(crate) fn show(
    ctx: &egui::Context,
    state: &EguiUiSnapshot,
    runtime: &mut EguiUiRuntime,
) -> bool {
    let now = ctx.input(|i| i.time);
    if let Some(receipt) = &state.project_receipt {
        let shown = &mut runtime.receipt;
        if shown.sequence != receipt.sequence {
            *shown = ShownReceipt {
                sequence: receipt.sequence,
                since: now,
                dismissed: false,
            };
        }
        let left = NOTICE_TIME - (now - shown.since);
        if receipt.success && !shown.dismissed && left > 0.0 && !receipt.message.is_empty() {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(left));
            let place = egui::Align2::CENTER_TOP;
            let offset = egui::vec2(0.0, toolbar::HEIGHT + 52.0);
            let message = (&*receipt.message, TEXT);
            shown.dismissed = bar(ctx, "project notice", place, offset, message);
        }
    }
    let Some(error) = &state.error else {
        return false;
    };
    let place = egui::Align2::CENTER_BOTTOM;
    let offset = egui::vec2(0.0, -16.0);
    bar(ctx, "error", place, offset, (error, ERROR))
}

fn bar(
    ctx: &egui::Context,
    name: &str,
    place: egui::Align2,
    offset: egui::Vec2,
    (message, color): (&str, egui::Color32),
) -> bool {
    egui::Area::new(egui::Id::new(name))
        .order(egui::Order::Foreground)
        .anchor(place, offset)
        .show(ctx, |ui| {
            egui::Frame::popup(ui.style())
                .inner_margin(egui::Margin::symmetric(12, 7))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let room = ctx.content_rect().width() * 0.6;
                        ui.set_max_width(room.max(240.0));
                        ui.spacing_mut().item_spacing.x = 12.0;
                        let layout = egui::Layout::left_to_right(egui::Align::Center);
                        ui.allocate_ui_with_layout(
                            egui::vec2(text_width(ui, message).min(room - 100.0), theme::ROW),
                            layout,
                            |ui| {
                                let text = egui::RichText::new(message).color(color);
                                ui.add(egui::Label::new(text).wrap());
                            },
                        );
                        let dismiss = ui.button("Dismiss");
                        let label = format!("Dismiss {name}");
                        dismiss
                            .widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, &label));
                        dismiss.clicked()
                    })
                    .inner
                })
                .inner
        })
        .inner
}
fn text_width(ui: &egui::Ui, text: &str) -> f32 {
    let galley = ui
        .painter()
        .layout_no_wrap(text.into(), theme::font(), TEXT);
    galley.size().x + 2.0
}
