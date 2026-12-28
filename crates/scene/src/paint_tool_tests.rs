//! The painting tools on an object, driven by commands and window input.
//!
//! The object is a 2 m square facing the camera with 64 by 64 texels, so a texel is
//! about 3 cm and the middle of the window lies on its middle.
use super::*;
use crate::material_paint::PaintedMaterial;
use pentimento_ipc::{
    PaintFillArea, PaintFillSettings, PaintHeightEdit, PaintMaterial, PaintOperation, PaintTool,
    UvLayerCommand,
};

const RED: [f32; 4] = [1.0, 0.0, 0.0, 1.0];
const BLUE: [f32; 4] = [0.0, 0.0, 1.0, 1.0];

impl Fixture {
    fn painting() -> Self {
        let mut f = Self::new();
        f.direct();
        f.command(PaintCommand::SetBrushSize { size: 30.0 });
        f.command(PaintCommand::SetBrushHardness { hardness: 1.0 });
        f.command(PaintCommand::SetBrushOpacity { opacity: 1.0 });
        f.color(RED);
        f
    }
    fn color(&mut self, color: [f32; 4]) {
        self.command(PaintCommand::SetBrushColor { color });
    }
    fn tool(&mut self, tool: PaintTool) {
        self.command(PaintCommand::SelectTool { tool });
    }
    fn drag(&mut self, from: f32, to: f32) {
        self.batch(vec![
            movement(self.window, from),
            button(self.window, true),
            movement(self.window, (from + to) / 2.0),
            movement(self.window, to),
            button(self.window, false),
        ]);
    }
    fn click(&mut self, x: f32) {
        self.batch(vec![
            movement(self.window, x),
            button(self.window, true),
            button(self.window, false),
        ]);
    }
    fn hold(&mut self, key_code: KeyCode, down: bool) {
        let event = key(self.window, key_code, down);
        self.batch(vec![event]);
    }
    /// Paint of the active layer under a window position on the middle line.
    fn at(&self, x: f32) -> [f32; 4] {
        let world = (x - 500.0) / 500.0 * 4.0 * (std::f32::consts::FRAC_PI_8).tan();
        let column = ((world + 1.0) / 2.0 * 64.0) as usize;
        self.raw()[32 * 64 + column]
    }
    fn layers(&self) -> &painting::uv_layers::UvLayers {
        let r = self.app.world().resource::<MeshPaintingResource>();
        r.uv_layers(12).unwrap()
    }
    fn material(&self) -> StandardMaterial {
        let world = self.app.world();
        let handle = &world
            .get::<MeshMaterial3d<StandardMaterial>>(self.a)
            .unwrap()
            .0;
        let materials = world.resource::<Assets<StandardMaterial>>();
        materials.get(handle).unwrap().clone()
    }
    /// Roughness and metalness shown at a texel of the bound texture.
    fn shown_material(&self, texel: usize) -> [u8; 2] {
        let handle = self.material().metallic_roughness_texture.unwrap();
        let images = self.app.world().resource::<Assets<Image>>();
        let data = images.get(&handle).unwrap().data.as_ref().unwrap();
        [data[texel * 4 + 1], data[texel * 4 + 2]]
    }
    fn errors(&self) -> Vec<String> {
        let messages = &self.app.world().resource::<OutboundUiMessages>().messages;
        let errors = messages.iter().filter_map(|m| match m {
            BevyToUi::Error { message, .. } => Some(message.clone()),
            _ => None,
        });
        errors.collect()
    }
}

#[test]
fn eraser_smudge_and_clone_work_on_the_surface() {
    let mut f = Fixture::painting();
    f.click(400.0);
    assert_eq!(f.at(400.0), RED);
    assert_eq!(f.at(600.0), [0.0; 4]);

    f.tool(PaintTool::Clone);
    f.click(600.0);
    assert_eq!(f.at(600.0), [0.0; 4]);
    assert!(f.errors().iter().any(|e| e.contains("Ctrl-click")));
    f.hold(KeyCode::ControlLeft, true);
    f.click(400.0);
    f.hold(KeyCode::ControlLeft, false);
    f.click(600.0);
    assert!(f.at(600.0)[0] > 0.9, "{:?}", f.at(600.0));
    f.command(PaintCommand::Undo);
    f.settle();
    assert_eq!(f.at(600.0), [0.0; 4]);

    f.tool(PaintTool::Smudge);
    f.drag(400.0, 460.0);
    assert!(f.at(445.0)[3] > 0.05, "{:?}", f.at(445.0));

    f.tool(PaintTool::Eraser);
    f.drag(380.0, 480.0);
    assert!(f.at(400.0)[3] < 0.01 && f.at(445.0)[3] < 0.01);
    f.layers().document().validate().unwrap();
}

