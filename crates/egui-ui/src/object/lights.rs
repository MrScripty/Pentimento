//! Lights of the scene: the list, and the settings of the selected one.
use super::Object;
use crate::{
    asks::Asks,
    egui::{self, Sense, Ui, WidgetInfo, WidgetType},
    file_dialog::FileDialog,
    icons::Mark,
    state::{EguiUiRuntime, EguiUiSnapshot},
    theme::{self, ACTIVE, HOVER, ROUND, ROW, STRONG, TEXT},
    widgets::{
        Dropdown, Entry, IconButton, Section, Slider, Swatch, TextAnswer, Tip, check, hint,
        text_field, wide_action,
    },
};
use pentimento_frontend_core::{
    look::{LIGHTS, too_many_shadows},
    numbers::Range,
};
use pentimento_ipc::{
    LightKind, LightPattern, LightPatternKind, LightSettings, LookCommand, LookState,
    SceneLightInfo,
};

pub(super) fn show(
    ui: &mut Ui,
    state: &EguiUiSnapshot,
    look: &LookState,
    runtime: &mut EguiUiRuntime,
    asks: &mut Asks,
) {
    let ready = state.project.available && !state.project.active;
    let mut picture_of = None;
    let object = &mut runtime.object;
    let count = look.lights.len();
    let note = if count > 0 {
        count.to_string()
    } else {
        String::new()
    };
    let mut added = None;
    let actions = |ui: &mut Ui| {
        let kinds = LIGHTS.map(|(kind, label)| Entry::new(kind, label));
        added = Dropdown::actions("Add light").show(ui, None, &kinds);
    };
    let mut chosen = look.lights.iter().filter(|l| l.selected);
    let one = chosen.next().filter(|_| chosen.next().is_none());
    let contents = |ui: &mut Ui| {
        if look.lights.is_empty() {
            let about =
                "The surroundings light the scene. Add lights of your own with \"Add light\".";
            hint(ui, about);
        }
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            for light in &look.lights {
                ui.push_id(light.id, |ui| {
                    row(ui, light, one.is_some(), object, asks);
                });
            }
        });
        if let Some(light) = one {
            let id = light.id;
            ui.push_id(("light", id), |ui| {
                let mut next = light.light.clone();
                settings(ui, &light.light, &mut next);
                if matches!(light.light.kind, LightKind::Spot | LightKind::Directional) {
                    if !look.light_patterns {
                        hint(ui, NO_PATTERNS);
                    } else if pattern(ui, light, &mut next, ready) {
                        picture_of = Some(id);
                    }
                }
                shadows(ui, &light.light, &look.lights, &mut next);
                if next != light.light {
                    asks.look(LookCommand::SetLight { id, light: next });
                }
            });
        }
    };
    Section::new("Lights")
        .note(&note)
        .show_with(ui, actions, contents);
    if let Some(kind) = added {
        asks.look(LookCommand::AddLight { kind });
    }
    if let Some(light) = picture_of {
        FileDialog::ask_picture_of(light, state, runtime);
    }
}

const NO_PATTERNS: &str =
    "Patterns such as light under water need a graphics card that can use many textures at once.";

