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
fn nonconvex_boundaries_and_invalid_coefficients_are_rejected() {
    let mut bent = slab(2, 0.);
    bent.positions[6] = [0., 0., 0.15];
    let mut r = studio(vec![slab(1, 0.), bent, slab(3, 0.4)], Lights::default());
    let fog = graph("1,1,1", "0,0,0", 0., "0,0,0");
    assert!(
        r.set_materials([(2, fog)].into())
            .unwrap_err()
            .contains("convex")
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

/// A ball of cells with holes in it. Outside of it there is nothing.
fn puff(size: u32) -> Density {
    let middle = size as f32 * 0.5;
    let cell = |i: u32| {
        let at = [i % size, i / size % size, i / size / size].map(|n| n as f32 + 0.5 - middle);
        let apart = Vec3::from(at).length() / middle;
        let waves = Vec3::from(at) * 12. / size as f32;
        (1. - apart).max(0.) * (1.2 + waves.x.sin() * waves.y.cos() + waves.z.sin()).max(0.)
    };
    Density {
        size: [size; 3],
        values: (0..size.pow(3)).map(cell).collect(),
    }
}

/// Light of one volume passes the part of another that lies before it.
#[test]
fn volumes_may_lie_in_each_other() {
    let mut r = studio(vec![slab(1, 0.), slab(3, 0.4)], Lights::default());
    let dark = graph("1,2,0.5", "0,0,0", 0., "0,0,0");
    let bright = graph("0,0,0", "0,0,0", 0., "1,1,1");
    r.set_materials([(1, dark.clone()), (3, dark.clone())].into())
        .unwrap();
    let seen = rgb(pixel(&mut r, &job()));
    let all = Vec3::new(-2., -4., -1.).exp();
    assert!(seen.abs_diff_eq(all, 1e-3), "{seen}");
    r.set_materials([(1, dark), (3, bright)].into()).unwrap();
    let mut request = job();
    (request.settings.samples, request.settings.transparent) = (20_000, true);
    let seen = rgb(pixel(&mut r, &request));
    // 0.4 m before the dark one and 0.6 m in it.
    let within = |k: f32| 0.4 + (1. - (-0.6 * k).exp()) / k;
    let all = Vec3::new(within(1.), within(2.), within(0.5));
    assert!(seen.abs_diff_eq(all, 0.01), "{seen} {all}");
}

fn cloud(fog: Fog, density: Option<Density>, light: Lights) -> Renderer {
    let scene = Scene {
        meshes: vec![Mesh {
            density,
            ..slab(1, 0.)
        }],
        materials: vec![Material {
            fog: Some(fog),
            ..Default::default()
        }],
        ..Default::default()
    };
    Renderer::new(scene, light).unwrap()
}

/// Smoke that takes no light away can't be seen where light comes from everywhere.
#[test]
fn white_clouds_vanish_in_even_light() {
    let light = || Lights {
        environment: [0.5, 1., 2.],
        sources: Vec::new(),
    };
    for (density, g, thick) in [(None, 0., 3.), (None, 0.7, 12.), (Some(puff(24)), 0.3, 20.)] {
        let fog = Fog {
            scattering: [thick, thick * 0.5, thick * 0.1],
            anisotropy: g,
            ..Default::default()
        };
        let mut renderer = cloud(fog, density, light());
        let mut request = job();
        request.settings.samples = 20_000;
        request.settings.bounces = 1;
        let seen = rgb(pixel(&mut renderer, &request)) / Vec3::new(0.5, 1., 2.);
        assert!(seen.abs_diff_eq(Vec3::ONE, 0.02), "{thick} {g}: {seen}");
    }
}

#[test]
fn a_constant_density_is_as_good_as_none() {
    let fog = |by: f32| Fog {
        absorption: [0.2 * by, 0.1 * by, 0.],
        scattering: [0.5 * by, 0.9 * by, 1.5 * by],
        emission: [0.1 * by, 0., 0.05 * by],
        anisotropy: 0.4,
    };
    let half = Density {
        size: [3, 9, 20],
        values: vec![0.5; 540],
    };
    for (bounces, samples) in [(0, 64), (4, 4096)] {
        let mut request = job();
        (request.settings.bounces, request.settings.samples) = (bounces, samples);
        let even = pixel(&mut cloud(fog(1.), None, lamp(-1., 4. * PI)), &request);
        let cells = pixel(
            &mut cloud(fog(2.), Some(half.clone()), lamp(-1., 4. * PI)),
            &request,
        );
        assert!(
            rgb(even).abs_diff_eq(rgb(cells), 1e-3),
            "{even:?} {cells:?}"
        );
    }
}

#[test]
fn fog_changes_its_values_but_an_object_does_not_turn_into_it() {
    let fog = |by: f32| Fog {
        scattering: [by; 3],
        ..Default::default()
    };
    let job = job();
    let mut renderer = cloud(fog(1.), None, lamp(-1., 4. * PI));
    let before = pixel(&mut renderer, &job);
    let mut looks = renderer.looks().to_vec();
    looks
        .iter_mut()
        .for_each(|m| m.fog = m.fog.map(|_| fog(3.)));
    renderer.set_looks(looks.clone()).unwrap();
    let after = pixel(&mut renderer, &job);
    assert_ne!(before, after);
    assert_eq!(
        after,
        pixel(&mut cloud(fog(3.), None, lamp(-1., 4. * PI)), &job)
    );
    looks.iter_mut().for_each(|m| m.fog = None);
    assert!(renderer.set_looks(looks).unwrap_err().contains("fog"));
    assert_eq!(after, pixel(&mut renderer, &job), "the old values stay");
}

/// What the lamp loses on its way into thick, white fog comes back out.
#[test]
fn light_is_scattered_more_than_once() {
    let bright = |bounces| {
        let fog = Fog {
            scattering: [20.; 3],
            ..Default::default()
        };
        let mut request = job();
        (request.settings.bounces, request.settings.samples) = (bounces, 4096);
        rgb(pixel(&mut cloud(fog, None, lamp(1., PI)), &request)).x
    };
    let (once, often) = (bright(0), bright(1));
    // A white, matte surface would show one. Isotropic fog of endless depth shows 1.06
    // where both look straight at it, after Chandrasekhar. Less the light that leaves on the
    // far side this is 0.958, after van de Hulst.
    assert!((once - 0.125).abs() < 0.002, "{once}");
    assert!((often - 0.958).abs() < 0.05, "{often}");
}

#[test]
fn faulty_densities_are_refused() {
    let wrong = [
        Density::default(),
        Density {
            size: [2, 2, 2],
            values: vec![1.; 7],
        },
        Density {
            size: [1, 1, 1],
            values: vec![-1.],
        },
    ];
    for density in wrong {
        let scene = Scene {
            meshes: vec![Mesh {
                density: Some(density),
                ..slab(1, 0.)
            }],
            materials: vec![Material::default()],
            ..Default::default()
        };
        assert!(Renderer::new(scene, Lights::default()).is_err());
    }
}

/// A block of fog with a wall behind one part of it, and nothing behind the other.
fn misty(samples: u32, denoise: bool, device: RenderDevice) -> Vec<Vec3> {
    let mut scene = Scene {
        meshes: vec![slab(1, 0.), receiver()],
        materials: vec![Material {
            fog: Some(Fog {
                scattering: [0.5, 0.6, 0.9],
                absorption: [0.1; 3],
                ..Default::default()
            }),
            ..Default::default()
        }],
        ..Default::default()
    };
    scene.materials.push(Material::default());
    scene.meshes[1].material = 1;
    let lights = Lights {
        environment: [0.2, 0.3, 0.5],
        ..lamp(0.4, 3.)
    };
    let mut renderer = Renderer::new(scene, lights).unwrap();
    let mut job = job();
    (job.settings.width, job.settings.height) = (64, 64);
    (job.settings.samples, job.settings.bounces) = (samples, 2);
    (job.settings.vertical_fov, job.settings.eye) = (50., [1., 1., 4.]);
    (job.settings.denoise, job.device) = (denoise, device);
    let frame = renderer.render(&job, |_, _| true).unwrap().unwrap();
    frame.pixels().map(rgb).collect()
}

fn fog_is_cleaned_on(device: RenderDevice) {
    let truth = misty(2048, false, RenderDevice::Cpu);
    let [raw, clean] = [false, true].map(|denoise| {
        let picture = misty(16, denoise, device);
        let pairs = picture.iter().zip(&truth);
        let error = pairs.map(|(a, b)| a.distance_squared(*b)).sum::<f32>();
        let light = picture.iter().sum::<Vec3>() / truth.iter().sum::<Vec3>();
        assert!(light.abs_diff_eq(Vec3::ONE, 0.01), "{denoise}: {light}");
        (error / truth.len() as f32).sqrt()
    });
    eprintln!("fog: {raw} before, {clean} after");
    assert!(clean < 0.4 * raw, "{raw} {clean}");
}

#[test]
fn fog_loses_its_noise_and_keeps_its_light() {
    fog_is_cleaned_on(RenderDevice::Cpu);
}

#[cfg(feature = "gpu")]
#[test]
#[ignore = "requires a hardware graphics adapter"]
fn fog_of_the_card_loses_its_noise() {
    fog_is_cleaned_on(RenderDevice::Gpu);
}

#[cfg(feature = "gpu")]
#[test]
#[ignore = "requires a hardware graphics adapter"]
fn the_card_sees_the_same_clouds() {
    let fog = Fog {
        absorption: [0.1, 0.4, 1.],
        scattering: [14., 12., 9.],
        emission: [0.2, 0.05, 0.],
        anisotropy: 0.5,
    };
    let lights = || Lights {
        environment: [0.1, 0.2, 0.4],
        ..lamp(0.4, 9.)
    };
    for density in [puff(24), puff(61)] {
        let mut renderer = cloud(fog, Some(density), lights());
        let mut request = job();
        (request.settings.width, request.settings.height) = (8, 8);
        (request.settings.samples, request.settings.bounces) = (4096, 3);
        request.settings.vertical_fov = 40.;
        request.settings.eye = [1., 1.5, 4.];
        let [slow, fast] = [RenderDevice::Cpu, RenderDevice::Gpu].map(|device| {
            request.device = device;
            renderer.render(&request, |_, _| true).unwrap().unwrap()
        });
        let mut both = [Vec3::ZERO; 2];
        for (a, b) in slow.pixels().zip(fast.pixels()) {
            assert!(rgb(a).abs_diff_eq(rgb(b), 0.1), "{a:?} vs {b:?}");
            both[0] += rgb(a) / 64.;
            both[1] += rgb(b) / 64.;
        }
        assert!((both[0] / both[1]).abs_diff_eq(Vec3::ONE, 0.01), "{both:?}");
    }
}

#[cfg(feature = "gpu")]
#[test]
#[ignore = "requires a hardware graphics adapter"]
fn gpu_matches_camera_and_shadow_segments() {
    let mut renderer = studio(vec![slab(1, 0.), receiver()], lamp(1., PI));
    renderer
        .set_materials([(1, graph("0.1,0.5,0", "0.3,0.2,0.1", 0.4, "0.1,0,0"))].into())
        .unwrap();
    let mut request = job();
    request.settings.width = 8;
    request.settings.height = 8;
    request.settings.samples = 4096;
    for z in [3., -1.] {
        request.settings.eye[2] = z;
        request.device = RenderDevice::Cpu;
        let reference = renderer.render(&request, |_, _| true).unwrap().unwrap();
        request.device = RenderDevice::Gpu;
        let frame = renderer.render(&request, |_, _| true).unwrap().unwrap();
        for (a, b) in reference.pixels().zip(frame.pixels()) {
            assert!(rgb(a).abs_diff_eq(rgb(b), 0.01), "{a:?} vs {b:?}");
        }
    }
}
