//! Names of modeling actions, and the numbers of an operation that can be changed.
use crate::numbers::Range;
use pentimento_ipc::{
    ExtrudeAlong, MeshSelectionMode, ModelAction, ModelMenu, ModelOperation, ModelingCommand,
};

/// The letter chooses the action while its menu is open; the renderer reads the key.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NamedAction {
    pub action: ModelAction,
    pub label: &'static str,
    pub key: Option<&'static str>,
}
const fn named(action: ModelAction, label: &'static str, key: Option<&'static str>) -> NamedAction {
    NamedAction { action, label, key }
}

pub const DELETING: [NamedAction; 6] = [
    named(ModelAction::DeleteVertices, "Delete vertices", Some("V")),
    named(ModelAction::DissolveVertices, "Dissolve vertices", None),
    named(ModelAction::DeleteEdges, "Delete edges", Some("E")),
    named(ModelAction::DissolveEdges, "Dissolve edges", None),
    named(ModelAction::DeleteFaces, "Delete faces", Some("F")),
    named(ModelAction::DissolveFaces, "Dissolve faces", None),
];
pub const MERGING: [NamedAction; 4] = [
    named(ModelAction::MergeAtCenter, "At center", Some("C")),
    named(ModelAction::MergeAtFirst, "At first", Some("F")),
    named(ModelAction::MergeAtLast, "At last", Some("L")),
    named(ModelAction::Collapse, "Collapse", Some("O")),
];
/// What "By distance" starts with.
pub const MERGE_BY_DISTANCE: ModelOperation = ModelOperation::MergeByDistance { distance: 0.01 };

/// The ways to delete. D dissolves the kind of element that is being selected.
pub fn deleting(elements: MeshSelectionMode) -> [NamedAction; 6] {
    let dissolving = match elements {
        MeshSelectionMode::Vertex => ModelAction::DissolveVertices,
        MeshSelectionMode::Edge => ModelAction::DissolveEdges,
        MeshSelectionMode::Face => ModelAction::DissolveFaces,
    };
    DELETING.map(|item| NamedAction {
        key: if item.action == dissolving {
            Some("D")
        } else {
            item.key
        },
        ..item
    })
}

