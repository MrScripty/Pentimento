//! Light that spreads below a surface is moved, neither added nor lost.
#![cfg(not(target_arch = "wasm32"))]
use pentimento_renderer::*;

fn square(id: u64, size: f32, z: f32, up: bool, material: usize) -> Mesh {
    Mesh {
        id,
        positions: vec![
            [-size, -size, z],
            [size, -size, z],
            [size, size, z],
            [-size, size, z],
        ],
        indices: if up {
            vec![0, 1, 2, 0, 2, 3]
        } else {
            vec![0, 2, 1, 0, 3, 2]
        },
        material,
        ..Default::default()
    }
}

/// Mean light of a small flat patch, seen from straight above.
fn patch(scatter: f32, bounces: u32, sky: f32, emitter: bool) -> f32 {
    let skin = Material {
        base_color: [0.6, 0.6, 0.6, 1.],
        roughness: 0.7,
        body: Body {
            scatter,
            reach: [0.03; 3],
            ..Default::default()
        },
        ..Default::default()
    };
    let lamp = Material {
        base_color: [0., 0., 0., 1.],
        emission: [3.; 3],
        ..Default::default()
    };
    let mut meshes = vec![square(1, 6., 0., true, 0)];
    if emitter {
        meshes.push(square(2, 1., 2., false, 1));
    }
    let scene = Scene {
        meshes,
        materials: vec![skin, lamp],
        ..Default::default()
    };
    let lights = Lights {
        environment: [sky; 3],
        sources: Vec::new(),
    };
    let mut renderer = Renderer::new(scene, lights).unwrap();
    let mut job = Job::default();
    job.settings.width = 32;
    job.settings.height = 32;
    job.settings.samples = 256;
    job.settings.bounces = bounces;
    job.settings.denoise = false;
    job.settings.eye = [0., 0.01, 1.];
    job.settings.vertical_fov = 12.;
    let frame = renderer.render(&job, |_, _| true).unwrap().unwrap();
    let count = frame.pixels().len() as f32;
    frame.pixels().map(|p| p[1]).sum::<f32>() / count
}

#[test]
fn skin_returns_as_much_even_light_as_a_matte_surface() {
    for (sky, emitter) in [(1., false), (0., true)] {
        for bounces in [0, 1, 3] {
            let matte = patch(0., bounces, sky, emitter);
            let skin = patch(1., bounces, sky, emitter);
            let ratio = skin / matte;
            assert!(matte > 0.05, "{matte}");
            assert!(
                (ratio - 1.).abs() < 0.03,
                "bounces {bounces}, emitter {emitter}: {skin} instead of {matte}"
            );
        }
    }
}

/// A closed ball with a radius of half a metre, or a box.
fn body(round: bool) -> Mesh {
    let steps = if round { 48 } else { 1 };
    let (mut positions, mut indices) = (Vec::new(), Vec::new());
    // Six squares of a cube, blown up to a ball.
    for side in 0..6 {
        let (axis, sign) = (side / 2, if side % 2 == 0 { 1. } else { -1. });
        let first = positions.len() as u32;
        for v in 0..=steps {
            for u in 0..=steps {
                let [u, v] = [u, v].map(|n| 2. * n as f32 / steps as f32 - 1.);
                let mut at = [0.; 3];
                (at[axis], at[(axis + 1) % 3], at[(axis + 2) % 3]) = (sign, sign * u, v);
                let size = at.iter().map(|x| x * x).sum::<f32>().sqrt();
                let scale = if round { 0.5 / size } else { 1. };
                positions.push(at.map(|x| x * scale));
            }
        }
        for v in 0..steps {
            for u in 0..steps {
                let a = first + v * (steps + 1) + u;
                let b = a + steps + 1;
                indices.extend([a, a + 1, b + 1, a, b + 1, b]);
            }
        }
    }
    Mesh {
        id: 1,
        normals: if round { positions.clone() } else { Vec::new() },
        positions,
        indices,
        ..Default::default()
    }
}

/// The middle of a waxy body in even light from everywhere.
fn wax(mesh: Mesh, color: [f32; 3], reach: f32, device: RenderDevice) -> [f32; 3] {
    let material = Material {
        base_color: [color[0], color[1], color[2], 1.],
        body: Body {
            reflections: 0.,
            scatter: 1.,
            reach: [reach, reach * 0.5, reach * 0.2],
            glow: 1.,
            ..Default::default()
        },
        roughness: 1.,
        ..Default::default()
    };
    let scene = Scene {
        meshes: vec![mesh],
        materials: vec![material],
        ..Default::default()
    };
    let mut renderer = Renderer::new(scene, Lights::default()).unwrap();
    let mut job = Job {
        device,
        ..Default::default()
    };
    (job.settings.width, job.settings.height) = (32, 32);
    (job.settings.samples, job.settings.bounces) = (256, 2);
    job.settings.denoise = false;
    job.settings.eye = [0., 0., 4.];
    job.settings.target = [0.; 3];
    job.settings.vertical_fov = 6.;
    let frame = renderer.render(&job, |_, _| true).unwrap().unwrap();
    let count = frame.pixels().len() as f32;
    let sum = frame
        .pixels()
        .fold([0.; 3], |sum, p| [0, 1, 2].map(|c| sum[c] + p[c]));
    sum.map(|v| v / count)
}

#[test]
fn white_wax_keeps_all_light_at_any_size() {
    for reach in [0.02, 0.3, 2., 20.] {
        let seen = wax(body(true), [1.; 3], reach, RenderDevice::Cpu);
        let even = seen.iter().all(|v| (v - 1.).abs() < 0.02);
        assert!(even, "{reach}: {seen:?}");
    }
}

#[test]
fn a_thick_body_has_its_color_and_a_small_one_is_lighter() {
    let color = [0.8, 0.5, 0.2];
    let thick = wax(body(false), color, 0.05, RenderDevice::Cpu);
    let close = |a: [f32; 3], b: [f32; 3]| (0..3).all(|c| (a[c] - b[c]).abs() < 0.02);
    assert!(close(thick, color), "{thick:?}");
    // Light leaves it before all of its turns. It never gets darker than a flat one.
    let small = wax(body(true), color, 3., RenderDevice::Cpu);
    assert!((0..3).all(|c| small[c] > color[c]), "{small:?}");
}

#[cfg(feature = "gpu")]
#[test]
#[ignore = "requires a hardware graphics adapter"]
fn the_card_sees_the_same_wax() {
    for reach in [0.05, 0.8, 5.] {
        let [slow, fast] = [RenderDevice::Cpu, RenderDevice::Gpu]
            .map(|device| wax(body(true), [0.9, 0.6, 0.3], reach, device));
        let same = (0..3).all(|c| (slow[c] - fast[c]).abs() < 0.01);
        assert!(same, "{reach}: {slow:?} {fast:?}");
    }
}
