use super::gloss::{average, lamp, render_gloss};
use super::*;

fn dielectric(ior: f32, tint: Vec3) -> Material {
    Material {
        base_color: tint.extend(1.).to_array(),
        dielectric_f0: [0.; 3],
        ior,
        roughness: 0.,
        transmission: 1.,
        ..Default::default()
    }
}

fn shot() -> Job {
    let mut shot = job();
    shot.settings.vertical_fov = 1.;
    shot.settings.samples = 64;
    shot
}

// Closed box with independent face normals. The camera looks down -Z.
fn shell(id: u64, material: usize, radius: f32, front: f32, back: f32) -> Mesh {
    let mut mesh = Mesh {
        id,
        material,
        ..Default::default()
    };
    let c = Vec3::Z * ((front + back) * 0.5);
    let x = Vec3::X * radius;
    let y = Vec3::Y * radius;
    let z = Vec3::Z * ((front - back) * 0.5);
    for (a, b, d) in [(x, y, z), (y, z, x), (z, x, y)] {
        for side in [1., -1.] {
            let center = c + d * side;
            let u = a * side;
            let index = mesh.positions.len() as u32;
            mesh.positions.extend(
                [
                    center - u - b,
                    center + u - b,
                    center + u + b,
                    center - u + b,
                ]
                .map(|v| v.to_array()),
            );
            mesh.indices.extend([0, 1, 2, 0, 2, 3].map(|i| i + index));
        }
    }
    mesh
}

#[test]
fn glass_requires_ggx_and_lamps_are_checked_before_hardware_selection() {
    let mut scene = wall();
    scene.materials[0] = dielectric(1.5, Vec3::ONE);
    let studio = Studio::new(scene.clone(), Lights::default()).unwrap();
    validate(&studio, &job(), Model::Ggx).unwrap();
    assert!(validate(&studio, &job(), Model::Lambertian).is_err());
    let lights = Lights {
        environment: [0.; 3],
        sources: vec![Light::Rectangle {
            center: [0., 0., 2.],
            axis_u: [1., 0., 0.],
            axis_v: [0., 1., 0.],
            color: [1.; 3],
            intensity: 1.,
            shadows: true,
        }],
    };
    let mut renderer = Renderer::new(scene, lights).unwrap();
    let reason = renderer.render_ggx_gpu(&job(), |_, _| true).err().unwrap();
    assert!(reason.contains("point and directional"), "{reason}");
}

#[test]
#[ignore = "requires a hardware compute adapter"]
fn single_interface_reflects_at_zero_bounces_and_refracts_with_entry_tint() {
    let mut scene = wall();
    let tint = Vec3::new(0.5, 0.75, 1.);
    let mut glass = dielectric(1.5, tint);
    glass.dielectric_f0 = [0.04; 3];
    scene.materials[0] = glass;
    let mut renderer = Renderer::new(scene, Lights::default()).unwrap();
    let mut options = shot();
    options.settings.samples = 256;
    let reflected = average(&render_gloss(&mut renderer, &options));
    assert!(
        reflected.abs_diff_eq(Vec3::splat(0.04).extend(1.), 0.004),
        "{reflected}"
    );
    options.settings.bounces = 1;
    let both = average(&render_gloss(&mut renderer, &options));
    let expected = Vec3::splat(0.04) + tint * (0.96 / 2.25);
    assert!(
        both.abs_diff_eq(expected.extend(1.), 0.004),
        "{both} != {expected}"
    );
    options.settings.eye = [0., 0., -1.];
    let exit = average(&render_gloss(&mut renderer, &options));
    assert!(
        exit.abs_diff_eq(Vec3::splat(0.04 + 0.96 * 2.25).extend(1.), 0.007),
        "{exit}"
    );
}

#[test]
#[ignore = "requires a hardware compute adapter"]
fn internal_reflection_above_the_critical_angle_preserves_the_sky() {
    let mut scene = wall();
    scene.materials[0] = dielectric(1.5, Vec3::ZERO);
    let mut renderer = Renderer::new(scene, Lights::default()).unwrap();
    let mut options = shot();
    // Inside the glass, around 68 degrees from the normal. No transmitted
    // radiance can contribute at this depth.
    options.settings.eye = [-1., 0., -0.4];
    let color = average(&render_gloss(&mut renderer, &options));
    assert!(color.abs_diff_eq(Vec4::ONE, 0.001), "{color}");
}

#[test]
#[ignore = "requires a hardware compute adapter"]
fn rough_transmission_and_reflection_mixture_matches_cpu() {
    let mut scene = wall();
    let mut glass = dielectric(1.5, Vec3::new(0.25, 0.75, 0.5));
    glass.dielectric_f0 = [0.04, 0.2, 0.08];
    glass.roughness = 0.4;
    glass.transmission = 0.75;
    glass.metallic = 0.15;
    scene.materials[0] = glass;
    let mut renderer = Renderer::new(scene, Lights::default()).unwrap();
    let mut options = job();
    options.settings.bounces = 1;
    options.settings.samples = 128;
    let gpu = average(&render_gloss(&mut renderer, &options));
    options.device = RenderDevice::Cpu;
    let cpu = average(&renderer.render(&options, |_, _| true).unwrap().unwrap());
    assert!(gpu.abs_diff_eq(cpu, 0.015), "{gpu} != {cpu}");
}

fn receiver() -> Material {
    Material {
        base_color: [0., 0., 0., 1.],
        dielectric_f0: [1.; 3],
        roughness: 1.,
        ..Default::default()
    }
}

