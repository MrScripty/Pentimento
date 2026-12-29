//! Painting as a user does it: an ordinary object, both painting routes, one file.
use crate::*;
use bevy::camera::{ComputedCameraValues, RenderTargetInfo, visibility::VisibilityPlugin};
use bevy::input::{ButtonState, InputPlugin, mouse::MouseButtonInput};
use bevy::window::{CursorMoved, PrimaryWindow, WindowEvent};
use pentimento_ipc::{BevyToUi, EditMode, PaintCommand, PaintTarget, ProjectCommand, UiToBevy};

pub(crate) struct Studio {
    pub app: App,
    pub window: Entity,
    pub cube: Entity,
}

impl Studio {
    pub fn new() -> Self {
        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            AssetPlugin::default(),
            InputPlugin,
            TransformPlugin,
            VisibilityPlugin,
        ))
        // Finished commands are only forgotten after a fixed step. Frames that
        // follow real time can outrun it and still see them as pending.
        .insert_resource(bevy::time::TimeUpdateStrategy::ManualDuration(
            std::time::Duration::from_millis(20),
        ))
        .init_asset::<Mesh>()
        .init_asset::<bevy::mesh::skinning::SkinnedMeshInverseBindposes>()
        .init_asset::<Image>()
        .init_asset::<StandardMaterial>()
        .init_resource::<OutboundUiMessages>()
        .init_resource::<FrontendInputBlockState>()
        .init_resource::<crate::project::ProjectState>()
        .add_message::<WindowEvent>()
        .add_message::<CursorMoved>()
        .add_plugins((
            EditModePlugin,
            PaintModePlugin,
            PaintingSystemPlugin,
            MeshPaintModePlugin,
            MeshPaintingSystemPlugin,
            ProjectionModePlugin,
            ProjectionPaintingPlugin,
            CanvasPlanePlugin,
        ));
        #[cfg(feature = "sculpting")]
        app.init_resource::<SculptState>()
            .init_resource::<crate::sculpt_mode::SculptingData>();
        let window = app
            .world_mut()
            .spawn((Window::default(), PrimaryWindow))
            .id();
        app.world_mut().spawn((
            MainCamera,
            OrbitCamera::default(),
            Camera {
                computed: ComputedCameraValues {
                    clip_from_view: Mat4::from_cols_array(&{
                        // Reverse-Z infinite perspective, 45 degrees, square.
                        let f = 1.0 / (std::f32::consts::FRAC_PI_8).tan();
                        [
                            f, 0., 0., 0., 0., f, 0., 0., 0., 0., 0., -1., 0., 0., 0.1, 0.,
                        ]
                    }),
                    target_info: Some(RenderTargetInfo {
                        physical_size: UVec2::splat(1000),
                        scale_factor: 1.,
                    }),
                    ..default()
                },
                ..default()
            },
            Transform::from_xyz(0., 0., 4.).looking_at(Vec3::ZERO, Vec3::Y),
        ));
        let mesh = app
            .world_mut()
            .resource_mut::<Assets<Mesh>>()
            .add(Cuboid::from_length(1.5));
        let material = app
            .world_mut()
            .resource_mut::<Assets<StandardMaterial>>()
            .add(StandardMaterial::default());
        // Nothing prepares this object for painting in advance.
        let cube = app
            .world_mut()
            .spawn((
                Name::new("Cube"),
                Selectable { id: "cube".into() },
                Mesh3d(mesh),
                MeshMaterial3d(material),
                Transform::default(),
                Visibility::Visible,
            ))
            .id();
        app.update();
        Self { app, window, cube }
    }
    pub fn send(&mut self, command: UiToBevy) {
        assert!(dispatch_brush_ui_command(self.app.world_mut(), &command));
    }
    /// Send a command that must not be refused.
    pub fn paint(&mut self, command: PaintCommand) {
        let name = format!("{command:?}");
        assert_eq!(self.refusal(command), None, "{name}");
    }
    /// Send a command. Returns why it was refused, if it was.
    pub fn refusal(&mut self, command: PaintCommand) -> Option<String> {
        self.app
            .world_mut()
            .resource_mut::<OutboundUiMessages>()
            .drain();
        self.send(UiToBevy::PaintCommand(command));
        let messages = &self.app.world().resource::<OutboundUiMessages>().messages;
        messages.iter().find_map(|m| match m {
            BevyToUi::Error { message, .. } => Some(message.clone()),
            _ => None,
        })
    }
    pub fn settle(&mut self) {
        for _ in 0..4 {
            self.app.update();
        }
    }
    pub fn events(&mut self, events: Vec<WindowEvent>) {
        for event in events {
            match &event {
                WindowEvent::CursorMoved(e) => {
                    self.app
                        .world_mut()
                        .get_mut::<Window>(e.window)
                        .unwrap()
                        .set_cursor_position(Some(e.position));
                    self.app.world_mut().write_message(e.clone());
                }
                WindowEvent::MouseButtonInput(e) => {
                    self.app.world_mut().write_message(*e);
                }
                _ => {}
            }
            self.app.world_mut().write_message(event);
        }
        self.app.update();
    }
    pub fn drag(&mut self, y: f32) {
        self.drag_through(y, &[450., 500., 550.]);
    }
    /// Press at the first position, move through the others, then release.
    pub fn drag_through(&mut self, y: f32, positions: &[f32]) {
        let window = self.window;
        let at = |x: f32| {
            WindowEvent::CursorMoved(CursorMoved {
                window,
                position: Vec2::new(x, y),
                delta: None,
            })
        };
        let button = |state| {
            WindowEvent::MouseButtonInput(MouseButtonInput {
                button: MouseButton::Left,
                state,
                window,
            })
        };
        let mut events = vec![at(positions[0]), button(ButtonState::Pressed)];
        events.extend(positions[1..].iter().map(|x| at(*x)));
        events.push(button(ButtonState::Released));
        self.events(events);
        self.settle();
    }
    pub fn succeeded(&mut self, command: ProjectCommand) -> Result<(), String> {
        self.send(UiToBevy::ProjectCommand(command));
        crate::project::wait_for_project_operation(self.app.world_mut());
        self.app
            .world()
            .resource::<OutboundUiMessages>()
            .messages
            .iter()
            .rev()
            .find_map(|m| match m {
                BevyToUi::ProjectOperationFinished {
                    success, message, ..
                } => Some(if *success {
                    Ok(())
                } else {
                    Err(message.clone())
                }),
                _ => None,
            })
            .unwrap()
    }
    /// Displayed sRGB color at a point of the cube.
    pub fn color_at(&mut self, point: Vec3) -> [u8; 4] {
        let world = self.app.world_mut();
        let mesh = world.get::<Mesh3d>(self.cube).unwrap().0.id();
        let surface = world.resource_scope(|world, mut cache: Mut<SurfaceCache>| {
            cache
                .surface(&world.resource_ref::<Assets<Mesh>>(), mesh)
                .unwrap()
        });
        let hit = surface
            .closest_point(point, Mat3::IDENTITY, f32::INFINITY)
            .unwrap();
        let uv = surface.face_uvs(hit.face).unwrap();
        let uv = uv[0] * hit.barycentric.x + uv[1] * hit.barycentric.y + uv[2] * hit.barycentric.z;
        let material = &world
            .get::<MeshMaterial3d<StandardMaterial>>(self.cube)
            .unwrap()
            .0;
        let material = world
            .resource::<Assets<StandardMaterial>>()
            .get(material)
            .unwrap();
        let Some(image) = &material.base_color_texture else {
            return material.base_color.to_srgba().to_u8_array();
        };
        let image = world.resource::<Assets<Image>>().get(image).unwrap();
        let size = image.texture_descriptor.size;
        let x = ((uv.x * size.width as f32) as u32).min(size.width - 1);
        let y = ((uv.y * size.height as f32) as u32).min(size.height - 1);
        let at = (y * size.width + x) as usize * 4;
        image.data.as_ref().unwrap()[at..at + 4].try_into().unwrap()
    }
}

