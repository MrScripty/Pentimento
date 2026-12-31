use super::*;
use crate::{ColorSpace, Frame, Material, Mesh, RenderDevice, RenderSettings, Renderer, Scene};

fn panel(id: u64, z: f32) -> Mesh {
    Mesh {
        id,
        positions: vec![[-5., -5., z], [5., -5., z], [0., 5., z]],
        indices: vec![0, 1, 2],
        ..Mesh::default()
    }
}

fn wall() -> Scene {
    Scene {
        meshes: vec![panel(7, 0.)],
        materials: vec![Material {
            base_color: [0.5, 0.25, 0.75, 1.],
            dielectric_f0: [0.; 3],
            ..Material::default()
        }],
        ..Default::default()
    }
}

fn job() -> Job {
    Job {
        device: RenderDevice::Gpu,
        settings: RenderSettings {
            width: 17,
            height: 13,
            eye: [0., 0., 1.],
            samples: 4,
            bounces: 0,
            ..Job::default().settings
        },
        ..Job::default()
    }
}

fn render(renderer: &mut Renderer, job: &Job) -> Frame {
    renderer
        .render_diffuse_gpu(job, |_, _| true)
        .unwrap()
        .unwrap()
}

#[test]
fn unsupported_inputs_are_rejected_before_device_access() {
    let mut renderer = Renderer::new(wall(), Lights::default()).unwrap();
    let fail = |renderer: &mut Renderer, job: &Job| {
        renderer.render_diffuse_gpu(job, |_, _| true).err().unwrap()
    };
    assert_eq!(
        fail(&mut renderer, &Job::default()),
        "Resident Lambertian tracing requires device gpu"
    );
    let mut shot = job();
    shot.settings.bounces = 17;
    assert_eq!(
        fail(&mut renderer, &shot),
        "Resident Lambertian tracing supports at most 16 bounces"
    );
    let mut saved = job();
    saved.settings.denoise = true;
    for invalid in [
        Job {
            passes: true,
            ..job()
        },
        Job {
            noise_threshold: Some(0.2),
            ..job()
        },
        saved,
    ] {
        assert_eq!(
            fail(&mut renderer, &invalid),
            "Resident Lambertian tracing requires fixed sampling without saved denoising or extra passes"
        );
    }
    let mut scene = wall();
    scene.materials[0].dielectric_f0 = [0.04; 3];
    let mut unsupported = Renderer::new(scene, Lights::default()).unwrap();
    assert_eq!(
        fail(&mut unsupported, &job()),
        "Object 7 requires an opaque uniform Lambertian material with dielectric_f0 [0,0,0], no emission, textures, vertex colors or MaterialX"
    );
}

#[test]
#[ignore = "requires a hardware compute adapter"]
fn resident_lambertian_matches_analytic_wall_and_reuses_scene_after_cancellation() {
    let lights = Lights {
        environment: [0.5, 0.25, 0.75],
        sources: vec![Light::Directional {
            direction: [0., 0., 1.],
            color: [1., 0.5, 0.25],
            intensity: std::f32::consts::PI,
            shadows: true,
        }],
    };
    let mut renderer = Renderer::new(wall(), lights).unwrap();
    let mut shot = job();
    let first = render(&mut renderer, &shot);
    eprintln!("{}", first.report.device);
    assert!(
        first
            .report
            .device
            .starts_with("GPU (resident Lambertian) ")
    );
    assert_eq!(first.report.paths, 17 * 13 * 4);
    // With a front-facing lamp of irradiance π and no blockers, the
    // reference is albedo * (lamp RGB + sky RGB).
    let expected = Vec4::new(0.75, 0.1875, 0.75, 1.);
    for color in first.pixels() {
        assert!(Vec4::from(color).abs_diff_eq(expected, 1e-5), "{color:?}");
    }
    shot.settings.samples = 137;
    shot.denoise = true;
    let mut calls = 0;
    assert!(
        renderer
            .render_diffuse_gpu(&shot, |_, _| {
                calls += 1;
                calls < 2
            })
            .unwrap()
            .is_none()
    );
    assert_eq!(calls, 2);
    let repeat = render(&mut renderer, &shot);
    for color in repeat.pixels() {
        assert!(Vec4::from(color).abs_diff_eq(expected, 1e-5));
    }
    shot.settings.eye = [0., 0., 2.];
    shot.settings.target = [0., 0., 3.];
    shot.settings.transparent = true;
    assert!(
        render(&mut renderer, &shot)
            .pixels()
            .all(|color| color == [0.; 4])
    );
}

