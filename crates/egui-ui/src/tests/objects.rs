//! Find and edit objects by ID even when hundreds have the same name.
use super::*;

fn item(n: usize) -> SceneObject {
    SceneObject {
        id: format!("part-{n}"),
        name: "Tile".into(),
        transform: Transform3D {
            position: [1., 2., 3.],
            rotation: [0., 0., 0., 1.],
            scale: [1.; 3],
        },
        material_id: None,
        visible: true,
    }
}
fn setup() -> Harness {
    let mut h = Harness::new();
    h.tell(BevyToUi::LookStateChanged(Box::new(object::look())));
    h.snapshot.project.generation = "41".into();
    h
}
fn load(h: &mut Harness) {
    h.tell(BevyToUi::ObjectsChanged {
        generation: "41".into(),
        reset: true,
        updated: (1..=1025).map(item).collect(),
        removed: vec![],
        selected_ids: Some(vec!["part-1025".into()]),
    });
    h.settle();
}
fn sent(commands: Vec<UiToBevy>) -> ObjectCommand {
    let mut found = commands.into_iter().filter_map(|m| match m {
        UiToBevy::EditObjects {
            expected_generation,
            command,
        } => {
            assert_eq!(expected_generation, "41");
            Some(command)
        }
        _ => None,
    });
    let result = found.next().expect("no object edit");
    assert!(found.next().is_none());
    result
}

#[test]
fn object_list_subscribes_only_while_visible_and_filters_by_id() {
    let mut h = setup();
    assert!(
        !h.frame(vec![])
            .iter()
            .any(|m| matches!(m, UiToBevy::WatchObjects { .. }))
    );
    assert!(
        h.click("Objects")
            .iter()
            .any(|m| matches!(m, UiToBevy::WatchObjects { enabled: true }))
    );
    load(&mut h);
    let rows = h
        .controls
        .iter()
        .filter(|c| c.name.starts_with("Select Tile "))
        .count();
    assert!(
        (1..=12).contains(&rows),
        "only visible rows should be laid out, got {rows}"
    );
    h.click("Find objects");
    let select = sent(h.enter("PART-1025"));
    assert!(matches!(select,ObjectCommand::Select { ids } if ids==["part-1025"]));
    assert!(h.has("Select Tile (part-1025)"));
    assert!(!h.has("Select Tile (part-1)"));
    assert!(
        matches!(sent(h.click("Hide Tile (part-1025)")), ObjectCommand::SetVisibility{id,visible:false} if id=="part-1025")
    );
    assert!(
        h.click("Objects")
            .iter()
            .any(|m| matches!(m, UiToBevy::WatchObjects { enabled: false }))
    );
    assert!(h.snapshot.objects.rows.is_empty());
}

#[test]
fn object_inspector_commits_a_name_and_transform_for_one_generation() {
    let mut h = setup();
    h.click("Objects");
    load(&mut h);
    h.click("Object name");
    assert!(
        matches!(sent(h.enter("Itapuã")), ObjectCommand::Rename{id,name} if name=="Itapuã" && id=="part-1025")
    );
    h.click("Position X");
    h.enter("-12.75");
    h.click("Rotation Y");
    h.enter("90");
    h.click("Scale Z");
    h.enter("-0.25");
    let ObjectCommand::Transform { id, transform } = sent(h.click("Apply transform")) else {
        panic!()
    };
    assert_eq!(id, "part-1025");
    assert_eq!(transform.position, [-12.75, 2., 3.]);
    assert_eq!(transform.scale, [1., 1., -0.25]);
    assert!(glam::Quat::from_array(transform.rotation).abs_diff_eq(
        glam::Quat::from_rotation_y(std::f32::consts::FRAC_PI_2),
        1e-5
    ));
    h.snapshot.project.generation = "42".into();
    h.settle();
    assert!(!h.has("Apply transform"));
    assert!(!h.has("Object name"));
}

#[test]
fn object_search_shortcut_and_mode_changes_manage_input_and_subscription() {
    let mut h = setup();
    h.settle();
    let messages = h.key_with(egui::Key::F, COMMAND);
    assert!(
        messages
            .iter()
            .any(|m| matches!(m, UiToBevy::WatchObjects { enabled: true }))
    );
    load(&mut h);
    assert!(h.ctx.egui_wants_keyboard_input());
    assert!(matches!(sent(h.enter("part-990")),ObjectCommand::Select{ids} if ids==["part-990"]));
    h.snapshot.edit_mode = EditMode::Paint;
    assert!(
        h.frame(vec![])
            .iter()
            .any(|m| matches!(m, UiToBevy::WatchObjects { enabled: false }))
    );
}

#[test]
fn object_list_reveals_the_active_row_and_sorts_numbered_parts_numerically() {
    let mut h = setup();
    h.click("Objects");
    load(&mut h);
    assert!(h.has("Select Tile (part-1025)"));
    assert!(h.has("Select Tile (part-1024)"));
    h.click("Find objects");
    h.enter("tile");
    h.settle();
    let first = h.control("Select Tile (part-1)");
    let second = h.control("Select Tile (part-2)");
    assert!(first.rect.top() < second.rect.top());
    h.modifiers = egui::Modifiers::SHIFT;
    assert!(
        matches!(sent(h.click("Select Tile (part-2)")), ObjectCommand::Select{ids} if ids==["part-1025","part-2"])
    );
}

#[test]
fn editing_position_preserves_a_nontrivial_quaternion_exactly_and_zero_scale_blocks_apply() {
    let mut h = setup();
    h.click("Objects");
    let mut rotated = item(3);
    let rotation = glam::Quat::from_euler(glam::EulerRot::XYZ, 0.62, 1.57, -1.15).to_array();
    rotated.transform.rotation = rotation;
    h.tell(BevyToUi::ObjectsChanged {
        generation: "41".into(),
        reset: true,
        updated: vec![rotated],
        removed: vec![],
        selected_ids: Some(vec!["part-3".into()]),
    });
    h.click("Scale Y");
    h.enter("0");
    h.settle();
    assert!(h.control("Apply transform").disabled);
    h.click("Revert");
    h.click("Position Y");
    h.enter("12.5");
    let ObjectCommand::Transform { transform, .. } = sent(h.click("Apply transform")) else {
        panic!()
    };
    assert_eq!(transform.position, [1., 12.5, 3.]);
    assert_eq!(transform.scale, [1.; 3]);
    assert_eq!(transform.rotation, rotation);
}
