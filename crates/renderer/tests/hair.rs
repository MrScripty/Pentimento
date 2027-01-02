//! Strands of hair scatter light without loss, and both devices see the same ones.
#![cfg(not(target_arch = "wasm32"))]
use glam::{Affine3A, Quat, Vec3};
use pentimento_renderer::*;

/// A tuft of strands that stand beside each other and bend to one side.
fn tuft(id: u64, side: u32, radius: f32) -> Mesh {
    let mut mesh = Mesh {
        id,
        ..Default::default()
    };
    let (count, points) = (side * side, 7);
    for i in 0..count {
        // Spread evenly without rows.
        let (x, z) = (
            (i as f32 * 0.754_877_7).fract() - 0.5,
            (i as f32 * 0.569_840_3).fract() - 0.5,
        );
        for j in 0..points {
            let up = j as f32 / (points - 1) as f32;
            let bend = 0.3 * up * up;
            mesh.positions.push([x + bend, up - 0.5, z + 0.2 * bend]);
            mesh.uvs.push([x + 0.5, up]);
            mesh.colors.push([1., 1. - 0.4 * up, 1. - 0.6 * up, 1.]);
        }
    }
    mesh.strands = Some(Strands {
        points: vec![points; count as usize],
        radii: vec![radius],
    });
    mesh
}

fn hair(color: [f32; 3]) -> Material {
    Material {
        base_color: [color[0], color[1], color[2], 1.],
        roughness: 0.3,
        ior: 1.55,
        ..Default::default()
    }
}

fn shoot(
    scene: &Scene,
    lights: Lights,
    device: RenderDevice,
    samples: u32,
    bounces: u32,
) -> Vec<Vec3> {
    let mut renderer = Renderer::new(scene.clone(), lights).unwrap();
    let mut job = Job {
        device,
        ..Default::default()
    };
    let view = &mut job.settings;
    (view.width, view.height, view.samples, view.bounces) = (24, 24, samples, bounces);
    (view.eye, view.target) = ([0., 0.2, 4.], [0.1, 0., 0.]);
    (view.vertical_fov, view.denoise) = (16., false);
    let frame = renderer.render(&job, |_, _| true).unwrap().unwrap();
    frame
        .pixels()
        .map(|[r, g, b, _]| Vec3::new(r, g, b))
        .collect()
}

fn mean(all: &[Vec3]) -> Vec3 {
    all.iter().sum::<Vec3>() / all.len() as f32
}

fn sky(light: f32) -> Lights {
    Lights {
        environment: [light; 3],
        sources: Vec::new(),
    }
}

fn of(mesh: Mesh, material: Material) -> Scene {
    Scene {
        meshes: vec![mesh],
        materials: vec![material],
        ..Default::default()
    }
}

/// White hair can't be told from even light around it.
fn furnace(device: RenderDevice) {
    let mut mesh = tuft(1, 12, 0.02);
    mesh.colors.clear();
    let pixels = shoot(&of(mesh, hair([1.; 3])), sky(1.), device, 256, 200);
    let found = mean(&pixels).x;
    assert!((found - 1.).abs() < 0.02, "{found}");
    let most = pixels.iter().map(|p| (p.x - 1.).abs()).fold(0., f32::max);
    assert!(most < 0.25, "{most}");
}

#[test]
fn white_hair_loses_no_light() {
    furnace(RenderDevice::Cpu);
}

/// A lamp that is sampled gives as much light as the same one that paths find by chance.
#[test]
fn lamps_and_glowing_shapes_light_hair_alike() {
    let panel = |size: f32, place: Vec3| Mesh {
        id: 2,
        positions: vec![
            [-size, -size, 0.],
            [size, -size, 0.],
            [size, size, 0.],
            [-size, size, 0.],
        ],
        indices: vec![0, 1, 2, 0, 2, 3],
        transform: Affine3A::from_rotation_translation(
            Quat::from_rotation_arc(Vec3::Z, -place.normalize()),
            place,
        ),
        material: 1,
        ..Default::default()
    };
    let place = Vec3::new(3., 3., 2.);
    let mut scene = of(tuft(1, 12, 0.02), hair([0.8, 0.5, 0.3]));
    scene.meshes.push(panel(0.25, place));
    scene.materials.push(Material {
        emission: [40.; 3],
        base_color: [0., 0., 0., 1.],
        ..Default::default()
    });
    let glowing = mean(&shoot(&scene, sky(0.), RenderDevice::Cpu, 512, 3));
    // From so far, the panel is as good as a point.
    scene.meshes.pop();
    scene.materials.pop();
    let lamp = Lights {
        environment: [0.; 3],
        sources: vec![Light::Point {
            position: place.to_array(),
            color: [1.; 3],
            // Light goes out over the whole sphere.
            intensity: 40. * 0.25 * 4. * std::f32::consts::PI,
            shadows: true,
        }],
    };
    let lamp = mean(&shoot(&scene, lamp, RenderDevice::Cpu, 512, 3));
    assert!(
        ((glowing - lamp) / lamp).abs().max_element() < 0.06,
        "{glowing} {lamp}"
    );
}

