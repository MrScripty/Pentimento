//! The brush shelf and everything that makes up a paint brush.
use crate::{
    controls::{button, check, choose, paint, percent, sculpt, slider, wide_slider},
    egui,
    state::{EguiUiRuntime, EguiUiSnapshot},
};
use pentimento_frontend_core::NativePaintState;
use pentimento_ipc::{PaintCommand, PaintDynamics, PaintTip, SculptCommand, UiToBevy};
use std::{collections::HashMap, sync::Arc};

const SAMPLE_HEIGHT: f32 = 26.0;

/// Sample strokes on the graphics card, kept until the engine sends new ones.
#[derive(Clone, Default)]
pub(crate) struct Samples(HashMap<(bool, u32), (Arc<[u8]>, egui::TextureHandle)>);
impl std::fmt::Debug for Samples {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Samples({})", self.0.len())
    }
}
impl Samples {
    fn texture(
        &mut self,
        ctx: &egui::Context,
        snapshot: &EguiUiSnapshot,
        saved: bool,
        id: u32,
    ) -> Option<egui::TextureId> {
        let previews = &snapshot.brush_previews;
        let list = if saved {
            &previews.saved
        } else {
            &previews.built_in
        };
        let (_, coverage) = list.iter().find(|(preview, _)| *preview == id)?;
        let known = self.0.get(&(saved, id));
        if !known.is_some_and(|(pixels, _)| Arc::ptr_eq(pixels, coverage)) {
            let pixels = coverage.iter().map(|c| egui::Color32::from_white_alpha(*c));
            let image = egui::ColorImage::new(previews.size.map(|n| n as usize), pixels.collect());
            let name = format!("brush sample {saved} {id}");
            let texture = ctx.load_texture(name, image, egui::TextureOptions::LINEAR);
            self.0.insert((saved, id), (coverage.clone(), texture));
        }
        self.0.get(&(saved, id)).map(|(_, texture)| texture.id())
    }
}

fn tile(
    ui: &mut egui::Ui,
    selected: bool,
    name: &str,
    sample: Option<egui::TextureId>,
) -> egui::Response {
    let width = ((ui.available_width() - 8.0) / 2.0).max(80.0);
    let height = if sample.is_some() {
        SAMPLE_HEIGHT + 20.0
    } else {
        28.0
    };
    let response = ui.add_sized(
        [width, height],
        egui::Button::selectable(selected, "").frame_when_inactive(true),
    );
    let color = ui
        .style()
        .interact_selectable(&response, selected)
        .text_color();
    let rect = response.rect.shrink2(egui::vec2(6.0, 3.0));
    if let Some(texture) = sample {
        let image = egui::Rect::from_min_size(rect.min, egui::vec2(rect.width(), SAMPLE_HEIGHT));
        let whole = egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0));
        ui.painter().image(texture, image, whole, color);
    }
    ui.painter()
        .with_clip_rect(rect.intersect(ui.clip_rect()))
        .text(
            rect.left_bottom(),
            egui::Align2::LEFT_BOTTOM,
            name,
            egui::FontId::proportional(12.0),
            color,
        );
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::Button, ui.is_enabled(), selected, name)
    });
    response.on_hover_text(name)
}

