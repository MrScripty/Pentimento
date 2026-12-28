//! Paint mode: tools, options, colors, brushes and work on whole layers.
use super::*;

#[test]
fn every_paint_tool_history_and_target_reach_the_renderer_without_optimism() {
    let mut h = Harness::new();
    h.paint();
    assert!(matches!(painted(h.click("Undo")), PaintCommand::Undo));
    assert!(matches!(painted(h.click("Redo")), PaintCommand::Redo));
    for tool in PaintTool::STRIP {
        let commands = h.click(&tool.info().label);
        if tool == PaintTool::Brush {
            assert!(commands.is_empty(), "chosen already");
        } else {
            assert!(
                matches!(painted(commands), PaintCommand::SelectTool { tool: sent } if sent == tool)
            );
        }
        assert_eq!(h.paint_state().settings.tools.tool, PaintTool::Brush);
    }
    assert!(matches!(
        painted(h.click("3D surface")),
        PaintCommand::SetTarget {
            target: PaintTarget::DirectUv
        }
    ));
    assert_eq!(h.paint_state().target.mode, PaintTarget::Canvas);
}

#[test]
fn a_stroke_holds_every_setting_the_renderer_would_refuse() {
    let mut h = Harness::new();
    h.paint();
    h.snapshot.layers = canvas_layers();
    for mode in [PaintTarget::Canvas, PaintTarget::DirectUv] {
        h.paint_state().target.mode = mode;
        h.paint_state().target.active = false;
        assert!(!h.click("Eraser").is_empty());
        h.paint_state().target.active = true;
        for name in ["Eraser", "Undo", "Swap colors", "Soft", "Canvas"] {
            assert!(h.click(name).is_empty(), "{name}");
        }
        // Escape ends the stroke in the scene, so it must get there.
        assert!(h.key(egui::Key::Escape).is_empty());
        assert!(!h.ctx.egui_wants_keyboard_input());
    }
}

#[test]
fn each_paint_tool_shows_the_options_it_has() {
    let mut h = Harness::new();
    h.paint();
    let mut has = |tool, name: &str| {
        h.paint_state().settings.tools.tool = tool;
        h.settle();
        h.has(name) || h.shows(name)
    };
    assert!(has(PaintTool::Brush, "Size"));
    assert!(has(PaintTool::Smudge, "Strength"));
    assert!(!has(PaintTool::Smudge, "Brush blending: Normal"));
    assert!(has(PaintTool::Clone, "Ctrl-click where to copy from."));
    assert!(!has(PaintTool::Fill, "Size"));
    assert!(has(PaintTool::Fill, "Tolerance"));
    assert!(has(PaintTool::Gradient, "Fade out"));
    assert!(!has(PaintTool::Picker, "Opacity"));
    assert!(matches!(
        painted(h.click("Active layer")),
        PaintCommand::SetColorSampleSource {
            source: ColorSampleSource::ActiveLayer
        }
    ));
}

#[test]
fn numbers_are_sent_exactly_and_shown_when_they_are_accepted() {
    let mut h = Harness::new();
    h.paint();
    let accepted = h.paint_state().settings.clone();
    for (text, expected) in [("40", 0.4), ("55", 0.55)] {
        let sent = painted(h.number("Opacity", text));
        assert!(
            matches!(sent, PaintCommand::SetBrushOpacity { opacity } if (opacity - expected).abs() < 1e-6)
        );
        assert_eq!(h.paint_state().settings, accepted);
        h.settle();
        assert!(h.shows("75"), "a refused edit shows the accepted value");
    }
    h.paint_state().settings.opacity = 0.4;
    h.settle();
    assert!(h.shows("40"));
    let sent = painted(h.number("Size", "7.25"));
    assert!(matches!(sent, PaintCommand::SetBrushSize { size } if (size - 7.25).abs() < 0.051));
}

