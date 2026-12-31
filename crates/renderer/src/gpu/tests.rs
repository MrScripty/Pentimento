use super::*;
use crate::{Light, Lights, Material, Mesh, Scene};

fn layers(count: usize) -> Studio {
    let mut scene = Scene {
        materials: vec![Material::default()],
        ..Default::default()
    };
    for layer in 0..count {
        // Enough objects and enough faces per object for both hierarchies
        // to split, with original indices different from spatial order.
        let mut piece = Mesh {
            id: layer as u64,
            transform: glam::Affine3A::from_translation(Vec3::Z * layer as f32),
            ..Default::default()
        };
        for x in (0..12).rev() {
            let x = x as f32;
            piece
                .positions
                .extend([[x, 0., 0.], [x + 1., 0., 0.], [x, 1., 0.]]);
            piece.normals.extend([[0., 0., 1.]; 3]);
        }
        piece.indices = (0..piece.positions.len() as u32).collect();
        scene.meshes.push(piece);
    }
    let lights = Lights::default();
    Studio::new(scene, lights).unwrap()
}

#[test]
fn triangle_upload_respects_device_limit_at_exact_capacity() {
    let scene = layers(7);
    let limit = 7 * 12 * 48;
    let tree = tree::Tree::pack(&scene.index, &scene.objects, limit).unwrap();
    assert_eq!(tree.triangles.len(), 84);
    assert_eq!(
        tree::Tree::pack(&scene.index, &scene.objects, limit - 1)
            .err()
            .as_deref(),
        Some("The scene exceeds the GPU storage buffer limit")
    );
}

#[test]
#[ignore = "requires a hardware compute adapter"]
fn closest_hits_match_cpu_in_both_directions_and_after_buffer_reuse() {
    let scene = layers(7);
    let mut gpu = Intersector::new(&scene).unwrap();
    eprintln!("GPU closest hits on {}", gpu.name());
    let cases = [
        (Vec3::new(1.25, 0.5, 10.), -Vec3::Z),
        (Vec3::new(2.5, 0.25, -1.), Vec3::Z),
        (Vec3::new(5., 0., 1.5), Vec3::Z),
        (Vec3::new(-1., 0.25, 1.5), Vec3::Z),
        (Vec3::new(0.8, 0.9, 1.5), -Vec3::Z),
        (Vec3::new(3., 0.25, 0.5), Vec3::new(0.5, 0., 1.).normalize()),
    ]
    .map(|(origin, dir)| (origin, dir, f32::INFINITY));
    let expected = cases.map(|(origin, dir, distance)| {
        scene.index.nearest(origin, dir, distance, |i, max| {
            let hit = scene.objects[i as usize].surface.raycast(
                origin,
                dir,
                max,
                painting::FaceSides::Both,
            )?;
            Some((hit.t, (i as usize, hit.point)))
        })
    });
    let (object, first) = expected[0].unwrap();
    assert_eq!((object, first.face), (6, 10));
    assert_eq!(first.barycentric, Vec3::new(0.25, 0.25, 0.5));
    for count in [MAX_RAYS, 67, 1, 0] {
        let rays: Vec<_> = cases.iter().copied().cycle().take(count).collect();
        let hits = gpu.intersect(&rays).unwrap();
        assert_eq!(hits.len(), count);
        for (actual, expected) in hits.iter().zip(expected.iter().cycle()) {
            match (actual, expected) {
                (None, None) => {}
                (Some((a, p)), Some((b, q))) => {
                    assert_eq!((a, p.face), (b, q.face));
                    assert!(p.position.abs_diff_eq(q.position, 1e-5));
                    assert!(p.barycentric.abs_diff_eq(q.barycentric, 1e-5));
                }
                _ => panic!("GPU {actual:?}, CPU {expected:?}"),
            }
        }
    }
    assert_eq!(
        gpu.intersect(&vec![cases[0]; MAX_RAYS + 1]).unwrap_err(),
        "GPU ray batch exceeds capacity"
    );
    assert_eq!(
        Intersector::new(&layers(0))
            .unwrap()
            .intersect(&cases)
            .unwrap(),
        vec![None; cases.len()]
    );
}

