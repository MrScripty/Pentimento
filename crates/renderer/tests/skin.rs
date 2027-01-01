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