fn row(ui: &mut Ui, light: &SceneLightInfo, single: bool, object: &mut Object, asks: &mut Asks) {
    let (id, name) = (light.id, &*light.name);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        let place = egui::vec2(ui.available_width(), ROW);
        let place = egui::Rect::from_min_size(ui.cursor().min, place);
        if light.selected {
            ui.painter().rect_filled(place, ROUND, ACTIVE);
        }
        let on = light.light.enabled;
        let (mark, does) = if on {
            (Mark::Eye, "Switch off")
        } else {
            (Mark::ClosedEye, "Switch on")
        };
        let label = format!("{does} {name}");
        if IconButton::new(mark, &label).on(on).quiet().clicked(ui) {
            let mut light = light.light.clone();
            light.enabled = !on;
            asks.look(LookCommand::SetLight { id, light });
        }
        let width = ui.available_width();
        if object.renaming == Some(id) {
            match text_field(ui, "Name of the light", name, width, true) {
                TextAnswer::None => {}
                TextAnswer::Left => object.renaming = None,
                TextAnswer::Entered(text) => {
                    object.renaming = None;
                    let name = text.trim().chars().take(80).collect::<String>();
                    if !name.is_empty() {
                        asks.look(LookCommand::RenameLight { id, name });
                    }
                }
            }
            return;
        }
        let (_, rect) = ui.allocate_space(egui::vec2(width, ROW));
        let response = ui.interact(rect, ui.make_persistent_id("name"), Sense::click());
        response.widget_info(|| {
            WidgetInfo::selected(WidgetType::SelectableLabel, true, light.selected, name)
        });
        if !light.selected && (response.hovered() || response.has_focus()) {
            ui.painter().rect_filled(rect, ROUND, HOVER);
        }
        let color = if light.selected { STRONG } else { TEXT };
        let at = egui::pos2(rect.left() + 6.0, rect.center().y);
        let clip = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
        clip.text(at, egui::Align2::LEFT_CENTER, name, theme::font(), color);
        Tip::new(name)
            .hint("Click to select, double-click to rename.")
            .on(&response);
        // A click elsewhere just before makes it the third in a row.
        if response.double_clicked() || response.triple_clicked() {
            object.renaming = Some(id);
        } else if response.clicked() && !(light.selected && single) {
            asks.look(LookCommand::SelectLight { id });
        }
    });
}

fn set(ui: &mut Ui, value: &mut f32, slider: Slider) {
    *value = slider.show(ui).unwrap_or(*value);
}

fn settings(ui: &mut Ui, light: &LightSettings, next: &mut LightSettings) {
    if let Some(color) = Swatch::new("Color", next.color).show(ui) {
        next.color = color;
    }
    let about = "Candles have about 1900 kelvin, bulbs 2700, daylight 6500 and shade 9000.";
    let by_temperature = light.temperature.is_some();
    if let Some(on) = check(ui, "Color by temperature", by_temperature, about) {
        next.temperature = on.then_some(5000.0);
    }
    if let (Some(value), Some(next)) = (light.temperature, &mut next.temperature) {
        let range = Range::new(1000.0, 20000.0, 50.0).power(2.0);
        set(ui, next, Slider::new("Temperature", value, range).unit("K"));
    }
    if light.kind == LightKind::Directional {
        let range = Range::new(0.0, 200_000.0, 10.0).power(3.0);
        let slider = Slider::new("Intensity", light.intensity, range)
            .unit("lx")
            .hint("The sun at noon gives about 100,000 lux.");
        set(ui, &mut next.intensity, slider);
    } else {
        let range = Range::new(0.0, 100_000.0, 0.01).power(5.0);
        let slider = Slider::new("Intensity", light.intensity / 1000.0, range)
            .unit("klm")
            .hint("Thousands of lumens. Lamps must be very bright beside daylight; for a dark room, lower the exposure value instead.");
        if let Some(value) = slider.show(ui) {
            next.intensity = value * 1000.0;
        }
    }
    let share = Range::new(0.0, 1.0, 0.01);
    if matches!(light.kind, LightKind::Point | LightKind::Spot) {
        let range = Range::new(0.0, 2.0, 0.01).power(2.0);
        let slider = Slider::new("Size", light.radius, range)
            .unit("m")
            .hint("Radius of the lamp. A larger one makes wider highlights.");
        set(ui, &mut next.radius, slider);
    }
    if light.kind == LightKind::Spot {
        let range = Range::new(1.0, 160.0, 1.0);
        let slider = Slider::new("Cone", light.cone, range).unit("\u{b0}");
        set(ui, &mut next.cone, slider);
        let slider = Slider::new("Soft edge", light.blend, share)
            .hint("Part of the cone over which the light fades out");
        set(ui, &mut next.blend, slider);
    }
    if light.kind == LightKind::Area {
        let range = Range::new(0.01, 100.0, 0.01).power(3.0);
        for (side, name) in ["Width", "Height"].into_iter().enumerate() {
            let slider = Slider::new(name, light.size[side], range).unit("m");
            set(ui, &mut next.size[side], slider);
        }
    }
}

