//! Light below surfaces as the renderer draws it, beside what theory says.

use super::*;
use crate::surface_shading::dressed;
use bevy::camera::{Hdr, RenderTarget, ScalingMode};
use bevy::core_pipeline::tonemapping::Tonemapping;
use bevy::light::GlobalAmbientLight;
use bevy::render::RenderPlugin;
use bevy::render::gpu_readback::{Readback, ReadbackComplete};
use bevy::render::render_resource::{PollType, TextureFormat, TextureUsages};
use painting::shading::{ORDINARY, Property, Shades};
use rayon::prelude::*;

const SIDE: u32 = 256;
/// Metres that the camera sees from side to side.
const WIDE: f32 = 1.0;

#[derive(Resource, Default)]
struct Picture(Vec<u8>);

/// A surface without reflections in which all light spreads. Reach in metres.
fn wax(reach: [f32; 3], glow: f32) -> Shades {
    let mut shades = ORDINARY;
    shades[Property::Reflections as usize] = 0.0;
    shades[Property::Scatter as usize] = 1.0;
    for (property, reach) in Property::REACH.into_iter().zip(reach) {
        shades[property as usize] = reach;
    }
    shades[Property::Glow as usize] = glow;
    shades
}

/// The same surface without light below it.
fn chalk() -> Shades {
    let mut shades = ORDINARY;
    shades[Property::Reflections as usize] = 0.0;
    shades
}

struct Studio {
    app: App,
    shown: Vec<Handle<StandardMaterial>>,
}

impl Studio {
    /// A camera that looks down from above on what is around the origin.
    fn new(msaa: Msaa, perspective: bool) -> Self {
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
        .init_resource::<super::super::area_shadows::engine::Shaders>()
        .init_resource::<Abilities>()
        .init_resource::<Picture>()
        .insert_resource(GlobalAmbientLight::NONE)
        .insert_resource(ClearColor(Color::BLACK))
        .add_plugins(ScatteringPlugin);
        let mut target = Image::new_target_texture(SIDE, SIDE, TextureFormat::Rgba16Float, None);
        target.texture_descriptor.usage |= TextureUsages::COPY_SRC;
        let world = app.world_mut();
        let target = world.resource_mut::<Assets<Image>>().add(target);
        world.spawn(Readback::texture(target.clone())).observe(
            |done: On<ReadbackComplete>, mut picture: ResMut<Picture>| {
                picture.0.clone_from(&done.data);
            },
        );
        let height = 4.0;
        let projection = match perspective {
            true => Projection::Perspective(PerspectiveProjection {
                fov: 2.0 * (WIDE / 2.0 / height).atan(),
                ..default()
            }),
            false => Projection::Orthographic(OrthographicProjection {
                scaling_mode: ScalingMode::Fixed {
                    width: WIDE,
                    height: WIDE,
                },
                ..OrthographicProjection::default_3d()
            }),
        };
        world.spawn((
            Camera3d::default(),
            Hdr,
            RenderTarget::Image(target.into()),
            Tonemapping::None,
            msaa,
            projection,
            Transform::from_xyz(0.0, height, 0.0).looking_at(Vec3::ZERO, Vec3::NEG_Z),
        ));
        app.finish();
        app.cleanup();
        Self {
            app,
            shown: Vec::new(),
        }
    }

    fn add(&mut self, mesh: impl Into<Mesh>, place: Transform, shades: &Shades) {
        let world = self.app.world_mut();
        let mesh = world.resource_mut::<Assets<Mesh>>().add(mesh.into());
        let mut materials = world.resource_mut::<Assets<StandardMaterial>>();
        let material = materials.add(dressed(shades));
        self.shown.push(material.clone());
        world.spawn((Mesh3d(mesh), MeshMaterial3d(material), place));
    }

    /// A lamp that lights a round place with a sharp edge.
    fn add_spot(&mut self, from: Vec3, to: Vec3, angle: f32) {
        self.app.world_mut().spawn((
            SpotLight {
                intensity: 1.0e6,
                range: 100.0,
                outer_angle: angle,
                inner_angle: angle * 0.98,
                shadow_maps_enabled: true,
                ..default()
            },
            Transform::from_translation(from).looking_at(to, Vec3::X),
        ));
    }

