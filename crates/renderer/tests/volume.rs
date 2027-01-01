//! Analytical checks of bounded MaterialX media through the public native API.
#![cfg(not(target_arch = "wasm32"))]
use glam::Vec3;
use pentimento_renderer::*;
use std::f32::consts::PI;

fn slab(id: u64, z: f32) -> Mesh {
    let mut mesh = Mesh {
        id,
        positions: vec![
            [-3., -3., 0.],
            [3., -3., 0.],
            [3., 3., 0.],
            [-3., 3., 0.],
            [-3., -3., 1.],
            [3., -3., 1.],
            [3., 3., 1.],
            [-3., 3., 1.],
        ],
        indices: vec![
            0, 2, 1, 0, 3, 2, 4, 5, 6, 4, 6, 7, 0, 1, 5, 0, 5, 4, 1, 2, 6, 1, 6, 5, 2, 3, 7, 2, 7,
            6, 3, 0, 4, 3, 4, 7,
        ],
        ..Default::default()
    };
    mesh.transform.translation.z = z;
    mesh
}

fn receiver() -> Mesh {
    Mesh {
        id: 9,
        positions: vec![
            [-1., -1., -2.],
            [1., -1., -2.],
            [1., 1., -2.],
            [-1., 1., -2.],
        ],
        uvs: vec![[0., 0.], [1., 0.], [1., 1.], [0., 1.]],
        indices: vec![0, 1, 2, 0, 2, 3],
        ..Default::default()
    }
}

fn graph(absorption: &str, scattering: &str, g: f32, emission: &str) -> MaterialX {
    let xml = format!(
        r#"<materialx version="1.39">
        <anisotropic_vdf name="fog" type="VDF">
            <input name="absorption" type="vector3" value="{absorption}"/>
            <input name="scattering" type="vector3" value="{scattering}"/>
            <input name="anisotropy" type="float" value="{g}"/>
        </anisotropic_vdf>
        <uniform_edf name="light" type="EDF"><input name="color" type="color3" value="{emission}"/></uniform_edf>
        <volume name="medium" type="volumeshader">
            <input name="vdf" type="VDF" nodename="fog"/>
            <input name="edf" type="EDF" nodename="light"/>
        </volume>
        <volumematerial name="m" type="material">
            <input name="volumeshader" type="volumeshader" nodename="medium"/>
        </volumematerial>
    </materialx>"#
    );
    MaterialX::parse(&xml, Some("m")).unwrap()
}

fn studio(meshes: Vec<Mesh>, light: Lights) -> Renderer {
    Renderer::new(
        Scene {
            meshes,
            materials: vec![Material {
                dielectric_f0: [0.; 3],
                roughness: 1.,
                ..Default::default()
            }],
            ..Default::default()
        },
        light,
    )
    .unwrap()
}

fn job() -> Job {
    Job {
        settings: RenderSettings {
            width: 1,
            height: 1,
            eye: [0., 0., 3.],
            target: [0., 0., -2.],
            vertical_fov: 1.,
            samples: 2,
            bounces: 0,
            ..Job::default().settings
        },
        ..Job::default()
    }
}

fn pixel(renderer: &mut Renderer, job: &Job) -> [f32; 4] {
    renderer
        .render(job, |_, _| true)
        .unwrap()
        .unwrap()
        .pixels()
        .next()
        .unwrap()
}

fn rgb(rgba: [f32; 4]) -> Vec3 {
    Vec3::from_slice(&rgba[..3])
}

#[test]
fn camera_inside_and_outside_integrate_signed_distance_emission_and_extinction() {
    let mut shell = slab(1, 0.);
    shell.transform.matrix3.x_axis *= -1.;
    let mut renderer = studio(vec![shell], Lights::default());
    renderer
        .set_materials([(1, graph("0,0.5,1", "0,0,0", 0., "0.1,0.2,0.3"))].into())
        .unwrap();
    for (z, length) in [(3., 1f32), (0.25, 0.25), (-0.5, 0.)] {
        let mut request = job();
        request.settings.eye[2] = z;
        let actual = pixel(&mut renderer, &request);
        let tr = Vec3::new(1., (-0.5 * length).exp(), (-length).exp());
        let emitted = Vec3::new(length * 0.1, 0.4 * (1. - tr.y), 0.3 * (1. - tr.z));
        // A one-degree field differs from the normal-incidence length
        // by less than 0.008 percent anywhere in the pixel.
        assert!(rgb(actual).abs_diff_eq(tr + emitted, 0.0001), "{actual:?}");
        assert_eq!(actual[3], 1.);
        request.settings.transparent = true;
        let clear = pixel(&mut renderer, &request);
        assert!(rgb(clear).abs_diff_eq(emitted, 0.0001), "{clear:?}");
        let alpha = 1. - tr.dot(Vec3::new(0.2126, 0.7152, 0.0722));
        assert!((clear[3] - alpha).abs() < 0.0001);
    }
}

