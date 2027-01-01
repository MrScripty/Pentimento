//! Nested interfaces exercised through public CPU and hardware render paths.
#![cfg(not(target_arch = "wasm32"))]
use glam::{Vec3, Vec4};
use pentimento_renderer::*;
use std::f32::consts::PI;

const OUTER: Vec3 = Vec3::new(0.6, 1., 0.8);
const INNER: Vec3 = Vec3::new(0.5, 0.75, 1.);

fn dielectric(ior: f32, tint: Vec3) -> Material {
    Material {
        base_color: tint.extend(1.).to_array(),
        transmission: 1.,
        roughness: 0.,
        ior,
        dielectric_f0: [0.; 3],
        ..Default::default()
    }
}

fn bounds(id: u64, extent: Vec3) -> Mesh {
    let mut mesh = Mesh {
        id,
        material: id as usize - 1,
        ..Default::default()
    };
    // Separate corners preserve flat normals at the edges.
    for axis in 0..3 {
        for sign in [-1., 1.] {
            let corner = mesh.positions.len() as u32;
            for (s, t) in [(-1., -1.), (1., -1.), (1., 1.), (-1., 1.)] {
                let mut point = Vec3::ZERO;
                point[axis] = sign;
                point[(axis + 1) % 3] = s * sign;
                point[(axis + 2) % 3] = t;
                mesh.positions.push((point * extent).to_array());
            }
            mesh.indices.extend([0, 1, 2, 2, 3, 0].map(|i| corner + i));
        }
    }
    mesh
}

fn request(bounces: u32) -> Job {
    Job {
        settings: RenderSettings {
            width: 8,
            height: 6,
            eye: [0., 0., 3.],
            target: [0., 0., 0.],
            vertical_fov: 1.,
            samples: 16,
            bounces,
            ..Job::default().settings
        },
        ..Job::default()
    }
}

fn nested(z: f32) -> Renderer {
    let mut plate = bounds(3, Vec3::new(1., 1., 0.05));
    plate.transform.translation.z = z;
    let scene = Scene {
        meshes: vec![
            bounds(1, Vec3::splat(2.)),
            bounds(2, Vec3::splat(1.5)),
            plate,
        ],
        materials: vec![
            dielectric(1.5, OUTER),
            dielectric(1.25, INNER),
            Material {
                base_color: [0., 0., 0., 1.],
                dielectric_f0: [1.; 3],
                roughness: 1.,
                ..Default::default()
            },
        ],
        ..Default::default()
    };
    let light = Lights {
        environment: [0.; 3],
        sources: vec![Light::Directional {
            direction: [0., 0., 1.],
            color: [1.; 3],
            intensity: PI,
            shadows: false,
        }],
    };
    Renderer::new(scene, light).unwrap()
}

fn mean(frame: &Frame) -> Vec4 {
    frame.pixels().map(Vec4::from).sum::<Vec4>() / frame.pixels().count() as f32
}

#[test]
fn nested_indices_telescope_and_restore_the_outer_medium_on_exit() {
    // At normal incidence a fully reflective roughness-one GGX surface
    // under a π-intensity lamp returns 1/4. Each transmission scales it
    // by (n_incident / n_transmitted)^2 and tints only on entry.
    for (z, depth, index) in [(0., 2, 1.25f32), (-1.75, 3, 1.5)] {
        let frame = nested(z)
            .render(&request(depth), |_, _| true)
            .unwrap()
            .unwrap();
        let expected = (OUTER * INNER * (0.25 / index.powi(2))).extend(1.);
        let actual = mean(&frame);
        assert!(
            actual.abs_diff_eq(expected, 0.002),
            "{actual} vs {expected}"
        );
    }
}

fn intersecting() -> Renderer {
    let mut inner = bounds(2, Vec3::splat(1.5));
    inner.transform.translation.z = -1.;
    Renderer::new(
        Scene {
            meshes: vec![bounds(1, Vec3::splat(2.)), inner],
            materials: vec![dielectric(1., OUTER), dielectric(1., INNER)],
            ..Default::default()
        },
        Lights::default(),
    )
    .unwrap()
}

#[test]
fn contradictory_exit_order_fails_the_frame() {
    let err = intersecting()
        .render(&request(3), |_, _| true)
        .err()
        .unwrap();
    assert!(err.contains("glass nesting"), "{err}");
}

#[test]
fn an_initial_exit_uses_the_inside_index_and_does_not_tint() {
    let scene = Scene {
        meshes: vec![bounds(1, Vec3::splat(2.))],
        materials: vec![dielectric(1.5, Vec3::ZERO)],
        ..Default::default()
    };
    let mut request = request(1);
    request.settings.eye = [0., 0., 1.];
    let mut renderer = Renderer::new(scene, Lights::default()).unwrap();
    let frame = renderer.render(&request, |_, _| true).unwrap().unwrap();
    assert!(mean(&frame).abs_diff_eq(Vec3::splat(2.25).extend(1.), 0.002));
}

#[cfg(feature = "gpu")]
#[test]
#[ignore = "requires a hardware compute adapter"]
fn nested_solid_matches_on_the_gpu() {
    let mut renderer = nested(0.);
    let mut request = request(2);
    let cpu = renderer.render(&request, |_, _| true).unwrap().unwrap();
    request.device = RenderDevice::Gpu;
    let gpu = renderer.render(&request, |_, _| true).unwrap().unwrap();
    assert!(mean(&cpu).abs_diff_eq(mean(&gpu), 0.002));
    let err = intersecting().render(&request, |_, _| true).err().unwrap();
    assert!(err.contains("glass nesting"), "{err}");
}

