//! Rebuilding the object from four-sided faces, and the guides their edges follow.
use super::with_action;
use crate::{
    asks::Asks,
    egui::Ui,
    widgets::{Section, Slider, action_grid, check, hint},
};
use pentimento_frontend_core::numbers::Range;
use pentimento_ipc::{SculptCommand, SculptFlowCommand, SculptFlowSettings, SculptMeshInfo};

pub(super) fn show(
    ui: &mut Ui,
    mesh: Option<&SculptMeshInfo>,
    free: bool,
    settings: &mut SculptFlowSettings,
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
    let mut flow = |command| asks.sculpt(SculptCommand::Flow { command });
    let contents = |ui: &mut Ui| {
        let range = Range::new(50.0, 500_000.0, 50.0).power(4.0);
        let quads = Slider::new("Quads", settings.faces as f32, range)
            .hint("About this many four-sided faces, in rows that follow the shape.");
        let (asked, remesh) = with_action(ui, quads, "Remesh to quads");
        settings.faces = asked.map_or(settings.faces, |v| v as u32);
        let share = |ui: &mut Ui, value: &mut f32, label: &str, about: &str| {
            *value = Slider::percent(ui, label, *value, about).unwrap_or(*value);
        };
        let about = "How much the edges turn into the directions in which the surface bends. Low values give calmer rows on rough sculpts.";
        share(ui, &mut settings.curvature, "Follow curvature", about);
        let about = "Uses smaller faces where the surface bends and larger ones where it is flat.";
        share(ui, &mut settings.adapt, "Smaller on bends", about);
        let switch = |ui: &mut Ui, on: &mut bool, label: &str, about: &str| {
            *on = check(ui, label, *on, about).unwrap_or(*on);
        };
        let about = "Rows of edges run along every sharp edge.";
        switch(ui, &mut settings.sharp_edges, "Keep sharp edges", about);
        if masked {
            switch(ui, &mut settings.finer_in_mask, "Smaller on the mask", "");
        }
        if remesh {
            let mut settings = settings.clone();
            settings.finer_in_mask &= masked;
            flow(SculptFlowCommand::Remesh { settings });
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
