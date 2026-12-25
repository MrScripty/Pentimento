//! Height painted on an object: how it is shown, and turning it into real geometry. The
//! docks of object, paint and sculpt mode have this section.
use crate::{
    asks::Asks,
    egui::Ui,
    state::EguiUiSnapshot,
    widgets::{
        Alternative, Dropdown, Entry, Section, Slider, check, choice, heading, hint, notice,
        strong_action,
    },
};
use pentimento_frontend_core::{
    numbers::{Range, grouped},
    painted_height::{VIEWS, detail, details},
};
use pentimento_ipc::{
    PaintedHeightCommand, PaintedHeightInfo, PaintedHeightSettings, PaintedHeightView,
};

/// What was chosen for baking but not asked for yet.
#[derive(Default)]
pub(crate) struct Height {
    /// The object that the chosen detail is for. Another one starts with what suits it.
    object: String,
    detail: Option<u32>,
    keep: bool,
}

pub(crate) fn show(
    ui: &mut Ui,
    state: &EguiUiSnapshot,
    height: &mut Height,
    free: bool,
    asks: &mut Asks,
) {
    let Some(object) = state.painted_height.as_ref().filter(|o| o.painted) else {
        return;
    };
    if height.object != object.object {
        height.object.clone_from(&object.object);
        height.detail = None;
    }
    let faces = object.shown_faces.map_or(String::new(), |faces| {
        format!("{} triangles", grouped(faces as u64))
    });
    Section::new("Painted height").note(&faces).show(ui, |ui| {
        if let Some(busy) = &object.busy {
            notice(ui, busy);
        }
        ui.add_enabled_ui(free, |ui| {
            let next = settings(ui, &object.settings);
            if next != object.settings {
                asks.height(PaintedHeightCommand::Set(next));
            }
            if object.settings.view == PaintedHeightView::Hidden {
                hint(ui, "Show the height to turn it into geometry.");
            } else {
                bake(ui, object, height, asks);
            }
        });
    });
}

fn settings(ui: &mut Ui, shown: &PaintedHeightSettings) -> PaintedHeightSettings {
    let mut next = *shown;
    let views = VIEWS.map(|(view, label, about)| Alternative::new(view, label).hint(about));
    next.view = choice(ui, "Show height", Some(shown.view), &views).unwrap_or(next.view);
    if shown.view != PaintedHeightView::Hidden {
        let most = PaintedHeightSettings::MOST;
        let strength = Slider::new("Strength", shown.amount, Range::new(-most, most, 0.05))
            .unit("\u{d7}")
            .hint("1 is the height as it was painted. Below zero, hills become hollows.");
        next.amount = strength.show(ui).unwrap_or(next.amount);
    }
    if shown.view == PaintedHeightView::Displaced {
        let about =
            "Shows fine height on objects with few triangles. The object itself keeps its own.";
        next.finer =
            check(ui, "More triangles on screen", shown.finer, about).unwrap_or(next.finer);
    }
    next
}

fn bake(ui: &mut Ui, object: &PaintedHeightInfo, height: &mut Height, asks: &mut Asks) {
    heading(ui, "Turn into geometry");
    let idle = object.busy.is_none();
    let splits = detail(object, height.detail);
    let offered: Vec<_> = details(object)
        .map(|(splits, label)| Entry::new(splits, label))
        .collect();
    let menu = |ui: &mut Ui| Dropdown::new("Detail").show(ui, Some(splits), &offered);
    if let Some(chosen) = ui.add_enabled_ui(idle, menu).inner {
        height.detail = Some(chosen);
    }
    let about = "It stays on its layers, switched off so that it does not show twice. Otherwise it is removed from all visible layers. Color and roughness stay in any case.";
    let keep = check(ui, "Keep the painted height", height.keep, about);
    height.keep = keep.unwrap_or(height.keep);
    let can = idle && object.settings.amount != 0.0;
    if strong_action(ui, can, "Bake into geometry") {
        asks.height(PaintedHeightCommand::Bake {
            splits,
            keep_height: height.keep,
        });
    }
}