    fn change(&mut self, index: usize, shades: &Shades) {
        let mut materials = self
            .app
            .world_mut()
            .resource_mut::<Assets<StandardMaterial>>();
        *materials.get_mut(&self.shown[index]).unwrap() = dressed(shades);
    }

    /// Light of each pixel, once everything is drawn that a change asks for.
    fn light(&mut self) -> Vec<Vec3> {
        for _ in 0..12 {
            self.app.update();
            let device = self.app.world().resource::<RenderDevice>();
            device.poll(PollType::wait_indefinitely()).unwrap();
        }
        let bytes = &self.app.world().resource::<Picture>().0;
        assert_eq!(bytes.len(), (SIDE * SIDE * 8) as usize);
        let half = |b: &[u8]| {
            let pair = u32::from(u16::from_le_bytes([b[0], b[1]]));
            let (power, part) = ((pair >> 10) & 31, (pair & 1023) as f32 / 1024.0);
            match power {
                0 => part * 2.0f32.powi(-14),
                _ => (1.0 + part) * 2.0f32.powi(power as i32 - 15),
            }
        };
        let texels = bytes.as_chunks::<8>().0.iter();
        let texels = texels.map(|t| Vec3::new(half(t), half(&t[2..]), half(&t[4..])));
        texels.collect()
    }
}

/// What part of the light comes out within a distance, for a width of 1.
fn within(distance: f32) -> f32 {
    1.0 - (-distance).exp() / 4.0 - (-distance / 3.0).exp() * 0.75
}

/// The picture of light that enters a plane, spread exactly.
fn spread(entered: &[Vec3], reach: [f32; 3]) -> Vec<Vec3> {
    let pixel = WIDE / SIDE as f32;
    let width = Vec3::from(reach) / 4.0;
    // The share of a pixel is taken from the ring that it lies on.
    let share = |dx: i32, dy: i32| {
        let distance = Vec2::new(dx as f32, dy as f32).length() * pixel;
        let (near, far) = ((distance - pixel / 2.0).max(0.0), distance + pixel / 2.0);
        let ring = std::f32::consts::PI * (far * far - near * near);
        let part = |w: f32| (within(far / w) - within(near / w)) * pixel * pixel / ring;
        Vec3::new(part(width.x), part(width.y), part(width.z))
    };
    let side = SIDE as i32;
    let shares: Vec<Vec3> = (0..side * side)
        .map(|i| share(i % side, i / side))
        .collect();
    let out = (0..side * side).into_par_iter().map(|at| {
        let (x, y) = (at % side, at / side);
        let (mut light, mut all) = (Vec3::ZERO, Vec3::ZERO);
        for (i, entered) in (0..).zip(entered) {
            let (dx, dy) = ((i % side - x).abs(), (i / side - y).abs());
            let share = shares[(dy * side + dx) as usize];
            light += *entered * share;
            all += share;
        }
        light / all
    });
    out.collect()
}

fn mean(light: &[Vec3]) -> Vec3 {
    light.iter().sum::<Vec3>() / light.len() as f32
}

/// The average of each block of eight by eight pixels.
fn softened(light: &[Vec3]) -> Vec<Vec3> {
    let side = SIDE as usize;
    let blocks = (0..side * side / 64).map(|i| (i % (side / 8) * 8, i / (side / 8) * 8));
    let block = |(x, y): (usize, usize)| {
        let texels = (0..64).map(|i| light[(y + i / 8) * side + x + i % 8]);
        texels.sum::<Vec3>() / 64.0
    };
    blocks.map(block).collect()
}

/// Light around a point of the picture, given in metres from its middle.
fn around(light: &[Vec3], x: f32, z: f32) -> Vec3 {
    let at = |v: f32| ((v / WIDE + 0.5) * SIDE as f32) as i32;
    let near = (-3..=3).flat_map(|dz| (-3..=3).map(move |dx| (at(x) + dx, at(z) + dz)));
    let near: Vec<Vec3> = near
        .map(|(x, z)| light[(z * SIDE as i32 + x) as usize])
        .collect();
    mean(&near)
}