#[test]
fn a_tool_that_finds_no_paint_on_the_layer_says_so() {
    let mut f = Fixture::painting();
    f.click(400.0);
    let told = |f: &Fixture| f.errors().iter().any(|e| e.contains("has no paint here"));
    for tool in [PaintTool::Burn, PaintTool::Blur, PaintTool::Smudge] {
        f.tool(tool);
        f.click(400.0);
        assert!(!told(&f), "{tool:?} on paint");
    }
    f.tool(PaintTool::Burn);
    f.click(600.0);
    assert!(told(&f), "{:?}", f.errors());
    assert_eq!(f.at(600.0), [0.0; 4]);
}

#[test]
fn mirrored_and_straight_strokes_reach_where_they_should() {
    let mut f = Fixture::painting();
    f.command(PaintCommand::SetSymmetry {
        axes: [true, false, false],
    });
    f.click(400.0);
    assert_eq!(f.at(400.0), RED);
    assert_eq!(f.at(600.0), RED);
    f.command(PaintCommand::SetSymmetry { axes: [false; 3] });
    assert_eq!(f.at(500.0), [0.0; 4]);
    f.hold(KeyCode::ShiftLeft, true);
    f.click(600.0);
    f.hold(KeyCode::ShiftLeft, false);
    assert_eq!(f.at(500.0), RED);
}

#[test]
fn fill_gradient_and_picker_use_one_step_each() {
    let mut f = Fixture::painting();
    f.click(400.0);
    let steps = f.layers().undo_count();
    f.command(PaintCommand::SetFill {
        fill: PaintFillSettings {
            area: PaintFillArea::Similar,
            tolerance: 0.1,
            ..default()
        },
    });
    f.tool(PaintTool::Fill);
    f.color(BLUE);
    f.click(600.0);
    assert_eq!(f.at(600.0), BLUE);
    assert_eq!(f.at(400.0), RED, "a fill stops at another color");
    assert_eq!(f.layers().undo_count(), steps + 1);

    f.settle();
    f.tool(PaintTool::Picker);
    f.click(400.0);
    let picked = f.app.world().resource::<MeshPaintingResource>().brush_color;
    assert!(picked[0] > 0.99 && picked[2] < 0.01, "{picked:?}");

    f.tool(PaintTool::Gradient);
    f.command(PaintCommand::SetSecondaryColor { color: BLUE });
    f.drag(350.0, 650.0);
    assert!(f.at(360.0)[0] > 0.9 && f.at(640.0)[2] > 0.9);
    let middle = f.at(500.0);
    // Halfway to the eye, which is darker than half in linear light.
    assert!(middle[0] > 0.15 && middle[2] > 0.15, "{middle:?}");
    assert_eq!(f.layers().undo_count(), steps + 2);
}