const SIDES: [Vec3; 5] = [Vec3::X, Vec3::NEG_X, Vec3::Y, Vec3::NEG_Y, Vec3::NEG_Z];
const WHITE: [u8; 4] = [255; 4];

#[test]
fn first_press_on_entering_paint_belongs_to_the_initial_receiver() {
    for admitted in [false, true] {
        let mut s = Studio::new();
        s.send(UiToBevy::SetEditMode {
            mode: EditMode::Paint,
        });
        let window = s.window;
        let button = |state| {
            WindowEvent::MouseButtonInput(MouseButtonInput {
                button: MouseButton::Left,
                state,
                window,
            })
        };
        let events = vec![
            WindowEvent::CursorMoved(CursorMoved {
                window,
                position: Vec2::splat(500.),
                delta: None,
            }),
            button(ButtonState::Pressed),
            button(ButtonState::Released),
        ];
        if admitted {
            let mut input = FrontendScenePointerInput::default();
            input.publish(window, events.clone());
            s.app.insert_resource(input);
        }
        s.events(events);
        let mode = s.app.world().resource::<PaintMode>();
        assert!(mode.active);
        assert_eq!(mode.target, PaintTarget::DirectUv);
        if admitted {
            // Explicit target changes still cannot divert an admitted gesture.
            assert!(
                s.refusal(PaintCommand::SetTarget {
                    target: PaintTarget::Canvas
                })
                .is_some()
            );
            s.app
                .world_mut()
                .resource_mut::<FrontendScenePointerInput>()
                .begin_frame();
        }
        s.settle();
        let center = Vec3::new(0., 0., 0.75);
        assert_eq!(s.color_at(center), [0, 0, 0, 255], "admitted={admitted}");
        let cube = s.cube;
        assert!(undo_mesh_paint(s.app.world_mut(), cube));
        s.settle();
        assert_eq!(s.color_at(center), WHITE);
        assert!(!undo_mesh_paint(s.app.world_mut(), cube));
    }
}

