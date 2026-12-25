//! Rebuilding the object from four-sided faces, and the guides their edges follow.
use super::{Goal, distance_slider, preview, with_action_unless};
use crate::{
    asks::Asks,
    egui::Ui,
    widgets::{Alternative, Section, Slider, action_grid, check, choice, hint},
};
use pentimento_frontend_core::numbers::Range;
use pentimento_ipc::{
    SculptCommand, SculptFlowCommand, SculptFlowSettings, SculptMeshInfo, SculptRebuild,
};

pub(super) fn show(
    ui: &mut Ui,
    mesh: Option<&SculptMeshInfo>,
    free: bool,
    settings: &mut SculptFlowSettings,
    goal: &mut Goal,
    tried: &mut Option<SculptRebuild>,
    asks: &mut Asks,
) {
    let count = mesh.map_or(0, |m| m.guides.count);
    let drawing = mesh.is_some_and(|m| m.guides.drawing);
    let masked = mesh.is_some_and(|m| m.masked);
    let note = match count {
        0 => String::new(),
        1 => "1 guide".into(),
        _ => format!("{count} guides"),
    };
    let previewed = preview::of(mesh, false);
    let contents = |ui: &mut Ui| {
        let about =
            "Finds the number and the sizes of the quads that stay this close to the shape.";
        let goals = [
            Alternative::new(false, "Number of quads"),
            Alternative::new(true, "Largest distance").hint(about),
        ];
        let chosen = choice(ui, "Decided by", Some(goal.by_distance), &goals);
        goal.by_distance = chosen.unwrap_or(goal.by_distance);
        let by_distance = goal.by_distance;
        let action = "Remesh to quads";
        let remesh = if by_distance {
            let slider = distance_slider("Distance", goal.distance);
            let (asked, remesh) = with_action_unless(ui, slider, action, previewed.is_some());
            goal.distance = asked.unwrap_or(goal.distance);
            remesh
        } else {
            let range = Range::new(50.0, 5_000_000.0, 50.0).power(5.0);
            let quads = Slider::new("Quads", settings.faces as f32, range)
                .hint("About this many four-sided faces, in rows that follow the shape.");
            let (asked, remesh) = with_action_unless(ui, quads, action, previewed.is_some());
            settings.faces = asked.map_or(settings.faces, |v| v as u32);
            remesh
        };
        let share = |ui: &mut Ui, value: &mut f32, label: &str, about: &str| {
            *value = Slider::percent(ui, label, *value, about).unwrap_or(*value);
        };
        let about = "How much the edges turn into the directions in which the surface bends. Low values give calmer rows on rough sculpts.";
        share(ui, &mut settings.curvature, "Follow curvature", about);
        if !by_distance {
            let about = "Uses smaller faces where the surface bends and larger ones where it is flat. Where sizes change, some rows of faces have to end.";
            share(ui, &mut settings.adapt, "Smaller on bends", about);
        }
        if by_distance || settings.adapt > 0.0 {
            let about = match by_distance {
                true => "How many times as long as the smallest edges those on flat areas may get.",
                false => {
                    "How many times as long as the smallest edges those on flat areas may get, when faces are 100% smaller on bends."
                }
            };
            let range = Range::new(1.0, 30.0, 0.5);
            let largest = Slider::new("Flat faces up to", settings.largest, range);
            let asked = largest.unit("×").hint(about).show(ui);
            settings.largest = asked.unwrap_or(settings.largest);
        }
        let switch = |ui: &mut Ui, on: &mut bool, label: &str, about: &str| {
            *on = check(ui, label, *on, about).unwrap_or(*on);
        };
        let about = "Rows of edges run along every sharp edge.";
        switch(ui, &mut settings.sharp_edges, "Keep sharp edges", about);
        if settings.sharp_edges {
            let about = "Uses smaller faces beside sharp edges.";
            let label = "Smaller at sharp edges";
            switch(ui, &mut settings.finer_at_edges, label, about);
        }
        if masked {
            switch(ui, &mut settings.finer_in_mask, "Smaller on the mask", "");
        }
        let asked_for = {
            let mut settings = *settings;
            settings.finer_in_mask &= masked;
            settings.finer_at_edges &= settings.sharp_edges;
            settings.deviation = by_distance.then_some(goal.distance / 100.0);
            settings
        };
        let rebuild = SculptRebuild::Flow {
            settings: asked_for,
        };
        preview::show(ui, previewed, rebuild, tried, asks);
        let mut flow = |command| asks.sculpt(SculptCommand::Flow { command });
        if remesh {
            flow(SculptFlowCommand::Remesh {
                settings: asked_for,
            });
        }
        let about = "Strokes draw lines on the object that the edges will run along. Ctrl-drag over a line removes it. Undo takes back guides while this is on.";
        if let Some(enabled) = check(ui, "Draw guides", drawing, about) {
            flow(SculptFlowCommand::SetDrawing { enabled });
        }
        if drawing {
            hint(ui, "Draw on the object. Ctrl-drag removes lines.");
        }
        if count > 0 {
            let reach = Slider::new("Guide reach", settings.reach, Range::new(0.0, 30.0, 0.5))
                .hint("How many faces beside a guide turn along with it.");
            settings.reach = reach.show(ui).unwrap_or(settings.reach);
            let buttons = [("Remove last guide", true), ("Remove all guides", true)];
            match action_grid(ui, 2, &buttons) {
                Some(0) => flow(SculptFlowCommand::RemoveLast),
                Some(_) => flow(SculptFlowCommand::ClearGuides),
                None => {}
            }
        }
    };
    Section::new("Quad remesh").note(&note).show(ui, |ui| {
        ui.add_enabled_ui(free, contents);
    });
}