#[test]
#[ignore = "requires a hardware compute adapter"]
fn nested_boxes_use_relative_ior_and_tint_exactly_once_per_entry() {
    let a = Vec3::new(0.5, 0.8, 1.);
    let b = Vec3::new(0.2, 0.75, 0.95);
    let mut plate = panel(3, -2.);
    plate.material = 2;
    let scene = Scene {
        meshes: vec![shell(1, 0, 5., 0., -4.), shell(2, 1, 3., -1., -3.), plate],
        materials: vec![dielectric(1.5, a), dielectric(1.25, b), receiver()],
        ..Default::default()
    };
    let mut light = lamp(1.);
    let Light::Directional { shadows, .. } = &mut light.sources[0] else {
        unreachable!()
    };
    *shadows = false;
    let mut renderer = Renderer::new(scene, light).unwrap();
    let mut options = shot();
    options.settings.bounces = 2;
    // At normal incidence a roughness-one receiver sees F0/4. The eta²
    // factors telescope to (1/1.25)² through the nested outer and inner box.
    let actual = average(&render_gloss(&mut renderer, &options));
    let expected = (a * b * (0.25 / (1.25 * 1.25))).extend(1.);
    assert!(
        actual.abs_diff_eq(expected, 0.002),
        "{actual} != {expected}"
    );
}

#[test]
#[ignore = "requires a hardware compute adapter"]
fn index_matched_shells_exit_in_stack_order_and_report_crossings() {
    for (back, valid) in [(-3., true), (-5., false)] {
        let tint = Vec3::new(0.5, 0.25, 1.);
        let scene = Scene {
            meshes: vec![shell(1, 0, 5., 0., -4.), shell(2, 0, 3., -1., back)],
            materials: vec![dielectric(1., tint)],
            ..Default::default()
        };
        let mut renderer = Renderer::new(scene, Lights::default()).unwrap();
        let mut options = shot();
        options.settings.samples = 65;
        options.settings.bounces = 4;
        options.denoise = true;
        if valid {
            for color in render_gloss(&mut renderer, &options).pixels() {
                assert!(Vec4::from(color).abs_diff_eq((tint * tint).extend(1.), 1e-5));
            }
        } else {
            let reason = renderer
                .render_ggx_gpu(&options, |_, _| true)
                .err()
                .unwrap();
            assert!(
                reason.contains("Invalid resident glass nesting"),
                "{reason}"
            );
        }
    }
}

#[test]
#[ignore = "requires a hardware compute adapter"]
fn analytic_shadow_tints_at_entry_and_attenuates_both_crossings() {
    let tint = Vec3::new(0.5, 0.25, 1.);
    let mut glass = dielectric(1.5, tint);
    glass.transmission = 0.8;
    let scene = Scene {
        meshes: vec![panel(1, 0.), shell(2, 1, 4., 2., 1.5)],
        materials: vec![receiver(), glass],
        ..Default::default()
    };
    let mut renderer = Renderer::new(scene, lamp(1.)).unwrap();
    let color = average(&render_gloss(&mut renderer, &shot()));
    let expected = (tint * (0.8 * 0.8 * 0.25)).extend(1.);
    assert!(color.abs_diff_eq(expected, 1e-4), "{color} != {expected}");
}

#[test]
#[ignore = "requires a hardware compute adapter"]
fn oblique_camera_hits_an_absorber_at_snells_refracted_position() {
    // The primary hits the interface at 45 degrees. At z=-1 the straight
    // ray would land at x=1. Snell predicts x=tan(asin(sin(45°)/1.5)).
    let sin = std::f32::consts::FRAC_1_SQRT_2 / 1.5;
    let bent = sin / (1. - sin * sin).sqrt();
    for (x, blocked) in [(bent, true), (1., false)] {
        let mut absorber = panel(2, -1.);
        absorber.material = 1;
        for p in &mut absorber.positions {
            p[0] = x + p[0] * 0.05;
            p[1] *= 0.05;
        }
        let scene = Scene {
            meshes: vec![panel(1, 0.), absorber],
            materials: vec![dielectric(1.5, Vec3::ONE), dielectric(1.5, Vec3::ZERO)],
            ..Default::default()
        };
        let mut renderer = Renderer::new(scene, Lights::default()).unwrap();
        let mut options = shot();
        options.settings.eye = [-1., 0., 1.];
        options.settings.bounces = 1;
        let value = average(&render_gloss(&mut renderer, &options));
        assert!(
            if blocked {
                value.x < 0.05
            } else {
                value.x > 0.4
            },
            "x={x}: {value}"
        );
    }
}

#[test]
#[ignore = "requires a hardware compute adapter"]
fn excessive_transmissive_shadow_depth_fails_the_frame() {
    let mut scene = Scene {
        meshes: vec![panel(1, 0.)],
        materials: vec![receiver(), dielectric(1., Vec3::ONE)],
        ..Default::default()
    };
    for i in 0..=SHADOW_LIMIT {
        let mut sheet = panel(u64::from(i) + 2, 2. + i as f32);
        sheet.material = 1;
        scene.meshes.push(sheet);
    }
    let mut renderer = Renderer::new(scene, lamp(1.)).unwrap();
    let mut options = shot();
    options.settings.width = 1;
    options.settings.height = 1;
    options.settings.samples = 1;
    let error = renderer
        .render_ggx_gpu(&options, |_, _| true)
        .err()
        .unwrap();
    assert!(error.contains("exceeded 64 interfaces"), "{error}");
}