/// Commands are enabled from the current selection, not from local button state.
pub struct Actions {
    pub label: &'static str,
    pub columns: usize,
    pub hint: &'static str,
    pub entries: Vec<(&'static str, bool, ModelingCommand)>,
}

pub fn sections(elements: MeshSelectionMode, selected: [usize; 3]) -> Vec<Actions> {
    use ModelingCommand::{Act, Run};
    let [some, edges, faces] = selected.map(|n| n > 0);
    let mut groups = Vec::new();
    let mut section = |label, columns, hint, entries: &[(&'static str, bool, ModelingCommand)]| {
        groups.push(Actions {
            label,
            columns,
            hint,
            entries: entries.to_vec(),
        });
    };
    let subdivide = ModelOperation::Subdivide { cuts: 1 };
    let bridge = ModelOperation::Bridge {
        segments: 1,
        twist: 0,
    };
    let build = [
        ("Subdivide", edges, Run(subdivide)),
        ("Fill", some, Act(ModelAction::Fill)),
        ("Connect", some, Act(ModelAction::Connect)),
        ("Bridge", some, Run(bridge)),
    ];
    section("Build", 3, "", &build);
    let mut merge = MERGING.map(|m| (m.label, some, Act(m.action))).to_vec();
    merge.push(("By distance", some, Run(MERGE_BY_DISTANCE)));
    section("Merge", 3, "", &merge);
    let remove = deleting(elements).map(|m| (m.label, some, Act(m.action)));
    let about = "Deleting leaves a hole. Dissolving joins the faces around it.";
    section("Remove", 2, about, &remove);
    let surface = [
        ("Smooth shading", faces, Act(ModelAction::ShadeSmooth)),
        ("Flat shading", faces, Act(ModelAction::ShadeFlat)),
        ("Hard edges", edges, Act(ModelAction::MarkHard)),
        ("Soft edges", edges, Act(ModelAction::ClearHard)),
        ("Turn faces over", faces, Act(ModelAction::FlipNormals)),
        ("Face outside", faces, Act(ModelAction::FaceOutside)),
    ];
    section("Surface", 2, "", &surface);
    groups
}

/// The command menu raised by a keyboard shortcut.
pub fn menu_items(
    menu: ModelMenu,
    elements: MeshSelectionMode,
) -> Vec<(&'static str, &'static str, ModelingCommand)> {
    use ModelingCommand::{Act, Run, SetMenu};
    let delete = deleting(elements);
    let named: &[_] = match menu {
        ModelMenu::Delete => &delete,
        ModelMenu::Merge => &MERGING,
    };
    let mut items: Vec<(&str, &str, ModelingCommand)> = named
        .iter()
        .map(|item| (item.label, item.key.unwrap_or_default(), Act(item.action)))
        .collect();
    if menu == ModelMenu::Merge {
        items.push(("By distance", "B", Run(MERGE_BY_DISTANCE)));
    }
    items.push(("Cancel", "Esc", SetMenu(None)));
    items
}

/// One line of the panel that changes the last operation.
#[derive(Debug, Clone, Copy)]
pub struct OperationRow {
    pub label: &'static str,
    pub value: RowValue,
}
#[derive(Debug, Clone, Copy)]
pub enum RowValue {
    Number {
        value: f32,
        range: Range,
        unit: &'static str,
        set: fn(&mut ModelOperation, f32),
    },
    Switch {
        value: bool,
        set: fn(&mut ModelOperation, bool),
    },
    /// Which way extruded faces go.
    Along(ExtrudeAlong),
}
pub const ALONG: [(ExtrudeAlong, &str); 3] = [
    (ExtrudeAlong::Together, "All in one direction"),
    (ExtrudeAlong::Normals, "Where each face points"),
    (ExtrudeAlong::Each, "Each face alone"),
];

fn number(
    label: &'static str,
    value: f32,
    range: Range,
    set: fn(&mut ModelOperation, f32),
) -> OperationRow {
    // A tool may go further than the bar, which then grows with it.
    let range = Range {
        min: range.min.min(value),
        max: range.max.max(value),
        ..range
    };
    let value = RowValue::Number {
        value,
        range,
        unit: "",
        set,
    };
    OperationRow { label, value }
}
fn switch(label: &'static str, value: bool, set: fn(&mut ModelOperation, bool)) -> OperationRow {
    let value = RowValue::Switch { value, set };
    OperationRow { label, value }
}

/// Sets one field of one kind of operation.
macro_rules! set {
    ($kind:ident, $field:ident) => {
        |operation, value| {
            if let ModelOperation::$kind { $field, .. } = operation {
                *$field = value;
            }
        }
    };
    ($kind:ident, $field:ident [$axis:literal]) => {
        |operation, value| {
            if let ModelOperation::$kind { $field, .. } = operation {
                $field[$axis] = value;
            }
        }
    };
    ($kind:ident, $field:ident as $count:ty) => {
        |operation, value| {
            if let ModelOperation::$kind { $field, .. } = operation {
                *$field = value.round() as $count;
            }
        }
    };
}

/// The numbers of an operation in the order they are shown.
pub fn operation_rows(operation: &ModelOperation) -> Vec<OperationRow> {
    let axis = Range::new(-10.0, 10.0, 0.001);
    let length = Range::new(-5.0, 5.0, 0.001);
    let size = Range::new(0.0, 5.0, 0.001).power(3.0);
    let reach = Range::new(0.0, 10.0, 0.01).power(3.0);
    let count = |min, max| Range::new(min, max, 1.0);
    match *operation {
        ModelOperation::Move { offset, soft } => vec![
            number("X", offset[0], axis, set!(Move, offset[0])),
            number("Y", offset[1], axis, set!(Move, offset[1])),
            number("Z", offset[2], axis, set!(Move, offset[2])),
            number("Soft radius", soft, reach, set!(Move, soft)),
        ],
        ModelOperation::Rotate { angle, soft, .. } => {
            let turn = Range::new(-360.0, 360.0, 0.1);
            let mut turned = number("Angle", angle, turn, set!(Rotate, angle));
            if let RowValue::Number { unit, .. } = &mut turned.value {
                *unit = "\u{b0}";
            }
            vec![
                turned,
                number("Soft radius", soft, reach, set!(Rotate, soft)),
            ]
        }
        ModelOperation::Scale {
            factors,
            local,
            soft,
        } => vec![
            number("X", factors[0], axis, set!(Scale, factors[0])),
            number("Y", factors[1], axis, set!(Scale, factors[1])),
            number("Z", factors[2], axis, set!(Scale, factors[2])),
            switch("Along the axes of the object", local, set!(Scale, local)),
            number("Soft radius", soft, reach, set!(Scale, soft)),
        ],
        ModelOperation::Extrude { distance, along } => vec![
            number("Distance", distance, length, set!(Extrude, distance)),
            OperationRow {
                label: "Direction",
                value: RowValue::Along(along),
            },
        ],
        ModelOperation::ExtrudeEdges { offset } => vec![
            number("X", offset[0], axis, set!(ExtrudeEdges, offset[0])),
            number("Y", offset[1], axis, set!(ExtrudeEdges, offset[1])),
            number("Z", offset[2], axis, set!(ExtrudeEdges, offset[2])),
        ],
        ModelOperation::Inset { width, depth, each } => vec![
            number("Width", width, size, set!(Inset, width)),
            number("Depth", depth, length, set!(Inset, depth)),
            switch("Each face alone", each, set!(Inset, each)),
        ],
        ModelOperation::Bevel { width, segments } => vec![
            number("Width", width, size, set!(Bevel, width)),
            number(
                "Segments",
                segments as f32,
                count(1.0, 64.0),
                set!(Bevel, segments as u32),
            ),
        ],
        ModelOperation::LoopCut { cuts, slide } => vec![
            number(
                "Cuts",
                cuts as f32,
                count(1.0, 100.0),
                set!(LoopCut, cuts as u32),
            ),
            number(
                "Slide",
                slide,
                Range::new(-1.0, 1.0, 0.01),
                set!(LoopCut, slide),
            ),
        ],
        ModelOperation::Subdivide { cuts } => vec![number(
            "Cuts",
            cuts as f32,
            count(1.0, 10.0),
            set!(Subdivide, cuts as u32),
        )],
        ModelOperation::MergeByDistance { distance } => vec![number(
            "Distance",
            distance,
            size,
            set!(MergeByDistance, distance),
        )],
        ModelOperation::Bridge { segments, twist } => vec![
            number(
                "Segments",
                segments as f32,
                count(1.0, 64.0),
                set!(Bridge, segments as u32),
            ),
            number(
                "Twist",
                twist as f32,
                count(-32.0, 32.0),
                set!(Bridge, twist as i32),
            ),
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changing_a_row_changes_its_number_and_nothing_else() {
        let operations = [
            ModelOperation::Move {
                offset: [1.0, 2.0, 3.0],
                soft: 0.0,
            },
            ModelOperation::Rotate {
                axis: [0.0, 1.0, 0.0],
                angle: 45.0,
                soft: 0.5,
            },
            ModelOperation::Bevel {
                width: 0.1,
                segments: 3,
            },
            ModelOperation::Bridge {
                segments: 2,
                twist: -4,
            },
        ];
        for operation in operations {
            let rows = operation_rows(&operation);
            for (at, row) in rows.iter().enumerate() {
                let RowValue::Number { set, .. } = row.value else {
                    continue;
                };
                let mut changed = operation;
                set(&mut changed, 7.0);
                for (other, row) in operation_rows(&changed).iter().enumerate() {
                    let RowValue::Number { value, .. } = row.value else {
                        continue;
                    };
                    let RowValue::Number { value: before, .. } = rows[other].value else {
                        panic!("rows keep their kind");
                    };
                    let expected = if at == other { 7.0 } else { before };
                    assert_eq!(value, expected, "{operation:?} {}", row.label);
                }
            }
        }
    }

    #[test]
    fn a_bar_reaches_as_far_as_the_tool_went() {
        let far = ModelOperation::MergeByDistance { distance: 40.0 };
        let RowValue::Number { range, .. } = operation_rows(&far)[0].value else {
            panic!("a number");
        };
        assert_eq!(range.max, 40.0);
    }

    #[test]
    fn d_dissolves_what_is_being_selected() {
        for (elements, action) in [
            (MeshSelectionMode::Vertex, ModelAction::DissolveVertices),
            (MeshSelectionMode::Face, ModelAction::DissolveFaces),
        ] {
            let with_d = deleting(elements)
                .into_iter()
                .filter(|a| a.key == Some("D"));
            assert_eq!(with_d.map(|a| a.action).collect::<Vec<_>>(), [action]);
        }
    }
}
