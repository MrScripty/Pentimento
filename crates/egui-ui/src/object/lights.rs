//! Lights of the scene: the list, and the settings of the selected one.
use super::Object;
use crate::{
    asks::Asks,
    egui::{self, Ui},
    file_dialog,
    icons::Mark,
    state::{EguiUiRuntime, EguiUiSnapshot},
    theme::{ACTIVE, ROUND, ROW},
    widgets::{
        Dropdown, Entry, IconButton, Section, Slider, Swatch, TextAnswer, Tip, check, hint,
        list_name, notice, renames, text_field, wide_action,
    },
};
use pentimento_frontend_core::{
    look::{LIGHTS, too_many_shadows},
    numbers::Range,
    render::{grouped, new_group, toggle_solo},
};
use pentimento_ipc::{
    EditMode, LightKind, LightPattern, LightPatternKind, LightSettings, LookCommand, LookState,
    RenderPageCommand, SceneLightInfo, Solo, UiToBevy,
};

pub(crate) fn show(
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
    // Lights are shown alone in the traced view only.
    let solo = state
        .render_page
        .as_ref()
        .filter(|page| state.edit_mode == EditMode::Render && page.view.traced)
        .map(|page| page.solo.as_ref());
    let mut chosen = look.lights.iter().filter(|l| l.selected);
    let one = chosen.next().filter(|_| chosen.next().is_none());
    let contents = |ui: &mut Ui| {
        if look.lights.is_empty() {
            let about =
                "The surroundings light the scene. Add lights of your own with \"Add light\".";
            hint(ui, about);
        }
        if solo.is_some_and(|solo| solo.is_some()) {
            notice(
                ui,
                "Only some lights are shown. Saved pictures have all of them.",
            );
            if wide_action(ui, true, "Show all lights") {
                set_solo(asks, None);
            }
        }
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            for (group, lights) in grouped(&look.lights) {
                if let Some(name) = group {
                    ui.push_id(("group", name), |ui| {
                        group_row(ui, name, &lights, solo, object, asks);
                    });
                }
                for light in lights {
                    ui.push_id(light.id, |ui| {
                        row(ui, light, one.is_some(), solo, object, asks);
                    });
                }
            }
        });
        if let Some(light) = one {
            let id = light.id;
            ui.push_id(("light", id), |ui| {
                let mut next = light.light.clone();
                group_of(ui, light, &look.lights, asks);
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
        file_dialog::ask_picture_of(light, state, runtime);
    }
}

const NO_PATTERNS: &str =
    "Patterns such as light under water need a graphics card that can use many textures at once.";

/// None where lights cannot be shown alone.
type Alone<'a> = Option<Option<&'a Solo>>;

fn set_solo(asks: &mut Asks, solo: Option<Solo>) {
    asks.send(UiToBevy::RenderPage(RenderPageCommand::SetSolo(solo)));
}

fn solo_button(ui: &mut Ui, name: &str, ids: &[u32], solo: Alone, asks: &mut Asks) {
    let Some(now) = solo else { return };
    let on = now.is_some_and(|solo| ids.iter().all(|id| solo.lights.contains(id)));
    let label = format!("Show only {name}");
    let tip = Tip::new(&label).hint("Further ones join it. Saved pictures have all lights.");
    let button = IconButton::new(Mark::Solo, &label).on(on).tip(tip);
    if button.clicked(ui) {
        set_solo(asks, toggle_solo(now, ids));
    }
}

/// The name of a group above its lights, with switches for all of them.
fn group_row(
    ui: &mut Ui,
    name: &str,
    lights: &[&SceneLightInfo],
    solo: Alone,
    object: &mut Object,
    asks: &mut Asks,
) {
    let ids: Vec<u32> = lights.iter().map(|light| light.id).collect();
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        let on = lights.iter().any(|light| light.light.enabled);
        let (mark, does) = if on {
            (Mark::Eye, "Switch off")
        } else {
            (Mark::ClosedEye, "Switch on")
        };
        let label = format!("{does} {name}");
        if IconButton::new(mark, &label).on(on).quiet().clicked(ui) {
            let ids = ids.clone();
            let enabled = !on;
            asks.look(LookCommand::SwitchLights { ids, enabled });
        }
        solo_button(ui, name, &ids, solo, asks);
        let width = ui.available_width();
        if object.renaming_group.as_deref() == Some(name) {
            match text_field(ui, "Name of the group", name, width, true) {
                TextAnswer::None => {}
                TextAnswer::Left => object.renaming_group = None,
                TextAnswer::Entered(text) => {
                    object.renaming_group = None;
                    let group = text.trim().chars().take(80).collect::<String>();
                    let group = Some(group).filter(|name| !name.is_empty());
                    asks.look(LookCommand::GroupLights { ids, group });
                }
            }
            return;
        }
        let response = list_name(ui, name, false, width, "Double-click to rename the group.");
        if renames(&response) {
            object.renaming_group = Some(name.to_owned());
        }
    });
}

#[derive(Clone, Copy, PartialEq)]
enum Group {
    None,
    Known(usize),
    New,
}

fn group_of(ui: &mut Ui, light: &SceneLightInfo, all: &[SceneLightInfo], asks: &mut Asks) {
    let names: Vec<&str> = grouped(all)
        .into_iter()
        .filter_map(|(name, _)| name)
        .collect();
    let mut entries = vec![Entry::new(Group::None, "Group: none")];
    let known = names.iter().enumerate();
    entries.extend(known.map(|(i, name)| Entry::new(Group::Known(i), format!("Group: {name}"))));
    entries.push(Entry::new(Group::New, "New group").line(true));
    let own = light.light.group.as_deref();
    let now = names.iter().position(|name| Some(*name) == own);
    let now = now.map_or(Group::None, Group::Known);
    let chosen = Dropdown::new("Group")
        .hint("Lights of a group are switched and shown together.")
        .show(ui, Some(now), &entries);
    let group = match chosen {
        None => return,
        Some(Group::None) => None,
        Some(Group::Known(i)) => Some(names[i].to_owned()),
        Some(Group::New) => Some(new_group(all)),
    };
    let ids = vec![light.id];
    asks.look(LookCommand::GroupLights { ids, group });
}

fn row(
    ui: &mut Ui,
    light: &SceneLightInfo,
    single: bool,
    solo: Alone,
    object: &mut Object,
    asks: &mut Asks,
) {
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
        solo_button(ui, name, &[id], solo, asks);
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
        let about = "Click to select, double-click to rename.";
        let response = list_name(ui, name, light.selected, width, about);
        if renames(&response) {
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
