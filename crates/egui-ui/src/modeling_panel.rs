//! Modeling in mesh edit mode: tools, operations with their numbers and actions.
use crate::controls::{button, check, choose, pick, tool_button};
use crate::egui;
use crate::state::EguiUiSnapshot;
use pentimento_ipc::{
    ExtrudeAlong, MeshEditCommand, MeshEditTool, MeshSelectionMode, ModelAction, ModelMenu,
    ModelOperation, ModelingCommand, UiToBevy,
};

fn model(commands: &mut Vec<UiToBevy>, command: ModelingCommand) {
    commands.push(UiToBevy::Modeling(command));
}
fn select(commands: &mut Vec<UiToBevy>, command: MeshEditCommand) {
    commands.push(UiToBevy::MeshEditCommand(command));
}

pub(crate) fn strip(ui: &mut egui::Ui, snapshot: &EguiUiSnapshot, commands: &mut Vec<UiToBevy>) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(2.0, 2.0);
        for tool in MeshEditTool::SHELF {
            let info = tool.info();
            let selected = snapshot.mesh_edit_tool == tool;
            let key = info.shortcut.as_deref();
            if tool_button(ui, selected, &info.label, &info.hint, key, &info.icon) {
                select(commands, MeshEditCommand::SetTool(tool));
            }
        }
    });
}

pub(crate) fn toolbar(ui: &mut egui::Ui, snapshot: &EguiUiSnapshot, commands: &mut Vec<UiToBevy>) {
    let state = &snapshot.modeling;
    ui.horizontal_wrapped(|ui| {
        if button(ui, state.can_undo, "Undo") {
            model(commands, ModelingCommand::Undo);
        }
        if button(ui, state.can_redo, "Redo") {
            model(commands, ModelingCommand::Redo);
        }
        ui.separator();
        let kinds = [
            (MeshSelectionMode::Vertex, "Vertices"),
            (MeshSelectionMode::Edge, "Edges"),
            (MeshSelectionMode::Face, "Faces"),
        ];
        if let Some(mode) = pick(ui, snapshot.mesh_selection_mode, kinds) {
            select(commands, MeshEditCommand::SetSelectionMode(mode));
        }
        if let Some(on) = check(ui, state.see_through, "See through") {
            model(commands, ModelingCommand::SetSeeThrough(on));
        }
        if let Some(running) = &state.running {
            ui.separator();
            ui.label(running);
        }
    });
}

