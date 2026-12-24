use crate::{
    brush_panel,
    controls::{
        button, check, choose, mirror, percent, pick, sculpt, sculpt_object, tool_button,
        toolbar_percent, toolbar_value, wide_slider,
    },
    egui,
    state::{EguiUiRuntime, EguiUiSnapshot},
};
use pentimento_ipc::{
    SculptAlpha, SculptAxis, SculptBrushSettings, SculptCommand, SculptDetail, SculptFalloff,
    SculptFilter, SculptFlowCommand, SculptFlowSettings, SculptLevelChange, SculptMeshInfo,
    SculptOperation, SculptShading, SculptTool, SculptToolGroup, UiToBevy,
};

/// Values of the whole-object operations until they are applied.
#[derive(Debug, Clone)]
pub(crate) struct Draft {
    faces: u32,
    flow: SculptFlowSettings,
    keep: f32,
    side: (SculptAxis, bool),
    filter: SculptFilter,
    amount: f32,
}
impl Default for Draft {
    fn default() -> Self {
        Self {
            faces: 100_000,
            flow: SculptFlowSettings::default(),
            keep: 0.5,
            side: (SculptAxis::X, true),
            filter: SculptFilter::Smooth,
            amount: 0.5,
        }
    }
}

/// Every sculpt tool, always in reach on the left.
pub(crate) fn strip(ui: &mut egui::Ui, snapshot: &EguiUiSnapshot, commands: &mut Vec<UiToBevy>) {
    let Some(settings) = &snapshot.sculpt else {
        return;
    };
    ui.add_enabled_ui(!snapshot.sculpt_locked(), |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(2.0, 2.0);
            for tool in SculptTool::SHELF {
                let info = tool.info();
                let key = info.shortcut.as_deref();
                let selected = settings.tool == tool;
                if tool_button(ui, selected, &info.label, &info.hint, key, &info.icon) {
                    sculpt(commands, SculptCommand::SetTool { tool });
                }
            }
        });
    });
}

/// Names of the two directions of a tool that has them.
fn directions(tool: SculptTool) -> Option<[&'static str; 2]> {
    match tool {
        SculptTool::Mask => Some(["Protect", "Release"]),
        SculptTool::Pinch => Some(["Gather", "Spread"]),
        SculptTool::Crease => Some(["Groove", "Ridge"]),
        SculptTool::Smooth | SculptTool::Flatten | SculptTool::Fill | SculptTool::Scrape => None,
        tool if tool.info().group == SculptToolGroup::Move => None,
        _ => Some(["Raise", "Carve"]),
    }
}

pub(crate) fn toolbar(ui: &mut egui::Ui, snapshot: &EguiUiSnapshot, commands: &mut Vec<UiToBevy>) {
    let Some(settings) = &snapshot.sculpt else {
        return;
    };
    let free = !snapshot.sculpt_locked();
    ui.horizontal_wrapped(|ui| {
        let history = &snapshot.sculpt_history;
        if button(ui, free && history.undo_strokes > 0, "Undo") {
            sculpt(commands, SculptCommand::Undo);
        }
        if button(ui, free && history.redo_strokes > 0, "Redo") {
            sculpt(commands, SculptCommand::Redo);
        }
        ui.separator();
        // The rest of the row, without a nested area that would not wrap.
        if !free {
            ui.disable();
        }
        options(ui, settings, commands);
    });
}

fn options(ui: &mut egui::Ui, settings: &SculptBrushSettings, commands: &mut Vec<UiToBevy>) {
    let info = settings.tool.info();
    if let Some(radius) = toolbar_value(ui, settings.radius, 0.01..=10.0, "Radius") {
        sculpt(commands, SculptCommand::SetRadius { radius });
    }
    if let Some(strength) = toolbar_percent(ui, settings.strength, "Strength") {
        sculpt(commands, SculptCommand::SetStrength { strength });
    }
    if !matches!(info.group, SculptToolGroup::Move | SculptToolGroup::Mask) {
        if let Some(amount) = toolbar_percent(ui, settings.autosmooth, "Smoothing") {
            sculpt(commands, SculptCommand::SetAutoSmooth { amount });
        }
    }
    if let Some([up, down]) = directions(settings.tool) {
        if let Some(subtract) = pick(ui, settings.subtract, [(false, up), (true, down)]) {
            sculpt(commands, SculptCommand::SetSubtract { subtract });
        }
    }
    if let Some(amount) = toolbar_percent(ui, settings.stabilizer, "Steady") {
        sculpt(commands, SculptCommand::SetStabilizer { amount });
    }
    if let Some(axes) = mirror(ui, settings.symmetry, false) {
        sculpt(commands, SculptCommand::SetSymmetry { axes });
    }
}