/// Built-in brushes and the ones saved on this device. The renderer decides
/// which one is current.
pub(crate) fn shelf(
    ui: &mut egui::Ui,
    snapshot: &EguiUiSnapshot,
    runtime: &mut EguiUiRuntime,
    sculpting: bool,
    commands: &mut Vec<UiToBevy>,
) {
    let saved = &snapshot.saved_brushes;
    let painting = snapshot.paint.as_ref().is_some_and(|p| p.target.active);
    let free = !saved.active && !(painting && !sculpting);
    ui.add_enabled_ui(free, |ui| {
        egui::ScrollArea::vertical()
            .id_salt(("brush shelf", sculpting))
            .max_height(210.0)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
                if let Some(state) = snapshot.paint.as_ref().filter(|_| !sculpting) {
                    ui.horizontal_wrapped(|ui| {
                        for preset in &state.presets {
                            let settings = &state.settings;
                            let current = saved.selected_paint.is_none()
                                && !settings.customized
                                && settings.preset_id == preset.id;
                            let sample =
                                runtime
                                    .samples
                                    .texture(ui.ctx(), snapshot, false, preset.id);
                            if tile(ui, current, &preset.name, sample).clicked() {
                                let preset_id = preset.id;
                                paint(commands, PaintCommand::SelectBrushPreset { preset_id });
                            }
                        }
                    });
                }
                let (own, selected) = if sculpting {
                    (&saved.sculpt, saved.selected_sculpt)
                } else {
                    (&saved.paint, saved.selected_paint)
                };
                if !own.is_empty() {
                    ui.small("Your brushes");
                    ui.horizontal_wrapped(|ui| {
                        for preset in own {
                            let sample = (!sculpting)
                                .then(|| {
                                    runtime.samples.texture(ui.ctx(), snapshot, true, preset.id)
                                })
                                .flatten();
                            let current = selected == Some(preset.id);
                            if tile(ui, current, &preset.name, sample).clicked() {
                                let preset_id = preset.id;
                                if sculpting {
                                    let command =
                                        SculptCommand::SelectSavedBrushPreset { preset_id };
                                    sculpt(commands, command);
                                } else {
                                    let command =
                                        PaintCommand::SelectSavedBrushPreset { preset_id };
                                    paint(commands, command);
                                }
                            }
                        }
                    });
                }
            });
        ui.add_enabled_ui(saved.available, |ui| {
            ui.horizontal(|ui| {
                let name = &mut runtime.brush_name;
                ui.add(
                    egui::TextEdit::singleline(name)
                        .desired_width((ui.available_width() - 130.0).max(60.0))
                        .char_limit(64)
                        .hint_text("Brush name"),
                );
                if button(ui, !name.trim().is_empty(), "Save this brush") {
                    let name = std::mem::take(name).trim().to_owned();
                    if sculpting {
                        sculpt(commands, SculptCommand::SaveBrushPreset { name });
                    } else {
                        paint(commands, PaintCommand::SaveBrushPreset { name });
                    }
                }
            });
        });
    });
    if let Some(notice) = &saved.notice {
        ui.label(notice);
    }
}

pub(crate) fn settings(ui: &mut egui::Ui, state: &NativePaintState, commands: &mut Vec<UiToBevy>) {
    let settings = &state.settings;
    let old = settings.dynamics;
    let mut new = old;
    let tips = PaintTip::ALL.map(|tip| (tip, tip.name()));
    if let Some(tip) = choose(ui, "Tip", old.tip, tips) {
        new.tip = tip;
    }
    if let Some(hardness) = percent(ui, settings.hardness, 0.0..=100.0, "Hardness") {
        paint(commands, PaintCommand::SetBrushHardness { hardness });
    }
    if let Some(spacing) = percent(ui, settings.spacing, 1.0..=100.0, "Spacing") {
        paint(commands, PaintCommand::SetBrushSpacing { spacing });
    }
    let share = |ui: &mut egui::Ui, value: &mut f32, range, label: &str| {
        if let Some(edited) = percent(ui, *value, range, label) {
            *value = edited;
        }
    };
    share(ui, &mut new.roundness, 5.0..=100.0, "Roundness");
    if let Some(angle) = slider(ui, old.angle, -180.0..=180.0, "Angle °") {
        new.angle = angle;
    }
    ui.checkbox(&mut new.follow_path, "Turn with the stroke");
    ui.strong("Variation");
    share(ui, &mut new.scatter, 0.0..=400.0, "Scatter");
    share(ui, &mut new.size_jitter, 0.0..=100.0, "Size jitter");
    share(ui, &mut new.flow_jitter, 0.0..=100.0, "Flow jitter");
    share(ui, &mut new.angle_jitter, 0.0..=100.0, "Angle jitter");
    share(ui, &mut new.color_jitter, 0.0..=100.0, "Color jitter");
    ui.strong("Paper grain");
    share(ui, &mut new.grain, 0.0..=100.0, "Grain");
    ui.add_enabled_ui(old.grain > 0.0, |ui| {
        let unit = if state.on_object() { "cm" } else { "px" };
        let label = format!("Grain size ({unit})");
        if let Some(scale) = wide_slider(ui, old.grain_scale, 0.5..=64.0, &label) {
            new.grain_scale = scale;
        }
    });
    ui.strong("Pen pressure");
    if let Some(on) = check(ui, old.pressure_size, "Changes size") {
        new.pressure_size = on;
    }
    if let Some(on) = check(ui, old.pressure_flow, "Changes flow") {
        new.pressure_flow = on;
    }
    if new != old {
        set_dynamics(commands, new);
    }
}

pub(crate) fn set_dynamics(commands: &mut Vec<UiToBevy>, dynamics: PaintDynamics) {
    paint(commands, PaintCommand::SetDynamics { dynamics });
}