/// Rows of a dropped down list of actions.
type Actions = [(&'static str, ModelAction)];

fn actions(ui: &mut egui::Ui, on: bool, rows: &Actions, commands: &mut Vec<UiToBevy>) {
    ui.horizontal_wrapped(|ui| {
        for (label, action) in rows {
            if button(ui, on, label) {
                model(commands, ModelingCommand::Act(*action));
            }
        }
    });
}

pub(crate) fn show(ui: &mut egui::Ui, snapshot: &EguiUiSnapshot, commands: &mut Vec<UiToBevy>) {
    let state = &snapshot.modeling;
    let selected = [
        snapshot.selected_vertex_count,
        snapshot.selected_edge_count,
        snapshot.selected_face_count,
    ];
    let some = selected[0] > 0;
    if let Some(last) = state.last {
        ui.strong(last.label());
        if let Some(changed) = numbers(ui, last) {
            model(commands, ModelingCommand::Adjust(changed));
        }
        ui.separator();
    }
    if let Some(menu) = state.menu {
        choices(ui, menu, commands);
        ui.separator();
    }
    ui.strong("Selection");
    for (name, (selected, total)) in ["vertices", "edges", "faces"]
        .iter()
        .zip(selected.iter().zip(&state.totals))
    {
        ui.label(format!("{selected} of {total} {name}"));
    }
    ui.horizontal_wrapped(|ui| {
        for (label, command) in [
            ("All", MeshEditCommand::SelectAll),
            ("None", MeshEditCommand::DeselectAll),
            ("Invert", MeshEditCommand::InvertSelection),
        ] {
            if button(ui, true, label) {
                select(commands, command);
            }
        }
        for (label, command) in [
            ("Grow", ModelingCommand::SelectMore),
            ("Shrink", ModelingCommand::SelectLess),
            ("Linked", ModelingCommand::SelectLinked),
            ("Loop", ModelingCommand::SelectLoop),
        ] {
            if button(ui, some, label) {
                model(commands, command);
            }
        }
    });
    ui.separator();
    ui.strong("Build");
    ui.horizontal_wrapped(|ui| {
        for (label, operation) in [
            ("Subdivide", ModelOperation::Subdivide { cuts: 1 }),
            (
                "Bridge",
                ModelOperation::Bridge {
                    segments: 1,
                    twist: 0,
                },
            ),
            (
                "Merge by distance",
                ModelOperation::MergeByDistance { distance: 0.01 },
            ),
        ] {
            if button(ui, some, label) {
                model(commands, ModelingCommand::Run(operation));
            }
        }
    });
    let build = [
        ("Fill", ModelAction::Fill),
        ("Connect", ModelAction::Connect),
        ("Merge", ModelAction::MergeAtCenter),
    ];
    actions(ui, some, &build, commands);
    ui.separator();
    ui.strong("Remove");
    choices(ui, ModelMenu::Delete, commands);
    ui.separator();
    ui.strong("Surface");
    let surface = [
        ("Smooth", ModelAction::ShadeSmooth),
        ("Flat", ModelAction::ShadeFlat),
        ("Hard edges", ModelAction::MarkHard),
        ("Soft edges", ModelAction::ClearHard),
        ("Turn over", ModelAction::FlipNormals),
        ("Face outside", ModelAction::FaceOutside),
    ];
    actions(ui, some, &surface, commands);
}

fn choices(ui: &mut egui::Ui, menu: ModelMenu, commands: &mut Vec<UiToBevy>) {
    let rows: &Actions = match menu {
        ModelMenu::Delete => &[
            ("Delete vertices", ModelAction::DeleteVertices),
            ("Delete edges", ModelAction::DeleteEdges),
            ("Delete faces", ModelAction::DeleteFaces),
            ("Dissolve vertices", ModelAction::DissolveVertices),
            ("Dissolve edges", ModelAction::DissolveEdges),
            ("Dissolve faces", ModelAction::DissolveFaces),
        ],
        ModelMenu::Merge => &[
            ("At center", ModelAction::MergeAtCenter),
            ("At first", ModelAction::MergeAtFirst),
            ("At last", ModelAction::MergeAtLast),
            ("Collapse parts", ModelAction::Collapse),
        ],
    };
    ui.push_id(rows[0].0, |ui| actions(ui, true, rows, commands));
}

fn number(ui: &mut egui::Ui, value: &mut f32, step: f64, label: &str) -> bool {
    ui.horizontal(|ui| {
        ui.label(label);
        ui.add(egui::DragValue::new(value).speed(step).max_decimals(4))
            .changed()
    })
    .inner
}
fn count(ui: &mut egui::Ui, value: &mut u32, most: u32, label: &str) -> bool {
    ui.horizontal(|ui| {
        ui.label(label);
        ui.add(egui::DragValue::new(value).range(1..=most))
            .changed()
    })
    .inner
}

/// The numbers of an operation, and the operation with new ones after a change.
fn numbers(ui: &mut egui::Ui, mut operation: ModelOperation) -> Option<ModelOperation> {
    let mut changed = false;
    let mut axes = |ui: &mut egui::Ui, values: &mut [f32; 3]| {
        for (value, axis) in values.iter_mut().zip(["X", "Y", "Z"]) {
            changed |= number(ui, value, 0.01, axis);
        }
    };
    match &mut operation {
        ModelOperation::Move { offset, .. } | ModelOperation::ExtrudeEdges { offset } => {
            axes(ui, offset);
        }
        ModelOperation::Scale { factors, .. } => axes(ui, factors),
        ModelOperation::Rotate { angle, .. } => changed |= number(ui, angle, 0.5, "Degrees"),
        ModelOperation::Extrude { distance, along } => {
            changed |= number(ui, distance, 0.01, "Distance");
            let ways = [
                (ExtrudeAlong::Together, "Together"),
                (ExtrudeAlong::Normals, "Where each face points"),
                (ExtrudeAlong::Each, "Each face alone"),
            ];
            if let Some(way) = choose(ui, "Direction", *along, ways) {
                *along = way;
                changed = true;
            }
        }
        ModelOperation::Inset { width, depth, each } => {
            changed |= number(ui, width, 0.01, "Width");
            changed |= number(ui, depth, 0.01, "Depth");
            if let Some(on) = check(ui, *each, "Each face alone") {
                *each = on;
                changed = true;
            }
        }
        ModelOperation::Bevel { width, segments } => {
            changed |= number(ui, width, 0.01, "Width");
            changed |= count(ui, segments, 64, "Segments");
        }
        ModelOperation::LoopCut { cuts, slide } => {
            changed |= count(ui, cuts, 1000, "Cuts");
            changed |= number(ui, slide, 0.01, "Slide");
        }
        ModelOperation::Subdivide { cuts } => changed |= count(ui, cuts, 32, "Cuts"),
        ModelOperation::MergeByDistance { distance } => {
            changed |= number(ui, distance, 0.001, "Distance");
        }
        ModelOperation::Bridge { segments, twist } => {
            changed |= count(ui, segments, 1000, "Segments");
            let mut turned = *twist as f32;
            if number(ui, &mut turned, 0.1, "Twist") {
                *twist = turned.round() as i32;
                changed = true;
            }
        }
    }
    if let ModelOperation::Move { soft, .. }
    | ModelOperation::Rotate { soft, .. }
    | ModelOperation::Scale { soft, .. } = &mut operation
    {
        changed |= number(ui, soft, 0.01, "Soft radius");
        *soft = soft.max(0.0);
    }
    changed.then_some(operation)
}
