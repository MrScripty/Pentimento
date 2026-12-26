//! Sculpt mode: tools, brush, mesh, levels and four-sided faces.
use super::*;

fn asked(commands: Vec<UiToBevy>) -> SculptCommand {
    match <[_; 1]>::try_from(commands) {
        Ok([UiToBevy::SculptCommand(command)]) => command,
        other => panic!("{other:?}"),
    }
}
fn operation(commands: Vec<UiToBevy>) -> SculptOperation {
    match asked(commands) {
        SculptCommand::Operation { operation } => operation,
        other => panic!("{other:?}"),
    }
}
fn with_mesh(mesh: SculptMeshInfo) -> Harness {
    let mut h = Harness::new();
    h.sculpt();
    h.tell(BevyToUi::SculptMeshChanged { mesh: Some(mesh) });
    h.settle();
    h
}

#[test]
fn sculpt_tools_and_history_follow_the_renderer_and_wait_for_long_work() {
    let mut h = Harness::new();
    h.sculpt();
    for tool in SculptTool::SHELF {
        let commands = h.click_left(&tool.info().label);
        if tool == SculptTool::Push {
            assert!(commands.is_empty(), "chosen already");
        } else {
            assert!(
                matches!(asked(commands), SculptCommand::SetTool { tool: sent } if sent == tool)
            );
        }
        assert_eq!(h.snapshot.sculpt.as_ref().unwrap().tool, SculptTool::Push);
    }
    assert!(matches!(asked(h.click("Undo")), SculptCommand::Undo));
    assert!(matches!(asked(h.click("Redo")), SculptCommand::Redo));
    let busy = |h: &mut Harness, busy: Option<&str>| {
        let mesh = SculptMeshInfo {
            faces: 5_012_480,
            busy: busy.map(Into::into),
            ..Default::default()
        };
        h.tell(BevyToUi::SculptMeshChanged { mesh: Some(mesh) });
    };
    busy(&mut h, Some("Remeshing"));
    h.settle();
    assert!(h.shows("Remeshing"));
    for name in ["Undo", "Remesh", "Grab", "Mask all", "Carve"] {
        if h.has(name) {
            assert!(h.click(name).is_empty(), "{name} during long work");
        }
    }
    busy(&mut h, None);
    h.snapshot.sculpt_history.active = true;
    for name in ["Undo", "Remesh", "Mask all"] {
        assert!(h.click(name).is_empty(), "{name} during a stroke");
    }
    h.snapshot.sculpt_history.active = false;
    h.settle();
    assert!(h.shows("5,012,480 faces"));
    assert!(h.has("Subdivide to 20,049,920 faces"));
    assert_eq!(
        operation(h.click("Remesh")),
        SculptOperation::Remesh { faces: 100_000 }
    );
    assert_eq!(operation(h.click("Mask all")), SculptOperation::FillMask);
    assert!(h.click("Grow").is_empty(), "nothing is masked");
    h.snapshot.sculpt_history.redo_strokes = 0;
    assert!(h.click("Redo").is_empty());
}

#[test]
fn a_tool_offers_the_directions_it_has() {
    let mut h = Harness::new();
    h.sculpt();
    let mut directions = |tool| {
        h.snapshot.sculpt.as_mut().unwrap().tool = tool;
        h.settle();
        let names = ["Raise", "Protect", "Gather", "Groove", "Smoothing"];
        names.map(|name| h.has(name))
    };
    assert!(directions(SculptTool::Push)[0]);
    assert_eq!(
        directions(SculptTool::Mask),
        [false, true, false, false, false]
    );
    assert_eq!(
        directions(SculptTool::Smooth),
        [false, false, false, false, true]
    );
    assert_eq!(directions(SculptTool::Grab), [false; 5], "it only moves");
    h.snapshot.sculpt.as_mut().unwrap().tool = SculptTool::Push;
    assert!(matches!(
        asked(h.click("Carve")),
        SculptCommand::SetSubtract { subtract: true }
    ));
}

