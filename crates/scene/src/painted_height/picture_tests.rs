//! Draws painted height without a window. It says whether the shaders of sculpting work
//! at all, and whether they agree with the normal map that other modes use.

use super::*;
use crate::*;
use bevy::camera::RenderTarget;
use bevy::core_pipeline::tonemapping::Tonemapping;
use bevy::render::RenderPlugin;
use bevy::render::gpu_readback::{Readback, ReadbackComplete};
use bevy::render::render_resource::{TextureFormat, TextureUsages};
use pentimento_ipc::{
    EditMode, PaintCommand, PaintHeightEdit, PaintOperation, PaintedHeightView, SculptCommand,
    SculptShading, SurfaceMaskKind, SurfaceMaskSettings, UiToBevy, UvLayerCommand,
};

const SIZE: usize = 512;

#[derive(Resource, Default)]
struct Picture(Vec<u8>);

struct Stage {
    app: App,
    ball: Entity,
    pictures: Vec<Vec<u8>>,
}

impl Stage {
    fn new() -> Self {
        let mut app = App::new();
        app.add_plugins(
            DefaultPlugins
                .set(WindowPlugin {
                    primary_window: None,
                    exit_condition: bevy::window::ExitCondition::DontExit,
                    ..default()
                })
                .set(RenderPlugin {
                    synchronous_pipeline_compilation: true,
                    ..default()
                }),
        )
        .insert_resource(ClearColor(Color::BLACK))
        .insert_resource(GlobalAmbientLight {
            brightness: 100.0,
            ..default()
        })
        .init_resource::<Picture>()
        .init_resource::<OutboundUiMessages>()
        .init_resource::<FrontendInputBlockState>()
        .init_resource::<crate::project::ProjectState>()
        .add_plugins((
            EditModePlugin,
            PaintModePlugin,
            PaintingSystemPlugin,
            MeshPaintModePlugin,
            MeshPaintingSystemPlugin,
            ProjectionModePlugin,
            ProjectionPaintingPlugin,
            CanvasPlanePlugin,
            PaintedHeightPlugin,
            (SculptModePlugin, RenderCameraPlugin, PixelCoveragePlugin),
        ));
        let side = SIZE as u32;
        let format = TextureFormat::Rgba8UnormSrgb;
        let mut target = Image::new_target_texture(side, side, format, None);
        target.texture_descriptor.usage |= TextureUsages::COPY_SRC;
        let world = app.world_mut();
        let target = world.resource_mut::<Assets<Image>>().add(target);
        world.spawn((
            MainCamera,
            OrbitCamera::default(),
            Camera3d::default(),
            RenderTarget::Image(target.clone().into()),
            Tonemapping::None,
            Msaa::Off,
            Transform::from_xyz(0.0, 0.0, 2.4).looking_at(Vec3::ZERO, Vec3::Y),
        ));
        world.spawn((
            DirectionalLight {
                illuminance: 2500.0,
                ..default()
            },
            Transform::from_xyz(2.0, 1.5, 1.0).looking_at(Vec3::ZERO, Vec3::Y),
        ));
        world.spawn(Readback::texture(target)).observe(
            |done: On<ReadbackComplete>, mut picture: ResMut<Picture>| {
                picture.0.clone_from(&done.data);
            },
        );
        let mesh = Sphere::new(0.75).mesh().uv(256, 128);
        let mesh = world.resource_mut::<Assets<Mesh>>().add(mesh);
        let material = StandardMaterial {
            perceptual_roughness: 1.0,
            reflectance: 0.0,
            ..default()
        };
        let material = world
            .resource_mut::<Assets<StandardMaterial>>()
            .add(material);
        let ball = world
            .spawn((
                Selectable { id: "ball".into() },
                Selected,
                Mesh3d(mesh),
                MeshMaterial3d(material),
                Transform::from_rotation(Quat::from_rotation_y(-1.6)),
            ))
            .id();
        app.finish();
        app.cleanup();
        app.update();
        Self {
            app,
            ball,
            pictures: Vec::new(),
        }
    }

    fn send(&mut self, command: UiToBevy) {
        assert!(dispatch_brush_ui_command(self.app.world_mut(), &command));
        for _ in 0..4 {
            self.app.update();
        }
    }