#[test]
fn strands_are_checked() {
    let refused = |change: fn(&mut Scene)| {
        let mut scene = of(tuft(1, 2, 0.01), hair([0.5; 3]));
        change(&mut scene);
        Renderer::new(scene, sky(1.)).err().unwrap()
    };
    let strands = |s: &mut Scene| s.meshes[0].strands.take().unwrap();
    assert!(
        refused(|s| s.meshes[0].strands.as_mut().unwrap().points[0] = 1).contains("two points")
    );
    assert!(
        refused(|s| s.meshes[0].strands.as_mut().unwrap().radii = vec![0.]).contains("above zero")
    );
    assert!(refused(|s| s.meshes[0].indices = vec![0, 1, 2]).contains("indices"));
    assert!(refused(|s| s.materials[0].fog = Some(Fog::default())).contains("fog"));
    let mut scene = of(tuft(1, 2, 0.01), hair([0.5; 3]));
    strands(&mut scene);
    assert!(Renderer::new(scene, sky(1.)).is_err());
}

/// Copies and hair of its own, one of them turned and larger, and one that moves.
fn heads(shared: bool, moving: bool) -> Scene {
    let mut scene = of(tuft(1, 10, 0.02), hair([0.8, 0.5, 0.3]));
    scene.meshes[0].transform = Affine3A::from_translation(Vec3::new(-0.3, 0.1, 0.));
    let mut other = tuft(2, 10, 0.02);
    if shared {
        other = Mesh {
            id: 2,
            copy_of: Some(1),
            ..Default::default()
        };
    }
    other.transform = Affine3A::from_scale_rotation_translation(
        Vec3::splat(0.6),
        Quat::from_rotation_z(0.9),
        Vec3::new(0.4, -0.2, 0.5),
    );
    if moving {
        let transform = Affine3A::from_translation(Vec3::new(0.2, 0.3, 0.)) * other.transform;
        other.moves = vec![Move {
            transform,
            ..Default::default()
        }];
    }
    scene.meshes.push(other);
    scene
}

fn lamps() -> Lights {
    Lights {
        environment: [0.2, 0.3, 0.4],
        sources: vec![Light::Directional {
            direction: [0.5, 0.7, 0.4],
            color: [1.; 3],
            intensity: 3.,
            shadows: true,
        }],
    }
}

#[test]
fn copies_of_hair_look_like_hair_of_their_own() {
    let [own, copy] =
        [false, true].map(|shared| shoot(&heads(shared, false), lamps(), RenderDevice::Cpu, 64, 4));
    let off = own
        .iter()
        .zip(&copy)
        .map(|(a, b)| (*a - *b).abs().max_element());
    let off = off.sum::<f32>() / own.len() as f32;
    assert!(off < 0.02, "{off}");
}

#[cfg(feature = "gpu")]
#[test]
#[ignore = "requires a hardware graphics adapter"]
fn the_card_sees_the_same_hair() {
    furnace(RenderDevice::Gpu);
    for (shared, moving) in [(false, false), (true, false), (false, true)] {
        let scene = heads(shared, moving);
        let shoot = |device| shoot(&scene, lamps(), device, 1024, 4);
        let (a, b) = (shoot(RenderDevice::Cpu), shoot(RenderDevice::Gpu));
        let (x, y) = (mean(&a), mean(&b));
        assert!(
            ((x - y) / x).abs().max_element() < 0.01,
            "{shared} {moving}: {x} {y}"
        );
        let off = a.iter().zip(&b).map(|(a, b)| (*a - *b).abs().max_element());
        let off = off.sum::<f32>() / a.len() as f32;
        assert!(off < 0.03, "{shared} {moving}: {off}");
    }
}
