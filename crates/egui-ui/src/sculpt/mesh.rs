//! The mesh that is sculpted: detail that strokes add, and rebuilding it.
use super::{Sculpt, beside, distance_slider, preview, with_action, with_action_unless};
use crate::{
    asks::Asks,
    egui::Ui,
    state::EguiUiSnapshot,
    widgets::{
        Alternative, Dropdown, Entry, Section, Slider, choice, heading, hint, notice, wide_action,
    },
};
use pentimento_frontend_core::numbers::{Range, grouped};
use pentimento_ipc::{
    SculptAxis, SculptBrushSettings, SculptCommand, SculptDetail, SculptMeshInfo, SculptOperation,
    SculptRebuild,
};

#[derive(Clone, Copy, PartialEq)]
enum Detail {
    Fixed,
    Screen,
    Constant,
}

const SIDES: [((SculptAxis, bool), &str); 6] = [
    ((SculptAxis::X, true), "Copy X+ side over"),
    ((SculptAxis::X, false), "Copy X− side over"),
    ((SculptAxis::Y, true), "Copy Y+ side over"),
    ((SculptAxis::Y, false), "Copy Y− side over"),
    ((SculptAxis::Z, true), "Copy Z+ side over"),
    ((SculptAxis::Z, false), "Copy Z− side over"),
];

pub(super) fn show(
    ui: &mut Ui,
    state: &EguiUiSnapshot,
    brush: &SculptBrushSettings,
    sculpt: &mut Sculpt,
    asks: &mut Asks,
) {
    let free = !state.sculpt_locked();
    let mesh = state.sculpt_mesh.as_ref();
    let layered = mesh.is_some_and(|m| m.levels.exist());
    let note = mesh.map_or(String::new(), |mesh| {
        let faces = format!("{} faces", grouped(mesh.faces as u64));
        match mesh.quads {
            0 => faces,
            quads => format!("{faces}, {} quads", grouped(quads as u64)),
        }
    });
    Section::new("Mesh").note(&note).show(ui, |ui| {
        if let Some(busy) = mesh.and_then(|m| m.busy.as_ref()) {
            notice(ui, busy);
        }
        if let Some(text) = &state.sculpt_history.notice {
            notice(ui, text);
        }
        heading(ui, "Detail added by strokes");
        ui.add_enabled_ui(free, |ui| detail(ui, brush, layered, asks));
        heading(ui, "Rebuild");
        if layered {
            hint(
                ui,
                "These remove all levels except the shown one. Undo brings them back.",
            );
        } else {
            let label = match mesh {
                Some(mesh) => {
                    let faces = grouped(mesh.faces as u64 * 4);
                    format!("Subdivide to {faces} faces")
                }
                None => "Subdivide".into(),
            };
            if wide_action(ui, free, &label) {
                asks.sculpt_operation(SculptOperation::Subdivide);
            }
        }
        ui.add_enabled_ui(free, |ui| rebuild(ui, sculpt, mesh, asks));
        if let Some(outcome) = mesh.and_then(|m| m.outcome.as_ref()) {
            notice(ui, outcome);
        }
    });
}

fn detail(ui: &mut Ui, brush: &SculptBrushSettings, layered: bool, asks: &mut Asks) {
    let kind = match brush.detail {
        _ if layered => Detail::Fixed,
        SculptDetail::Fixed => Detail::Fixed,
        SculptDetail::Screen { .. } => Detail::Screen,
        SculptDetail::Constant { .. } => Detail::Constant,
    };
    let mut set = |detail| asks.sculpt(SculptCommand::SetDetail { detail });
    let kinds = [
        Alternative::new(Detail::Fixed, "None").hint("Strokes only move what is there."),
        Alternative::new(Detail::Screen, "By view").hint("Finer when you work closer."),
        Alternative::new(Detail::Constant, "By size").hint("The same everywhere."),
    ];
    let chosen = ui.add_enabled_ui(!layered, |ui| choice(ui, "Detail", Some(kind), &kinds));
    match chosen.inner {
        Some(Detail::Fixed) => set(SculptDetail::Fixed),
        Some(Detail::Screen) => set(SculptDetail::default()),
        Some(Detail::Constant) => set(SculptDetail::Constant { size: 0.02 }),
        None => {}
    }
    if layered {
        let about = "Strokes only move what is there, so that all levels keep fitting together. Add a level for finer detail.";
        return hint(ui, about);
    }
    match brush.detail {
        SculptDetail::Fixed => {}
        SculptDetail::Screen { pixels } => {
            let slider = Slider::new("Triangle size", pixels, Range::new(2.0, 40.0, 0.5));
            if let Some(pixels) = slider.unit("px").show(ui) {
                set(SculptDetail::Screen { pixels });
            }
        }
        SculptDetail::Constant { size } => {
            let range = Range::new(0.001, 1.0, 0.001).power(3.0);
            if let Some(size) = Slider::new("Triangle size", size, range).show(ui) {
                set(SculptDetail::Constant { size });
            }
        }
    }
}