#[test]
#[ignore = "requires a hardware compute adapter"]
fn resident_two_parallel_walls_accumulate_only_illuminated_bounces() {
    let mut scene = wall();
    scene.meshes.push(panel(8, 2.));
    // Approximate infinite planes. A shadowless directional lamp points
    // up, illuminating the ceiling but never the camera-facing floor.
    for mesh in &mut scene.meshes {
        for p in &mut mesh.positions {
            p[0] *= 1e4;
            p[1] *= 1e4;
        }
    }
    let lights = Lights {
        environment: [0.; 3],
        sources: vec![Light::Directional {
            direction: [0., 0., -1.],
            color: [1.; 3],
            intensity: std::f32::consts::PI,
            shadows: false,
        }],
    };
    let mut renderer = Renderer::with_space(scene, lights, ColorSpace::AcesCg).unwrap();
    let mut shot = job();
    shot.view.aperture = Some(4.);
    shot.settings.samples = 8;
    let ap1 = ColorSpace::AcesCg.from_rec709();
    let output = ColorSpace::AcesCg.transform_to(ColorSpace::Rec709);
    let rho = ap1 * Vec3::new(0.5, 0.25, 0.75);
    let pair = rho * rho;
    for (bounces, response) in [
        (0, Vec3::ZERO),
        (1, pair),
        (2, pair),
        (3, pair + pair * pair),
    ] {
        shot.settings.bounces = bounces;
        let expected = (output * (response * (ap1 * Vec3::ONE))).extend(1.);
        for pixel in render(&mut renderer, &shot).pixels() {
            assert!(
                Vec4::from(pixel).abs_diff_eq(expected, 1e-5),
                "depth {bounces}: {pixel:?} != {expected}"
            );
        }
    }
}

#[test]
#[ignore = "requires a hardware compute adapter"]
fn resident_point_light_shadows_end_at_the_emitter() {
    let mut scene = wall();
    scene.meshes.push(panel(8, 2.));
    let mut shot = job();
    shot.settings.vertical_fov = 1.;
    shot.settings.width = 1;
    shot.settings.height = 1;
    for (z, shadows, blocked) in [(1.5, true, false), (3., true, true), (3., false, false)] {
        // Power 4π²z² gives unit-reflectance radiance one at normal incidence.
        let lights = Lights {
            environment: [0.; 3],
            sources: vec![Light::Point {
                position: [0., 0., z],
                color: [1.; 3],
                shadows,
                intensity: 4. * std::f32::consts::PI.powi(2) * z * z,
            }],
        };
        let mut renderer = Renderer::new(scene.clone(), lights).unwrap();
        let pixel = Vec4::from(render(&mut renderer, &shot).pixels().next().unwrap());
        let expected = if blocked {
            Vec4::W
        } else {
            Vec4::new(0.5, 0.25, 0.75, 1.)
        };
        assert!(pixel.abs_diff_eq(expected, 2e-4), "lamp z {z}: {pixel}");
    }
}

#[test]
#[ignore = "requires a hardware compute adapter"]
fn resident_filter_changes_noisy_sky_visibility_and_preserves_coverage() {
    let mut scene = wall();
    let mut blocker = panel(8, 1.5);
    blocker.positions = vec![[0., -3., 1.5], [3., -3., 1.5], [0., 3., 1.5]];
    scene.meshes.push(blocker);
    let mut renderer = Renderer::new(scene, Lights::default()).unwrap();
    let mut shot = job();
    shot.settings.samples = 8;
    shot.settings.transparent = true;
    let raw = render(&mut renderer, &shot);
    shot.denoise = true;
    let filtered = render(&mut renderer, &shot);
    let mut changed = false;
    for (a, b) in raw.pixels().zip(filtered.pixels()) {
        assert_eq!(a[3], b[3]);
        changed |= (a[0] - b[0]).abs() > 1e-4;
    }
    assert!(changed);
}