#[test]
fn a_bar_follows_the_pointer_and_sends_on_the_way() {
    let mut h = Harness::new();
    h.paint();
    h.settle();
    let bar = h.control_as(egui::accesskit::Role::Slider, "Opacity").rect;
    let at = |share| egui::pos2(bar.left() + bar.width() * share, bar.center().y);
    let commands = h.drag(at(0.1), at(0.5));
    let sent: Vec<f32> = commands
        .iter()
        .map(|command| match command {
            UiToBevy::PaintCommand(PaintCommand::SetBrushOpacity { opacity }) => *opacity,
            other => panic!("{other:?}"),
        })
        .collect();
    assert!(sent.len() >= 3, "{sent:?}");
    assert!(sent.is_sorted(), "{sent:?}");
    assert!((sent[sent.len() - 1] - 0.5).abs() < 0.02, "{sent:?}");
}

#[test]
fn actual_hex_field_commits_linear_rgb_and_rejects_invalid_input_without_optimism() {
    let mut h = Harness::new();
    h.paint();
    h.settle();
    let original = h.paint_state().settings.color;
    let hex = |h: &mut Harness, text: &str| {
        assert!(h.click("Hex color").is_empty());
        h.frame(vec![]);
        h.enter(text)
    };
    let sent = painted(hex(&mut h, "#808080"));
    let PaintCommand::SetBrushColor { color } = sent else {
        panic!("{sent:?}");
    };
    for channel in &color[..3] {
        assert!((*channel - 0.2158605).abs() < 0.000001);
    }
    assert_eq!(color[3], 1.0);
    assert_eq!(h.paint_state().settings.color, original);
    for invalid in ["#zz0080", "#+08080", "#80+080", "#é0808"] {
        assert!(hex(&mut h, invalid).is_empty(), "{invalid}");
    }
    h.click("Hex color");
    h.frame(vec![]);
    assert!(
        h.key(egui::Key::Enter).is_empty(),
        "an untouched field must not round the precise color"
    );
}

#[test]
fn linear_midtones_reach_the_actual_color_picker_without_double_conversion() {
    let mut h = Harness::new();
    h.paint();
    h.frame(vec![]);
    let (output, _) = h.output(vec![]);
    let expected = egui::Color32::from(egui::Rgba::from_rgb(0.2, 0.4, 0.6));
    fn contains(shape: &egui::epaint::Shape, expected: egui::Color32) -> bool {
        match shape {
            egui::epaint::Shape::Rect(r) => r.fill == expected,
            egui::epaint::Shape::Vec(shapes) => shapes.iter().any(|s| contains(s, expected)),
            _ => false,
        }
    }
    assert!(output.shapes.iter().any(|s| contains(&s.shape, expected)));
    assert_eq!(h.paint_state().settings.color, [0.2, 0.4, 0.6, 1.0]);
}

#[test]
fn chosen_colors_are_kept_at_hand() {
    let mut h = Harness::new();
    h.paint();
    assert!(matches!(
        painted(h.click("Swap colors")),
        PaintCommand::SwapColors
    ));
    assert!(matches!(
        painted(h.click("Use #ffffff")),
        PaintCommand::SetBrushColor {
            color: [1.0, 1.0, 1.0, 1.0]
        }
    ));
    h.settle();
    assert!(h.has("Use recent #ffffff"));
}

#[test]
fn a_saved_brush_is_recalled_by_the_renderer_and_never_marked_early() {
    for sculpt_mode in [false, true] {
        let mut h = Harness::new();
        if sculpt_mode {
            h.sculpt();
        } else {
            h.paint();
        }
        let entry = vec![PaintBrushPresetInfo {
            id: 19,
            name: "Owned custom brush".into(),
        }];
        let saved = &mut h.snapshot.saved_brushes;
        saved.available = true;
        if sculpt_mode {
            saved.sculpt = entry;
        } else {
            saved.paint = entry;
        }
        let commands = h.click("Owned custom brush");
        assert_eq!(commands.len(), 1);
        assert!(match commands[0] {
            UiToBevy::SculptCommand(SculptCommand::SelectSavedBrushPreset { preset_id: 19 }) =>
                sculpt_mode,
            UiToBevy::PaintCommand(PaintCommand::SelectSavedBrushPreset { preset_id: 19 }) =>
                !sculpt_mode,
            _ => false,
        });
        assert_eq!(h.snapshot.saved_brushes.selected_paint, None);
        assert_eq!(h.snapshot.saved_brushes.selected_sculpt, None);
        assert!(!h.control("Owned custom brush").on);
        assert!(h.click("Save this brush").is_empty(), "it needs a name");
        h.settle();
        let commands = h.enter("  Next one ");
        assert!(match &commands[..] {
            [UiToBevy::SculptCommand(SculptCommand::SaveBrushPreset { name })] =>
                sculpt_mode && name == "Next one",
            [UiToBevy::PaintCommand(PaintCommand::SaveBrushPreset { name })] =>
                !sculpt_mode && name == "Next one",
            _ => false,
        });
        h.snapshot.saved_brushes.active = true;
        assert!(h.click("Owned custom brush").is_empty());
    }
}

