//! References for the resident, isotropic GGX transport specialization.
use super::*;
use std::f32::consts::PI;

fn render_gloss(renderer: &mut Renderer, job: &Job) -> Frame {
    let frame = renderer.render_ggx_gpu(job, |_, _| true).unwrap().unwrap();
    assert!(frame.report.device.starts_with("GPU (resident GGX) "));
    frame
}

fn average(frame: &Frame) -> Vec4 {
    let count = frame.pixels().len() as f32;
    frame.pixels().map(Vec4::from).sum::<Vec4>() / count
}

fn lamp(z: f32) -> Lights {
    Lights {
        environment: [0.; 3],
        sources: vec![Light::Directional {
            direction: [0., 0., z],
            color: [1.; 3],
            intensity: PI,
            shadows: true,
        }],
    }
}

#[test]
fn ggx_accepts_a_mixed_dielectric_and_metal_but_rejects_unsupported_lobes() {
    let mut scene = wall();
    scene.materials[0].metallic = 0.4;
    scene.materials[0].dielectric_f0 = [0.04; 3];
    let studio = Studio::new(scene.clone(), Lights::default()).unwrap();
    validate(&studio, &job(), Model::Ggx).unwrap();
    assert!(validate(&studio, &job(), Model::Lambertian).is_err());
    for (transmission, coat, sheen) in [(1., 0., 0.), (0., 0.25, 0.), (0., 0., 1.)] {
        let m = &mut scene.materials[0];
        m.transmission = transmission;
        m.coat = coat;
        m.sheen = sheen;
        let mut renderer = Renderer::new(scene.clone(), Lights::default()).unwrap();
        let err = renderer.render_ggx_gpu(&job(), |_, _| true).err().unwrap();
        assert!(err.contains("requires opaque GGX"), "{err}");
    }
}

#[test]
#[ignore = "requires a hardware compute adapter"]
fn dielectric_at_normal_incidence_matches_analytic_ggx_and_shadow_limit() {
    let mut scene = wall();
    let m = &mut scene.materials[0];
    m.base_color = [0., 0., 0., 1.];
    m.dielectric_f0 = [1., 0.5, 0.25];
    m.roughness = 1.;
    scene.meshes.push(panel(8, 2.));
    let mut shot = job();
    shot.settings.vertical_fov = 1.;
    shot.settings.width = 1;
    shot.settings.height = 1;
    shot.settings.samples = 16;
    for (z, blocked) in [(1.5, false), (3., true)] {
        let mut renderer = Renderer::new(
            scene.clone(),
            Lights {
                environment: [0.; 3],
                sources: vec![Light::Point {
                    position: [0., 0., z],
                    color: [1.; 3],
                    intensity: 4. * PI * PI * z * z,
                    shadows: true,
                }],
            },
        )
        .unwrap();
        let pixel = average(&render_gloss(&mut renderer, &shot));
        // At normal incidence and alpha=1, D=1/pi, G=1 and F=F0.
        // Irradiance pi therefore yields F0/4 for a black substrate.
        let expected = if blocked {
            Vec4::W
        } else {
            Vec4::new(0.25, 0.125, 0.0625, 1.)
        };
        assert!(pixel.abs_diff_eq(expected, 1e-4), "{pixel} != {expected}");
    }
}

#[test]
#[ignore = "requires a hardware compute adapter"]
fn glossy_directional_response_matches_cpu_across_material_mixtures() {
    let mut shot = job();
    shot.settings.vertical_fov = 1.;
    shot.settings.samples = 16;
    shot.output_space = ColorSpace::AcesCg;
    shot.denoise = true;
    for metallic in [0., 0.4, 1.] {
        let mut scene = wall();
        let m = &mut scene.materials[0];
        m.metallic = metallic;
        m.roughness = 0.6;
        m.dielectric_f0 = [0.18, 0.25, 0.67];
        m.body.reflections = 0.8;
        m.base_texture = Some(0);
        scene.meshes[0].uvs = vec![[0.5, 0.5]; 3];
        scene.textures.push(byte_texture());
        let mut lights = lamp(1.);
        let Light::Directional { direction, .. } = &mut lights.sources[0] else {
            unreachable!()
        };
        *direction = [0.5, 0.25, 1.];
        let mut renderer = Renderer::with_space(scene, lights, ColorSpace::AcesCg).unwrap();
        let gpu = average(&render_gloss(&mut renderer, &shot));
        let cpu = renderer
            .render(
                &Job {
                    device: RenderDevice::Cpu,
                    ..shot.clone()
                },
                |_, _| true,
            )
            .unwrap()
            .unwrap();
        let expected = average(&cpu);
        assert!(expected.x > 0.01);
        assert!(
            gpu.abs_diff_eq(expected, 5e-4),
            "metallic {metallic}: {gpu} != {expected}"
        );
    }
}

#[test]
#[ignore = "requires a hardware compute adapter"]
fn rough_white_metal_preserves_environment_and_matches_a_second_bounce() {
    let mut scene = wall();
    let m = &mut scene.materials[0];
    m.base_color = [1.; 4];
    m.metallic = 1.;
    m.roughness = 0.85;
    let mut shot = job();
    shot.settings.samples = 128;
    let mut renderer = Renderer::new(scene.clone(), Lights::default()).unwrap();
    let sky = average(&render_gloss(&mut renderer, &shot));
    assert!(sky.abs_diff_eq(Vec4::ONE, 0.015), "white furnace: {sky}");
    scene.meshes.push(panel(8, 2.));
    for p in &mut scene.meshes[1].positions {
        p[0] *= 1e4;
        p[1] *= 1e4;
    }
    let mut lights = lamp(-1.);
    let Light::Directional { shadows, .. } = &mut lights.sources[0] else {
        unreachable!()
    };
    *shadows = false;
    let mut renderer = Renderer::new(scene, lights).unwrap();
    let dark = average(&render_gloss(&mut renderer, &shot));
    assert_eq!(dark, Vec4::W);
    shot.settings.bounces = 1;
    let gpu = average(&render_gloss(&mut renderer, &shot));
    shot.device = RenderDevice::Cpu;
    let cpu = average(&renderer.render(&shot, |_, _| true).unwrap().unwrap());
    assert!(cpu.x > 0.2);
    assert!(gpu.abs_diff_eq(cpu, 0.03), "second bounce: {gpu} != {cpu}");
}

#[test]
#[ignore = "requires a hardware compute adapter"]
fn switching_resident_integrators_keeps_their_brdfs_separate() {
    let mut scene = wall();
    // F0 zero still has a grazing Fresnel response in the GGX model.
    scene.materials[0].roughness = 0.7;
    let mut renderer = Renderer::new(scene, lamp(1.)).unwrap();
    let shot = job();
    let before = average(&render(&mut renderer, &shot));
    let glossy = average(&render_gloss(&mut renderer, &shot));
    let after = average(&render(&mut renderer, &shot));
    assert_eq!(before, after);
    assert!(!before.abs_diff_eq(glossy, 1e-4), "{before} == {glossy}");
}