#[test]
fn brush_settings_are_sent_and_never_shown_early() {
    let mut h = Harness::new();
    h.sculpt();
    let accepted = h.snapshot.sculpt.clone();
    for (text, expected) in [("2.25", 2.25), ("3.5", 3.5)] {
        let sent = asked(h.number("Radius", text));
        assert!(
            matches!(sent, SculptCommand::SetRadius { radius } if (radius - expected).abs() < 1e-5)
        );
        assert_eq!(h.snapshot.sculpt, accepted);
    }
    assert!(matches!(
        asked(h.click("Sharp falloff")),
        SculptCommand::SetFalloff {
            falloff: SculptFalloff::Sharp
        }
    ));
    assert!(matches!(
        asked(h.click("Pen pressure changes size")),
        SculptCommand::SetPressure {
            size: true,
            strength: true
        }
    ));
    assert!(matches!(
        asked(h.click("By size")),
        SculptCommand::SetDetail {
            detail: SculptDetail::Constant { .. }
        }
    ));
    assert!(matches!(
        asked(h.choose("Shading: Own material", "Red wax")),
        SculptCommand::SetShading {
            shading: SculptShading::Wax
        }
    ));
}

#[test]
fn numbers_of_an_operation_wait_for_its_button() {
    let mut h = with_mesh(SculptMeshInfo {
        faces: 40_000,
        masked: true,
        ..Default::default()
    });
    assert!(h.number("Keep", "25").is_empty());
    assert_eq!(
        operation(h.click("Reduce")),
        SculptOperation::Decimate {
            ratio: 0.25,
            quads: false,
            deviation: None
        }
    );
    assert!(
        h.choose("Side to copy: Copy X+ side over", "Copy Z− side over")
            .is_empty()
    );
    assert_eq!(
        operation(h.click("Mirror")),
        SculptOperation::Symmetrize {
            axis: SculptAxis::Z,
            positive: false
        }
    );
    assert!(h.choose("Filter: Smooth", "Roughen").is_empty());
    assert_eq!(
        operation(h.click("Apply")),
        SculptOperation::Filter {
            filter: SculptFilter::Noise,
            amount: 0.5
        }
    );
    assert_eq!(operation(h.click("Soften")), SculptOperation::BlurMask);
}

#[test]
fn very_large_meshes_can_be_asked_for() {
    let mut h = with_mesh(SculptMeshInfo::default());
    assert!(h.number("Faces", "100000000").is_empty());
    assert!(h.shows("100000000"), "the whole number has room");
    assert_eq!(
        operation(h.click("Remesh")),
        SculptOperation::Remesh { faces: 100_000_000 }
    );
    assert!(h.number("Quads", "5000000").is_empty());
    match asked(h.click("Remesh to quads")) {
        SculptCommand::Flow {
            command: SculptFlowCommand::Remesh { settings },
        } => assert_eq!(settings.faces, 5_000_000),
        other => panic!("{other:?}"),
    }
}

#[test]
fn levels_are_shown_added_and_deleted() {
    let level = |commands| match asked(commands) {
        SculptCommand::Level { change } => change,
        other => panic!("{other:?}"),
    };
    let mut h = with_mesh(SculptMeshInfo {
        faces: 80_000,
        levels: SculptLevels {
            current: 2,
            total: 2,
            next_faces: 320_000,
            max_faces: 24_000_000,
        },
        ..Default::default()
    });
    assert!(h.click("Higher level").is_empty(), "this is the highest");
    assert_eq!(
        level(h.click("Lower level")),
        SculptLevelChange::Show { level: 1 }
    );
    assert_eq!(
        level(h.click("Add level 3 with 320,000 faces")),
        SculptLevelChange::Add
    );
    assert_eq!(
        level(h.click("Delete lower")),
        SculptLevelChange::DeleteLower
    );
    assert!(!h.has("Delete higher"));
    assert!(h.click("By view").is_empty(), "strokes keep the levels");
    h.snapshot.sculpt_mesh.as_mut().unwrap().levels.next_faces = 96_000_000;
    assert!(h.click("Add level 3 with 96,000,000 faces").is_empty());
    assert!(h.shows("The free memory is enough for 24,000,000 faces at most. Close other programs or reduce the faces first."));
}