/// Write pictures beside each other if `PENTIMENTO_SCATTER_PICTURES` names a folder.
fn keep(name: &str, pictures: &[&[Vec3]]) {
    let Some(folder) = std::env::var_os("PENTIMENTO_SCATTER_PICTURES") else {
        return;
    };
    let most = pictures[0]
        .iter()
        .map(|p| p.max_element())
        .fold(1.0e-6, f32::max);
    let path = std::path::Path::new(&folder).join(format!("{name}.png"));
    let file = std::fs::File::create(path).unwrap();
    let mut encoder = png::Encoder::new(file, SIDE * pictures.len() as u32, SIDE);
    encoder.set_color(png::ColorType::Rgb);
    let side = SIDE as usize;
    let rows = (0..side).flat_map(|y| pictures.iter().map(move |p| &p[y * side..(y + 1) * side]));
    let byte = |v: f32| ((v / most).clamp(0.0, 1.0).powf(1.0 / 2.2) * 255.0) as u8;
    let bytes: Vec<u8> = rows
        .flatten()
        .flat_map(|p| p.to_array().map(byte))
        .collect();
    let mut writer = encoder.write_header().unwrap();
    writer.write_image_data(&bytes).unwrap();
}

#[test]
#[ignore = "needs a graphics adapter"]
fn light_spreads_as_far_as_theory_says_and_none_is_lost() {
    let reach = [0.2, 0.1, 0.04];
    for (name, msaa, perspective) in [
        ("above", Msaa::Off, false),
        ("camera", Msaa::Off, true),
        ("smooth", Msaa::Sample4, true),
    ] {
        let mut studio = Studio::new(msaa, perspective);
        let floor = Plane3d::new(Vec3::Y, Vec2::splat(2.0));
        studio.add(floor, Transform::default(), &chalk());
        studio.add_spot(Vec3::new(0.0, 3.0, 0.0), Vec3::ZERO, 0.06);
        let entered = studio.light();
        studio.change(0, &wax(reach, 0.0));
        let drawn = studio.light();
        let exact = spread(&entered, reach);
        keep(&format!("spread-{name}"), &[&entered, &drawn, &exact]);
        let brightest = exact.iter().map(|p| p.max_element()).fold(0.0, f32::max);
        let apart = |a: &[Vec3], b: &[Vec3]| {
            let apart: Vec<Vec3> = a.iter().zip(b).map(|(a, b)| (*a - *b).abs()).collect();
            mean(&apart) / brightest
        };
        // Pixels have grain, as each looks at other places. Together they are right.
        let grain = apart(&drawn, &exact);
        let apart = apart(&softened(&drawn), &softened(&exact));
        let kept = mean(&drawn) / mean(&exact);
        println!("{name}: {apart} apart, {grain} with grain, {kept} of the light");
        assert!(brightest > 0.0, "nothing is lit");
        assert!(apart.max_element() < 0.005, "{name}: {apart}");
        assert!(grain.max_element() < 0.02, "{name}: {grain}");
        assert!((kept - 1.0).abs().max_element() < 0.04, "{name}: {kept}");
        // Red came further than blue.
        let edge = around(&drawn, 0.24, 0.0);
        assert!(edge.x > edge.z * 1.5, "{name}: {edge}");
    }
}

