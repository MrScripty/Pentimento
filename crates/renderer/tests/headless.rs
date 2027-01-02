//! A consumer of the public API with no project, filesystem, display or GPU.
#![cfg(not(target_arch = "wasm32"))]
use exr::prelude::{ReadChannels, ReadLayers, read};
use pentimento_renderer::*;
use std::{collections::BTreeMap, io::Cursor};

fn panel() -> Scene {
    Scene {
        meshes: vec![Mesh {
            id: 7,
            positions: vec![[-5., -5., 0.], [5., -5., 0.], [0., 5., 0.]],
            indices: vec![0, 1, 2],
            ..Mesh::default()
        }],
        materials: vec![Material {
            base_color: [1., 0., 0., 1.],
            unlit: true,
            ..Material::default()
        }],
        ..Scene::default()
    }
}

fn job() -> Job {
    Job {
        settings: RenderSettings {
            eye: [0., 0., 1.],
            width: 4,
            height: 4,
            samples: 2,
            ..Job::default().settings
        },
        ..Job::default()
    }
}

fn run(renderer: &mut Renderer, job: &Job) -> Frame {
    renderer.render(job, |_, _| true).unwrap().unwrap()
}

#[test]
fn scene_reuse_survives_failed_material_update_cancellation_and_camera_changes() {
    let mut renderer = Renderer::new(panel(), Lights::default()).unwrap();
    let mut job = job();
    let first = run(&mut renderer, &job);
    assert_eq!(first.report.paths, 32);
    assert!(first.pixels().all(|p| p == [1., 0., 0., 1.]));
    let xml = r#"<materialx version="1.39"><surface_unlit name="blue" type="surfaceshader">
        <input name="emission_color" type="color3" value="0,0,4"/>
        </surface_unlit></materialx>"#;
    let graph = MaterialX::parse(xml, None).unwrap();
    renderer
        .set_materials(BTreeMap::from([(7, graph.clone())]))
        .unwrap();
    assert!(
        renderer
            .set_materials(BTreeMap::from([(9, graph)]))
            .is_err()
    );
    assert!(renderer.render(&job, |_, _| false).unwrap().is_none());
    assert!(
        run(&mut renderer, &job)
            .pixels()
            .all(|p| p == [0., 0., 4., 1.])
    );
    renderer.set_materials(BTreeMap::new()).unwrap();
    job.settings.eye = [0., 0., -1.];
    job.settings.target = [0., 0., -2.];
    job.settings.transparent = true;
    assert!(run(&mut renderer, &job).pixels().all(|p| p == [0.; 4]));
    drop(renderer);
    assert_eq!(first.pixels().next(), Some([1., 0., 0., 1.]));
}

#[test]
fn color_passes_and_metadata_match_independent_aces_references() {
    let mut renderer =
        Renderer::with_space(panel(), Lights::default(), ColorSpace::AcesCg).unwrap();
    let mut job = job();
    job.passes = true;
    job.output_space = ColorSpace::AcesCg;
    let frame = run(&mut renderer, &job);
    assert!(frame.encode(OutputFormat::Png).is_err());
    let bytes = frame.encode(OutputFormat::Exr).unwrap();
    let image = read()
        .no_deep_data()
        .largest_resolution_level()
        .all_channels()
        .first_valid_layer()
        .all_attributes()
        .from_buffered(Cursor::new(bytes))
        .unwrap();
    let xy = image.attributes.chromaticities.unwrap();
    assert_eq!(xy.red, exr::math::Vec2(0.713, 0.293));
    assert_eq!(xy.white, exr::math::Vec2(0.32168, 0.33767));
    let value = |name: &str| {
        image
            .layer_data
            .channel_data
            .list
            .iter()
            .find(|c| c.name.to_string() == name)
            .unwrap()
            .sample_data
            .values_as_f32()
            .next()
            .unwrap()
    };
    for (channel, expected) in [("R", 0.6130974), ("G", 0.0701937), ("B", 0.0206156)] {
        for prefix in ["", "first.", "albedo."] {
            assert!((value(&format!("{prefix}{channel}")) - expected).abs() < 2e-6);
        }
        assert_eq!(value(&format!("variance.{channel}")), 0.);
        assert_eq!(value(&format!("indirect.{channel}")), 0.);
    }
    for (name, expected) in [
        ("A", 1.),
        ("coverage", 1.),
        ("samples", 2.),
        ("normal.X", 0.),
        ("normal.Z", 1.),
    ] {
        assert_eq!(value(name), expected);
    }

    job.output_space = ColorSpace::Aces2065_1;
    job.passes = false;
    let bytes = run(&mut renderer, &job).encode(OutputFormat::Exr).unwrap();
    let image = read()
        .no_deep_data()
        .largest_resolution_level()
        .all_channels()
        .first_valid_layer()
        .all_attributes()
        .from_buffered(Cursor::new(bytes))
        .unwrap();
    assert_eq!(
        image.attributes.chromaticities.unwrap().blue,
        exr::math::Vec2(0.0001, -0.077)
    );
    let red = image
        .layer_data
        .channel_data
        .list
        .iter()
        .find(|c| c.name.to_string() == "R")
        .unwrap();
    assert!((red.sample_data.values_as_f32().next().unwrap() - 0.43963).abs() < 0.0005);
}

