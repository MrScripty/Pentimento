//! Objects that share a shape look like objects with a shape each.
#![cfg(not(target_arch = "wasm32"))]
use glam::{Affine3A, EulerRot, Quat, Vec3};
use pentimento_renderer::*;

/// A closed shape like a pebble, without any symmetry.
fn pebble(id: u64) -> Mesh {
    let (rings, sides) = (10, 16);
    let mut mesh = Mesh {
        id,
        ..Default::default()
    };
    for ring in 0..=rings {
        for side in 0..=sides {
            let (v, u) = (ring as f32 / rings as f32, side as f32 / sides as f32);
            let (up, round) = (v * std::f32::consts::PI, u * std::f32::consts::TAU);
            let out = Vec3::new(up.sin() * round.cos(), up.cos(), up.sin() * round.sin());
            let lumpy = 1. + 0.25 * (2. * out.x + out.y).sin() * (1.5 * out.z - out.y).cos();
            mesh.positions.push((out * lumpy).to_array());
            mesh.uvs.push([4. * u, 2. * v]);
            mesh.colors.push([1., 0.6 + 0.4 * v, 1. - 0.5 * v, 1.]);
        }
    }
    for ring in 0..rings {
        for side in 0..sides {
            let at = ring * (sides + 1) + side;
            let below = at + sides + 1;
            mesh.indices.extend([at, at + 1, below]);
            mesh.indices.extend([at + 1, below + 1, below]);
        }
    }
    mesh
}

/// What holds smoke has to be convex.
fn container(id: u64) -> Mesh {
    let corner = |i: u32| [i & 1, i >> 1 & 1, i >> 2].map(|v| v as f32 - 0.5);
    Mesh {
        id,
        positions: (0..8).map(corner).collect(),
        indices: vec![
            0, 2, 3, 0, 3, 1, 4, 5, 7, 4, 7, 6, 0, 1, 5, 0, 5, 4, 2, 6, 7, 2, 7, 3, 0, 4, 6, 0, 6,
            2, 1, 3, 7, 1, 7, 5,
        ],
        density: Some(Density {
            size: [2, 1, 1],
            values: vec![1., 0.5],
        }),
        ..Default::default()
    }
}

fn materials() -> Vec<Material> {
    let plain = Material::default;
    let tint = |r, g, b| Material {
        base_color: [r, g, b, 1.],
        ..plain()
    };
    vec![
        tint(0.7, 0.7, 0.7),
        Material {
            base_texture: Some(0),
            roughness: 0.4,
            ..plain()
        },
        Material {
            emission: [3., 2., 1.],
            ..tint(0., 0., 0.)
        },
        Material {
            transmission: 1.,
            roughness: 0.05,
            ..plain()
        },
        Material {
            alpha_mode: AlphaMode::Mask(0.5),
            base_texture: Some(0),
            double_sided: true,
            ..plain()
        },
        Material {
            body: Body {
                scatter: 1.,
                reach: [0.1, 0.05, 0.02],
                ..Default::default()
            },
            ..tint(0.9, 0.6, 0.5)
        },
        Material {
            fog: Some(Fog {
                scattering: [6.; 3],
                absorption: [1., 2., 3.],
                ..Default::default()
            }),
            ..plain()
        },
    ]
}

/// A row of pebbles of different stuff, turned, stretched and mirrored.
fn scene(shared: bool, looks: &[usize]) -> Scene {
    let mut floor = Mesh {
        id: 100,
        positions: vec![
            [-9., -1., 9.],
            [9., -1., 9.],
            [9., -1., -9.],
            [-9., -1., -9.],
        ],
        indices: vec![0, 1, 2, 0, 2, 3],
        ..Default::default()
    };
    floor.uvs = vec![[0.; 2]; 4];
    let mut meshes = vec![floor];
    for (i, &material) in looks.iter().enumerate() {
        let i = i as u64;
        let mut mesh = match looks[0] {
            6 => container(i),
            _ => pebble(i),
        };
        if shared && i > 0 {
            mesh = Mesh {
                id: i,
                copy_of: Some(0),
                ..Default::default()
            };
        }
        let n = i as f32;
        let mirror = if i % 2 == 1 { -1. } else { 1. };
        mesh.material = material;
        mesh.transform = Affine3A::from_scale_rotation_translation(
            Vec3::new(0.45 * mirror, 0.5 + 0.1 * n, 0.4),
            Quat::from_euler(EulerRot::XYZ, 0.5 * n, 0.3 + n, 0.2 * n),
            Vec3::new(1.3 * (n - 0.5 * (looks.len() as f32 - 1.)), 0.1, -0.3 * n),
        );
        meshes.push(mesh);
    }
    // Opaque and clear squares.
    let pattern = (0..16).flat_map(|i| match (i % 4 + i / 4) % 2 {
        0 => [200, 80, 40, 255],
        _ => [60, 140, 220, 0],
    });
    Scene {
        meshes,
        materials: materials(),
        textures: vec![Texture {
            width: 4,
            height: 4,
            rgba: pattern.collect(),
            srgb: true,
            repeats: true,
            ..Default::default()
        }],
    }
}