#[test]
fn painted_material_is_shown_undone_and_saved() {
    let mut f = Fixture::painting();
    let own = f.material();
    f.command(PaintCommand::SetMaterial {
        material: PaintMaterial {
            color: false,
            roughness: Some(0.2),
            metallic: Some(1.0),
            ..default()
        },
    });
    f.click(500.0);
    f.settle();
    let middle = 32 * 64 + 32;
    assert_eq!(f.at(500.0), [0.0; 4], "color stays");
    assert_eq!(f.shown_material(middle), [51, 255]);
    let bare = [(own.perceptual_roughness * 255.0).round() as u8, 0];
    assert_eq!(f.shown_material(0), bare);
    let shown = f.material();
    assert_eq!((shown.perceptual_roughness, shown.metallic), (1.0, 1.0));

    f.command(PaintCommand::Undo);
    f.settle();
    let undone = f.material();
    assert!(undone.metallic_roughness_texture.is_none());
    assert_eq!(undone.perceptual_roughness, own.perceptual_roughness);
    f.command(PaintCommand::Redo);
    f.settle();
    assert_eq!(f.shown_material(middle), [51, 255]);

    let path = f.path.join("material.pentimento.json");
    assert!(f.save(&path), "{:?}", f.errors());
    f.click(400.0);
    assert!(f.open(&path), "{:?}", f.errors());
    f.settle();
    assert_eq!(f.shown_material(middle), [51, 255]);
    assert_eq!(f.shown_material(0), bare);
    let painted = f.app.world().get::<PaintedMaterial>(f.a).unwrap();
    assert!(painted.bound);

    // Clearing the layer takes the material with it. Opening ends paint mode.
    f.app.world_mut().resource_mut::<PaintMode>().active = true;
    f.direct();
    f.command(PaintCommand::UvLayers {
        command: UvLayerCommand::SelectReceiver { mesh_id: 12 },
    });
    f.command(PaintCommand::Operation {
        operation: PaintOperation::Clear,
    });
    f.settle();
    assert_eq!(f.shown_material(middle), bare, "{:?}", f.errors());
}

#[test]
fn later_strokes_reach_every_texture_an_object_shows() {
    use crate::painting_system::DirtyTileUploadBuffer;
    let mut f = Fixture::painting();
    f.command(PaintCommand::SetMaterial {
        material: PaintMaterial {
            color: true,
            roughness: Some(0.2),
            height: Some(3.0),
            ..default()
        },
    });
    // The first stroke makes the textures; the second one only patches them, and
    // those patches must stay until the renderer has taken them.
    f.click(400.0);
    f.settle();
    f.click(600.0);
    f.settle();
    let material = f.material();
    for (kind, image) in [
        ("color", material.base_color_texture),
        ("roughness", material.metallic_roughness_texture),
        ("height", material.normal_map_texture),
    ] {
        let image = image.unwrap().id();
        let pending = &f.app.world().resource::<DirtyTileUploadBuffer>().canvases;
        assert!(pending.iter().any(|p| p.image_id == image), "{kind}");
    }
}

#[test]
fn painted_height_shows_as_relief_and_is_undone_saved_and_reworked() {
    let mut f = Fixture::painting();
    let height = |f: &Fixture| {
        let document = f.layers().document();
        let all = (0, 0, document.width, document.height);
        document.height_region(None, None, all).values
    };
    let raise = |height: f32| PaintCommand::SetMaterial {
        material: PaintMaterial {
            color: false,
            height: Some(height),
            ..default()
        },
    };
    f.command(raise(3.0));
    f.click(500.0);
    f.settle();
    let middle = 32 * 64 + 32;
    assert_eq!(f.at(500.0), [0.0; 4], "color stays");
    assert!((height(&f)[middle] - 0.03).abs() < 1e-6);
    let relief = |f: &Fixture| {
        let map = f.material().normal_map_texture?;
        let images = f.app.world().resource::<Assets<Image>>();
        images.get(&map)?.data.clone()
    };
    let level = relief(&f).unwrap()[..4].to_vec();
    let tilted = |f: &Fixture| {
        relief(f)
            .unwrap()
            .chunks(4)
            .filter(|p| **p != level)
            .count()
    };
    assert!(tilted(&f) > 20, "{}", tilted(&f));
    let mesh = f.app.world().get::<Mesh3d>(f.a).unwrap().0.clone();
    let meshes = f.app.world().resource::<Assets<Mesh>>();
    assert!(
        meshes
            .get(&mesh)
            .unwrap()
            .contains_attribute(Mesh::ATTRIBUTE_TANGENT)
    );

    // Digging with Ctrl held takes the same amount away again.
    f.hold(KeyCode::ControlLeft, true);
    f.click(500.0);
    f.hold(KeyCode::ControlLeft, false);
    f.settle();
    assert!(height(&f).iter().all(|h| h.abs() < 1e-6));
    assert_eq!(tilted(&f), 0);
    f.command(PaintCommand::Undo);
    f.settle();
    let shown = relief(&f).unwrap();
    f.command(PaintCommand::Undo);
    f.settle();
    assert!(f.material().normal_map_texture.is_none());
    f.command(PaintCommand::Redo);
    f.settle();
    assert_eq!(relief(&f).unwrap(), shown);

    let path = f.path.join("height.pentimento.json");
    assert!(f.save(&path), "{:?}", f.errors());
    f.command(raise(-1.0));
    f.click(400.0);
    f.settle();
    assert_ne!(relief(&f).unwrap(), shown);
    assert!(f.open(&path), "{:?}", f.errors());
    f.settle();
    assert_eq!(relief(&f).unwrap(), shown);

    f.app.world_mut().resource_mut::<PaintMode>().active = true;
    f.direct();
    f.command(PaintCommand::UvLayers {
        command: UvLayerCommand::SelectReceiver { mesh_id: 12 },
    });
    let edit = |f: &mut Fixture, edit| {
        f.command(PaintCommand::Operation {
            operation: PaintOperation::Height { edit },
        });
        f.settle();
    };
    edit(&mut f, PaintHeightEdit::Scale { factor: -2.0 });
    assert!((height(&f)[middle] + 0.06).abs() < 1e-6, "{:?}", f.errors());
    let sharp = height(&f);
    edit(&mut f, PaintHeightEdit::Smooth { radius: 3.0 });
    assert!(height(&f)[middle] > sharp[middle] && height(&f)[middle] < 0.0);
    f.command(PaintCommand::Operation {
        operation: PaintOperation::Clear,
    });
    f.settle();
    assert!(height(&f).iter().all(|h| *h == 0.0));
}

