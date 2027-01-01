//! A shared Pentimento atlas as the only lighting in a Bevy game scene.
//! Run the ignored test with a graphics adapter for a full HDR frame check.
#![cfg(all(feature = "atmosphere", not(target_arch = "wasm32")))]

#[path = "../src/offscreen.rs"]
mod offscreen;

use bevy::{
    camera::{Exposure, Hdr, RenderTarget, ScalingMode},
    core_pipeline::tonemapping::Tonemapping,
    image::{ImageSampler, ToExtents},
    light::GlobalAmbientLight,
    mesh::{Indices, PrimitiveTopology, VertexAttributeValues},
    pbr::Lightmap,
    prelude::*,
    render::{
        RenderPlugin,
        gpu_readback::{Readback, ReadbackComplete},
        render_resource::{PollType, TextureDimension, TextureFormat, TextureUsages},
        renderer::RenderDevice,
    },
};
use exr::prelude::f16;
use pentimento_renderer as bake;
use std::f32::consts::PI;

const SUN: Vec3 = Vec3::new(2.26, 0.035, 0.42);
const BULB: Vec3 = Vec3::new(0.075, 0.61, 1.12);
const LAMP: Vec3 = Vec3::new(-0.53, 0.26, 1.);
const ALBEDO: [Vec3; 2] = [Vec3::new(0.8, 0.4, 0.6), Vec3::new(0.3, 0.75, 1.)];

// For a lamp one metre above the receiver, cos(theta) = 1 / distance.
fn incident(p: Vec3) -> Vec3 {
    SUN + BULB / (LAMP - p).length().powi(3)
}

// Load linear Rec.709 EXR. Retain RGB in the coverage-zero gutters.
fn texture(exr: &[u8]) -> Image {
    let rgb = image::load_from_memory_with_format(exr, image::ImageFormat::OpenExr)
        .unwrap()
        .into_rgb32f();
    let bytes = rgb
        .pixels()
        .flat_map(|p| {
            let [r, g, b] = p.0;
            [r, g, b, 1.]
                .into_iter()
                .flat_map(|x| f16::from_f32(x).to_le_bytes())
        })
        .collect();
    let mut image = Image::new(
        UVec2::new(rgb.width(), rgb.height()).to_extents(),
        TextureDimension::D2,
        bytes,
        TextureFormat::Rgba16Float,
        default(),
    );
    image.sampler = ImageSampler::linear();
    image
}

fn panel(id: u64, x: f32) -> bake::Mesh {
    bake::Mesh {
        id,
        positions: vec![
            [x, -0.5, 0.],
            [x + 1., -0.5, 0.],
            [x + 1., 0.5, 0.],
            [x, 0.5, 0.],
        ],
        normals: vec![[0., 0., 1.]; 4],
        // Stacked, folded material UVs deliberately force the repair path.
        uvs: vec![[0., 0.], [1., 0.], [1., 1.], [1., 0.]],
        indices: vec![0, 1, 2, 0, 2, 3],
        ..default()
    }
}

fn assets() -> (Image, Vec<Mesh>) {
    let panels = [panel(7, -1.), panel(2, 0.)];
    let mut renderer = bake::Renderer::new(
        bake::Scene {
            meshes: panels.to_vec(),
            materials: vec![bake::Material::default()],
            ..default()
        },
        bake::Lights {
            environment: [0.; 3],
            sources: vec![
                bake::Light::Directional {
                    direction: [0., 0., 1.],
                    color: SUN.to_array(),
                    intensity: PI,
                    shadows: true,
                },
                bake::Light::Point {
                    position: LAMP.to_array(),
                    color: BULB.to_array(),
                    intensity: 4. * PI * PI,
                    shadows: true,
                },
            ],
        },
    )
    .unwrap();
    let layout = renderer
        .atlas(&bake::AtlasSettings {
            width: 72,
            height: 36,
            padding: 2,
            texels_per_meter: Some(32.),
            ..default()
        })
        .unwrap();
    let map = renderer
        .bake_atlas(
            &layout,
            &bake::BakeSettings {
                samples: 64,
                bounces: 0,
                ..default()
            },
            |_, _| true,
        )
        .unwrap()
        .unwrap();
    let meshes = panels
        .into_iter()
        .map(|source| {
            let obj = layout
                .objects
                .iter()
                .find(|o| o.object == source.id)
                .unwrap();
            assert!(obj.generated);
            let mut mesh = Mesh::new(PrimitiveTopology::TriangleList, default());
            mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, source.positions);
            mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, source.normals);
            mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, source.uvs);
            mesh.insert_indices(Indices::U32(source.indices));
            // Lightmap UVs are per corner. Expand all indexed attributes together.
            mesh.duplicate_vertices();
            mesh.insert_attribute(Mesh::ATTRIBUTE_UV_1, obj.uvs.clone());
            mesh
        })
        .collect();
    (texture(&map.exr().unwrap()), meshes)
}