pub(crate) fn show(
    ui: &mut egui::Ui,
    snapshot: &EguiUiSnapshot,
    runtime: &mut EguiUiRuntime,
    commands: &mut Vec<UiToBevy>,
) {
    let Some(settings) = &snapshot.sculpt else {
        ui.label(if snapshot.sculpt_received {
            "This build has no sculpting engine."
        } else {
            "Waiting for sculpt settings…"
        });
        return;
    };
    let free = !snapshot.sculpt_locked();
    let mesh = snapshot.sculpt_mesh.as_ref();
    let section = |title: &str, open: bool| {
        egui::CollapsingHeader::new(egui::RichText::new(title).strong())
            .id_salt(title)
            .default_open(open)
    };
    section("Brush", true).show_unindented(ui, |ui| {
        ui.add_enabled_ui(free, |ui| brush(ui, settings, commands));
        brush_panel::shelf(ui, snapshot, runtime, true, commands);
    });
    let draft = &mut runtime.sculpt_operation;
    section("Mesh", true).show_unindented(ui, |ui| {
        if let Some(mesh) = mesh {
            ui.label(format!("{} faces", grouped(mesh.faces as u64)));
            if let Some(busy) = &mesh.busy {
                ui.strong(busy);
            }
        }
        if let Some(mesh) = mesh {
            ui.add_enabled_ui(free, |ui| levels(ui, mesh, commands));
        }
        ui.add_enabled_ui(free, |ui| rebuild(ui, settings, mesh, draft, commands));
    });
    section("Mask", true).show_unindented(ui, |ui| {
        ui.add_enabled_ui(free, |ui| mask(ui, mesh, commands));
    });
    section("Whole object", false).show_unindented(ui, |ui| {
        ui.add_enabled_ui(free, |ui| {
            let filters = [
                (SculptFilter::Smooth, "Smooth"),
                (SculptFilter::Sharpen, "Sharpen"),
                (SculptFilter::Inflate, "Inflate"),
                (SculptFilter::Relax, "Even out triangles"),
                (SculptFilter::Noise, "Roughen"),
            ];
            if let Some(filter) = choose(ui, "Filter", draft.filter, filters) {
                draft.filter = filter;
            }
            if let Some(amount) = percent(ui, draft.amount, 0.0..=100.0, "Amount") {
                draft.amount = amount;
            }
            if ui.button("Apply filter").clicked() {
                let (filter, amount) = (draft.filter, draft.amount);
                sculpt_object(commands, SculptOperation::Filter { filter, amount });
            }
        });
    });
    section("Display", false).show_unindented(ui, |ui| {
        let shadings = [
            (SculptShading::Object, "Own material"),
            (SculptShading::Clay, "Clay"),
            (SculptShading::Wax, "Red wax"),
            (SculptShading::Metal, "Dark metal"),
            (SculptShading::Normals, "Surface direction"),
        ];
        if let Some(shading) = choose(ui, "Shading", settings.shading, shadings) {
            sculpt(commands, SculptCommand::SetShading { shading });
        }
        if let Some(visible) = check(ui, settings.wireframe, "Show edges") {
            sculpt(commands, SculptCommand::SetWireframe { visible });
        }
    });
    if let Some(notice) = &snapshot.sculpt_history.notice {
        ui.label(notice);
    }
    ui.separator();
    ui.small("Ctrl: reverse the tool · Shift: smooth · F: radius · Shift+F: strength · Escape: cancel the stroke");
    ui.small("Middle-drag: orbit · Shift+middle: pan · Scroll: zoom · Ctrl+Tab: leave sculpting");
}

fn brush(ui: &mut egui::Ui, settings: &SculptBrushSettings, commands: &mut Vec<UiToBevy>) {
    ui.horizontal_wrapped(|ui| {
        let falloffs = [
            (SculptFalloff::Smooth, "Smooth"),
            (SculptFalloff::Sphere, "Round"),
            (SculptFalloff::Linear, "Straight"),
            (SculptFalloff::Sharp, "Sharp"),
            (SculptFalloff::Constant, "Flat"),
        ];
        ui.label("Falloff");
        if let Some(falloff) = pick(ui, settings.falloff, falloffs) {
            sculpt(commands, SculptCommand::SetFalloff { falloff });
        }
    });
    if let Some(hardness) = percent(ui, settings.hardness, 0.0..=100.0, "Hardness") {
        sculpt(commands, SculptCommand::SetHardness { hardness });
    }
    if let Some(spacing) = percent(ui, settings.spacing, 1.0..=100.0, "Spacing") {
        sculpt(commands, SculptCommand::SetSpacing { spacing });
    }
    let alphas = SculptAlpha::ALL.map(|alpha| (alpha, alpha.label()));
    if let Some(alpha) = choose(ui, "Relief", settings.alpha, alphas) {
        sculpt(commands, SculptCommand::SetAlpha { alpha });
    }
    if let Some(enabled) = check(ui, settings.front_faces_only, "Only the side facing me") {
        sculpt(commands, SculptCommand::SetFrontFacesOnly { enabled });
    }
    let (size, strength) = (settings.pressure_size, settings.pressure_strength);
    if let Some(size) = check(ui, size, "Pen pressure changes size") {
        sculpt(commands, SculptCommand::SetPressure { size, strength });
    }
    if let Some(strength) = check(ui, strength, "Pen pressure changes strength") {
        sculpt(commands, SculptCommand::SetPressure { size, strength });
    }
    if ui.button("Reset this tool").clicked() {
        sculpt(commands, SculptCommand::ResetTool);
    }
}