#[test]
fn intervals_are_sorted_by_depth_and_failed_rebindings_preserve_the_previous_medium() {
    let mut open = slab(3, 1.5);
    open.indices.truncate(33);
    for point in &mut open.positions {
        point[0] += 12.;
    }
    let mut renderer = studio(vec![slab(2, -1.5), slab(1, 0.), open], Lights::default());
    let near = graph("1,1,1", "0,0,0", 0., "0,0,0");
    let far = graph("0,0,0", "0,0,0", 0., "2,0,0");
    renderer
        .set_materials([(2, far), (1, near.clone())].into())
        .unwrap();
    let first = pixel(&mut renderer, &job());
    assert!(
        rgb(first).abs_diff_eq(Vec3::new(3., 1., 1.) * (-1f32).exp(), 0.0002),
        "{first:?}"
    );
    assert!(
        renderer
            .set_materials([(3, near)].into())
            .unwrap_err()
            .contains("closed")
    );
    assert_eq!(first, pixel(&mut renderer, &job()));
}

#[test]
fn nonconvex_or_overlapping_boundaries_and_invalid_coefficients_are_rejected() {
    let mut bent = slab(2, 0.);
    bent.positions[6] = [0., 0., 0.15];
    let mut r = studio(vec![slab(1, 0.), bent, slab(3, 0.4)], Lights::default());
    let fog = graph("1,1,1", "0,0,0", 0., "0,0,0");
    assert!(
        r.set_materials([(2, fog.clone())].into())
            .unwrap_err()
            .contains("convex")
    );
    assert!(
        r.set_materials([(1, fog.clone()), (3, fog)].into())
            .unwrap_err()
            .contains("overlap")
    );
    for bad in [
        graph("-1,0,0", "0,0,0", 0., "0,0,0"),
        graph("0,0,0", "1,1,1", 1., "0,0,0"),
    ] {
        assert!(r.set_materials([(1, bad)].into()).is_err());
    }
}

#[test]
fn boundary_limits_reject_excess_work_before_intersection() {
    let medium = graph("1,1,1", "0,0,0", 0., "0,0,0");
    let mut oversized = slab(1, 0.);
    oversized.indices = oversized.indices.repeat(342);
    let mut renderer = studio(vec![oversized], Lights::default());
    let err = renderer
        .set_materials([(1, medium.clone())].into())
        .unwrap_err();
    assert!(err.contains("4096"), "{err}");

    let meshes = (1..=17).map(|id| slab(id, id as f32 * 2.)).collect();
    let mut renderer = studio(meshes, Lights::default());
    let bindings = (1..=17).map(|id| (id, medium.clone())).collect();
    let err = renderer.set_materials(bindings).unwrap_err();
    assert!(err.contains("16 boundaries"), "{err}");
}

fn lamp(sign: f32, power: f32) -> Lights {
    Lights {
        environment: [0.; 3],
        sources: vec![Light::Directional {
            direction: [0., 0., sign],
            color: [1., 0.25, 0.75],
            intensity: power,
            shadows: true,
        }],
    }
}

#[test]
fn collimated_beam_matches_the_henyey_greenstein_single_scattering_solution() {
    let mut renderer = studio(vec![slab(1, 0.)], lamp(-1., 4. * PI));
    let mut request = job();
    request.settings.samples = 16384;
    for g in [0., 0.4, -0.4] {
        renderer
            .set_materials([(1, graph("0.3,0.3,0.3", "0.5,0.5,0.5", g, "0,0,0"))].into())
            .unwrap();
        let actual = rgb(pixel(&mut renderer, &request));
        // Forward light crosses exactly one metre in total, independent of
        // scattering depth. The lamp's 4π cancels the phase normalization.
        let expected =
            Vec3::new(1., 0.25, 0.75) * (0.5 * (-0.8f32).exp() * (1. + g) / (1. - g).powi(2));
        assert!(
            (actual / expected).abs_diff_eq(Vec3::ONE, 0.012),
            "{actual} vs {expected}"
        );
    }
}

