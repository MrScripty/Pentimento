//! Materials to start from. Choosing one adds a layer, which can then be changed.
use super::held;
use crate::{
    asks::Asks,
    egui::{self, Color32, Sense, WidgetInfo, WidgetType},
    pictures,
    state::{EguiUiRuntime, EguiUiSnapshot},
    theme::{self, HOVER, ROUND, TEXT, WELL},
    widgets::{Card, Tip, hint},
};
use pentimento_frontend_core::{NativePaintState, add_material};
use pentimento_ipc::LiveLayerCommand;

const COLUMNS: usize = 3;
const SIDE: f32 = 72.0;

#[derive(Default)]
pub(super) struct Gallery {
    asked: bool,
}

pub(super) fn card(
    ctx: &egui::Context,
    at: egui::Pos2,
    state: &EguiUiSnapshot,
    paint: &NativePaintState,
    runtime: &mut EguiUiRuntime,
    asks: &mut Asks,
) {
    let Some(gallery) = runtime.paint.choosing.as_mut() else {
        return;
    };
    // Pictures are drawn when they are first asked for.
    if !std::mem::replace(&mut gallery.asked, true) {
        asks.live_layer(LiveLayerCommand::ShowMaterials);
    }
    let free = !held(paint) && paint.on_object();
    let textures = &mut runtime.pictures;
    let title = "New material layer";
    let width = 242.0;
    let mut chosen = None;
    let stays = Card { title, at, width }.show(ctx, |ui| {
        ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
        if state.live.materials.is_empty() {
            hint(ui, "Waiting for the renderer.");
        }
        let column = (ui.available_width() - 4.0 * (COLUMNS as f32 - 1.0)) / COLUMNS as f32;
        for line in state.live.materials.chunks(COLUMNS) {
            let words: Vec<_> = line
                .iter()
                .map(|material| {
                    let mut job = egui::text::LayoutJob::simple(
                        material.label.clone(),
                        theme::font(),
                        TEXT,
                        column - 6.0,
                    );
                    job.halign = egui::Align::Center;
                    ui.painter().layout_job(job)
                })
                .collect();
            let text = words.iter().map(|w| w.size().y).fold(0.0, f32::max);
            let size = egui::vec2(ui.available_width(), SIDE + 12.0 + text);
            let (_, row) = ui.allocate_space(size);
            for (index, (material, words)) in line.iter().zip(words).enumerate() {
                let left = row.left() + index as f32 * (column + 4.0);
                let rect = egui::vec2(column, row.height());
                let rect = egui::Rect::from_min_size(egui::pos2(left, row.top()), rect);
                let sense = if free { Sense::click() } else { Sense::hover() };
                let id = ui.make_persistent_id(&material.key);
                let response = ui.interact(rect, id, sense);
                response
                    .widget_info(|| WidgetInfo::labeled(WidgetType::Button, free, &material.label));
                if free && (response.hovered() || response.has_focus()) {
                    ui.painter().rect_filled(rect, 4.0, HOVER);
                }
                let tint = if free {
                    Color32::WHITE
                } else {
                    Color32::from_white_alpha(115)
                };
                let middle = egui::pos2(rect.center().x, rect.top() + 4.0 + SIDE / 2.0);
                let area = egui::Rect::from_center_size(middle, egui::Vec2::splat(SIDE));
                ui.painter().rect_filled(area, ROUND, WELL);
                if let Some(picture) = state.live.samples.get(&material.key) {
                    let texture = textures.picture(ui.ctx(), picture);
                    pictures::draw(ui.painter(), texture, area, tint);
                }
                let at = egui::pos2(rect.center().x, area.bottom() + 3.0);
                ui.painter().galley(at, words, tint);
                Tip::new(&material.label).hint(&material.hint).on(&response);
                if response.clicked() {
                    chosen = Some(&material.key);
                }
            }
        }
    });
    if let Some(key) = chosen {
        asks.paint(add_material(key));
    }
    if chosen.is_some() || !stays {
        runtime.paint.choosing = None;
    }
}
