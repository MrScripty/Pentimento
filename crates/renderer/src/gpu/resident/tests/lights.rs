//! Lamp quadrature, angular profiles and segment limits on a physical GPU.
use super::gloss::{average, render_gloss};
use super::*;
use std::f32::consts::{FRAC_PI_2, PI};

fn receiver_job() -> Job {
    let mut shot = job();
    shot.settings.vertical_fov = 1.;
    shot.settings.samples = 128;
    shot
}

fn rig(source: Light) -> Lights {
    Lights {
        environment: [0.; 3],
        sources: vec![source],
    }
}

fn disk() -> Light {
    Light::Disk {
        center: [0., 0., 2.],
        axis_u: [2., 0., 0.],
        axis_v: [0., -2., 0.],
        color: [1.; 3],
        intensity: 1.,
        shadows: true,
    }
}

fn rectangle() -> Light {
    Light::Rectangle {
        center: [0., 0., 2.],
        axis_u: [1.5, 0., 0.],
        axis_v: [0., -2.3, 0.],
        color: [1.; 3],
        intensity: 1.,
        shadows: true,
    }
}

fn spot(direction: [f32; 3], z: f32) -> Light {
    Light::Spot {
        position: [0., 0., z],
        direction,
        inner_angle: 0.,
        outer_angle: FRAC_PI_2,
        color: [1.; 3],
        intensity: 4. * PI,
        shadows: true,
    }
}

fn lambert(scene: Scene, source: Light) -> Vec4 {
    let mut renderer = Renderer::new(scene, rig(source)).unwrap();
    average(&render(&mut renderer, &receiver_job()))
}

const RHO: Vec3 = Vec3::new(0.5, 0.25, 0.75);

#[test]
fn materialx_lamps_require_the_general_tracer() {
    let xml = r#"<materialx version="1.39">
        <directional_light name="source" type="lightshader">
            <input name="direction" type="vector3" value="0,0,-1"/>
            <input name="color" type="color3" value="1,1,1"/>
            <input name="intensity" type="float" value="1"/>
        </directional_light></materialx>"#;
    let light = crate::MaterialXLight::parse(xml, None).unwrap();
    let mut renderer = Renderer::new(
        wall(),
        rig(Light::MaterialX {
            light,
            shadows: true,
        }),
    )
    .unwrap();
    let reason = renderer.render_ggx_gpu(&job(), |_, _| true).err().unwrap();
    assert_eq!(reason, lamps::UNSUPPORTED);
}

#[test]
#[ignore = "requires a hardware compute adapter"]
fn spot_matches_axial_power_half_cosine_gain_and_distance() {
    for (direction, z, expected) in [
        ([0., 0., -2.], 2., 1.),
        ([0., 0., -1.], 4., 0.25),
        ([3f32.sqrt(), 0., -1.], 2., 0.5),
        ([0., 0., 1.], 2., 0.),
    ] {
        let pixel = lambert(wall(), spot(direction, z));
        assert!(
            pixel.abs_diff_eq((RHO * expected).extend(1.), 3e-4),
            "{direction:?}, {z}: {pixel}"
        );
    }
}

#[test]
#[ignore = "requires a hardware compute adapter"]
fn projected_area_matches_the_disk_and_rectangle_integrals_and_culls_back_faces() {
    // Differential receiver facing the center. Rectangle view factor in
    // half-width/distance units. The circular disk gives r²/(r²+d²).
    let (x, y) = (0.75f32 / 2., 1.15f32 / 2.);
    let term = |a: f32, b: f32| {
        let length = (1. + a * a).sqrt();
        a / length * (b / length).atan()
    };
    let projected = 2. / PI * (term(x, y) + term(y, x));
    for (mut source, factor) in [(disk(), 0.2), (rectangle(), projected)] {
        let pixel = lambert(wall(), source);
        assert!(
            pixel.abs_diff_eq((RHO * factor).extend(1.), 0.001),
            "{pixel}, {factor}"
        );
        match &mut source {
            Light::Rectangle { axis_v, .. } | Light::Disk { axis_v, .. } => axis_v[1] *= -1.,
            _ => unreachable!(),
        }
        assert_eq!(lambert(wall(), source), Vec4::W);
    }
}

#[test]
#[ignore = "requires a hardware compute adapter"]
fn finite_area_and_spot_shadows_stop_at_the_source_and_respect_the_toggle() {
    for mut source in [spot([0., 0., -1.], 2.), rectangle(), disk()] {
        let open = lambert(wall(), source);
        assert!(open.x > 0.05);
        let mut blocked = wall();
        blocked.meshes.push(panel(8, 1.5));
        assert_eq!(lambert(blocked.clone(), source), Vec4::W);
        let mut beyond = wall();
        beyond.meshes.push(panel(8, 3.));
        assert_eq!(lambert(beyond, source), open);
        match &mut source {
            Light::Spot { shadows, .. }
            | Light::Rectangle { shadows, .. }
            | Light::Disk { shadows, .. } => *shadows = false,
            _ => unreachable!(),
        }
        assert_eq!(lambert(blocked, source), open);
    }
}

#[test]
#[ignore = "requires a hardware compute adapter"]
fn half_blocked_disk_produces_half_irradiance() {
    let mut scene = wall();
    let mut half = panel(8, 1.5);
    half.positions[0][0] = 0.;
    scene.meshes.push(half);
    let pixel = lambert(scene, disk());
    assert!(pixel.abs_diff_eq((RHO * 0.1).extend(1.), 0.002), "{pixel}");
}

#[test]
#[ignore = "requires a hardware compute adapter"]
fn skewed_area_sources_match_cpu_for_polished_and_mixed_surfaces() {
    let mut shot = receiver_job();
    shot.output_space = ColorSpace::AcesCg;
    for mut source in [disk(), rectangle()] {
        match &mut source {
            Light::Rectangle { axis_u, color, .. } | Light::Disk { axis_u, color, .. } => {
                *axis_u = [1.5, 0.5, 0.];
                *color = [0.5, 1., 0.8];
            }
            _ => unreachable!(),
        }
        for (roughness, metallic) in [(0.04, 1.), (0.4, 0.3)] {
            let mut scene = wall();
            scene.materials[0].roughness = roughness;
            scene.materials[0].metallic = metallic;
            scene.materials[0].dielectric_f0 = [0.04; 3];
            let mut renderer =
                Renderer::with_space(scene, rig(source), ColorSpace::AcesCg).unwrap();
            let gpu = average(&render_gloss(&mut renderer, &shot));
            let cpu = average(
                &renderer
                    .render(
                        &Job {
                            device: RenderDevice::Cpu,
                            ..shot.clone()
                        },
                        |_, _| true,
                    )
                    .unwrap()
                    .unwrap(),
            );
            assert!(cpu.x > 0.02);
            assert!(
                gpu.abs_diff_eq(cpu, 0.006),
                "roughness {roughness}: {gpu} != {cpu}"
            );
        }
    }
}