    /// Hills up to three centimetres high, all of one color.
    fn paint_hills(&mut self) {
        let mode = EditMode::Paint;
        self.send(UiToBevy::SetEditMode { mode });
        let world = self.app.world_mut();
        crate::paint_receivers::prepare(world, self.ball).unwrap();
        world.resource_mut::<PaintMode>().direct_target = Some(self.ball);
        for command in [
            PaintCommand::UvLayers {
                command: UvLayerCommand::Enable,
            },
            PaintCommand::SetBrushColor { color: [1.0; 4] },
            PaintCommand::Operation {
                operation: PaintOperation::Resize { size: 2048 },
            },
            PaintCommand::Operation {
                operation: PaintOperation::FillSurface {
                    mask: SurfaceMaskSettings {
                        kind: SurfaceMaskKind::Noise,
                        size: 12.0,
                        amount: 0.5,
                        contrast: 0.2,
                        breakup: 0.0,
                        invert: false,
                    },
                },
            },
            PaintCommand::Operation {
                operation: PaintOperation::Height {
                    edit: PaintHeightEdit::FromColor { height: 3.0 },
                },
            },
        ] {
            self.send(UiToBevy::PaintCommand(command));
        }
        let world = self.app.world();
        let id = world.get::<PaintableMesh>(self.ball).unwrap().mesh_id;
        let painting = world.resource::<MeshPaintingResource>();
        assert!(painting.uv_layers(id).unwrap().document().has_height());
        let mode = EditMode::None;
        self.send(UiToBevy::SetEditMode { mode });
    }

    fn show(&mut self, view: PaintedHeightView) {
        let settings = PaintedHeightSettings { view, ..default() };
        self.send(UiToBevy::PaintedHeight(PaintedHeightCommand::Set(settings)));
    }

    fn take(&mut self) -> Vec<u8> {
        for _ in 0..60 {
            self.app.update();
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let picture = self.app.world().resource::<Picture>().0.clone();
        assert_eq!(picture.len(), SIZE * SIZE * 4);
        self.pictures.push(picture.clone());
        picture
    }

    /// All pictures so far below each other.
    fn save(&self) {
        let Some(path) = std::env::var_os("PENTIMENTO_HEIGHT_PICTURE") else {
            return;
        };
        let file = std::fs::File::create(path).unwrap();
        let rows = SIZE * self.pictures.len();
        let mut encoder = png::Encoder::new(file, SIZE as u32, rows as u32);
        encoder.set_color(png::ColorType::Rgba);
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(&self.pictures.concat()).unwrap();
    }
}

fn is_object(texel: &[u8; 4]) -> bool {
    texel[..3].iter().any(|v| *v > 0)
}

/// Average difference of brightness where both show the object.
fn difference(a: &[u8], b: &[u8]) -> f32 {
    let (a, b) = (a.as_chunks::<4>().0, b.as_chunks::<4>().0);
    let both = a
        .iter()
        .zip(b)
        .filter(|(a, b)| is_object(a) && is_object(b));
    let (sum, count) = both.fold((0.0, 0), |(sum, count), (a, b)| {
        (sum + (a[1] as f32 - b[1] as f32).abs(), count + 1)
    });
    assert!(count > SIZE * SIZE / 4, "the object is not in the picture");
    sum / count as f32
}

/// Texels of the object, for its outline.
fn covered(picture: &[u8]) -> usize {
    let texels = picture.as_chunks::<4>().0.iter();
    texels.filter(|texel| is_object(texel)).count()
}

#[test]
#[ignore = "needs a graphics adapter"]
fn sculpting_draws_painted_height_like_the_other_modes() {
    let mut stage = Stage::new();
    stage.paint_hills();
    let [plain, relief, displaced] = [
        PaintedHeightView::Hidden,
        PaintedHeightView::Relief,
        PaintedHeightView::Displaced,
    ]
    .map(|view| {
        stage.show(view);
        stage.take()
    });
    let mode = EditMode::Sculpt;
    stage.send(UiToBevy::SetEditMode { mode });
    let sculpted_displaced = stage.take();
    stage.show(PaintedHeightView::Relief);
    let sculpted_relief = stage.take();
    stage.show(PaintedHeightView::Hidden);
    let sculpted_plain = stage.take();
    let shading = SculptShading::Clay;
    let look = SculptCommand::SetShading { shading };
    stage.send(UiToBevy::SculptCommand(look));
    let clay_plain = stage.take();
    stage.show(PaintedHeightView::Relief);
    let clay_relief = stage.take();
    stage.save();

    let strength = difference(&plain, &relief);
    let apart = [
        difference(&plain, &sculpted_plain),
        difference(&relief, &sculpted_relief),
        difference(&displaced, &sculpted_displaced),
    ];
    let clay = difference(&clay_plain, &clay_relief);
    let outlines = [&relief, &sculpted_relief, &displaced, &sculpted_displaced].map(|p| covered(p));
    println!("relief {strength}, apart {apart:?}, clay {clay}, outlines {outlines:?}");
    assert!(strength > 5.0, "the height is hardly visible");
    assert!(clay > 3.0, "the height is hardly visible on clay");
    assert!(apart[0] < 1.0);
    assert!(apart[1] < 0.15 * strength && apart[2] < 0.15 * strength);
    assert!(outlines[0].abs_diff(outlines[1]) < 200);
    assert!(outlines[2].abs_diff(outlines[3]) < 400);
    assert!(outlines[2] > outlines[0] + 1000, "the outline did not move");
}
