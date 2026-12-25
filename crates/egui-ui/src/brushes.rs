//! The brush shelf that painting and sculpting share: built-in brushes as the strokes
//! they make, and the ones saved on this device. The renderer decides which is current.
use crate::{
    asks::Asks,
    egui::{self, Key, Sense, Ui, WidgetInfo, WidgetType},
    icons::Mark,
    pictures::{self, Pictures},
    state::{EguiUiRuntime, EguiUiSnapshot},
    theme::{ACCENT, EDGE, MUTED, ROUND, ROW, TEXT, WELL},
    widgets::{IconButton, Tip, name_field, notice, wide_button},
};
use pentimento_ipc::{PaintBrushPresetInfo, PaintCommand, SculptCommand};
use std::sync::Arc;

const SAMPLE: f32 = 24.0;
const SAMPLE_COLOR: egui::Color32 = egui::Color32::from_gray(222);
/// Longer shelves scroll, so that the sections below stay near.
const HIGHEST: f32 = 214.0;
const MOST_LETTERS: usize = 64;

/// The name of a brush that is being saved.
#[derive(Default)]
pub(crate) struct BrushNames {
    typed: Option<String>,
}

fn select(asks: &mut Asks, sculpting: bool, preset_id: u32) {
    if sculpting {
        asks.sculpt(SculptCommand::SelectSavedBrushPreset { preset_id });
    } else {
        asks.paint(PaintCommand::SelectSavedBrushPreset { preset_id });
    }
}
fn save(asks: &mut Asks, sculpting: bool, name: String) {
    if sculpting {
        asks.sculpt(SculptCommand::SaveBrushPreset { name });
    } else {
        asks.paint(PaintCommand::SaveBrushPreset { name });
    }
}

pub(crate) fn shelf(
    ui: &mut Ui,
    state: &EguiUiSnapshot,
    runtime: &mut EguiUiRuntime,
    sculpting: bool,
    asks: &mut Asks,
) {
    let saved = &state.saved_brushes;
    let painting = state.paint.as_ref().is_some_and(|p| p.target.active);
    let working = if sculpting {
        state.sculpt_history.active
    } else {
        painting
    };
    let free = !saved.active && !working;
    let previews = &state.brush_previews;
    let size = previews.size;
    if let Some(paint) = state.paint.as_ref().filter(|_| !sculpting) {
        let settings = &paint.settings;
        let built_in = saved.selected_paint.is_none() && !settings.customized;
        let chosen = built_in.then_some(settings.preset_id);
        let samples = Some((size, &*previews.built_in));
        let pressed = tiles(
            ui,
            free,
            &paint.presets,
            chosen,
            samples,
            &mut runtime.pictures,
        );
        if let Some(preset_id) = pressed {
            asks.paint(PaintCommand::SelectBrushPreset { preset_id });
        }
    }
    let (own, chosen) = if sculpting {
        (&saved.sculpt, saved.selected_sculpt)
    } else {
        (&saved.paint, saved.selected_paint)
    };
    if !own.is_empty() {
        ui.push_id("your brushes", |ui| {
            let samples = (!sculpting).then_some((size, &*previews.saved));
            let pressed = tiles(ui, free, own, chosen, samples, &mut runtime.pictures);
            if let Some(id) = pressed {
                select(asks, sculpting, id);
            }
        });
    }
    let can_save = saved.available && free;
    if let Some(name) = naming(ui, can_save, &mut runtime.brush_names) {
        save(asks, sculpting, name);
    }
    if let Some(text) = &saved.notice {
        notice(ui, text);
    }
}

/// Gives the name to save the brush under.
fn naming(ui: &mut Ui, can_save: bool, names: &mut BrushNames) -> Option<String> {
    let Some(typed) = names.typed.as_mut() else {
        let button = wide_button(ui, can_save, egui::Button::new("Save this brush"));
        Tip::new("Save this brush")
            .hint("Keeps every brush setting on this computer. Using a name again replaces that brush.")
            .on(&button);
        if button.clicked() {
            names.typed = Some(String::new());
        }
        return None;
    };
    let (mut send, mut cancel) = (false, false);
    ui.horizontal(|ui| {
        let id = ui.make_persistent_id("brush name");
        let start = ui.ctx().read_response(id).is_none();
        let field = egui::TextEdit::singleline(typed)
            .id(id)
            .hint_text("Name")
            .char_limit(MOST_LETTERS)
            .margin(egui::Margin::symmetric(6, 5))
            .desired_width(ui.available_width() - 96.0);
        let response = ui.add(field);
        name_field(ui, id, "Brush name");
        if start {
            response.request_focus();
        }
        if response.lost_focus() {
            send = ui.input(|i| i.key_pressed(Key::Enter));
            cancel = ui.input(|i| i.key_pressed(Key::Escape));
        }
        let named = !typed.trim().is_empty();
        let button = ui.add_enabled(can_save && named, egui::Button::new("Save"));
        send = named && can_save && (send || button.clicked());
        cancel |= IconButton::new(Mark::Close, "Cancel").clicked(ui);
    });
    let name = typed.trim().to_owned();
    if send || cancel {
        names.typed = None;
    }
    send.then_some(name)
}

