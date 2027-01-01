//! Reference integrals and path tests for standalone area and spot sources.
#![cfg(not(target_arch = "wasm32"))]
use glam::{Vec2, Vec3};
use pentimento_renderer::*;
use std::f32::consts::{FRAC_PI_2, PI};

fn light(shape: &str) -> Lights {
    let value = serde_json::json!({"kind":shape,"center":[0,0,2],"axis_u":[2,0,0],"axis_v":[0,-2,0],"color":[1,0.5,0.25],"intensity":2});
    let lamp = serde_json::from_value(value).unwrap();
    Lights {
        environment: [0.; 3],
        sources: vec![lamp],
    }
}

#[test]
fn sample_and_direction_agree_on_density_and_one_sided_support() {
    for kind in ["disk", "rectangle"] {
        let mut rig = light(kind);
        rig.validate().unwrap();
        assert!(rig.is_extended(0));
        let area = if kind == "disk" { PI } else { 4. };
        let axis = rig
            .sample(
                0,
                Vec3::ZERO,
                if kind == "disk" {
                    Vec2::ZERO
                } else {
                    Vec2::splat(0.5)
                },
            )
            .unwrap();
        assert_eq!(axis.direction, Vec3::Z);
        assert!((rig.density(0, Vec3::ZERO, &axis) - 4. / area).abs() < 1e-6);
        assert!(rig.sample(0, Vec3::Z * 3., Vec2::splat(0.5)).is_none());
        assert!(rig.along(0, Vec3::ZERO, Vec3::X).is_none());
        assert!(
            rig.along(0, Vec3::ZERO, Vec3::new(0.95, 0.95, 2.))
                .is_some()
                == (kind == "rectangle")
        );
        match &mut rig.sources[0] {
            Light::Rectangle { axis_u, .. } | Light::Disk { axis_u, .. } => *axis_u = [2., 1., 0.],
            _ => unreachable!(),
        }
        for i in 0..512 {
            let uv = Vec2::new((i as f32 + 0.5) / 512., (i as f32 * 0.618034).fract());
            let at = Vec3::new(0.5, -0.75, -1.);
            let first = rig.sample(0, at, uv).unwrap();
            let along = rig.along(0, at, first.direction).unwrap();
            assert!((first.distance - along.distance).abs() < 1e-5);
            let pdf = rig.density(0, at, &along);
            assert!((first.irradiance * pdf).abs_diff_eq(Vec3::new(2., 1., 0.5), 2e-5));
        }
    }
}

#[test]
fn disk_matches_projected_solid_angle_for_near_and_far_receivers() {
    let rig = light("disk");
    for distance in [0.5, 1., 2., 10.] {
        let at = Vec3::Z * (2. - distance);
        let mut sum = 0f64;
        let n = 8192;
        for i in 0..n {
            let jitter = Vec2::new((i as f32 + 0.5) / n as f32, (i as f32 * 0.618034).fract());
            let sample = rig.sample(0, at, jitter).unwrap();
            sum += f64::from(sample.irradiance.x * sample.direction.z);
        }
        let expected = 2. * PI / (distance * distance + 1.);
        assert!(((sum / n as f64) as f32 / expected - 1.).abs() < 1e-5);
    }
}

#[test]
fn spot_has_inverse_square_falloff_and_smooth_penumbra() {
    let mut rig = Lights {
        environment: [0.; 3],
        sources: vec![Light::Spot {
            position: [0.; 3],
            direction: [0., 0., -3.],
            color: [1.; 3],
            intensity: 4.,
            inner_angle: 0.,
            outer_angle: FRAC_PI_2,
            shadows: true,
        }],
    };
    rig.validate().unwrap();
    let sample = |at| rig.sample(0, at, Vec2::ZERO).unwrap().irradiance.x;
    assert_eq!(sample(-Vec3::Z), 4.);
    assert_eq!(sample(-Vec3::Z * 2.), 1.);
    assert!((sample(Vec3::new(3f32.sqrt(), 0., -1.)) - 0.5).abs() < 1e-5);
    assert!(rig.sample(0, Vec3::Z, Vec2::ZERO).is_none());
    if let Light::Spot { outer_angle, .. } = &mut rig.sources[0] {
        *outer_angle = -1.;
    }
    assert!(rig.validate().is_err());
    let mut broken = light("rectangle");
    if let Light::Rectangle { axis_v, .. } = &mut broken.sources[0] {
        *axis_v = [2., 0., 0.];
    }
    assert!(broken.validate().is_err());
}

fn capture(kind: &str, device: RenderDevice) -> FrameLightmap {
    let scene = Scene {
        meshes: vec![Mesh {
            id: 42,
            positions: vec![[-4., -4., 0.], [4., -4., 0.], [0., 4., 0.]],
            indices: vec![0, 1, 2],
            ..Default::default()
        }],
        materials: vec![Material {
            base_color: [0.5, 0.5, 0.5, 1.],
            roughness: 0.42,
            ..Default::default()
        }],
        ..Default::default()
    };
    let mut renderer = Renderer::with_space(scene, light(kind), ColorSpace::AcesCg).unwrap();
    let mut job = Job {
        device,
        output_space: ColorSpace::AcesCg,
        ..Default::default()
    };
    job.settings.width = 8;
    job.settings.height = 4;
    job.settings.samples = 2048;
    job.settings.eye = [0., 0., 1.];
    job.settings.bounces = 1;
    renderer.lightmap(&job, |_, _| true).unwrap().unwrap()
}

#[test]
fn lightmap_retains_extended_source_through_both_sampling_techniques() {
    for kind in ["rectangle", "disk"] {
        let map = capture(kind, RenderDevice::Cpu);
        let original = map.pixels(&LightMix::default()).unwrap();
        assert!(original.iter().all(|p| p[0] > 0.001));
        let off = serde_json::from_str(r#"{"sources":{"lamp_0":[0,0,0]}}"#).unwrap();
        assert!(
            map.pixels(&off)
                .unwrap()
                .iter()
                .all(|p| *p == [0., 0., 0., 1.])
        );
    }
}

#[cfg(feature = "gpu")]
#[test]
#[ignore = "requires a hardware adapter"]
fn area_sampling_agrees_on_the_gpu() {
    for kind in ["rectangle", "disk"] {
        let rgb = |device| capture(kind, device).pixels(&LightMix::default()).unwrap();
        let mean = |pixels: Vec<[f32; 4]>| -> glam::Vec4 {
            let count = pixels.len() as f32;
            pixels.into_iter().map(glam::Vec4::from).sum::<glam::Vec4>() / count
        };
        let (a, b) = (mean(rgb(RenderDevice::Cpu)), mean(rgb(RenderDevice::Gpu)));
        assert!(a.abs_diff_eq(b, 0.01 * a.max_element()), "{a} vs {b}");
    }
}