#[test]
fn a_brush_name_belongs_to_its_project_and_mode() {
    let mut h = Harness::new();
    h.paint();
    h.snapshot.saved_brushes.available = true;
    h.click("Save this brush");
    h.settle();
    h.frame(vec![egui::Event::Text("Half typed".into())]);
    assert!(h.has("Brush name"));
    h.snapshot.project.generation = "another owned project".into();
    h.settle();
    assert!(!h.has("Brush name"));
}

#[test]
fn built_in_preset_tiles_dispatch_once_and_obey_the_owner_lock() {
    let mut h = Harness::new();
    h.paint();
    for _ in 0..3 {
        assert!(matches!(
            painted(h.click("Marker")),
            PaintCommand::SelectBrushPreset { preset_id: 12 }
        ));
        assert_eq!(h.paint_state().settings.preset_id, 7);
        assert!(h.control("Round").on && !h.control("Marker").on);
    }
    h.snapshot.saved_brushes.active = true;
    assert!(h.click("Marker").is_empty());
    h.snapshot.saved_brushes.active = false;
    h.paint_state().target.active = true;
    assert!(h.click("Marker").is_empty());
}

#[test]
fn sample_strokes_are_uploaded_once_and_replaced_with_new_ones() {
    let mut h = Harness::new();
    h.paint();
    let previews = |coverage: &str| BevyToUi::BrushPreviews {
        width: 2,
        height: 1,
        built_in: vec![BrushPreview {
            id: 7,
            coverage: coverage.into(),
        }],
        saved: Vec::new(),
    };
    let samples = |h: &Harness| {
        let is_sample = |image: &&egui::ColorImage| image.size == [2, 1];
        let images = h.textures.images().filter(is_sample);
        images.map(|i| i.pixels.clone()).collect::<Vec<_>>()
    };
    h.tell(previews("00ff"));
    h.settle();
    let first = [0, 255].map(egui::Color32::from_white_alpha).to_vec();
    assert_eq!(samples(&h), std::slice::from_ref(&first));
    h.tell(previews("ff00"));
    h.settle();
    let second = [255, 0].map(egui::Color32::from_white_alpha).to_vec();
    assert!(samples(&h).contains(&second));
    // The old one is freed soon.
    for _ in 0..300 {
        h.frame(vec![]);
    }
    assert_eq!(samples(&h), [second]);
    assert_eq!(h.runtime.pictures.count(), 1);
}

#[test]
fn every_part_of_a_brush_is_in_its_settings() {
    let mut h = Harness::new();
    h.paint();
    h.unfold("Brush settings");
    let old = h.paint_state().settings.dynamics;
    let dynamics = |commands| match painted(commands) {
        PaintCommand::SetDynamics { dynamics } => dynamics,
        other => panic!("{other:?}"),
    };
    let new = dynamics(h.number("Scatter", "150"));
    assert_eq!(
        new,
        PaintDynamics {
            scatter: 1.5,
            ..old
        }
    );
    let new = dynamics(h.number("Angle", "-45"));
    assert_eq!(
        new,
        PaintDynamics {
            angle: -45.0,
            ..old
        }
    );
    let new = dynamics(h.click("Turn with the stroke"));
    assert_eq!(new.follow_path, !old.follow_path);
    assert!(h.control("Grain size").disabled, "there is no grain");
    assert!(matches!(
        painted(h.number("Hardness", "30")),
        PaintCommand::SetBrushHardness { hardness } if (hardness - 0.3).abs() < 1e-6
    ));
}