fn shoot(scene: Scene, device: RenderDevice) -> Vec<Vec3> {
    let lights = Lights {
        environment: [0.3, 0.4, 0.5],
        sources: Vec::new(),
    };
    let mut renderer = Renderer::new(scene, lights).unwrap();
    let mut job = Job {
        device,
        ..Default::default()
    };
    let view = &mut job.settings;
    // The card keeps glowing faces in another order for copies, so it chooses others.
    let samples = if device == RenderDevice::Cpu { 32 } else { 512 };
    (view.width, view.height, view.samples, view.bounces) = (72, 32, samples, 4);
    (view.eye, view.target) = ([0., 1.2, 6.], [0., -0.1, 0.]);
    (view.vertical_fov, view.denoise) = (30., false);
    let frame = renderer.render(&job, |_, _| true).unwrap().unwrap();
    frame
        .pixels()
        .map(|[r, g, b, _]| Vec3::new(r, g, b))
        .collect()
}

/// The same numbers make both pictures, so that only rounding sets them apart.
fn compare(a: &[Vec3], b: &[Vec3], most: f32) {
    assert!(a.iter().any(|p| p.max_element() > 0.5), "something glows");
    let mean = |all: &[Vec3]| all.iter().sum::<Vec3>() / all.len() as f32;
    let (x, y) = (mean(a), mean(b));
    assert!(((x - y) / x).abs().max_element() < 0.01, "{x} {y}");
    let off = a
        .iter()
        .zip(b)
        .filter(|(a, b)| (**a - **b).abs().max_element() > 0.05);
    let off = off.count() as f32 / a.len() as f32;
    assert!(off < most, "{off} of the pixels differ");
}

const SOLID: [usize; 6] = [0, 1, 2, 3, 4, 5];
const SMOKY: [usize; 3] = [6, 2, 6];

fn same(device: RenderDevice) {
    for looks in [&SOLID[..], &SMOKY] {
        let one = shoot(scene(false, looks), device);
        compare(&one, &shoot(scene(true, looks), device), 0.03);
    }
}

#[test]
fn copies_look_like_meshes_of_their_own() {
    same(RenderDevice::Cpu);
}

#[cfg(feature = "gpu")]
#[test]
#[ignore = "requires a hardware GPU"]
fn the_card_sees_the_same_copies() {
    same(RenderDevice::Gpu);
    let copies = |device| shoot(scene(true, &SOLID), device);
    let mean = |all: Vec<Vec3>| all.iter().sum::<Vec3>() / all.len() as f32;
    let (a, b) = (
        mean(copies(RenderDevice::Cpu)),
        mean(copies(RenderDevice::Gpu)),
    );
    assert!(((a - b) / a).abs().max_element() < 0.02, "{a} {b}");
}

#[test]
fn copies_bring_no_shape_of_their_own() {
    let refused = |change: fn(&mut Vec<Mesh>)| {
        let mut scene = scene(true, &[0, 0, 0]);
        change(&mut scene.meshes);
        Renderer::new(scene, Lights::default()).err().unwrap()
    };
    assert!(refused(|m| m[2].copy_of = Some(7)).contains("isn't there"));
    assert!(refused(|m| m[2].copy_of = Some(2)).contains("isn't there"));
    assert!(refused(|m| m[2].positions = vec![[0.; 3]]).contains("of its own"));
    assert!(refused(|m| m[1].moves = vec![Move::default()]).contains("move"));
    assert!(refused(|m| m[2].transform = Affine3A::ZERO).contains("transform"));
    let far = |m: &mut Vec<Mesh>| m[2].transform = Affine3A::from_scale(Vec3::splat(3e38));
    assert!(refused(far).contains("transform"));
}