type Samples<'a> = ([u32; 2], &'a [(u32, Arc<[u8]>)]);

/// Brushes in rows. Gives the pressed one. Samples say more than names, so they fit in
/// smaller tiles.
fn tiles(
    ui: &mut Ui,
    enabled: bool,
    presets: &[PaintBrushPresetInfo],
    chosen: Option<u32>,
    samples: Option<Samples>,
    textures: &mut Pictures,
) -> Option<u32> {
    let (columns, height) = if samples.is_some() {
        (3, 44.0)
    } else {
        (2, ROW)
    };
    let gap = 3.0;
    let width = ui.available_width();
    let side = (width + gap) / columns as f32 - gap;
    let mut pressed = None;
    let area = egui::ScrollArea::vertical().max_height(HIGHEST);
    area.id_salt("brushes").show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = gap;
        for line in presets.chunks(columns) {
            let (_, row) = ui.allocate_space(egui::vec2(width, height));
            for (column, preset) in line.iter().enumerate() {
                let left = row.left() + column as f32 * (side + gap);
                let size = egui::vec2(side, height);
                let rect = egui::Rect::from_min_size(egui::pos2(left, row.top()), size);
                let on = chosen == Some(preset.id);
                let sample = samples.and_then(|(size, samples)| {
                    let own = samples.iter().find(|(id, _)| *id == preset.id);
                    let own = own.filter(|_| ui.is_rect_visible(rect));
                    own.map(|(_, sample)| textures.sample(ui.ctx(), size, sample))
                });
                if tile(ui, rect, enabled, on, preset, sample) {
                    pressed = Some(preset.id);
                }
            }
        }
    });
    pressed
}

fn tile(
    ui: &Ui,
    rect: egui::Rect,
    enabled: bool,
    on: bool,
    preset: &PaintBrushPresetInfo,
    sample: Option<egui::TextureId>,
) -> bool {
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let id = ui.make_persistent_id(("brush", preset.id));
    let response = ui.interact(rect, id, sense);
    response.widget_info(|| WidgetInfo::selected(WidgetType::Button, enabled, on, &preset.name));
    if !ui.is_rect_visible(rect) {
        return response.clicked();
    }
    let lit = enabled && (response.hovered() || response.has_focus());
    let color = if on || lit { TEXT } else { MUTED };
    let color = if enabled {
        color
    } else {
        color.gamma_multiply(0.45)
    };
    let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    painter.rect_filled(rect, ROUND, WELL);
    let inside = egui::StrokeKind::Inside;
    if on {
        painter.rect_stroke(rect, ROUND, egui::Stroke::new(2.0, ACCENT), inside);
    } else if lit {
        painter.rect_stroke(rect, ROUND, egui::Stroke::new(1.0, EDGE), inside);
    }
    let area = rect.shrink2(egui::vec2(4.0, 3.0));
    if let Some(sample) = sample {
        let area = egui::Rect::from_min_size(area.min, egui::vec2(area.width(), SAMPLE));
        let tint = SAMPLE_COLOR.gamma_multiply(if enabled { 1.0 } else { 0.45 });
        pictures::draw(&painter, sample, area, tint);
    }
    let words = egui::WidgetText::from(&preset.name).into_galley(
        ui,
        Some(egui::TextWrapMode::Truncate),
        area.width(),
        egui::FontId::proportional(11.5),
    );
    let middle = if rect.height() > ROW {
        rect.bottom() - 9.0
    } else {
        rect.center().y
    };
    let at = egui::pos2(
        rect.center().x - words.size().x / 2.0,
        middle - words.size().y / 2.0,
    );
    painter.galley_with_override_text_color(at, words, color);
    response.clicked()
}