#[test]
fn four_sided_faces_follow_guides() {
    let flow = |commands| match asked(commands) {
        SculptCommand::Flow { command } => command,
        other => panic!("{other:?}"),
    };
    let mut h = with_mesh(SculptMeshInfo {
        faces: 80_000,
        ..Default::default()
    });
    assert!(!h.has("Remove last guide") && !h.has("Smaller on the mask"));
    assert!(matches!(
        flow(h.click("Draw guides")),
        SculptFlowCommand::SetDrawing { enabled: true }
    ));
    let mesh = h.snapshot.sculpt_mesh.as_mut().unwrap();
    mesh.guides = SculptGuideInfo {
        count: 2,
        drawing: true,
    };
    h.settle();
    assert!(h.shows("2 guides"));
    assert!(h.shows("Draw on the object. Ctrl-drag removes lines."));
    assert!(matches!(
        flow(h.click("Remove last guide")),
        SculptFlowCommand::RemoveLast
    ));
    assert!(h.number("Quads", "25000").is_empty());
    assert!(h.number("Smaller on bends", "40").is_empty());
    assert!(h.click("Keep sharp edges").is_empty());
    let SculptFlowCommand::Remesh { settings } = flow(h.click("Remesh to quads")) else {
        panic!("a remesh");
    };
    assert_eq!(settings.faces, 25_000);
    assert!((settings.adapt - 0.4).abs() < 1e-6);
    assert!(!settings.sharp_edges && !settings.finer_in_mask);
}

#[test]
fn a_distance_can_decide_the_number_of_faces() {
    let mut h = with_mesh(SculptMeshInfo {
        faces: 80_000,
        quads: 40_000,
        outcome: Some("40,000 quads, at most 0.1% of the object's size from the original.".into()),
        ..Default::default()
    });
    assert!(h.shows("40,000 quads, at most 0.1% of the object's size from the original."));
    let remesh = |h: &mut Harness| match asked(h.click("Remesh to quads")) {
        SculptCommand::Flow {
            command: SculptFlowCommand::Remesh { settings },
        } => settings,
        other => panic!("{other:?}"),
    };
    assert!(h.number("Smaller on bends", "0").is_empty());
    assert!(!h.has("Flat faces up to"), "without a use for it");
    assert!(h.number("Smaller on bends", "100").is_empty());
    assert!(h.number("Flat faces up to", "12").is_empty());
    assert!(h.click("Smaller at sharp edges").is_empty());
    let settings = remesh(&mut h);
    assert_eq!(settings.largest, 12.0);
    assert!(settings.finer_at_edges && settings.deviation.is_none());
    assert!(h.click("Largest distance").is_empty());
    assert!(!h.has("Quads value") && !h.has("Smaller on bends"));
    assert!(h.number("Distance", "0.25").is_empty());
    assert!((remesh(&mut h).deviation.unwrap() - 0.0025).abs() < 1e-7);

    // What has quads keeps them unless asked otherwise.
    let ask = |h: &mut Harness| match operation(h.click("Reduce")) {
        SculptOperation::Decimate {
            quads, deviation, ..
        } => (quads, deviation),
        other => panic!("{other:?}"),
    };
    assert_eq!(ask(&mut h), (true, None));
    assert!(h.click("Distance limit").is_empty());
    assert!(h.number("Stay within", "1").is_empty());
    assert_eq!(ask(&mut h), (true, Some(0.01)));
    assert!(h.click("Triangles").is_empty());
    assert_eq!(ask(&mut h), (false, Some(0.01)));
}

#[test]
fn a_preview_follows_its_settings_until_it_is_applied() {
    let asked = |commands| match asked(commands) {
        SculptCommand::Preview { command } => command,
        other => panic!("{other:?}"),
    };
    let mut h = with_mesh(SculptMeshInfo {
        faces: 80_000,
        quads: 40_000,
        preview: Some(SculptPreviewInfo::default()),
        ..Default::default()
    });
    assert!(h.shows("Preparing the object…"));
    assert!(!h.has("Remesh to quads") && h.has("Reduce"));
    let SculptPreviewCommand::Show {
        rebuild: SculptRebuild::Flow { settings },
    } = asked(h.number("Quads", "4000"))
    else {
        panic!("the new number is tried");
    };
    assert_eq!(settings.faces, 4000);
    assert!(h.number("Keep", "20").is_empty(), "this is not previewed");
    let mesh = h.snapshot.sculpt_mesh.as_mut().unwrap();
    mesh.preview = Some(SculptPreviewInfo {
        stage: SculptPreviewStage::Ready,
        text: Some("3,990 quads".into()),
        again: true,
        ..Default::default()
    });
    h.settle();
    assert!(h.shows("3,990 quads"));
    assert!(h.shows("Made from the shape before the last rebuild, which this replaces."));
    assert_eq!(
        asked(h.click("Apply this result")),
        SculptPreviewCommand::Apply
    );
    assert_eq!(
        asked(h.click("Back to the original")),
        SculptPreviewCommand::Cancel
    );
}