#[test]
#[ignore = "needs a graphics adapter"]
fn light_stays_in_the_object_that_it_entered() {
    let mut studio = Studio::new(Msaa::Off, true);
    let skin = wax([0.2; 3], 0.0);
    let half = Plane3d::new(Vec3::Y, Vec2::new(0.5, 1.0));
    let left = Transform::from_xyz(-0.5, 0.0, 0.0);
    studio.add(half, left, &skin);
    studio.add(half, Transform::from_xyz(0.5, 0.0, 0.0), &skin);
    // Only the left one is lit, up to a line near its edge.
    studio.add_spot(Vec3::new(-0.3, 3.0, 0.0), Vec3::new(-0.3, 0.0, 0.0), 0.095);
    let apart = studio.light();
    keep("gap", &[&apart]);
    let (lit, near, beyond) = (
        around(&apart, -0.3, 0.0).x,
        around(&apart, -0.02, 0.0).x,
        around(&apart, 0.03, 0.0).x,
    );
    println!("lit {lit}, before the gap {near}, beyond {beyond}");
    assert!(near > lit * 0.05);
    assert!(beyond < lit * 0.001);
}

#[test]
#[ignore = "needs a graphics adapter"]
fn a_sheet_and_a_thin_part_glow_from_behind_and_a_thick_body_does_not() {
    let mut leaf = chalk();
    leaf[Property::Through as usize] = 1.0;
    for (property, value) in Property::THROUGH_COLOR.into_iter().zip([0.2, 0.6, 0.1]) {
        leaf[property as usize] = value;
    }
    let skin = wax([0.08, 0.03, 0.015], 1.0);
    let above = Vec3::new(0.0, 3.0, 0.0);
    // From above and from below, where the camera is not.
    let mut seen = [above, -above].map(|lamp| {
        let mut studio = Studio::new(Msaa::Off, true);
        let place = |x: f32| Transform::from_xyz(x, 0.0, 0.0);
        let sheet = Plane3d::new(Vec3::Y, Vec2::splat(0.1));
        studio.add(sheet, place(-0.35), &leaf);
        studio.add(Cuboid::new(0.2, 0.01, 0.2), place(0.0), &skin);
        studio.add(Cuboid::new(0.2, 0.4, 0.2), place(0.35), &skin);
        let world = studio.app.world_mut();
        let mut materials = world.resource_mut::<Assets<StandardMaterial>>();
        let mut material = materials.get_mut(&studio.shown[0]).unwrap();
        material.cull_mode = None;
        material.double_sided = true;
        drop(material);
        studio.add_spot(lamp, Vec3::ZERO, 0.4);
        studio.light()
    });
    let behind = seen[1].split_off(0);
    let front = seen[0].split_off(0);
    keep("behind", &[&front, &behind]);
    let of = |light: &[Vec3]| [-0.35, 0.0, 0.35].map(|x| around(light, x, 0.0));
    let ([_, thin_lit, _], [sheet, thin, thick]) = (of(&front), of(&behind));
    println!("sheet {sheet}, thin part {thin} of {thin_lit}, thick body {thick}");
    assert!(sheet.y > sheet.x * 2.0 && sheet.y > sheet.z * 4.0);
    assert!(thin.x > thin_lit.x * 0.05, "a thin part glows");
    // By theory 79 of 100 parts of red come through and 32 of blue, and the light is
    // shared between both sides.
    let (red, blue) = (0.79 / 1.79, 0.32 / 1.32);
    assert!(
        (thin.x / thin.z / (red / blue) - 1.0).abs() < 0.1,
        "red goes farthest"
    );
    assert!(thick.x < thin.x * 0.02, "a thick body stays dark");
}

#[test]
#[ignore = "needs a graphics adapter"]
fn nothing_is_drawn_for_a_scene_that_does_not_scatter() {
    let mut studio = Studio::new(Msaa::Off, true);
    let floor = Plane3d::new(Vec3::Y, Vec2::splat(2.0));
    studio.add(floor, Transform::default(), &chalk());
    studio.add_spot(Vec3::new(0.0, 3.0, 0.0), Vec3::ZERO, 0.1);
    studio.light();
    assert!(studio.app.world().resource::<Scattering>().0.is_empty());
    let programs = |studio: &Studio| {
        let render = studio.app.sub_app(RenderApp).world();
        pass::made(render)
    };
    assert_eq!(programs(&studio), 0);
    studio.change(0, &wax([0.1; 3], 0.0));
    studio.light();
    assert_eq!(programs(&studio), 1);
}