/// What the light shines through. Gives whether a picture is to be chosen.
fn pattern(ui: &mut Ui, light: &SceneLightInfo, next: &mut LightSettings, ready: bool) -> bool {
    let now = light.light.pattern.as_ref();
    let picture = match &light.picture {
        Some(name) => format!("Pattern: {name}"),
        None => "Pattern: picture (choose a file below)".into(),
    };
    let kinds = [
        Entry::new(None, "Pattern: none"),
        Entry::new(
            Some(LightPatternKind::Caustics),
            "Pattern: light under water",
        ),
        Entry::new(Some(LightPatternKind::Picture), picture)
            .enabled(light.picture.is_some())
            .line(true),
    ];
    if let Some(kind) = Dropdown::new("Pattern").show(ui, Some(now.map(|p| p.kind)), &kinds) {
        let light = next.kind;
        next.pattern = kind.map(|kind| match next.pattern.take() {
            Some(pattern) => LightPattern { kind, ..pattern },
            None => LightPattern::new(kind, light),
        });
    }
    let label = match light.picture {
        Some(_) => "Choose another picture…",
        None => "Choose a picture…",
    };
    let choose = wide_action(ui, ready, label);
    if let (Some(now), Some(next)) = (now, &mut next.pattern) {
        form(ui, light.light.kind, now, next);
    }
    choose
}

fn form(ui: &mut Ui, light: LightKind, now: &LightPattern, next: &mut LightPattern) {
    let whole = Range::new(0.0, 100.0, 1.0);
    let part = |ui: &mut Ui, value: &mut f32, slider: Slider| {
        if let Some(asked) = slider.unit("%").show(ui) {
            *value = asked / 100.0;
        }
    };
    if light == LightKind::Directional {
        let range = Range::new(0.05, 50.0, 0.01).power(3.0);
        let slider = Slider::new("Pattern size", now.size, range).unit("m");
        set(ui, &mut next.size, slider.hint("Extent of one repetition"));
    } else {
        let range = Range::new(5.0, 400.0, 1.0).power(2.0);
        let slider = Slider::new("Pattern size", now.size * 100.0, range);
        let about = "Extent of one repetition beside the width of the cone";
        part(ui, &mut next.size, slider.hint(about));
    }
    let slider = Slider::new("Pattern strength", now.strength * 100.0, whole);
    let about = "From an even light to the whole pattern";
    part(ui, &mut next.strength, slider.hint(about));
    let net = now.kind == LightPatternKind::Caustics;
    if net {
        let range = Range::new(0.0, 100.0, 5.0);
        let slider = Slider::new("Pattern sharpness", now.sharpness * 100.0, range);
        let about = "How thin and bright the lines are. The light as a whole stays the same.";
        part(ui, &mut next.sharpness, slider.hint(about));
    }
    let slider = Slider::new("Pattern turn", now.turn, Range::new(-180.0, 180.0, 1.0));
    set(ui, &mut next.turn, slider.unit("\u{b0}"));
    let about = "Otherwise there is no light beside it.";
    if !net && let Some(on) = check(ui, "Repeat the picture", now.repeat, about) {
        next.repeat = on;
    }
    if net || now.repeat {
        let range = Range::new(0.0, 10.0, 0.05).power(2.0);
        let slider = Slider::new("Pattern drift", now.drift, range)
            .hint("At 1 it moves as below calm water, at 0 it stands still. Saved pictures show the moment.");
        set(ui, &mut next.drift, slider);
    }
}

fn shadows(ui: &mut Ui, light: &LightSettings, all: &[SceneLightInfo], next: &mut LightSettings) {
    if let Some(on) = check(ui, "Shadows", light.shadows, "") {
        next.shadows = on;
    }
    if light.kind == LightKind::Area
        && light.shadows
        && let Some(about) = too_many_shadows(all)
    {
        hint(ui, &about);
    }
}