/// Detail levels of the object, counted from 1.
fn levels(ui: &mut egui::Ui, mesh: &SculptMeshInfo, commands: &mut Vec<UiToBevy>) {
    let levels = mesh.levels;
    let mut change = None;
    if levels.exist() {
        ui.label(format!("Level {} of {}", levels.current, levels.total));
        ui.horizontal_wrapped(|ui| {
            if button(ui, levels.current > 1, "Lower level") {
                let level = levels.current - 1;
                change = Some(SculptLevelChange::Show { level });
            }
            if button(ui, levels.current < levels.total, "Higher level") {
                let level = levels.current + 1;
                change = Some(SculptLevelChange::Show { level });
            }
            if levels.current > 1 && button(ui, true, "Delete lower") {
                change = Some(SculptLevelChange::DeleteLower);
            }
            if levels.current < levels.total && button(ui, true, "Delete higher") {
                change = Some(SculptLevelChange::DeleteHigher);
            }
        });
    }
    let label = format!(
        "Add a level with {} faces",
        grouped(levels.next_faces as u64)
    );
    if button(ui, levels.can_add(), &label) {
        change = Some(SculptLevelChange::Add);
    }
    if !levels.can_add() {
        let most = grouped(levels.max_faces as u64);
        ui.small(format!("An object can have {most} faces at most."));
    }
    if let Some(change) = change {
        sculpt(commands, SculptCommand::Level { change });
    }
}

fn rebuild(
    ui: &mut egui::Ui,
    settings: &SculptBrushSettings,
    mesh: Option<&SculptMeshInfo>,
    draft: &mut Draft,
    commands: &mut Vec<UiToBevy>,
) {
    if mesh.is_some_and(|mesh| mesh.levels.exist()) {
        ui.small("Strokes add no triangles while there are levels.");
        ui.small("Remeshing, reducing and mirroring remove the levels. Undo brings them back.");
    } else {
        stroke_detail(ui, settings, commands);
        let subdivided =
            mesh.map(|m| format!("Subdivide to {} faces", grouped(m.faces as u64 * 4)));
        if ui
            .button(subdivided.unwrap_or_else(|| "Subdivide".into()))
            .clicked()
        {
            sculpt_object(commands, SculptOperation::Subdivide);
        }
    }
    ui.horizontal(|ui| {
        ui.add(
            egui::DragValue::new(&mut draft.faces)
                .range(1_000..=5_000_000)
                .speed(1_000.0)
                .suffix(" faces"),
        );
        let hint = "Rebuilds the mesh evenly and joins parts that overlap.";
        if ui.button("Remesh").on_hover_text(hint).clicked() {
            let faces = draft.faces;
            sculpt_object(commands, SculptOperation::Remesh { faces });
        }
    });
    quads(ui, mesh, &mut draft.flow, commands);
    if let Some(keep) = percent(ui, draft.keep, 1.0..=99.0, "Faces to keep") {
        draft.keep = keep;
    }
    let hint = "Removes faces where the shape needs them least.";
    if ui.button("Reduce").on_hover_text(hint).clicked() {
        let ratio = draft.keep;
        sculpt_object(commands, SculptOperation::Decimate { ratio });
    }
    let sides = [
        ((SculptAxis::X, true), "X+ side"),
        ((SculptAxis::X, false), "X− side"),
        ((SculptAxis::Y, true), "Y+ side"),
        ((SculptAxis::Y, false), "Y− side"),
        ((SculptAxis::Z, true), "Z+ side"),
        ((SculptAxis::Z, false), "Z− side"),
    ];
    if let Some(side) = choose(ui, "Copy over", draft.side, sides) {
        draft.side = side;
    }
    if ui.button("Mirror the object").clicked() {
        let (axis, positive) = draft.side;
        sculpt_object(commands, SculptOperation::Symmetrize { axis, positive });
    }
}