#[test]
fn frame_and_baked_source_layers_include_medium_transport_once() {
    let mut renderer = studio(vec![slab(1, 0.)], lamp(-1., 4. * PI));
    renderer
        .set_materials([(1, graph("0.3,0.3,0.3", "0.5,0.5,0.5", 0., "0,0,0"))].into())
        .unwrap();
    let mut request = job();
    request.settings.samples = 64;
    let expected = rgb(pixel(&mut renderer, &request));
    let map = renderer.lightmap(&request, |_, _| true).unwrap().unwrap();
    let mut mix = LightMix::default();
    mix.sources.insert("lamp_0".into(), [2.; 3]);
    assert!(rgb(map.pixels(&mix).unwrap()[0]).abs_diff_eq(expected * 2., 1e-5));
    // Camera-axis scatter belongs only to volume.direct.
    mix.transmission = 0.;
    mix.indirect = 0.;
    assert!(rgb(map.pixels(&mix).unwrap()[0]).abs_diff_eq(expected * 2., 1e-5));
    mix.volume = 0.;
    assert_eq!(rgb(map.pixels(&mix).unwrap()[0]), Vec3::ZERO);
    mix.volume = 1.;
    mix.direct = 0.;
    mix.indirect = 1.;
    assert_eq!(rgb(map.pixels(&mix).unwrap()[0]), Vec3::ZERO);

    // Visible self-emission remains independent of the scattering control.
    renderer
        .set_materials([(1, graph("0,0,0", "0,0,0", 0., "2,1,0"))].into())
        .unwrap();
    let map = renderer.lightmap(&request, |_, _| true).unwrap().unwrap();
    mix.direct = 1.;
    mix.volume = 0.;
    assert!(rgb(map.pixels(&mix).unwrap()[0]).abs_diff_eq(Vec3::new(2., 1., 0.), 0.0002));

    let mut renderer = studio(vec![slab(1, 0.), receiver()], lamp(1., PI));
    renderer
        .set_materials([(1, graph("1,0.5,0", "0,0,0", 0., "0,0,0"))].into())
        .unwrap();
    let mut bake = BakeSettings {
        object: 9,
        width: 2,
        height: 2,
        bounces: 0,
        padding: 0,
        per_light: true,
        ..Default::default()
    };
    let expected = Vec3::new((-1f32).exp(), 0.25 * (-0.5f32).exp(), 0.75);
    let baked = renderer.bake(&bake, |_, _| true).unwrap().unwrap();
    let source = baked
        .light_groups()
        .iter()
        .find(|g| g.name == "lamp_0")
        .unwrap();
    for (p, direct) in baked.pixels().iter().zip(&source.direct) {
        assert!(Vec3::from(*p).abs_diff_eq(expected, 1e-5));
        assert_eq!(p, direct);
    }
    let layout = renderer
        .atlas(&AtlasSettings {
            width: 16,
            height: 16,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(layout.objects.len(), 1);
    assert_eq!(layout.objects[0].object, 9);
    bake.object = 1;
    assert!(renderer.bake(&bake, |_, _| true).is_err());
}

#[cfg(feature = "gpu")]
#[test]
#[ignore = "requires a hardware graphics adapter"]
fn hybrid_matches_camera_and_shadow_segments_and_resident_rejects_volume_assignments() {
    let mut renderer = studio(vec![slab(1, 0.), receiver()], lamp(1., PI));
    renderer
        .set_materials([(1, graph("0.1,0.5,0", "0.3,0.2,0.1", 0.4, "0.1,0,0"))].into())
        .unwrap();
    let mut request = job();
    request.settings.width = 8;
    request.settings.height = 8;
    request.settings.samples = 4;
    for z in [3., -1.] {
        request.settings.eye[2] = z;
        request.device = RenderDevice::Cpu;
        let reference = renderer.render(&request, |_, _| true).unwrap().unwrap();
        request.device = RenderDevice::Gpu;
        let frame = renderer.render(&request, |_, _| true).unwrap().unwrap();
        for (a, b) in reference.pixels().zip(frame.pixels()) {
            assert!(rgb(a).abs_diff_eq(rgb(b), 1e-4), "{a:?} vs {b:?}");
        }
    }
    assert!(renderer.render_ggx_gpu(&request, |_, _| true).is_err());
}
