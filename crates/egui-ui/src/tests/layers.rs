//! The list of layers, masks, and layers that fill themselves.
use super::*;
use egui::Key;

#[test]
fn canvas_stack_edits_only_the_acknowledged_selected_layer() {
    let mut h = Harness::new();
    h.paint();
    h.snapshot.layers = canvas_layers();
    assert!(matches!(
        painted(h.click("Base color")),
        PaintCommand::SetActiveLayer { layer_id: 1 }
    ));
    assert!(h.snapshot.layers[1].is_active);
    assert!(h.click("Details, active layer").is_empty());
    assert!(matches!(
        painted(h.number("Layer opacity", "25")),
        PaintCommand::SetLayerOpacity { layer_id: 2, opacity } if (opacity - 0.25).abs() < 1e-6
    ));
    // The report changes what is selected, and later edits follow it.
    h.snapshot.layers[0].is_active = true;
    h.snapshot.layers[1].is_active = false;
    assert!(matches!(
        painted(h.click("Delete layer")),
        PaintCommand::RemoveLayer { layer_id: 1 }
    ));
    h.paint_state().target.active = true;
    for name in ["Delete layer", "New layer", "Details", "Show Details"] {
        assert!(h.click(name).is_empty(), "{name}");
    }
}

#[test]
fn layers_are_moved_by_dragging_and_with_the_keyboard() {
    let mut h = Harness::new();
    h.paint();
    h.on_object(object_layers(&["Top", "Middle", "Bottom"], 1));
    h.settle();
    let middle = h.control("Middle, active layer").rect.center();
    let bottom = h.control("Bottom").rect;
    let commands = h.drag(middle, bottom.center_bottom() - egui::vec2(0.0, 3.0));
    assert!(matches!(
        layered(commands),
        UvLayerCommand::Reorder {
            layer_id: 2,
            new_index: 0
        }
    ));
    // Back where it was, or only a little shaken, nothing happens.
    assert!(h.drag(middle, middle + egui::vec2(9.0, 4.0)).is_empty());
    h.key(Key::F6);
    for _ in 0..200 {
        h.settle();
        let row = h.control("Middle, active layer").rect;
        let focused = h.ctx.memory(|m| m.focused());
        let focused = focused.and_then(|id| h.ctx.read_response(id));
        if focused.is_some_and(|r| r.rect == row) {
            break;
        }
        h.key(Key::Tab);
    }
    let up = h.key_with(Key::ArrowUp, egui::Modifiers::ALT);
    assert!(matches!(
        layered(up),
        UvLayerCommand::Reorder {
            layer_id: 2,
            new_index: 2
        }
    ));
}

#[test]
fn a_layer_name_is_typed_in_its_place() {
    let mut h = Harness::new();
    h.paint();
    h.snapshot.layers = canvas_layers();
    h.settle();
    let open = |h: &mut Harness| {
        h.time += 1.0;
        h.settle();
        let name = h.control("Details, active layer").rect.center();
        h.press(name);
        h.press(name);
        h.settle();
        assert!(h.has("Layer name"));
    };
    open(&mut h);
    assert!(matches!(
        painted(h.enter("Shadows")),
        PaintCommand::RenameLayer { layer_id: 2, name } if name == "Shadows"
    ));
    h.settle();
    assert!(h.shows("Details"), "the renderer has not agreed yet");
    open(&mut h);
    h.frame(vec![egui::Event::Text("Forgotten".into())]);
    assert!(h.key(Key::Escape).is_empty());
    h.settle();
    assert!(!h.has("Layer name"));
    assert!(h.shows("Details"));
}

#[test]
fn object_layers_keep_their_order_and_the_reported_choice() {
    let mut h = Harness::new();
    h.paint();
    h.on_object(object_layers(&["Top", "Middle", "Bottom"], 1));
    for id in [1, 3, 2] {
        let name = ["Top", "Middle", "Bottom"][(id - 1) as usize];
        assert!(
            matches!(layered(h.click(name)), UvLayerCommand::Select { layer_id } if layer_id == id)
        );
        let object = h.paint_state().target.uv_layers.as_mut().unwrap();
        for layer in &mut object.layers {
            layer.is_active = layer.id == id;
        }
        assert!(
            matches!(layered(h.click("Duplicate layer")), UvLayerCommand::Duplicate { layer_id } if layer_id == id)
        );
    }
    assert!(matches!(
        layered(h.click("Show Top")),
        UvLayerCommand::Visible {
            layer_id: 1,
            visible: false
        }
    ));
}

#[test]
fn mask_controls_obey_preview_and_conflict_guards() {
    let mut h = Harness::new();
    h.paint();
    let mut layers = object_layers(&["Surface detail", "Base"], 0);
    layers.layers[0].has_mask = true;
    layers.layers[0].mask_enabled = true;
    h.on_object(layers);
    let mask = "Paint mask of Surface detail";
    assert!(matches!(
        layered(h.click(mask)),
        UvLayerCommand::PaintTarget {
            layer_id: 1,
            target: UvLayerPaintTarget::Mask
        }
    ));
    let object = |h: &mut Harness, preview, conflicted| {
        let object = h.paint_state().target.uv_layers.as_mut().unwrap();
        object.projection_preview = preview;
        object.conflicted = conflicted;
    };
    for (preview, conflicted) in [(true, false), (false, true)] {
        object(&mut h, preview, conflicted);
        for name in [mask, "Remove mask", "Turn mask off", "New layer"] {
            assert!(h.click(name).is_empty(), "{name}");
        }
    }
    h.paint_state().target.mode = PaintTarget::Canvas;
    assert!(h.click("Project while painting").is_empty(), "conflicted");
    h.paint_state().target.mode = PaintTarget::DirectUv;
    // Painting the mask offers shades instead of colors.
    object(&mut h, false, false);
    h.paint_state().target.uv_layers.as_mut().unwrap().layers[0].paint_target =
        UvLayerPaintTarget::Mask;
    h.settle();
    assert!(h.has("Shows the layer") && !h.has("Hex color"));
    assert!(matches!(
        painted(h.click("Hide")),
        PaintCommand::SetBrushColor {
            color: [0.0, 0.0, 0.0, 1.0]
        }
    ));
    assert!(matches!(
        layered(h.click(mask)),
        UvLayerCommand::PaintTarget {
            target: UvLayerPaintTarget::Color,
            ..
        }
    ));
}