#[test]
#[ignore = "requires a hardware compute adapter"]
fn analytic_shadows_stop_at_lamp_and_transmit_through_glass() {
    use super::super::{LightPath, Random};
    let mut scene = layers(2);
    let tint = Vec3::new(0.5, 0.25, 0.125);
    scene.materials[0].base_color = tint.extend(1.).to_array();
    scene.materials.push(Material::default());
    scene.objects[1].material = 1;
    let mut gpu = Intersector::new(&scene).unwrap();

    // Camera inside the gap looking up at z=1. The lamp is below the
    // second plane (z=0), then in front of it. Isolate this single lamp.
    let mut measure = |lamp_z: f32, glass: f32| {
        scene.lights = Box::new(Lights {
            environment: [0.; 3],
            sources: vec![Light::Point {
                position: [0.25, 0.25, lamp_z],
                color: [1.; 3],
                intensity: 10.,
                shadows: true,
            }],
        });
        scene.materials[0].transmission = glass;
        let mut path = LightPath::new(Vec3::new(0.25, 0.25, 0.5), Vec3::Z, Random::seeded(1));
        let hit = scene
            .visible(path.origin, path.dir, &mut path.random)
            .unwrap();
        let reference = scene.direct(&hit, &mut path);
        path.random = Random::seeded(1);
        let actual = gpu.wave(&scene, &mut [&mut path]).unwrap()[0].1;
        assert!(
            actual.abs_diff_eq(reference, 1e-6),
            "{actual} versus {reference}"
        );
        actual
    };
    assert_eq!(measure(-1., 0.), Vec3::ZERO);
    let through = measure(-1., 1.);
    assert!(through.min_element() > 0.);
    assert!((through.x / through.z - 4.).abs() < 1e-5);
    assert!(measure(0.25, 0.).min_element() > 0.);
}

#[test]
#[ignore = "requires a hardware compute adapter"]
fn gpu_denoise_render_matches_cpu_in_aces_with_stochastic_coverage() {
    use crate::{AlphaMode, ColorSpace, Job, RenderDevice, Renderer};
    let scene = Scene {
        meshes: vec![Mesh {
            id: 1,
            positions: vec![[-4., -4., 0.], [4., -4., 0.], [0., 4., 0.]],
            indices: vec![0, 1, 2],
            ..Mesh::default()
        }],
        materials: vec![Material {
            base_color: [0.75, 0.35, 0.2, 0.65],
            alpha_mode: AlphaMode::Blend,
            ..Material::default()
        }],
        ..Scene::default()
    };
    let mut renderer = Renderer::with_space(scene, Lights::default(), ColorSpace::AcesCg).unwrap();
    let mut job = Job::default();
    job.settings.width = 19;
    job.settings.height = 17;
    job.settings.eye = [0., 0., 2.];
    job.settings.samples = 8;
    job.settings.transparent = true;
    job.settings.denoise = true; // Native selection must override the saved filter.
    job.denoise = true;
    job.passes = true;
    let mut render = |options: &Job| renderer.render(options, |_, _| true).unwrap().unwrap();
    let cpu = render(&job);
    job.device = RenderDevice::Gpu;
    let gpu = render(&job);
    eprintln!("Filtered beauty integration on {}", gpu.report.device);
    assert_eq!(gpu.report.paths, cpu.report.paths);
    job.settings.denoise = false;
    job.denoise = false;
    let raw = render(&job);
    let mut changed = false;
    for ((a, b), c) in cpu.pixels().zip(gpu.pixels()).zip(raw.pixels()) {
        assert_eq!(a[3], b[3]);
        assert_eq!(b[3], c[3]);
        for k in 0..3 {
            assert!((a[k] - b[k]).abs() < 2e-5, "CPU {a:?} GPU {b:?}");
            changed |= (b[k] - c[k]).abs() > 1e-5;
        }
    }
    assert!(
        changed,
        "expected filtered radiance to differ from raw samples"
    );
}