/// Four-sided faces, and the guides their edges follow.
fn quads(
    ui: &mut egui::Ui,
    mesh: Option<&SculptMeshInfo>,
    draft: &mut SculptFlowSettings,
    commands: &mut Vec<UiToBevy>,
) {
    let mut flow = |command| sculpt(commands, SculptCommand::Flow { command });
    ui.add(
        egui::DragValue::new(&mut draft.faces)
            .range(50..=500_000)
            .speed(50.0)
            .suffix(" quads"),
    );
    if let Some(curvature) = percent(ui, draft.curvature, 0.0..=100.0, "Follow bends") {
        draft.curvature = curvature;
    }
    if let Some(sharp) = check(ui, draft.sharp_edges, "Keep sharp edges") {
        draft.sharp_edges = sharp;
    }
    let hint = "Rebuilds the mesh from four-sided faces in rows that follow the shape.";
    if ui.button("Remesh to quads").on_hover_text(hint).clicked() {
        flow(SculptFlowCommand::Remesh { settings: *draft });
    }
    let guides = mesh.map(|m| m.guides).unwrap_or_default();
    if let Some(enabled) = check(ui, guides.drawing, "Draw guides (Ctrl removes)") {
        flow(SculptFlowCommand::SetDrawing { enabled });
    }
    if button(ui, guides.count > 0, "Remove all guides") {
        flow(SculptFlowCommand::ClearGuides);
    }
}

fn stroke_detail(ui: &mut egui::Ui, settings: &SculptBrushSettings, commands: &mut Vec<UiToBevy>) {
    ui.horizontal_wrapped(|ui| {
        ui.label("Detail added by strokes");
        let kind = |detail| match detail {
            SculptDetail::Fixed => 0,
            SculptDetail::Screen { .. } => 1,
            SculptDetail::Constant { .. } => 2,
        };
        let kinds = [(0, "None"), (1, "By view"), (2, "By size")];
        if let Some(chosen) = pick(ui, kind(settings.detail), kinds) {
            let detail = match chosen {
                0 => SculptDetail::Fixed,
                1 => SculptDetail::default(),
                _ => SculptDetail::Constant { size: 0.02 },
            };
            sculpt(commands, SculptCommand::SetDetail { detail });
        }
    });
    let detail = match settings.detail {
        SculptDetail::Fixed => None,
        SculptDetail::Screen { pixels } => {
            wide_slider(ui, pixels, 2.0..=40.0, "Triangle size (px)")
                .map(|pixels| SculptDetail::Screen { pixels })
        }
        SculptDetail::Constant { size } => wide_slider(ui, size, 0.001..=1.0, "Triangle size")
            .map(|size| SculptDetail::Constant { size }),
    };
    if let Some(detail) = detail {
        sculpt(commands, SculptCommand::SetDetail { detail });
    }
}

fn mask(ui: &mut egui::Ui, mesh: Option<&SculptMeshInfo>, commands: &mut Vec<UiToBevy>) {
    let masked = mesh.is_some_and(|m| m.masked);
    ui.horizontal_wrapped(|ui| {
        for (label, needs_mask, operation) in [
            ("Clear mask", true, SculptOperation::ClearMask),
            ("Invert mask", false, SculptOperation::InvertMask),
            ("Mask all", false, SculptOperation::FillMask),
            ("Soften", true, SculptOperation::BlurMask),
            ("Sharpen", true, SculptOperation::SharpenMask),
            ("Grow", true, SculptOperation::GrowMask),
            ("Shrink", true, SculptOperation::ShrinkMask),
        ] {
            if button(ui, masked || !needs_mask, label) {
                sculpt_object(commands, operation);
            }
        }
    });
}

/// 5012480 reads as 5,012,480.
fn grouped(number: u64) -> String {
    let digits = number.to_string();
    let mut text = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            text.push(',');
        }
        text.push(digit);
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn face_counts_are_grouped_by_thousands() {
        let shown = [0, 999, 1_000, 5_012_480].map(grouped);
        assert_eq!(shown, ["0", "999", "1,000", "5,012,480"]);
    }

    #[test]
    fn only_tools_with_an_opposite_offer_a_direction() {
        assert_eq!(directions(SculptTool::Push), Some(["Raise", "Carve"]));
        assert_eq!(directions(SculptTool::Mask), Some(["Protect", "Release"]));
        assert_eq!(directions(SculptTool::Crease), Some(["Groove", "Ridge"]));
        for tool in [SculptTool::Grab, SculptTool::Smooth, SculptTool::Twist] {
            assert_eq!(directions(tool), None);
        }
    }
}