#[test]
fn resize_history_preserves_pixels_and_order_across_multiple_sizes() {
    let mut f = Fixture::painting();
    f.click(500.);
    f.settle();
    let original = f.layers().document().clone();
    let resize = |size| PaintCommand::Operation {
        operation: PaintOperation::Resize { size },
    };
    for size in [0, u32::MAX] {
        f.command(resize(size));
        f.settle();
        assert_eq!(f.layers().document(), &original);
    }
    f.command(resize(273));
    f.settle();
    assert_eq!(f.layers().document().width, 273, "{:?}", f.errors());
    let medium = f.layers().document().clone();
    f.command(resize(63));
    f.settle();
    let small = f.layers().document().clone();
    assert_eq!(small.width, 63);
    f.command(PaintCommand::Undo);
    f.settle();
    assert_eq!(f.layers().document(), &medium);
    f.command(PaintCommand::Undo);
    f.settle();
    assert_eq!(f.layers().document(), &original);
    f.command(PaintCommand::Undo);
    f.settle();
    assert_ne!(f.layers().document(), &original);
    for expected in [&original, &medium, &small] {
        f.command(PaintCommand::Redo);
        f.settle();
        assert_eq!(f.layers().document(), expected);
    }
    f.command(PaintCommand::Undo);
    f.settle();
    f.color([0., 0., 1., 1.]);
    f.click(500.);
    f.settle();
    let branch = f.layers().document().clone();
    assert_ne!(branch, medium);
    f.command(PaintCommand::Redo);
    f.settle();
    assert_eq!(f.layers().document(), &branch);
    f.command(PaintCommand::Undo);
    f.settle();
    assert_eq!(f.layers().document(), &medium);
    f.command(PaintCommand::Undo);
    f.settle();
    assert_eq!(f.layers().document(), &original);
}