#[test]
fn full_stacks_and_catalogs_stay_bounded_and_preserve_toolbar_access() {
    let mut h = Harness::new();
    h.paint();
    h.size = egui::vec2(1440.0, 900.0);
    h.snapshot.layers = (0..200)
        .map(|id| LayerInfo {
            id,
            name: format!("Layer {id}: a deliberately long layer name to test clipping"),
            visible: true,
            opacity: 1.0,
            is_active: id == 199,
            ..Default::default()
        })
        .collect();
    h.snapshot.saved_brushes.paint = (0..64)
        .map(|id| PaintBrushPresetInfo {
            id,
            name: format!("Saved brush {id}"),
        })
        .collect();
    h.settle();
    assert!(matches!(painted(h.click("Undo")), PaintCommand::Undo));
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, h.size);
    for region in h.runtime.ui_regions() {
        assert!(screen.contains_rect(*region), "{region:?}");
    }
    let dock = h.runtime.ui_regions()[3];
    let row = h.control("Layer 3: a deliberately long layer name to test clipping");
    assert!(dock.x_range().contains(row.rect.right()));
}

fn live(graph: Option<serde_json::Value>, masks: serde_json::Value) -> BevyToUi {
    BevyToUi::LiveLayerChanged {
        layer: Some(LiveLayerState {
            mesh_id: 3,
            layer_id: 1,
            graph,
            masks,
            edit: 0,
            working: false,
        }),
    }
}
fn live_command(commands: Vec<UiToBevy>) -> LiveLayerCommand {
    match layered(commands) {
        UvLayerCommand::Live { command } => command,
        other => panic!("{other:?}"),
    }
}

/// An object whose upper layer is filled by a material.
pub(super) fn with_material(key: &str) -> (Harness, serde_json::Value) {
    let mut h = Harness::new();
    h.project();
    h.paint();
    let mut layers = object_layers(&["Rust", "Base"], 0);
    layers.layers[0].live = Some(LiveLayerInfo {
        filled: true,
        masks: 0,
    });
    h.on_object(layers);
    let materials = h.materials();
    let graph = materials.into_iter().find(|m| m.0 == key).unwrap().1;
    h.tell(live(Some(graph.clone()), serde_json::json!([])));
    h.settle();
    (h, graph)
}

#[test]
fn a_material_layer_is_chosen_by_its_picture() {
    let (mut h, _) = with_material("worn_paint");
    let mut commands = h.click("New material layer");
    commands.extend(h.frame(vec![]));
    assert!(matches!(
        live_command(commands),
        LiveLayerCommand::ShowMaterials
    ));
    h.settle();
    let first = h.snapshot.live.materials[0].clone();
    let sent = live_command(h.click(&first.label));
    assert!(matches!(sent, LiveLayerCommand::CreateMaterial { material } if material == first.key));
    h.settle();
    assert!(!h.has(&first.label), "the gallery closes");
}

#[test]
fn masks_are_stacked_changed_and_taken_away() {
    let (mut h, _) = with_material("worn_paint");
    let kinds = h.snapshot.live.catalog.clone().unwrap();
    let kind = &kinds.masks[0];
    let sent = live_command(h.add_mask(&kind.label));
    let LiveLayerCommand::SetMasks {
        layer_id: 1, masks, ..
    } = sent
    else {
        panic!("{sent:?}");
    };
    assert_eq!(masks.as_array().unwrap().len(), 1);
    // It shows at once, before the renderer has answered.
    h.settle();
    let off = live_command(h.click(&format!("Turn off {}", kind.label)));
    let LiveLayerCommand::SetMasks { masks, edit, .. } = off else {
        panic!("{off:?}");
    };
    assert_eq!(masks[0]["on"], false);
    assert_eq!(edit, 2, "edits are numbered");
    let gone = live_command(h.click(&format!("Delete {}", kind.label)));
    assert!(
        matches!(gone, LiveLayerCommand::SetMasks { masks, .. } if masks.as_array().unwrap().is_empty())
    );
}

#[test]
fn a_material_is_masked_by_hand_and_baked() {
    let (mut h, graph) = with_material("worn_paint");
    assert!(matches!(
        layered(h.click("Paint where it shows")),
        UvLayerCommand::AddMask { layer_id: 1 }
    ));
    assert!(matches!(
        live_command(h.click("Bake to paint")),
        LiveLayerCommand::Bake { layer_id: 1 }
    ));
    let mut working = live(Some(graph), serde_json::json!([]));
    if let BevyToUi::LiveLayerChanged { layer: Some(layer) } = &mut working {
        layer.working = true;
    }
    h.tell(working);
    assert!(
        h.click("Bake to paint").is_empty(),
        "still being worked out"
    );
    for _ in 0..12 {
        h.frame(vec![]);
    }
    assert!(h.shows("Working it out…"));
    assert!(matches!(
        live_command(h.click("Edit material")),
        LiveLayerCommand::ShowGraph {
            layer_id: Some(1),
            mask: None
        }
    ));
}