#[test]
fn an_object_takes_more_than_color() {
    let mut h = Harness::new();
    h.paint();
    h.on_object(object_layers(&["Base"], 0));
    h.unfold("Material");
    let material = |commands| match painted(commands) {
        PaintCommand::SetMaterial { material } => material,
        other => panic!("{other:?}"),
    };
    assert_eq!(material(h.click("Paint roughness")).roughness, Some(0.5));
    assert_eq!(material(h.click("Paint metal")).metallic, Some(1.0));
    assert_eq!(material(h.click("Paint height")).height, Some(0.5));
    h.paint_state().settings.tools.material.height = Some(0.5);
    // Shown in millimetres and kept in centimetres.
    assert_eq!(material(h.number("Height", "-12")).height, Some(-1.2));
    assert!(material(h.click("Make level")).level);
}

#[test]
fn whole_layer_work_sends_one_operation_with_the_prepared_values() {
    let mut h = Harness::new();
    h.paint();
    h.on_object(object_layers(&["Base"], 0));
    assert_eq!(
        operated(h.choose("Fill layer", "With the color")),
        PaintOperation::FillLayer
    );
    assert!(h.choose("Adjust", "Levels...").is_empty());
    let filter = PaintFilter::Levels {
        black: 0.0,
        white: 1.0,
        gamma: 1.0,
    };
    let sent = operated(h.click("Apply"));
    assert_eq!(sent, PaintOperation::Filter { filter });
    assert!(h.has("Apply"), "the card stays for another try");
    let edges = h.snapshot.catalog.surface_masks[0].clone();
    assert!(
        h.choose("Fill layer", &format!("{}...", edges.label))
            .is_empty()
    );
    let mask = SurfaceMaskSettings::default();
    assert_eq!(
        operated(h.click("Apply")),
        PaintOperation::FillSurface { mask }
    );
    assert!(h.click("Mask the layer").is_empty());
    assert_eq!(
        operated(h.click("Apply")),
        PaintOperation::MaskSurface { mask }
    );
    assert!(
        h.choose("Texture", "✓ 1024 × 1024 pixels").is_empty(),
        "already that size"
    );
    h.key(egui::Key::Escape);
    assert_eq!(
        operated(h.choose("Texture", "2048 × 2048 pixels")),
        PaintOperation::Resize { size: 2048 }
    );
    h.choose("Texture", "Custom size...");
    h.click("Longest side");
    h.frame(vec![]);
    assert!(h.enter("0").is_empty());
    h.click("Longest side");
    h.frame(vec![]);
    assert_eq!(
        operated(h.enter("1537")),
        PaintOperation::Resize { size: 1537 }
    );
    h.choose("Texture", "Export images...");
    assert!(h.click("Export").is_empty(), "no folder yet");
    h.click("Folder");
    h.frame(vec![]);
    let sent = painted(h.enter("/tmp/textures"));
    assert!(matches!(sent, PaintCommand::ExportImages { folder } if folder == "/tmp/textures"));
}

#[test]
fn canvas_paint_is_projected_or_its_preview_put_away() {
    let mut h = Harness::new();
    h.paint();
    assert!(matches!(
        painted(h.click("Project onto objects")),
        PaintCommand::ProjectToScene
    ));
    assert!(matches!(
        painted(h.click("Project while painting")),
        PaintCommand::SetLiveProjection { enabled: true }
    ));
    assert!(matches!(
        painted(h.click("Show canvas")),
        PaintCommand::SetSourceVisible { visible: false }
    ));
    h.paint_state().target.uv_layers = Some(object_layers(&["Base"], 0));
    assert!(matches!(
        layered(h.click("Undo last change on Chair")),
        UvLayerCommand::Undo
    ));
    let object = h.paint_state().target.uv_layers.as_mut().unwrap();
    object.projection_preview = true;
    assert!(matches!(
        painted(h.click("Discard preview")),
        PaintCommand::CancelUvProjection
    ));
    assert!(h.click("3D surface").is_empty(), "the preview comes first");
}