#[test]
fn resizing_and_exporting_keep_color_and_material() {
    let mut f = Fixture::painting();
    f.command(PaintCommand::SetMaterial {
        material: PaintMaterial {
            height: Some(2.0),
            roughness: Some(0.0),
            ..default()
        },
    });
    f.click(500.0);
    f.settle();
    f.command(PaintCommand::Operation {
        operation: PaintOperation::Resize { size: 512 },
    });
    f.settle();
    assert_eq!(f.layers().document().width, 512, "{:?}", f.errors());
    let middle = 256 * 512 + 256;
    assert_eq!(f.raw()[middle], RED);
    assert_eq!(f.shown_material(middle)[0], 0);
    assert_eq!(f.image().len(), 512 * 512 * 4);

    let folder = f.path.join("textures");
    std::fs::create_dir(&folder).unwrap();
    let export = PaintCommand::ExportImages {
        folder: folder.to_string_lossy().into_owned(),
    };
    f.command(export.clone());
    let told = f.app.world().resource::<PaintMode>().target_notice.clone();
    assert!(told.unwrap().contains("2.000 cm"));
    f.command(export);
    let mut names: Vec<_> = std::fs::read_dir(&folder)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    assert_eq!(
        names,
        [
            "uv12-color-2.png",
            "uv12-color.png",
            "uv12-height-2.png",
            "uv12-height.png",
            "uv12-metalness-2.png",
            "uv12-metalness.png",
            "uv12-normal-2.png",
            "uv12-normal.png",
            "uv12-roughness-2.png",
            "uv12-roughness.png",
        ]
    );
}

/// The square fills its whole texture, so new faces need another layout.
#[cfg(feature = "mesh_editing")]
#[test]
fn paint_follows_the_surface_when_the_object_is_modeled() {
    use pentimento_ipc::{ExtrudeAlong, ModelOperation, ModelingCommand};
    let mut f = Fixture::painting();
    f.click(500.0);
    f.settle();
    f.app.add_plugins(crate::MeshEditModePlugin);
    let entity = f.a;
    let send = |f: &mut Fixture, event| {
        f.app.world_mut().write_message(event);
        f.app.update();
        f.app.update();
    };
    send(&mut f, crate::MeshEditEvent::Enter { entity });
    assert!(!f.app.world().resource::<PaintMode>().active);
    send(&mut f, crate::MeshEditEvent::SelectAll);
    let extrude = ModelOperation::Extrude {
        distance: 0.5,
        along: ExtrudeAlong::Together,
    };
    let command = ModelingCommand::Run(extrude);
    send(&mut f, crate::MeshEditEvent::Command(command));
    send(&mut f, crate::MeshEditEvent::Exit);
    assert!(f.errors().is_empty(), "{:?}", f.errors());
    f.settle();

    let world = f.app.world();
    let handle = &world.get::<Mesh3d>(entity).unwrap().0;
    let mesh = world.resource::<Assets<Mesh>>().get(handle).unwrap();
    let surface = crate::surface_cache::build(mesh).unwrap();
    assert!(painting::unwrap::uvs_are_paintable(&surface, 64, 64));
    let bevy::mesh::VertexAttributeValues::Float32x2(uvs) =
        mesh.attribute(Mesh::ATTRIBUTE_UV_0).unwrap()
    else {
        panic!()
    };
    let positions = mesh.attribute(Mesh::ATTRIBUTE_POSITION).unwrap();
    let positions = positions.as_float3().unwrap();
    let indices: Vec<usize> = mesh.indices().unwrap().iter().collect();
    let pixels = f.raw();
    let color = |x: f32, y: f32| {
        let at = Vec2::new(x, y);
        let uv = indices.as_chunks::<3>().0.iter().find_map(|triangle| {
            let points = triangle.map(|i| Vec3::from(positions[i]));
            if points.iter().any(|p| p.z != 0.5) {
                return None;
            }
            let [a, b, c] = points.map(|p| p.truncate());
            let area = (b - a).perp_dot(c - a);
            let share = [
                (c - b).perp_dot(at - b) / area,
                (a - c).perp_dot(at - c) / area,
                (b - a).perp_dot(at - a) / area,
            ];
            let inside = share.iter().all(|s| *s >= -1e-4);
            let uv = |i: usize| Vec2::from(uvs[triangle[i]]) * share[i];
            inside.then(|| uv(0) + uv(1) + uv(2))
        });
        let texel = (uv.unwrap() * 64.0).as_uvec2();
        pixels[(texel.y * 64 + texel.x) as usize]
    };
    assert_eq!(color(0.0, 0.0), RED);
    assert_eq!(color(0.7, 0.7)[3], 0.0);
}
