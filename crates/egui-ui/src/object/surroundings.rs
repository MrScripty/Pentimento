//! What lights the scene from all around: the sky, a panorama or a studio.
use crate::{
    asks::Asks,
    egui::Ui,
    file_dialog,
    state::{EguiUiRuntime, EguiUiSnapshot},
    widgets::{Dropdown, Entry, Section, Slider, Swatch, check, wide_action},
};
use pentimento_frontend_core::{
    files::FileOperation,
    look::{SURROUNDINGS, clock},
    numbers::Range,
};
use pentimento_ipc::{
    EditMode, LookCommand, LookState, RenderPageCommand, Solo, SurroundingsKind, UiToBevy,
};

pub(crate) fn show(
    ui: &mut Ui,
    state: &EguiUiSnapshot,
    look: &LookState,
    runtime: &mut EguiUiRuntime,
    asks: &mut Asks,
) {
    Section::new("Surroundings").show(ui, |ui| {
        if let Some(page) = &state.render_page
            && state.edit_mode == EditMode::Render
            && let Some(solo) = &page.solo
        {
            let about = "Whether they stay while only some lights are shown";
            if let Some(surroundings) = check(ui, "Show them too", solo.surroundings, about) {
                let next = Solo {
                    surroundings,
                    ..solo.clone()
                };
                let next = Some(next).filter(|solo| *solo != Solo::default());
                asks.send(UiToBevy::RenderPage(RenderPageCommand::SetSolo(next)));
            }
        }
        let now = &look.surroundings;
        let mut next = now.clone();
        let panorama = look.panorama.as_ref();
        let mut kinds: Vec<_> = SURROUNDINGS
            .iter()
            .map(|(kind, label)| {
                let studio = *kind == SurroundingsKind::ThreePoint;
                Entry::new(*kind, *label).line(studio)
            })
            .collect();
        let picture = match panorama {
            Some(name) => format!("Panorama: {name}"),
            None => "Panorama (choose a file below)".into(),
        };
        let image = Entry::new(SurroundingsKind::Image, picture);
        kinds.push(image.enabled(panorama.is_some()).line(true));
        if let Some(kind) = Dropdown::new("Surroundings").show(ui, Some(now.kind), &kinds) {
            next.kind = kind;
        }
        let label = if panorama.is_some() {
            "Choose another panorama…"
        } else {
            "Choose a panorama…"
        };
        let ready = state.project.available && !state.project.active;
        if wide_action(ui, ready, label) {
            file_dialog::ask(FileOperation::Surroundings, state, runtime);
        }
        if now.kind == SurroundingsKind::Sky {
            sky(ui, look, asks);
        } else {
            let turn = Range::new(-180.0, 180.0, 1.0);
            let turn = Slider::new("Rotation", now.rotation, turn).unit("\u{b0}");
            next.rotation = turn.show(ui).unwrap_or(next.rotation);
            let bright = Range::new(0.0, 20.0, 0.01).power(3.0);
            let bright = Slider::new("Brightness", now.brightness, bright);
            next.brightness = bright.show(ui).unwrap_or(next.brightness);
            if let Some(on) = check(ui, "Show behind the objects", now.background, "") {
                next.background = on;
            }
            if now.background {
                let blur = Slider::new("Blur", now.blur, Range::new(0.0, 1.0, 0.01))
                    .hint("Blurs the background only; light and reflections stay as they are.");
                next.blur = blur.show(ui).unwrap_or(next.blur);
            } else if let Some(color) = Swatch::new("Background", now.background_color).show(ui) {
                next.background_color = color;
            }
        }
        if next != *now {
            asks.look(LookCommand::SetSurroundings(next));
        }
        if let Some(visible) = check(ui, "Ground", look.ground, "") {
            asks.look(LookCommand::ShowGround { visible });
        }
    });
}

fn sky(ui: &mut Ui, look: &LookState, asks: &mut Asks) {
    let mut next = look.sky.clone();
    let mut changed = false;
    let mut set = |ui: &mut Ui, value: &mut f32, slider: Slider, scale: f32| {
        if let Some(asked) = slider.show(ui) {
            *value = asked / scale;
            changed = true;
        }
    };
    // The bar keeps its name while the clock beside it changes.
    let hours = Range::new(0.0, 24.0, 0.1);
    let time = clock(next.time_of_day);
    let slider = Slider::new("Time of day", next.time_of_day, hours).unit("h");
    set(ui, &mut next.time_of_day, slider.detail(&time), 1.0);
    let slider = Slider::new("Sun angle", next.azimuth_angle, Range::new(0.0, 360.0, 1.0));
    set(ui, &mut next.azimuth_angle, slider.unit("\u{b0}"), 1.0);
    let whole = Range::new(0.0, 100.0, 1.0);
    let slider = Slider::new("Clouds", next.cloudiness * 100.0, whole).unit("%");
    set(ui, &mut next.cloudiness, slider, 100.0);
    let slider = Slider::new("Haze", next.pollution * 100.0, whole).unit("%");
    set(ui, &mut next.pollution, slider, 100.0);
    if changed {
        next.use_time_of_day = true;
        asks.send(UiToBevy::UpdateLighting(next));
    }
}