#[test]
fn working_gamut_changes_light_transport_before_output_conversion() {
    let mut scene = panel();
    scene.materials[0].unlit = false;
    scene.materials[0].dielectric_f0 = [0.; 3];
    let lights = Lights {
        environment: [0.; 3],
        sources: vec![Light::Directional {
            direction: [0., 0., 1.],
            color: [0., 1., 0.],
            intensity: 3.,
            shadows: true,
        }],
    };
    let mut job = job();
    job.settings.bounces = 0;
    let mut srgb = Renderer::new(scene.clone(), lights.clone()).unwrap();
    let mut aces = Renderer::with_space(scene, lights, ColorSpace::AcesCg).unwrap();
    let a = run(&mut srgb, &job).pixels().next().unwrap();
    let b = run(&mut aces, &job).pixels().next().unwrap();
    // Green illumination of red diffuse paint has nonzero overlap in AP1.
    assert!(b[0] > a[0] + 0.1 && b[1] > a[1] + 0.01);
    assert_eq!(a[3], b[3]);
}

#[cfg(feature = "gpu")]
#[test]
#[ignore = "requires a hardware adapter"]
fn gpu_reuse_keeps_material_edits_and_matches_aces_cpu_frames() {
    let mut renderer =
        Renderer::with_space(panel(), Lights::default(), ColorSpace::AcesCg).unwrap();
    let mut shot = job();
    shot.output_space = ColorSpace::AcesCg;
    shot.device = RenderDevice::Gpu;
    let initial = run(&mut renderer, &shot);
    eprintln!("{}", initial.report.device);
    let graph = MaterialX::parse(
        r#"<materialx version="1.39"><surface_unlit name="blue" type="surfaceshader">
        <input name="emission_color" type="color3" value="0,0,4"/>
        </surface_unlit></materialx>"#,
        None,
    )
    .unwrap();
    renderer
        .set_materials(BTreeMap::from([(7, graph)]))
        .unwrap();
    shot.device = RenderDevice::Cpu;
    let reference = run(&mut renderer, &shot);
    shot.device = RenderDevice::Gpu;
    let updated = run(&mut renderer, &shot);
    assert!(initial.pixels().next().unwrap()[0] > 0.6);
    assert!(updated.pixels().next().unwrap()[2] > 3.);
    for (a, b) in reference.pixels().zip(updated.pixels()) {
        assert!((0..4).all(|i| (a[i] - b[i]).abs() < 1e-5), "{a:?} vs {b:?}");
    }
}

#[test]
fn output_primaries_leave_adaptive_sampling_and_filtering_in_working_space() {
    use glam::Vec3;
    let mut scene = panel();
    scene.materials[0].alpha_mode = AlphaMode::Blend;
    scene.materials[0].base_color[3] = 0.55;
    let lights = Lights {
        environment: [0., 0., 1.],
        ..Lights::default()
    };
    let mut renderer = Renderer::new(scene, lights).unwrap();
    let mut shot = job();
    shot.noise_threshold = Some(0.25);
    shot.settings.samples = 64;
    shot.passes = true;
    shot.denoise = true;
    let source = run(&mut renderer, &shot);
    shot.output_space = ColorSpace::AcesCg;
    let aces = run(&mut renderer, &shot);
    assert!(source.report.paths < 16 * 64);
    assert_eq!(source.report.paths, aces.report.paths);
    let transform = ColorSpace::Rec709.transform_to(ColorSpace::AcesCg);
    for (a, b) in source.pixels().zip(aces.pixels()) {
        let rgb = |v: [f32; 4]| Vec3::new(v[0], v[1], v[2]);
        assert!((transform * rgb(a)).abs_diff_eq(rgb(b), 2e-6));
        assert_eq!(a[3], b[3]);
    }

    // Each raw sample is either red paint or blue sky. The variance of
    // each converted channel is the Bernoulli variance times its squared range.
    let image = read()
        .no_deep_data()
        .largest_resolution_level()
        .all_channels()
        .first_valid_layer()
        .all_attributes()
        .from_buffered(Cursor::new(aces.encode(OutputFormat::Exr).unwrap()))
        .unwrap();
    let values = |name: &str| {
        image
            .layer_data
            .channel_data
            .list
            .iter()
            .find(|c| c.name.to_string() == name)
            .unwrap()
            .sample_data
            .values_as_f32()
            .collect::<Vec<_>>()
    };
    let range = transform * (Vec3::X - Vec3::Z);
    for (i, (p, n)) in values("coverage")
        .into_iter()
        .zip(values("samples"))
        .enumerate()
    {
        let expected = range * range * (p * (1. - p) * n / (n - 1.));
        for (channel, target) in ["variance.R", "variance.G", "variance.B"]
            .into_iter()
            .zip(expected.to_array())
        {
            assert!((values(channel)[i] - target).abs() < 2e-6);
        }
    }
}

#[test]
fn a_small_picture_tells_its_progress_between_samples() {
    let mut renderer = Renderer::new(panel(), Lights::default()).unwrap();
    let mut job = job();
    job.settings.samples = 8;
    let height = job.settings.height as usize;
    let mut told = Vec::new();
    let frame = renderer.render(&job, |rows, total| {
        assert_eq!(total, height);
        told.push(rows);
        true
    });
    assert!(frame.unwrap().is_some());
    assert!(told.is_sorted(), "{told:?}");
    assert!(
        told.iter().any(|rows| (1..height).contains(rows)),
        "{told:?}"
    );
}