fn rebuild(ui: &mut Ui, sculpt: &mut Sculpt, mesh: Option<&SculptMeshInfo>, asks: &mut Asks) {
    let range = Range::new(1000.0, 100_000_000.0, 1000.0).power(5.0);
    let faces = Slider::new("Faces", sculpt.faces, range)
        .hint("Rebuilds the mesh evenly and joins parts that overlap.");
    let (asked, remesh) = with_action(ui, faces, "Remesh");
    sculpt.faces = asked.unwrap_or(sculpt.faces);
    if remesh {
        let faces = sculpt.faces as u32;
        asks.sculpt_operation(SculptOperation::Remesh { faces });
    }
    reduce(ui, sculpt, mesh, asks);
    let sides = SIDES.map(|(side, label)| Entry::new(side, label));
    let side = sculpt.side;
    let (asked, mirror) = beside(ui, "Mirror", |ui, width| {
        let menu = Dropdown::new("Side to copy").width(width);
        menu.show(ui, Some(side), &sides)
    });
    sculpt.side = asked.unwrap_or(side);
    if mirror {
        let (axis, positive) = sculpt.side;
        asks.sculpt_operation(SculptOperation::Symmetrize { axis, positive });
    }
}

fn reduce(ui: &mut Ui, sculpt: &mut Sculpt, mesh: Option<&SculptMeshInfo>, asks: &mut Asks) {
    let has_quads = mesh.is_some_and(|m| m.quads > 0);
    let previewed = preview::of(mesh, true);
    let quads = sculpt.into_quads.unwrap_or(has_quads);
    let about = "Joins the quads that are there. Edge loops and sharp edges stay, and flat areas lose most faces. An object of triangles is paired to quads first.";
    let kinds = [
        Alternative::new(true, "Quads").hint(about),
        Alternative::new(false, "Triangles").hint("Needs the fewest faces for a shape."),
    ];
    let chosen = choice(ui, "Reduce to", Some(quads), &kinds);
    sculpt.into_quads = chosen.or(sculpt.into_quads);
    let goal = &mut sculpt.reduce_goal;
    let limits = [
        Alternative::new(false, "Share of faces"),
        Alternative::new(true, "Distance limit")
            .hint("Removes as many faces as this distance allows."),
    ];
    let chosen = choice(ui, "Reduce until", Some(goal.by_distance), &limits);
    goal.by_distance = chosen.unwrap_or(goal.by_distance);
    let reduce = if goal.by_distance {
        let slider = distance_slider("Stay within", goal.distance);
        let (asked, reduce) = with_action_unless(ui, slider, "Reduce", previewed.is_some());
        goal.distance = asked.unwrap_or(goal.distance);
        reduce
    } else {
        let range = Range::new(1.0, 99.0, 1.0);
        let keep = Slider::new("Keep", sculpt.keep * 100.0, range)
            .unit("%")
            .hint("Removes faces where the shape needs them least.");
        let (asked, reduce) = with_action_unless(ui, keep, "Reduce", previewed.is_some());
        sculpt.keep = asked.map_or(sculpt.keep, |v| v / 100.0);
        reduce
    };
    let ratio = sculpt.keep;
    let deviation = goal.by_distance.then_some(goal.distance / 100.0);
    if reduce {
        asks.sculpt_operation(SculptOperation::Decimate {
            ratio,
            quads,
            deviation,
        });
    }
    let rebuild = SculptRebuild::Reduce {
        ratio,
        quads,
        deviation,
    };
    preview::show(ui, previewed, rebuild, &mut sculpt.tried[1], asks);
}