#[test]
fn an_ordinary_object_is_painted_directly_and_through_a_canvas_and_saved() {
    let mut s = Studio::new();
    s.send(UiToBevy::SetEditMode {
        mode: EditMode::Paint,
    });
    s.settle();
    let mode = s.app.world().resource::<PaintMode>();
    assert!(mode.active);
    assert_eq!(mode.target, PaintTarget::DirectUv, "no canvas is needed");

    // A red stroke across the middle of the front, straight onto the cube.
    s.paint(PaintCommand::SetBrushSize { size: 20. });
    s.paint(PaintCommand::SetBrushHardness { hardness: 1. });
    s.paint(PaintCommand::SetBrushOpacity { opacity: 1. });
    s.paint(PaintCommand::SetBrushColor {
        color: [1., 0., 0., 1.],
    });
    s.drag(500.);
    let middle = Vec3::new(0., 0., 0.75);
    assert_eq!(s.color_at(middle), [255, 0, 0, 255]);
    for side in SIDES {
        assert_eq!(s.color_at(side * 0.75), WHITE, "{side} shares no paint");
    }

    // The canvas route opens its own canvas; cover its upper half in blue.
    s.paint(PaintCommand::SetTarget {
        target: PaintTarget::Canvas,
    });
    s.settle();
    let brush = crate::direct_uv_tool::brush(s.app.world()).unwrap();
    assert_eq!(
        brush.brush_color,
        [1., 0., 0., 1.],
        "one color, both routes"
    );
    assert_ne!(
        brush.brush_preset.max_size, 20.,
        "canvas pixels and centimetres stay apart"
    );
    let canvas = s
        .app
        .world()
        .resource::<ActiveCanvasPlane>()
        .entity
        .expect("choosing Canvas creates one");
    s.app
        .world_mut()
        .entity_mut(canvas)
        .insert(Transform::from_xyz(0., 0., 1.5));
    let plane = s.app.world().get::<CanvasPlane>(canvas).unwrap();
    let (id, width, height) = (plane.plane_id, plane.width, plane.height);
    {
        let mut painting = s.app.world_mut().resource_mut::<PaintingResource>();
        let pipeline = painting.get_pipeline_mut(id).unwrap();
        let layer = pipeline.layers.active_layer_mut().unwrap();
        let pixels = layer.surface.surface_mut().pixels_mut();
        pixels[..(width * height) as usize * 9 / 20].fill([0., 0., 1., 1.]);
    }
    s.settle();
    s.paint(PaintCommand::ProjectToScene);
    s.settle();
    let upper = Vec3::new(0., 0.4, 0.75);
    assert_eq!(s.color_at(upper), [0, 0, 255, 255]);
    assert_eq!(
        s.color_at(middle),
        [255, 0, 0, 255],
        "projection keeps direct paint"
    );
    // Our own projection is not an outside change to warn about.
    let status = crate::direct_uv_tool::status(s.app.world_mut());
    assert_eq!(status.notice, None);
    assert!(!status.uv_layers.unwrap().conflicted);
    assert_eq!(s.color_at(Vec3::NEG_Z * 0.75), WHITE);

    // One file holds both.
    let path = std::env::temp_dir().join(format!(
        "pentimento-workflow-{}.pentimento.json",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&path);
    let name = path.to_string_lossy().into_owned();
    s.succeeded(ProjectCommand::Save { path: name.clone() })
        .unwrap();
    assert!(std::fs::metadata(&path).unwrap().len() < 16 * 1024 * 1024);
    s.settle();
    assert_eq!(s.color_at(middle), [255, 0, 0, 255]);
    assert_eq!(s.color_at(upper), [0, 0, 255, 255]);

    // Direct strokes continue over the projected paint, and undo returns it.
    s.paint(PaintCommand::SetTarget {
        target: PaintTarget::DirectUv,
    });
    s.settle();
    s.paint(PaintCommand::SetBrushColor {
        color: [0., 1., 0., 1.],
    });
    s.drag(500. - 0.4 / 3.25 / (std::f32::consts::FRAC_PI_8).tan() * 500.);
    assert_eq!(s.color_at(upper), [0, 255, 0, 255]);
    assert_eq!(s.color_at(middle), [255, 0, 0, 255]);
    s.paint(PaintCommand::Undo);
    s.settle();
    assert_eq!(s.color_at(upper), [0, 0, 255, 255]);

    s.succeeded(ProjectCommand::Open { path: name }).unwrap();
    s.cube = {
        let world = s.app.world_mut();
        let mut names = world.query::<(Entity, &Name)>();
        names
            .iter(world)
            .find(|(_, n)| n.as_str() == "Cube")
            .unwrap()
            .0
    };
    s.settle();
    assert_eq!(s.color_at(middle), [255, 0, 0, 255]);
    assert_eq!(s.color_at(upper), [0, 0, 255, 255]);
    for side in SIDES {
        assert_eq!(s.color_at(side * 0.75), WHITE);
    }
    std::fs::remove_file(&path).unwrap();
    let _ = std::fs::remove_file(path.with_file_name(format!(
        ".{}.lock",
        path.file_name().unwrap().to_string_lossy()
    )));
}

#[test]
fn projection_first_then_direct_paint_keeps_both() {
    let mut s = Studio::new();
    s.send(UiToBevy::SetEditMode {
        mode: EditMode::Paint,
    });
    s.settle();
    s.paint(PaintCommand::SetTarget {
        target: PaintTarget::Canvas,
    });
    s.settle();
    let canvas = s
        .app
        .world()
        .resource::<ActiveCanvasPlane>()
        .entity
        .unwrap();
    s.app
        .world_mut()
        .entity_mut(canvas)
        .insert(Transform::from_xyz(0., 0., 1.5));
    let id = s.app.world().get::<CanvasPlane>(canvas).unwrap().plane_id;
    {
        let mut painting = s.app.world_mut().resource_mut::<PaintingResource>();
        let layers = &mut painting.get_pipeline_mut(id).unwrap().layers;
        let layer = layers.active_layer_mut().unwrap();
        layer.surface.surface_mut().clear([0., 0., 1., 1.]);
    }
    s.settle();
    s.paint(PaintCommand::ProjectToScene);
    s.settle();
    let middle = Vec3::new(0., 0., 0.75);
    let upper = Vec3::new(0., 0.4, 0.75);
    assert_eq!(s.color_at(middle), [0, 0, 255, 255]);
    for side in SIDES {
        assert_eq!(
            s.color_at(side * 0.75),
            WHITE,
            "{side} is hidden from the canvas"
        );
    }
    s.paint(PaintCommand::SetTarget {
        target: PaintTarget::DirectUv,
    });
    s.settle();
    s.paint(PaintCommand::SetBrushSize { size: 20. });
    s.paint(PaintCommand::SetBrushHardness { hardness: 1. });
    s.paint(PaintCommand::SetBrushOpacity { opacity: 1. });
    s.paint(PaintCommand::SetBrushColor {
        color: [1., 0., 0., 1.],
    });
    s.drag(500.);
    assert_eq!(s.color_at(middle), [255, 0, 0, 255]);
    assert_eq!(s.color_at(upper), [0, 0, 255, 255]);
}

/// Objects get layers at their first 3D stroke. A canvas in front of several must
/// still paint them all, not only the one painted last.
#[test]
fn a_canvas_paints_every_object_it_covers() {
    let mut s = Studio::new();
    let cube = s.cube;
    let mut beside = |x: f32| {
        let world = s.app.world_mut();
        let mesh = world
            .resource_mut::<Assets<Mesh>>()
            .add(Cuboid::from_length(0.4));
        let material = world
            .resource_mut::<Assets<StandardMaterial>>()
            .add(StandardMaterial::default());
        world
            .spawn((
                Selectable {
                    id: format!("beside {x}"),
                },
                Mesh3d(mesh),
                MeshMaterial3d(material),
                Transform::from_xyz(x, 0., 0.),
                Visibility::Visible,
            ))
            .id()
    };
    let (painted, untouched) = (beside(1.2), beside(-1.2));
    let wall = {
        let world = s.app.world_mut();
        let mesh = world
            .resource_mut::<Assets<Mesh>>()
            .add(Cuboid::new(10., 10., 0.1));
        let material = world
            .resource_mut::<Assets<StandardMaterial>>()
            .add(StandardMaterial::default());
        world
            .spawn((
                Mesh3d(mesh),
                MeshMaterial3d(material),
                Transform::from_xyz(0., 0., -2.),
                Visibility::Visible,
            ))
            .id()
    };
    s.settle();
    s.send(UiToBevy::SetEditMode {
        mode: EditMode::Paint,
    });
    s.settle();
    s.paint(PaintCommand::SetBrushSize { size: 10. });
    s.paint(PaintCommand::SetBrushHardness { hardness: 1. });
    s.paint(PaintCommand::SetBrushOpacity { opacity: 1. });
    s.paint(PaintCommand::SetBrushColor {
        color: [1., 0., 0., 1.],
    });
    s.drag(500.);
    s.drag_through(500., &[875., 881., 887.]);
    assert_eq!(s.color_at(Vec3::Z * 0.75), [255, 0, 0, 255]);
    s.cube = painted;
    assert_eq!(s.color_at(Vec3::Z * 0.2), [255, 0, 0, 255]);

    s.paint(PaintCommand::SetTarget {
        target: PaintTarget::Canvas,
    });
    s.settle();
    let canvas = s
        .app
        .world()
        .resource::<ActiveCanvasPlane>()
        .entity
        .unwrap();
    s.app
        .world_mut()
        .entity_mut(canvas)
        .insert(Transform::from_xyz(0., 0., 1.5));
    let id = s.app.world().get::<CanvasPlane>(canvas).unwrap().plane_id;
    {
        let mut painting = s.app.world_mut().resource_mut::<PaintingResource>();
        let layers = &mut painting.get_pipeline_mut(id).unwrap().layers;
        let layer = layers.active_layer_mut().unwrap();
        layer.surface.surface_mut().clear([0., 0., 1., 1.]);
    }
    s.settle();
    s.paint(PaintCommand::ProjectToScene);
    s.settle();
    for (name, object, front) in [
        ("first", cube, 0.75),
        ("last painted", painted, 0.2),
        ("not painted yet", untouched, 0.2),
    ] {
        s.cube = object;
        assert_eq!(s.color_at(Vec3::Z * front), [0, 0, 255, 255], "{name}");
        assert_eq!(s.color_at(Vec3::NEG_Z * front), WHITE, "{name}");
    }
    s.cube = wall;
    assert_eq!(s.color_at(Vec3::new(0., 1.5, 0.05)), WHITE, "scenery");
}

#[test]
fn returning_to_the_canvas_returns_to_its_view() {
    let mut s = Studio::new();
    s.send(UiToBevy::SetEditMode {
        mode: EditMode::Paint,
    });
    s.settle();
    let to = |s: &mut Studio, target| {
        s.paint(PaintCommand::SetTarget { target });
        s.settle();
    };
    let orbit = |s: &mut Studio| {
        let world = s.app.world_mut();
        let camera = world.query::<&OrbitCamera>().single(world).unwrap();
        (camera.calculate_position(), camera.target, camera.distance)
    };
    let turn = |s: &mut Studio| {
        let world = s.app.world_mut();
        let mut camera = world.query::<&mut OrbitCamera>().single_mut(world).unwrap();
        camera.yaw += 1.2;
        camera.pitch = 0.3;
        camera.distance += 2.0;
    };
    to(&mut s, PaintTarget::Canvas);
    let canvas = s.app.world().resource::<ActiveCanvasPlane>().entity;
    let plane = s.app.world().get::<CanvasPlane>(canvas.unwrap()).unwrap();
    let view = plane.paint_camera_pos.unwrap();
    let center = plane.paint_camera_target.unwrap();
    for _ in 0..2 {
        to(&mut s, PaintTarget::DirectUv);
        assert!(!s.app.world().resource::<ActiveCanvasPlane>().camera_locked);
        turn(&mut s);
        to(&mut s, PaintTarget::Canvas);
        let (position, target, distance) = orbit(&mut s);
        assert!(position.distance(view) < 1e-3);
        let ahead = (target - view).normalize();
        assert!(ahead.dot((center - view).normalize()) > 0.99999);
        assert!(distance > center.distance(view), "turns about the objects");
        let active = s.app.world().resource::<ActiveCanvasPlane>();
        assert!(active.camera_locked && active.entity == canvas);
    }
}

#[test]
fn paint_mode_opens_ready_to_use_every_time() {
    let mut s = Studio::new();
    for visit in 1..=3 {
        s.send(UiToBevy::SetEditMode {
            mode: EditMode::Paint,
        });
        s.settle();
        assert_eq!(
            s.app.world().resource::<PaintMode>().target,
            PaintTarget::DirectUv,
            "visit {visit}"
        );
        s.send(UiToBevy::SetEditMode {
            mode: EditMode::None,
        });
        s.settle();
        assert!(!s.app.world().resource::<PaintMode>().active);
    }
}

#[test]
fn paint_mode_starts_with_an_object_that_was_selected_since() {
    let mut s = Studio::new();
    let mode = |s: &mut Studio, mode| {
        s.send(UiToBevy::SetEditMode { mode });
        s.settle();
    };
    let target = |s: &Studio| s.app.world().resource::<PaintMode>().direct_target;
    let cube = s.cube;
    let copied = |s: &Studio| {
        let object = s.app.world().entity(cube);
        let mesh = object.get::<Mesh3d>().unwrap().clone();
        (mesh, Selectable { id: "other".into() })
    };
    let (mesh, name) = copied(&s);
    let material = s
        .app
        .world_mut()
        .resource_mut::<Assets<StandardMaterial>>()
        .add(StandardMaterial::default());
    let world = s.app.world_mut();
    let other = world
        .spawn((
            mesh,
            name,
            MeshMaterial3d(material),
            Transform::from_xyz(3., 0., 0.),
        ))
        .id();
    world.entity_mut(cube).insert(Selected);
    mode(&mut s, EditMode::Paint);
    assert_eq!(target(&s), Some(cube));
    mode(&mut s, EditMode::None);
    s.app.world_mut().entity_mut(cube).remove::<Selected>();
    s.app.world_mut().entity_mut(other).insert(Selected);
    mode(&mut s, EditMode::Paint);
    assert_eq!(target(&s), Some(other));
    // Painting something else needs no selection, and is where work goes on.
    s.app.world_mut().resource_mut::<PaintMode>().direct_target = Some(cube);
    mode(&mut s, EditMode::None);
    mode(&mut s, EditMode::Paint);
    assert_eq!(target(&s), Some(cube));
}

#[test]
fn a_press_beside_an_object_paints_from_its_edge_as_one_stroke() {
    let mut s = Studio::new();
    s.send(UiToBevy::SetEditMode {
        mode: EditMode::Paint,
    });
    s.settle();
    s.paint(PaintCommand::SetBrushSize { size: 20. });
    s.paint(PaintCommand::SetBrushHardness { hardness: 1. });
    s.paint(PaintCommand::SetBrushOpacity { opacity: 1. });
    s.paint(PaintCommand::SetBrushColor {
        color: [1., 0., 0., 1.],
    });
    // Nothing is reached, so nothing is painted and no stroke is left open.
    s.drag_through(500., &[20., 60., 100.]);
    assert_eq!(s.color_at(Vec3::new(0., 0., 0.75)), WHITE);
    // The front spans about 221 to 779 pixels. One fast move crosses all of it.
    s.drag_through(500., &[100., 900.]);
    for x in [-0.73, 0., 0.73] {
        assert_eq!(
            s.color_at(Vec3::new(x, 0., 0.75)),
            [255, 0, 0, 255],
            "{x} is on the path"
        );
    }
    let id = s.app.world().get::<PaintableMesh>(s.cube).unwrap().mesh_id;
    let painted = s.app.world().resource::<MeshPaintingResource>();
    assert!(!painted.has_active_stroke());
    assert_eq!(painted.undo_count(id), 1);
}

#[test]
fn a_press_on_the_floor_paints_the_object_the_drag_reaches() {
    let mut s = Studio::new();
    let floor = s
        .app
        .world_mut()
        .resource_mut::<Assets<Mesh>>()
        .add(Cuboid::new(50., 50., 0.1));
    let material = s
        .app
        .world_mut()
        .resource_mut::<Assets<StandardMaterial>>()
        .add(StandardMaterial::default());
    // Scenery is not selectable and cannot be painted.
    s.app.world_mut().spawn((
        Mesh3d(floor),
        MeshMaterial3d(material),
        Transform::from_xyz(0., 0., -2.),
        Visibility::Visible,
    ));
    s.send(UiToBevy::SetEditMode {
        mode: EditMode::Paint,
    });
    s.settle();
    s.paint(PaintCommand::SetBrushColor {
        color: [1., 0., 0., 1.],
    });
    // Pointer events arrive over several frames.
    let window = s.window;
    let at = |x: f32| {
        WindowEvent::CursorMoved(CursorMoved {
            window,
            position: Vec2::new(x, 500.),
            delta: None,
        })
    };
    let button = |state| {
        WindowEvent::MouseButtonInput(MouseButtonInput {
            button: MouseButton::Left,
            state,
            window,
        })
    };
    s.events(vec![at(60.), button(ButtonState::Pressed)]);
    let notice = |s: &Studio| s.app.world().resource::<PaintMode>().target_notice.clone();
    assert_eq!(notice(&s), None, "the drag may still reach an object");
    for x in [120., 300., 500.] {
        s.events(vec![at(x)]);
        s.app.update();
    }
    s.events(vec![button(ButtonState::Released)]);
    s.settle();
    assert_eq!(s.color_at(Vec3::new(0., 0., 0.75)), [255, 0, 0, 255]);
    assert_eq!(notice(&s), None);
    // A press that stays on the scenery explains why nothing happens.
    s.events(vec![at(60.), button(ButtonState::Pressed)]);
    s.events(vec![button(ButtonState::Released)]);
    s.settle();
    assert!(notice(&s).unwrap().contains("scene setup"));
}

mod with_live_layers {
    use super::*;
    use pentimento_ipc::{LiveLayerCommand, LiveLayerState, ModelCommand, UvLayerCommand};
    use serde_json::json;

    const RED: [u8; 4] = [255, 0, 0, 255];
    const BLUE: [u8; 4] = [0, 0, 255, 255];
    const MIDDLE: Vec3 = Vec3::new(0., 0., 0.75);
    const TOP: Vec3 = Vec3::new(0., 0.75, 0.);
    const BOTTOM: Vec3 = Vec3::new(0., -0.75, 0.);

    /// A cube with a red stroke across the middle of its front.
    fn painted() -> Studio {
        let mut s = Studio::new();
        #[cfg(feature = "sculpting")]
        crate::sculpt_mode::headless(&mut s.app);
        s.send(UiToBevy::SetEditMode {
            mode: EditMode::Paint,
        });
        s.settle();
        s.paint(PaintCommand::SetBrushSize { size: 20. });
        s.paint(PaintCommand::SetBrushHardness { hardness: 1. });
        color(&mut s, [1., 0., 0., 1.]);
        s.drag(500.);
        s
    }
    fn color(s: &mut Studio, color: [f32; 4]) {
        s.paint(PaintCommand::SetBrushColor { color });
    }
    fn layers(s: &mut Studio, command: UvLayerCommand) {
        s.paint(PaintCommand::UvLayers { command });
    }
    fn live(s: &mut Studio, command: LiveLayerCommand) {
        layers(s, UvLayerCommand::Live { command });
    }
    fn object(s: &Studio) -> u32 {
        s.app.world().get::<PaintableMesh>(s.cube).unwrap().mesh_id
    }
    fn document(s: &Studio) -> painting::uv_layers::UvLayersDocument {
        let paint = s.app.world().resource::<MeshPaintingResource>();
        paint.uv_layers(object(s)).unwrap().document().clone()
    }
    /// Run until every live layer shows what is set, with a bound on the time.
    fn finish(s: &mut Studio) {
        let started = std::time::Instant::now();
        while {
            s.app.update();
            crate::live_layers::settled(s.app.world(), object(s), |_, _| true).is_err()
        } {
            assert!(started.elapsed().as_secs() < 60, "a live layer hangs");
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        s.settle();
    }
    /// What interfaces were told last.
    fn told(s: &Studio) -> Option<LiveLayerState> {
        let messages = &s.app.world().resource::<OutboundUiMessages>().messages;
        let mut told = messages.iter().rev().filter_map(|m| match m {
            BevyToUi::LiveLayerChanged { layer } => Some(layer.clone()),
            _ => None,
        });
        told.next().flatten()
    }
    /// Add a material layer and make it plain blue. Returns its number.
    fn blue(s: &mut Studio) -> u32 {
        let material = "wood".into();
        live(s, LiveLayerCommand::CreateMaterial { material });
        let layer_id = document(s).active_layer;
        set_blue(s, layer_id);
        layer_id
    }
    fn set_blue(s: &mut Studio, layer_id: u32) {
        let graph = json!({ "nodes": [
            { "id": 1, "kind": "Material", "values": { "color": [0.0, 0.0, 1.0] }, "at": [0.0, 0.0] },
        ], "links": [] });
        let (edit, run) = (7, 0);
        let command = LiveLayerCommand::SetGraph {
            layer_id,
            graph,
            edit,
            run,
        };
        live(s, command);
    }
    fn masks(s: &mut Studio, layer_id: u32, masks: serde_json::Value) {
        let (edit, run) = (8, 0);
        let command = LiveLayerCommand::SetMasks {
            layer_id,
            masks,
            edit,
            run,
        };
        live(s, command);
    }
    fn step(s: &mut Studio, command: UvLayerCommand) {
        layers(s, command);
        finish(s);
    }

    #[test]
    fn a_material_covers_the_object_follows_its_settings_and_undoes() {
        let mut s = painted();
        let material = "wood".into();
        live(&mut s, LiveLayerCommand::CreateMaterial { material });
        s.app.update();
        assert!(told(&s).unwrap().working);
        finish(&mut s);
        let wood = s.color_at(MIDDLE);
        assert!(wood != RED && wood != WHITE, "{wood:?}");
        for side in SIDES {
            assert_ne!(s.color_at(side * 0.75), WHITE, "{side}");
        }

        let layer_id = document(&s).active_layer;
        set_blue(&mut s, layer_id);
        finish(&mut s);
        assert_eq!([MIDDLE, TOP].map(|p| s.color_at(p)), [BLUE; 2]);
        let state = told(&s).unwrap();
        assert_eq!(
            (state.layer_id, state.edit, state.working),
            (layer_id, 7, false)
        );
        assert_eq!(state.graph.unwrap()["nodes"][0]["kind"], "Material");
        step(&mut s, UvLayerCommand::Undo);
        assert_eq!(s.color_at(MIDDLE), wood);
        step(&mut s, UvLayerCommand::Redo);
        assert_eq!(s.color_at(MIDDLE), BLUE);

        // Paint stays what it was, below the material.
        layers(&mut s, UvLayerCommand::Delete { layer_id });
        s.settle();
        assert_eq!([MIDDLE, TOP].map(|p| s.color_at(p)), [RED, WHITE]);
        assert_eq!(told(&s), None);
    }

    /// Show the cube in another pose, as the timeline does.
    #[cfg(feature = "atmosphere")]
    fn pose(s: &mut Studio, seconds: Option<f32>) {
        use crate::animation::{Animation, Cursor};
        let (world, cube) = (s.app.world_mut(), s.cube);
        let mut animation = world.get::<Animation>(cube).unwrap().clone();
        animation.cursor = seconds.map(|seconds| Cursor {
            clip: "Stretch".into(),
            seconds,
        });
        let mesh = world.get::<Mesh3d>(cube).unwrap().0.id();
        let mut meshes = world.resource_mut::<Assets<Mesh>>();
        let shown = meshes.get(mesh).unwrap();
        let mut shown = crate::project_assets::MeshDocument::capture(shown).unwrap();
        shown.pose(&animation).unwrap();
        let mut asset = meshes.get_mut(mesh).unwrap();
        *asset = shown.restore();
        drop(asset);
        world.entity_mut(cube).insert(animation);
    }

    #[cfg(feature = "atmosphere")]
    #[test]
    fn a_material_stays_where_it_is_on_a_surface_that_a_pose_moves() {
        use crate::animation::{Animation, Clip, Interpolation, Rig, ShapeKey, Target, Track};
        let colors = |s: &Studio| {
            let document = document(s);
            let live = document.layers.last().unwrap();
            assert!(live.live.is_some());
            (live.pixels.clone(), live.height.clone())
        };
        let add = |s: &mut Studio| {
            let material = "bricks".into();
            live(s, LiveLayerCommand::CreateMaterial { material });
            finish(s);
        };
        let mut s = painted();
        add(&mut s);
        let still = colors(&s);

        let world = s.app.world_mut();
        let mesh = &world.get::<Mesh3d>(s.cube).unwrap().0;
        let mesh = world.resource::<Assets<Mesh>>().get(mesh).unwrap();
        let mesh = crate::project_assets::MeshDocument::capture(mesh).unwrap();
        let bind = mesh.positions;
        // The upper half moves up and to the side.
        let moves = |p: &[f32; 3]| if p[1] > 0. { [1.3, 0.8, 0.] } else { [0.; 3] };
        let rig = Rig {
            shapes: vec![ShapeKey {
                name: "Stretch".into(),
                deltas: bind.iter().map(moves).collect(),
                normals: Vec::new(),
            }],
            clips: vec![Clip {
                name: "Stretch".into(),
                tracks: vec![Track {
                    target: Target::Weights,
                    times: vec![0., 1.],
                    values: vec![0., 1.],
                    interpolation: Interpolation::Linear,
                }],
            }],
            ..default()
        };
        world.entity_mut(s.cube).insert(Animation {
            rig,
            cursor: None,
            bind: bind.clone(),
            normals: None,
        });
        finish(&mut s);
        assert!(colors(&s) == still);

        // Playback and a rest after it leave the layer alone.
        let mut messages = s.app.world_mut().resource_mut::<OutboundUiMessages>();
        messages.drain();
        for step in 1..=10 {
            pose(&mut s, Some(step as f32 / 10.));
            s.app.update();
        }
        finish(&mut s);
        for _ in 0..30 {
            s.app.update();
        }
        let mesh = &s.app.world().get::<Mesh3d>(s.cube).unwrap().0;
        let mesh = s.app.world().resource::<Assets<Mesh>>().get(mesh).unwrap();
        let mesh = crate::project_assets::MeshDocument::capture(mesh).unwrap();
        assert_ne!(mesh.positions, bind);
        assert!(told(&s).is_none(), "nothing was worked out again");
        assert!(colors(&s) == still);

        // One that is made in a pose lies as if it had been made at rest.
        let layer_id = document(&s).active_layer;
        layers(&mut s, UvLayerCommand::Delete { layer_id });
        s.settle();
        add(&mut s);
        assert!(colors(&s) == still);
        pose(&mut s, None);
        finish(&mut s);
        assert!(colors(&s) == still);
    }

    #[test]
    fn a_material_shows_its_height_and_gloss_until_it_is_deleted() {
        let mut s = painted();
        let material = "bricks".into();
        live(&mut s, LiveLayerCommand::CreateMaterial { material });
        finish(&mut s);
        let shown = |s: &Studio| {
            let world = s.app.world();
            let relief = world.get::<crate::painted_relief::PaintedRelief>(s.cube);
            let gloss = world.get::<crate::material_paint::PaintedMaterial>(s.cube);
            [
                relief.is_some_and(|r| r.bound),
                gloss.is_some_and(|g| g.bound),
            ]
        };
        assert_eq!(shown(&s), [true; 2]);
        let document = document(&s);
        let layer = document.layers.last().unwrap();
        // The joints are a centimetre deep at most.
        let height = layer.height.as_ref().unwrap();
        let deepest = height.iter().fold(0.0f32, |most, h| most.max(h.abs()));
        assert!(deepest > 0.001 && deepest <= 0.0101, "{deepest}");
        let layer_id = layer.meta.id;
        layers(&mut s, UvLayerCommand::Delete { layer_id });
        s.settle();
        assert_eq!(shown(&s), [false; 2]);
    }

    #[test]
    fn a_refused_graph_changes_nothing_and_its_number_comes_back() {
        let mut s = painted();
        let layer_id = blue(&mut s);
        finish(&mut s);
        let before = document(&s);
        let circle = json!({ "nodes": [
            { "id": 1, "kind": "Material", "at": [0.0, 0.0] },
            { "id": 2, "kind": "Mix", "at": [0.0, 0.0] },
        ], "links": [
            { "from": 2, "output": "color", "to": 2, "input": "below" },
        ] });
        s.app
            .world_mut()
            .resource_mut::<OutboundUiMessages>()
            .drain();
        for graph in [circle, json!({ "nodes": 3 }), json!(null)] {
            let command = LiveLayerCommand::SetGraph {
                layer_id,
                graph,
                edit: 99,
                run: 0,
            };
            let command = UvLayerCommand::Live { command };
            s.send(UiToBevy::PaintCommand(PaintCommand::UvLayers { command }));
        }
        s.settle();
        let messages = &s.app.world().resource::<OutboundUiMessages>().messages;
        let errors = messages
            .iter()
            .filter(|m| matches!(m, BevyToUi::Error { .. }));
        assert_eq!(errors.count(), 3);
        assert_eq!(told(&s).unwrap().edit, 99);
        assert!(document(&s) == before);
    }

    #[test]
    fn a_live_mask_follows_the_object_when_it_turns() {
        let mut s = painted();
        let layer_id = blue(&mut s);
        masks(&mut s, layer_id, json!([{ "id": 1, "kind": "Facing" }]));
        finish(&mut s);
        assert_eq!([TOP, BOTTOM].map(|p| s.color_at(p)), [BLUE, WHITE]);
        let turned = Transform::from_rotation(Quat::from_rotation_x(std::f32::consts::PI));
        s.app.world_mut().entity_mut(s.cube).insert(turned);
        s.app.update();
        finish(&mut s);
        assert_eq!([TOP, BOTTOM].map(|p| s.color_at(p)), [WHITE, BLUE]);
    }

    #[test]
    fn painting_a_mask_shows_during_the_stroke_and_stays() {
        let mut s = painted();
        let layer_id = blue(&mut s);
        // The painted mask itself decides, turned around: black shows the material.
        let values = json!({ "invert": true });
        let painted = json!([{ "id": 1, "kind": "Painted", "values": values }]);
        masks(&mut s, layer_id, painted);
        layers(&mut s, UvLayerCommand::AddMask { layer_id });
        finish(&mut s);
        assert_eq!([MIDDLE, TOP].map(|p| s.color_at(p)), [RED, WHITE]);

        color(&mut s, [0., 0., 0., 1.]);
        let window = s.window;
        let at = |x: f32| {
            WindowEvent::CursorMoved(CursorMoved {
                window,
                position: Vec2::new(x, 500.),
                delta: None,
            })
        };
        let button = |state| {
            WindowEvent::MouseButtonInput(MouseButtonInput {
                button: MouseButton::Left,
                state,
                window,
            })
        };
        s.events(vec![at(450.), button(ButtonState::Pressed)]);
        s.events(vec![at(550.)]);
        s.app.update();
        let painting = s.app.world().resource::<MeshPaintingResource>();
        assert!(painting.has_active_stroke());
        assert_eq!(s.color_at(MIDDLE), BLUE, "before the stroke ends");
        s.events(vec![button(ButtonState::Released)]);
        finish(&mut s);
        assert_eq!([MIDDLE, TOP].map(|p| s.color_at(p)), [BLUE, WHITE]);
        step(&mut s, UvLayerCommand::Undo);
        assert_eq!(s.color_at(MIDDLE), RED);
        step(&mut s, UvLayerCommand::Redo);
        assert_eq!(s.color_at(MIDDLE), BLUE);
    }

    #[test]
    fn a_file_keeps_layers_live_and_baking_keeps_their_look() {
        let mut s = painted();
        let layer_id = blue(&mut s);
        masks(&mut s, layer_id, json!([{ "id": 1, "kind": "Facing" }]));
        finish(&mut s);
        let folder = std::env::temp_dir().join(format!("pentimento-live-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("live.pentimento.json");
        let path = path.to_string_lossy().into_owned();
        s.succeeded(ProjectCommand::Save { path: path.clone() })
            .unwrap();

        live(&mut s, LiveLayerCommand::Bake { layer_id });
        s.settle();
        let baked = document(&s);
        assert!(baked.layers.iter().all(|l| l.live.is_none()));
        let state = told(&s).unwrap();
        assert!(state.graph.is_none() && state.masks == json!([]) && !state.working);
        assert_eq!([TOP, BOTTOM].map(|p| s.color_at(p)), [BLUE, WHITE]);

        s.succeeded(ProjectCommand::Open { path }).unwrap();
        std::fs::remove_dir_all(&folder).unwrap();
        let world = s.app.world_mut();
        let mut names = world.query::<(Entity, &Name)>();
        let cube = names.iter(world).find(|(_, n)| n.as_str() == "Cube");
        s.cube = cube.unwrap().0;
        s.app.update();
        finish(&mut s);
        let opened = document(&s);
        let layer = opened.layers.iter().find(|l| l.meta.id == layer_id);
        assert_eq!(layer.unwrap().live.as_ref().unwrap().masks.masks.len(), 1);
        assert_eq!([TOP, BOTTOM].map(|p| s.color_at(p)), [BLUE, WHITE]);
    }

    /// A folder of its own for the files of one test.
    struct Folder(std::path::PathBuf);
    impl Folder {
        fn new(name: &str) -> Self {
            let name = format!("pentimento-{name}-{}", std::process::id());
            let folder = std::env::temp_dir().join(name);
            std::fs::create_dir_all(&folder).unwrap();
            Self(folder)
        }
        fn file(&self, name: &str) -> String {
            self.0.join(name).to_string_lossy().into_owned()
        }
    }
    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    fn open(s: &mut Studio, path: &str) {
        s.succeeded(ProjectCommand::Open { path: path.into() })
            .unwrap();
        let world = s.app.world_mut();
        let mut names = world.query::<(Entity, &Name)>();
        let cube = names.iter(world).find(|(_, n)| n.as_str() == "Cube");
        s.cube = cube.unwrap().0;
    }
    fn json(path: &str) -> serde_json::Value {
        crate::project::project_file_as_json(path.as_ref()).unwrap()
    }
    /// Paint, a material with relief and a painted mask, and a mask from the shape.
    fn varied() -> Studio {
        let mut s = painted();
        masks(&mut s, 0, json!([{ "id": 1, "kind": "Facing" }]));
        let material = "bricks".into();
        live(&mut s, LiveLayerCommand::CreateMaterial { material });
        let layer_id = document(&s).active_layer;
        layers(&mut s, UvLayerCommand::AddMask { layer_id });
        color(&mut s, [0.3, 0.3, 0.3, 1.]);
        s.drag(480.);
        finish(&mut s);
        s
    }

    /// Leave the cube alone until only the small form of its paint is there.
    fn rest(s: &mut Studio) {
        s.app.world_mut().resource_mut::<PaintMode>().direct_target = None;
        let started = std::time::Instant::now();
        while {
            s.app.update();
            let painting = s.app.world().resource::<MeshPaintingResource>();
            painting.is_awake(object(s))
        } {
            assert!(started.elapsed().as_secs() < 60, "the paint never rests");
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }

    #[test]
    fn paint_that_rests_is_the_same_for_whoever_comes_back_to_it() {
        // Every step looks at one that rested and at one that nobody let rest.
        let [mut rested, mut other] = [varied(), varied()];
        let bytes = |s: &Studio| s.app.world().resource::<MeshPaintingResource>().memory();
        let before = bytes(&rested)[0];
        rest(&mut rested);
        assert!(bytes(&rested)[0] < before / 2, "resting saves memory");
        let folder = Folder::new("rest");
        let path = folder.file("rest.pentimento");
        let saved = rested.succeeded(ProjectCommand::Save { path: path.clone() });
        saved.unwrap();
        let painting = rested.app.world().resource::<MeshPaintingResource>();
        assert!(!painting.is_awake(object(&rested)), "saving opens nothing");
        assert!(document(&rested) == document(&other));

        rest(&mut rested);
        for s in [&mut rested, &mut other] {
            s.app.world_mut().resource_mut::<PaintMode>().direct_target = Some(s.cube);
            s.drag(520.);
            finish(s);
        }
        assert!(document(&rested) == document(&other), "a stroke on both");
        rest(&mut rested);
        rested
            .app
            .world_mut()
            .resource_mut::<PaintMode>()
            .direct_target = Some(rested.cube);
        for s in [&mut rested, &mut other] {
            s.paint(PaintCommand::Undo);
            finish(s);
        }
        assert!(document(&rested) == document(&other), "and undone again");
        for point in [Vec3::new(0., 0., 0.75), TOP, BOTTOM] {
            assert_eq!(rested.color_at(point), other.color_at(point));
        }
    }

    #[test]
    fn brushes_have_pixels_of_their_own_before_a_stroke_begins() {
        let mut s = painted();
        let wait = |s: &mut Studio| {
            let started = std::time::Instant::now();
            loop {
                s.app.update();
                let painting = s.app.world().resource::<MeshPaintingResource>();
                let layers = painting.uv_layers(object(s));
                if layers.is_some() && painting.pixels_to_own(object(s)).is_none() {
                    return;
                }
                assert!(
                    started.elapsed().as_secs() < 60,
                    "a stroke would have to copy"
                );
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
        };
        wait(&mut s);
        // Another texture size is another set of pixels.
        let operation = pentimento_ipc::PaintOperation::Resize { size: 512 };
        s.paint(PaintCommand::Operation { operation });
        finish(&mut s);
        wait(&mut s);
    }

    #[test]
    fn a_file_holds_how_a_material_is_made_and_opening_makes_the_same() {
        let mut s = varied();
        let before = document(&s);
        let filled = |document: &painting::uv_layers::UvLayersDocument| {
            let layer = document.layers.last().unwrap();
            (layer.material.is_some(), layer.height.is_some())
        };
        assert_eq!(filled(&before), (true, true));
        let folder = Folder::new("recipe");
        let [first, second] = ["first.pentimento", "second.pentimento"].map(|n| folder.file(n));
        let path = first.clone();
        s.succeeded(ProjectCommand::Save { path }).unwrap();
        let saved = json(&first);
        assert_eq!(saved["version"], 5);
        let objects = saved["objects"].as_array().unwrap().iter();
        let mut stored = objects.filter_map(|o| o["uv_layers"]["layers"].as_array());
        let stored = stored.next().unwrap();
        assert!(stored[0]["pixels"].is_string(), "paint is stored");
        assert!(stored[1]["mask"].is_string(), "and so are painted masks");
        for layer in stored {
            assert!(layer["live"].is_object());
            assert!(layer.get("live_mask").is_none());
        }
        for plane in ["pixels", "material", "height", "shading"] {
            assert!(stored[1].get(plane).is_none(), "{plane}");
        }

        open(&mut s, &first);
        assert!(document(&s).is_unfinished());
        // Nothing half finished leaves the program, and saving loses nothing.
        let export = ModelCommand::Export {
            path: folder.file("cube.glb"),
            selected_only: false,
            own_geometry: true,
            replace: false,
        };
        s.send(UiToBevy::ModelCommand(export));
        crate::project::wait_for_project_operation(s.app.world_mut());
        let messages = &s.app.world().resource::<OutboundUiMessages>().messages;
        let refused = messages.iter().rev().find_map(|m| match m {
            BevyToUi::ProjectOperationFinished {
                operation, message, ..
            } if operation == "Export" => Some(message.clone()),
            _ => None,
        });
        let refused = refused.unwrap();
        assert!(refused.contains("still being worked out"), "{refused}");
        assert!(!folder.0.join("cube.glb").exists());
        let path = second.clone();
        s.succeeded(ProjectCommand::Save { path }).unwrap();
        assert_eq!(json(&second), saved);

        s.app.update();
        finish(&mut s);
        let after = document(&s);
        assert!(after.layers == before.layers, "the same to the last bit");
    }

    #[test]
    fn a_file_with_the_maps_of_materials_opens_and_shows_them_at_once() {
        let mut s = varied();
        let before = document(&s);
        let shown = s.color_at(TOP);
        let folder = Folder::new("maps");
        let path = folder.file("new.pentimento");
        let save = ProjectCommand::Save { path: path.clone() };
        s.succeeded(save).unwrap();
        let mut old = json(&path);
        old["version"] = json!(4);
        let objects = old["objects"].as_array_mut().unwrap().iter_mut();
        let mut painted = objects.filter(|o| o["uv_layers"].is_object());
        painted.next().unwrap()["uv_layers"] = serde_json::to_value(&before).unwrap();
        let path = folder.file("old.pentimento.json");
        std::fs::write(&path, old.to_string()).unwrap();
        open(&mut s, &path);
        assert!(document(&s) == before);
        assert_eq!(s.color_at(TOP), shown);
        s.app.update();
        finish(&mut s);
        assert!(document(&s) == before);

        // Without the maps, that version would not say what is missing.
        let objects = old["objects"].as_array_mut().unwrap().iter_mut();
        let mut painted = objects.filter(|o| o["uv_layers"].is_object());
        let layers = &mut painted.next().unwrap()["uv_layers"]["layers"];
        let layer = layers[1].as_object_mut().unwrap();
        for plane in ["pixels", "material", "height", "live_mask"] {
            layer.remove(plane);
        }
        std::fs::write(&path, old.to_string()).unwrap();
        assert!(s.succeeded(ProjectCommand::Open { path }).is_err());
        assert!(document(&s) == before, "the scene stays as it was");
    }

    #[test]
    fn everything_can_be_done_while_materials_are_still_missing() {
        let mut s = varied();
        let before = document(&s);
        let folder = Folder::new("missing");
        let path = folder.file("a.pentimento");
        let save = ProjectCommand::Save { path: path.clone() };
        s.succeeded(save).unwrap();
        open(&mut s, &path);
        let layer_id = before.active_layer;
        let error = |s: &mut Studio, command| s.refusal(PaintCommand::UvLayers { command });
        // What would freeze a layer waits for it. No frame has passed yet.
        let world = s.app.world_mut();
        let mode = world.resource::<crate::PaintMode>().direct_target;
        assert_eq!(mode, Some(s.cube));
        let merged = error(&mut s, UvLayerCommand::MergeDown { layer_id });
        assert!(merged.is_none_or(|e| e.contains("still being worked out")));
        // The rest works as always, whatever is there by now.
        let copy = UvLayerCommand::Duplicate { layer_id };
        assert_eq!(error(&mut s, copy), None);
        let copy = document(&s).active_layer;
        let opacity = UvLayerCommand::Opacity {
            layer_id: copy,
            opacity: 0.5,
        };
        assert_eq!(error(&mut s, opacity), None);
        finish(&mut s);
        let now = document(&s);
        let find = |id: u32| now.layers.iter().find(|l| l.meta.id == id).unwrap();
        let old = before
            .layers
            .iter()
            .find(|l| l.meta.id == layer_id)
            .unwrap();
        assert!(find(layer_id) == old);
        assert!(find(copy).height == old.height && find(copy).pixels == old.pixels);
    }

    #[cfg(feature = "sculpting")]
    #[test]
    fn a_material_moves_to_a_new_texture_size_and_a_rebuilt_surface() {
        use pentimento_ipc::{SculptCommand, SculptOperation};
        let mut s = painted();
        let layer_id = blue(&mut s);
        masks(&mut s, layer_id, json!([{ "id": 1, "kind": "Facing" }]));
        finish(&mut s);
        crate::uv_layer_scene::resize(s.app.world_mut(), s.cube, 512).unwrap();
        s.app.update();
        finish(&mut s);
        assert_eq!(document(&s).width, 512);
        assert_eq!([TOP, BOTTOM].map(|p| s.color_at(p)), [BLUE, WHITE]);

        s.send(UiToBevy::SetEditMode {
            mode: EditMode::Sculpt,
        });
        s.settle();
        let operation = SculptOperation::Remesh { faces: 5_000 };
        let command = SculptCommand::Operation { operation };
        crate::sculpt_mode::apply_sculpt_command(s.app.world_mut(), &command);
        let running = |s: &Studio| {
            let data = s
                .app
                .world()
                .resource::<crate::sculpt_mode::SculptingData>();
            data.running.is_some()
        };
        let started = std::time::Instant::now();
        while {
            s.app.update();
            running(&s)
        } {
            assert!(started.elapsed().as_secs() < 60, "the operation hangs");
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        s.app.update();
        // It moved with the surface, and is not worked out from the old one again.
        let moved = document(&s);
        for _ in 0..100 {
            s.app.update();
            std::thread::sleep(std::time::Duration::from_millis(3));
        }
        assert!(document(&s) == moved);
        s.send(UiToBevy::SetEditMode {
            mode: EditMode::Paint,
        });
        s.settle();
        finish(&mut s);
        assert_eq!([TOP, BOTTOM].map(|p| s.color_at(p)), [BLUE, WHITE]);
    }
}

#[cfg(feature = "sculpting")]
mod with_sculpting {
    use super::*;
    use crate::sculpt_mode::SculptingData;
    use pentimento_ipc::{SculptAxis, SculptCommand, SculptOperation};

    const RED: [u8; 4] = [255, 0, 0, 255];
    const GREEN: [u8; 4] = [0, 255, 0, 255];

    /// A cube with a red stroke of the given extent on the middle of its front.
    fn painted(positions: &[f32]) -> Studio {
        let mut s = Studio::new();
        crate::sculpt_mode::headless(&mut s.app);
        enter(&mut s, EditMode::Paint);
        s.paint(PaintCommand::SetBrushSize { size: 20. });
        s.paint(PaintCommand::SetBrushHardness { hardness: 1. });
        s.paint(PaintCommand::SetBrushColor {
            color: [1., 0., 0., 1.],
        });
        s.drag_through(500., positions);
        s
    }
    fn enter(s: &mut Studio, mode: EditMode) {
        s.send(UiToBevy::SetEditMode { mode });
        s.settle();
        // Large objects take longer than those frames.
        let started = std::time::Instant::now();
        while crate::sculpt_mode::is_changing(s.app.world()) {
            assert!(started.elapsed().as_secs() < 60, "the mode change hangs");
            std::thread::sleep(std::time::Duration::from_millis(2));
            s.settle();
        }
    }
    fn operate(s: &mut Studio, operation: SculptOperation) {
        let command = SculptCommand::Operation { operation };
        crate::sculpt_mode::apply_sculpt_command(s.app.world_mut(), &command);
        let started = std::time::Instant::now();
        while {
            s.app.update();
            s.app.world().resource::<SculptingData>().running.is_some()
        } {
            assert!(started.elapsed().as_secs() < 60, "the operation hangs");
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        s.settle();
    }
    fn layers(s: &Studio) -> painting::uv_layers::UvLayersDocument {
        let world = s.app.world();
        let id = world.get::<PaintableMesh>(s.cube).unwrap().mesh_id;
        let paint = world.resource::<MeshPaintingResource>();
        paint.uv_layers(id).unwrap().document().clone()
    }

    #[test]
    fn paint_stays_in_place_when_the_surface_is_rebuilt() {
        let mut s = painted(&[450., 500., 550.]);
        let (middle, above) = (Vec3::new(0., 0., 0.75), Vec3::new(0., 0.4, 0.75));
        assert_eq!((s.color_at(middle), s.color_at(above)), (RED, WHITE));
        let before = layers(&s);

        enter(&mut s, EditMode::Sculpt);
        operate(&mut s, SculptOperation::Remesh { faces: 20_000 });
        let after = layers(&s);
        assert_ne!(before.layers[0].pixels, after.layers[0].pixels);
        s.app.world_mut().write_message(SculptEvent::Undo);
        s.settle();
        assert_eq!(before.layers[0].pixels, layers(&s).layers[0].pixels);
        s.app.world_mut().write_message(SculptEvent::Redo);
        s.settle();
        assert_eq!(after.layers[0].pixels, layers(&s).layers[0].pixels);

        enter(&mut s, EditMode::Paint);
        assert_eq!((s.color_at(middle), s.color_at(above)), (RED, WHITE));
        for side in SIDES {
            assert_eq!(s.color_at(side * 0.75), WHITE, "{side}");
        }
        // The new surface takes paint like any other.
        s.paint(PaintCommand::SetBrushColor {
            color: [0., 1., 0., 1.],
        });
        s.drag(500. - 0.4 * 371.);
        assert_eq!((s.color_at(middle), s.color_at(above)), (RED, GREEN));
    }

    #[test]
    fn mirrored_sides_are_painted_separately() {
        let mut s = painted(&[570., 590., 610.]);
        let (right, left) = (Vec3::new(0.25, 0., 0.75), Vec3::new(-0.25, 0., 0.75));
        assert_eq!((s.color_at(right), s.color_at(left)), (RED, WHITE));
        enter(&mut s, EditMode::Sculpt);
        let mirror = SculptOperation::Symmetrize {
            axis: SculptAxis::X,
            positive: true,
        };
        operate(&mut s, mirror);
        enter(&mut s, EditMode::Paint);
        assert_eq!((s.color_at(right), s.color_at(left)), (RED, RED));
        s.paint(PaintCommand::SetBrushColor {
            color: [0., 1., 0., 1.],
        });
        s.drag_through(500., &[390., 410., 430.]);
        assert_eq!((s.color_at(right), s.color_at(left)), (RED, GREEN));
    }

    #[test]
    fn paint_and_levels_do_not_disturb_each_other() {
        use pentimento_ipc::SculptLevelChange::{self, Add, Show};
        let mut s = Studio::new();
        crate::sculpt_mode::headless(&mut s.app);
        let change = |s: &mut Studio, change: SculptLevelChange| {
            let command = SculptCommand::Level { change };
            crate::sculpt_mode::apply_sculpt_command(s.app.world_mut(), &command);
            s.settle();
        };
        // The faces of the cube share their texels, so painting unwraps it.
        enter(&mut s, EditMode::Sculpt);
        // Everything masked stays a cube.
        operate(&mut s, SculptOperation::FillMask);
        change(&mut s, Add);
        change(&mut s, Add);
        enter(&mut s, EditMode::Paint);
        s.paint(PaintCommand::SetBrushSize { size: 20. });
        s.paint(PaintCommand::SetBrushHardness { hardness: 1. });
        s.paint(PaintCommand::SetBrushColor {
            color: [1., 0., 0., 1.],
        });
        s.drag_through(500., &[450., 500., 550.]);
        let (middle, above) = (Vec3::new(0., 0., 0.75), Vec3::new(0., 0.4, 0.75));
        assert_eq!((s.color_at(middle), s.color_at(above)), (RED, WHITE));
        for level in [1, 3, 2] {
            enter(&mut s, EditMode::Sculpt);
            let data = s.app.world().resource::<SculptingData>();
            assert_eq!(data.chunked_mesh.as_ref().unwrap().level_count(), 3);
            change(&mut s, Show { level });
            enter(&mut s, EditMode::Paint);
            assert_eq!((s.color_at(middle), s.color_at(above)), (RED, WHITE));
            for side in SIDES {
                assert_eq!(s.color_at(side * 0.75), WHITE, "{level} {side}");
            }
        }

        // Detail of the highest level becomes height on a lower one.
        let heights = |s: &Studio| {
            let id = s.app.world().get::<PaintableMesh>(s.cube).unwrap().mesh_id;
            let painting = s.app.world().resource::<MeshPaintingResource>();
            let document = painting.uv_layers(id).unwrap().document();
            let all = (0, 0, document.width, document.height);
            document.height_region(None, None, all).values
        };
        let bake = PaintCommand::Operation {
            operation: pentimento_ipc::PaintOperation::Height {
                edit: pentimento_ipc::PaintHeightEdit::FromSculpt,
            },
        };
        assert!(crate::uv_layer_scene::state(s.app.world_mut()).finer_levels);
        s.paint(bake.clone());
        let before = heights(&s);
        s.paint(PaintCommand::Undo);
        enter(&mut s, EditMode::Sculpt);
        operate(&mut s, SculptOperation::ClearMask);
        change(&mut s, Show { level: 3 });
        let (filter, amount) = (pentimento_ipc::SculptFilter::Noise, 1.0);
        operate(&mut s, SculptOperation::Filter { filter, amount });
        change(&mut s, Show { level: 2 });
        enter(&mut s, EditMode::Paint);
        s.paint(bake);
        let pairs = before.iter().zip(heights(&s));
        let most = pairs.fold(0f32, |most, (old, new)| most.max((old - new).abs()));
        assert!(most > 1e-3 && most < 0.1, "{most}");
        s.paint(PaintCommand::Undo);
        assert!(heights(&s).iter().all(|h| *h == 0.0));
    }
}
