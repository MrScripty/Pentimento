//! Pictures of the real output of every mode, drawn on request into the folder that
//! `PENTIMENTO_EGUI_EVIDENCE_DIR` names.
use super::{layers::with_material, *};

pub(super) fn save(h: &mut Harness, name: &str, size: [f32; 2]) {
    let Ok(folder) = std::env::var("PENTIMENTO_EGUI_EVIDENCE_DIR") else {
        return;
    };
    let folder = std::path::Path::new(&folder);
    std::fs::create_dir_all(folder).unwrap();
    h.size = size.into();
    h.settle();
    h.settle();
    let (output, _) = h.output(vec![]);
    let path = folder.join(format!("{name}.ppm"));
    h.textures.write_frame(&path, &h.ctx, output, h.size);
}
const WIDE: [f32; 2] = [1440.0, 900.0];
const NARROW: [f32; 2] = [800.0, 900.0];

#[test]
fn capture_actual_egui_workspaces_when_requested() {
    let saved = |id: u32, name: &str| PaintBrushPresetInfo {
        id,
        name: name.into(),
    };
    let entries = vec![saved(30, "Detail brush"), saved(31, "Soft shading")];

    let mut h = Harness::new();
    h.project();
    h.tell(BevyToUi::LookStateChanged(Box::new(object::look())));
    height::report(&mut h, |object| {
        object.settings.view = PaintedHeightView::Displaced;
        object.shown_faces = Some(1_280_000);
    });
    save(&mut h, "object-wide", WIDE);
    save(&mut h, "object-high", [1440.0, 1500.0]);
    h.snapshot.show_add_menu = true;
    h.frame(vec![egui::Event::PointerMoved(egui::pos2(400.0, 300.0))]);
    save(&mut h, "object-add", WIDE);
    h.key(egui::Key::Escape);
    h.choose("File", "Save picture...");
    save(&mut h, "object-picture", WIDE);

    let mut h = Harness::new();
    h.project();
    h.sculpt();
    h.snapshot.saved_brushes.available = true;
    h.snapshot.saved_brushes.sculpt = entries.clone();
    h.snapshot.saved_brushes.selected_sculpt = Some(30);
    h.tell(BevyToUi::SculptMeshChanged {
        mesh: Some(SculptMeshInfo {
            faces: 80_000,
            quads: 1200,
            levels: SculptLevels {
                current: 2,
                total: 3,
                next_faces: 1_280_000,
                max_faces: 24_000_000,
            },
            guides: SculptGuideInfo {
                count: 2,
                drawing: true,
            },
            masked: true,
            ..Default::default()
        }),
    });
    height::report(&mut h, |_| {});
    save(&mut h, "sculpt-wide", WIDE);
    save(&mut h, "sculpt-narrow", NARROW);
    save(&mut h, "sculpt-high", [1440.0, 1800.0]);

    let mut h = Harness::new();
    h.project();
    h.paint();
    h.snapshot.layers = canvas_layers();
    h.snapshot.saved_brushes.available = true;
    h.snapshot.saved_brushes.paint = entries;
    save(&mut h, "canvas-wide", WIDE);
    save(&mut h, "canvas-narrow", NARROW);

    let (mut h, _) = with_material("bricks");
    let object = h.paint_state().target.uv_layers.as_mut().unwrap();
    object.layers[1].has_mask = true;
    object.layers[1].mask_enabled = true;
    object.layers[1].locked = true;
    h.add_mask("Edge wear");
    h.settle();
    height::report(&mut h, |_| {});
    save(&mut h, "paint-high", [1440.0, 1500.0]);
    h.click("New material layer");
    save(&mut h, "paint-gallery", WIDE);
    h.size = egui::vec2(1440.0, 2400.0);
    h.click("New material layer");
    h.choose("Adjust", "Levels...");
    save(&mut h, "paint-card", WIDE);
    h.size = egui::vec2(1440.0, 2400.0);
    h.click("Edit material");
    save(&mut h, "graph-wide", WIDE);
    h.click("Add node");
    save(&mut h, "graph-add", WIDE);

    let mut h = Harness::new();
    h.project();
    h.tell(BevyToUi::EditModeChanged {
        mode: EditMode::MeshEdit,
    });
    h.tell(BevyToUi::MeshEditModeChanged {
        active: true,
        selection_mode: MeshSelectionMode::Face,
        tool: MeshEditTool::Select,
    });
    h.tell(BevyToUi::MeshEditSelectionChanged {
        vertex_count: 4,
        edge_count: 4,
        face_count: 1,
    });
    h.tell(BevyToUi::ModelingStateChanged(ModelingState {
        totals: [5_000_000, 10_000_000, 5_000_000],
        can_undo: true,
        last: Some(ModelOperation::Move {
            offset: [0.1, 0.0, 0.5],
            soft: 0.0,
        }),
        menu: Some(ModelMenu::Delete),
        ..Default::default()
    }));
    h.frame(vec![egui::Event::PointerMoved(egui::pos2(500.0, 300.0))]);
    save(&mut h, "mesh-wide", WIDE);
    save(&mut h, "mesh-high", [1440.0, 1300.0]);
}