#[test]
fn bevy_secondary_uvs_cover_the_linear_exr_without_clipping() {
    let (image, meshes) = assets();
    assert_eq!(image.size(), UVec2::new(72, 36));
    for mesh in meshes {
        let Some(VertexAttributeValues::Float32x3(p)) = mesh.attribute(Mesh::ATTRIBUTE_POSITION)
        else {
            panic!()
        };
        let Some(VertexAttributeValues::Float32x2(uv)) = mesh.attribute(Mesh::ATTRIBUTE_UV_1)
        else {
            panic!()
        };
        assert_eq!(mesh.count_vertices(), 6);
        assert_eq!(uv.len(), 6);
        // Unit-square coordinates at texel centers. Each transform stays
        // affine across the two triangles, even when a chart is rotated.
        for y in 0..32 {
            for x in 0..32 {
                let u = (x as f32 + 0.5) / 32.;
                let v = (y as f32 + 0.5) / 32.;
                let world = Vec3::from(p[0]) + Vec3::new(u, v, 0.);
                let [a, b, c] = [uv[0], uv[1], uv[5]].map(Vec2::from);
                let texel = ((a + (b - a) * u + (c - a) * v) * image.size().as_vec2()).as_uvec2();
                let rgb = image.get_color_at(texel.x, texel.y).unwrap().to_linear();
                let pixel = Vec3::new(rgb.red, rgb.green, rgb.blue);
                assert!(
                    pixel.abs_diff_eq(incident(world), 0.005),
                    "{world} -> {pixel}"
                );
            }
        }
    }
}

#[derive(Resource, Default)]
struct Frame(Vec<u8>);

#[test]
#[ignore = "requires a Bevy-compatible graphics adapter"]
fn bevy_pbr_lightmap_matches_the_analytic_frame() {
    let (image, meshes) = assets();
    let mut app = App::new();
    offscreen::graphics(
        &mut app,
        RenderPlugin {
            synchronous_pipeline_compilation: true,
            ..default()
        },
    );
    app.init_resource::<Frame>()
        .insert_resource(GlobalAmbientLight::NONE)
        .insert_resource(ClearColor(Color::BLACK));
    let world = app.world_mut();
    let atlas = world.resource_mut::<Assets<Image>>().add(image);
    for (mesh, color) in meshes.into_iter().zip(ALBEDO) {
        let mesh = world.resource_mut::<Assets<Mesh>>().add(mesh);
        let material = world
            .resource_mut::<Assets<StandardMaterial>>()
            .add(StandardMaterial {
                base_color: Color::linear_rgb(color.x, color.y, color.z),
                reflectance: 0.,
                lightmap_exposure: 1.,
                ..default()
            });
        world.spawn((
            Mesh3d(mesh),
            MeshMaterial3d(material),
            Lightmap {
                image: atlas.clone(),
                uv_rect: Rect::new(0., 0., 1., 1.),
                bicubic_sampling: false,
            },
        ));
    }
    // Twice the density of the bake. This exercises linear filtering across
    // every chart edge, including the join between the two panels.
    let mut target = Image::new_target_texture(128, 64, TextureFormat::Rgba16Float, None);
    target.texture_descriptor.usage |= TextureUsages::COPY_SRC;
    let target = world.resource_mut::<Assets<Image>>().add(target);
    world.spawn(Readback::texture(target.clone())).observe(
        |done: On<ReadbackComplete>, mut frame: ResMut<Frame>| frame.0.clone_from(&done.data),
    );
    world.spawn((
        Camera3d::default(),
        Hdr,
        RenderTarget::Image(target.into()),
        Tonemapping::None,
        Msaa::Off,
        Exposure {
            ev100: -1.2f32.log2(),
        },
        Projection::Orthographic(OrthographicProjection {
            scaling_mode: ScalingMode::Fixed {
                width: 2.,
                height: 1.,
            },
            ..OrthographicProjection::default_3d()
        }),
        Transform::from_xyz(0., 0., 2.),
    ));
    app.finish();
    app.cleanup();
    for _ in 0..10 {
        app.update();
        app.world()
            .resource::<RenderDevice>()
            .poll(PollType::wait_indefinitely())
            .unwrap();
    }
    let bytes = &app.world().resource::<Frame>().0;
    assert_eq!(bytes.len(), 128 * 64 * 8);
    let mut peak = 0f32;
    let mut squared = 0.;
    for (i, pixel) in bytes.as_chunks::<8>().0.iter().enumerate() {
        let x = (i % 128) as f32 + 0.5;
        let y = (i / 128) as f32 + 0.5;
        let p = Vec3::new(x / 64. - 1., 0.5 - y / 64., 0.);
        let expected = incident(p) * ALBEDO[(i % 128) / 64];
        let rgb = Vec3::from_array(std::array::from_fn(|c| {
            f16::from_le_bytes([pixel[2 * c], pixel[2 * c + 1]]).to_f32()
        }));
        let error = rgb - expected;
        peak = peak.max(error.abs().max_element());
        squared += error.length_squared();
    }
    let rms = (squared / (128. * 64. * 3.)).sqrt();
    eprintln!("Bevy linear RGB error, peak {peak:.6}, RMS {rms:.6}");
    assert!(peak < 0.015 && rms < 0.002);
}