#[test]
fn oblique_ray_reaches_the_position_predicted_by_snell_in_each_medium() {
    let angle = 40f32.to_radians();
    let slope = |n: f32| (angle.sin() / n).asin().tan();
    let mut target = bounds(3, Vec3::new(0.03, 0.03, 0.01));
    target.transform.translation.x = 0.5 * slope(1.5) + 1.5 * slope(1.25);
    target.transform.translation.z = -0.01;
    let scene = Scene {
        meshes: vec![
            bounds(1, Vec3::splat(2.)),
            bounds(2, Vec3::splat(1.5)),
            target,
        ],
        materials: vec![
            dielectric(1.5, Vec3::ONE),
            dielectric(1.25, Vec3::ONE),
            Material {
                unlit: true,
                base_color: [1.; 4],
                ..Default::default()
            },
        ],
        ..Default::default()
    };
    let lights = Lights {
        environment: [0.; 3],
        sources: Vec::new(),
    };
    let scene = ProbeScene::for_rays(scene, lights, ColorSpace::Rec709).unwrap();
    let origin = Vec3::new(-angle.tan(), 0., 3.);
    let dir = Vec3::new(angle.sin(), 0., -angle.cos());
    let mut hits = 0;
    for seed in 0..128 {
        let value = scene.radiance(origin, dir, 2, seed).unwrap().x;
        if value > 0. {
            assert!((value - 1. / 1.25f32.powi(2)).abs() < 1e-5);
            hits += 1;
        }
    }
    // The GGX model has a small minimum width even on polished surfaces.
    assert!(hits >= 120, "Only {hits} rays reached the inner target");
}

/// A solid block in light that comes evenly from everywhere.
fn dispersed(dispersion: f32) -> Renderer {
    let glass = Material {
        dispersion,
        ..dielectric(1.6, Vec3::ONE)
    };
    let scene = Scene {
        meshes: vec![bounds(1, Vec3::new(0.7, 0.5, 0.6))],
        materials: vec![glass],
        ..Default::default()
    };
    let even = Lights {
        environment: [1.; 3],
        ..Default::default()
    };
    Renderer::new(scene, even).unwrap()
}

#[test]
fn glass_that_spreads_the_colors_keeps_even_light_white() {
    let mut job = request(24);
    job.settings.samples = 4096;
    (job.settings.eye, job.settings.target) = ([2., 1.4, 2.4], [0.; 3]);
    let frame = dispersed(1.).render(&job, |_, _| true).unwrap().unwrap();
    for pixel in frame.pixels() {
        let rgb = Vec3::from_slice(&pixel[..3]);
        assert!(rgb.abs_diff_eq(Vec3::ONE, 0.08), "{rgb}");
    }
}

#[test]
fn a_prism_sends_red_and_blue_to_different_places() {
    // The line of sight meets a slanted face, so that colors part. A lamp as narrow as a
    // pixel is replaced by the edge of a glowing wall behind the block.
    // The leaning face bends the sight to this side by about as much.
    let edge = -1.2;
    let picture = |dispersion: f32| {
        let mut glass = bounds(1, Vec3::new(1., 1., 0.4));
        for p in &mut glass.positions {
            // The rear face leans, so both sides are not parallel.
            if p[2] < 0. {
                p[2] += 0.35 * p[0];
            }
        }
        let wall = Mesh {
            id: 2,
            material: 1,
            positions: vec![
                [edge, -9., -6.],
                [edge + 9., -9., -6.],
                [edge + 9., 9., -6.],
                [edge, 9., -6.],
            ],
            indices: vec![0, 1, 2, 2, 3, 0],
            ..Default::default()
        };
        let scene = Scene {
            meshes: vec![glass, wall],
            materials: vec![
                Material {
                    dispersion,
                    ..dielectric(1.6, Vec3::ONE)
                },
                Material {
                    base_color: [0., 0., 0., 1.],
                    dielectric_f0: [0.; 3],
                    emission: [1.; 3],
                    double_sided: true,
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let dark = Lights {
            environment: [0.; 3],
            ..Default::default()
        };
        let mut job = request(4);
        (job.settings.width, job.settings.height) = (160, 16);
        job.settings.samples = 400;
        job.settings.vertical_fov = 1.;
        let frame = Renderer::new(scene, dark)
            .unwrap()
            .render(&job, |_, _| true)
            .unwrap()
            .unwrap();
        let row = frame.pixels().take(160).collect::<Vec<_>>();
        // How far the wall covers the row, which is where its edge is seen.
        [0, 1, 2].map(|c| row.iter().map(|p| p[c]).sum::<f32>())
    };
    let plain = picture(0.);
    eprintln!("The edge of the wall is at {plain:?}");
    assert!(
        (plain[0] - plain[2]).abs() < 1e-3 && plain[0] > 5. && plain[0] < 155.,
        "{plain:?}"
    );
    let parted = picture(1.);
    eprintln!("and at {parted:?} with the colors apart");
    assert!((parted[0] - parted[2]).abs() > 4., "{parted:?}");
    assert!(
        (parted[0] - plain[0]).signum() != (parted[2] - plain[2]).signum(),
        "{parted:?}"
    );
    assert!((parted[1] - plain[1]).abs() < 1.5, "{parted:?} {plain:?}");
}
