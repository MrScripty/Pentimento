//! Exercise the public relighting API with an independently re-rendered scene.
#![cfg(not(target_arch = "wasm32"))]
use exr::prelude::{
    AnyChannels, AttributeValue, FlatSamples, Layer, ReadChannels, ReadLayers, read,
};
use pentimento_renderer::*;
use std::io::Cursor;

fn renderer(power: f32) -> Renderer {
    // The camera sees the wall. The ceiling is out of frame but catches
    // bounced rays, so changing the point light affects both path classes.
    let triangle = |id, name: &str, positions| Mesh {
        id,
        name: name.into(),
        positions,
        indices: vec![0, 1, 2],
        ..Mesh::default()
    };
    let scene = Scene {
        meshes: vec![
            triangle(1, "wall", vec![[-6., -6., 0.], [6., -6., 0.], [0., 6., 0.]]),
            triangle(
                2,
                "ceiling",
                vec![[-6., 1., -1.], [6., 1., -1.], [0., 1., 7.]],
            ),
        ],
        materials: vec![Material {
            base_color: [0.8, 0.55, 0.25, 1.],
            emission: [0.04, 0.07, 0.03],
            dielectric_f0: [0.; 3],
            ..Material::default()
        }],
        ..Scene::default()
    };
    let lights = Lights {
        environment: [0.25, 0.3, 0.5],
        sources: vec![Light::Point {
            position: [0., 0., 1.],
            color: [1., 0.8, 0.6],
            intensity: power,
            shadows: true,
        }],
    };
    Renderer::new(scene, lights).unwrap()
}

fn job() -> Job {
    Job {
        settings: RenderSettings {
            width: 6,
            height: 4,
            eye: [0., 0., 2.],
            vertical_fov: 28.,
            bounces: 2,
            samples: 16,
            ..Job::default().settings
        },
        ..Job::default()
    }
}

fn close(actual: f32, expected: f32, tolerance: f32) {
    assert!(
        (actual - expected).abs() <= tolerance * expected.abs().max(1.),
        "{actual} vs {expected}"
    );
}

fn compare(pixels: &[[f32; 4]], expected: &[[f32; 4]], tolerance: f32) {
    assert_eq!(pixels.len(), expected.len());
    for (a, b) in pixels.iter().zip(expected) {
        for c in 0..3 {
            close(a[c], b[c], tolerance);
        }
        assert_eq!(a[3], b[3]);
    }
}

fn graded() -> LightMix {
    serde_json::from_str(
        r#"{
        "sources":{"lamp_0":[2,2,2],"environment":[1,0.9,0.5]},
        "direct":1, "indirect":0.5, "exposure_stops":1
    }"#,
    )
    .unwrap()
}

#[test]
fn neutral_and_doubled_lamp_match_independent_path_tracing() {
    let mut base = renderer(20.);
    let shot = job();
    assert!(base.lightmap(&shot, |_, _| false).unwrap().is_none());
    let frame = base.lightmap(&shot, |_, _| true).unwrap().unwrap();
    assert_eq!(frame.report.paths, 6 * 4 * 16);
    for source in ["lamp_0", "environment", "emission"] {
        assert!(frame.sources().iter().any(|name| name == source));
    }
    let raw = base.render(&shot, |_, _| true).unwrap().unwrap();
    let neutral = frame.pixels(&LightMix::default()).unwrap();
    compare(&neutral, &raw.pixels().collect::<Vec<_>>(), 3e-6);

    let twice: LightMix = serde_json::from_str(r#"{"sources":{"lamp_0":[2,2,2]}}"#).unwrap();
    let relit = frame.pixels(&twice).unwrap();
    let reference = renderer(40.).render(&shot, |_, _| true).unwrap().unwrap();
    assert!(relit.iter().zip(&neutral).all(|(a, b)| a[0] > b[0]));
    compare(&relit, &reference.pixels().collect::<Vec<_>>(), 3e-6);

    let unknown = serde_json::from_str(r#"{"sources":{"missing":[1,1,1]}}"#).unwrap();
    assert!(frame.pixels(&unknown).is_err());
    assert_eq!(frame.pixels(&LightMix::default()).unwrap(), neutral);
}

type ExrLayer = Layer<AnyChannels<FlatSamples>>;

fn decode(bytes: Vec<u8>) -> ExrLayer {
    read()
        .no_deep_data()
        .largest_resolution_level()
        .all_channels()
        .first_valid_layer()
        .all_attributes()
        .from_buffered(Cursor::new(bytes))
        .unwrap()
        .layer_data
}

fn channel<'a>(layer: &'a ExrLayer, name: &str) -> &'a [f32] {
    let channel = layer
        .channel_data
        .list
        .iter()
        .find(|c| c.name.as_slice() == name.as_bytes())
        .unwrap_or_else(|| panic!("Missing {name}"));
    let FlatSamples::F32(samples) = &channel.sample_data else {
        panic!("{name} must be F32")
    };
    assert_eq!(samples.len(), 24);
    samples
}

#[test]
fn translucent_mattes_include_misses_in_the_camera_sample_count() {
    let scene = Scene {
        meshes: vec![Mesh {
            id: 5,
            name: "veil".into(),
            positions: vec![[-6., -6., 0.], [6., -6., 0.], [0., 6., 0.]],
            indices: vec![0, 1, 2],
            ..Mesh::default()
        }],
        materials: vec![Material {
            alpha_mode: AlphaMode::Blend,
            base_color: [1., 0., 0., 0.5],
            unlit: true,
            ..Material::default()
        }],
        ..Scene::default()
    };
    let mut camera = job();
    camera.settings.transparent = true;
    let mut renderer = Renderer::new(scene, Lights::default()).unwrap();
    let raw = renderer.render(&camera, |_, _| true).unwrap().unwrap();
    let expected: Vec<_> = raw.pixels().map(|p| p[3]).collect();
    assert!(expected.iter().any(|&a| a > 0. && a < 1.));
    let frame = renderer.lightmap(&camera, |_, _| true).unwrap().unwrap();
    let layer = decode(frame.exr(&LightMix::default()).unwrap());
    for name in [
        "A",
        "coverage",
        "CryptoObject00.G",
        "CryptoMaterial00.G",
        "CryptoAsset00.G",
    ] {
        assert_eq!(channel(&layer, name), expected);
    }
}

#[test]
fn exr_layers_reconstruct_the_mix_and_preserve_camera_mattes() {
    let frame = renderer(20.)
        .lightmap(&job(), |_, _| true)
        .unwrap()
        .unwrap();
    let neutral = LightMix::default();
    let pixels = frame.pixels(&neutral).unwrap();
    let graded = frame.pixels(&graded()).unwrap();
    let bytes = frame.exr(&neutral).unwrap();
    let layer = decode(bytes);
    let samples = |name: &str| channel(&layer, name);
    assert!(samples("lamp_0.direct.R").iter().all(|&v| v > 0.));
    assert!(samples("lamp_0.indirect.R").iter().any(|&v| v > 0.));
    assert!(samples("emission.direct.R").iter().all(|&v| v > 0.));
    for i in 0..24 {
        assert_eq!(samples("A")[i], pixels[i][3]);
        assert_eq!(samples("coverage")[i], 1.);
        assert_eq!(samples("samples")[i], 16.);
        close(samples("position.Z")[i], 0., 1e-5);
        assert!(samples("position.X")[i].abs() < 0.8);
        assert!((1.99..2.25).contains(&samples("Z")[i]));
        close(samples("normal.X")[i], 0., 1e-5);
        close(samples("normal.Z")[i], 1., 1e-5);
        close(samples("albedo.R")[i], 0.8, 1e-5);
        for (c, component) in ["R", "G", "B"].iter().enumerate() {
            close(samples(component)[i], pixels[i][c], 2e-6);
            let mut sum = samples(&format!("fixed.{component}"))[i];
            for (source, gain) in [
                ("lamp_0", 2.),
                ("environment", [1., 0.9, 0.5][c]),
                ("emission", 1.),
            ] {
                let direct = samples(&format!("{source}.direct.{component}"))[i];
                let indirect = samples(&format!("{source}.indirect.{component}"))[i];
                sum += gain * (direct + 0.5 * indirect);
            }
            close(graded[i][c], 2. * sum, 3e-6);
        }
    }
    for (kind, key) in [
        ("CryptoObject", "3ae39a5"),
        ("CryptoMaterial", "be359d6"),
        ("CryptoAsset", "f42029d"),
    ] {
        let name = format!("cryptomatte/{key}/manifest");
        let AttributeValue::Text(json) = &layer.attributes.other[name.as_bytes()] else {
            panic!("Missing {kind} manifest")
        };
        let manifest: std::collections::BTreeMap<String, String> =
            serde_json::from_slice(json.as_slice()).unwrap();
        let id = samples(&format!("{kind}00.R"))[0].to_bits();
        assert!(manifest.values().any(|v| *v == format!("{id:08x}")));
        assert_eq!(samples(&format!("{kind}00.G")), samples("coverage"));
        assert!(samples(&format!("{kind}00.A")).iter().all(|&v| v == 0.));
    }
}

#[cfg(feature = "gpu")]
#[test]
#[ignore = "requires a hardware adapter"]
fn gpu_relighting_matches_cpu_for_direct_and_bounced_light() {
    let mut studio = renderer(20.);
    let mut shot = job();
    // Each device has random numbers of its own.
    shot.settings.samples = 8192;
    let cpu = studio.lightmap(&shot, |_, _| true).unwrap().unwrap();
    shot.device = RenderDevice::Gpu;
    let gpu = studio.lightmap(&shot, |_, _| true).unwrap().unwrap();
    assert!(gpu.report.device.contains("GPU"));
    assert_eq!(cpu.report.paths, gpu.report.paths);
    for mix in [LightMix::default(), graded()] {
        compare(&gpu.pixels(&mix).unwrap(), &cpu.pixels(&mix).unwrap(), 0.02);
    }
}

#[test]
fn mixing_one_receiver_preserves_the_other_at_a_transparent_edge() {
    let panel = |id, z, material| Mesh {
        id,
        material,
        name: "same name".into(),
        positions: vec![[-6., -6., z], [6., -6., z], [0., 6., z]],
        indices: vec![0, 1, 2],
        ..Mesh::default()
    };
    let unlit = |base_color| Material {
        alpha_mode: AlphaMode::Blend,
        base_color,
        unlit: true,
        ..Material::default()
    };
    let scene = Scene {
        meshes: vec![panel(7, 0.5, 0), panel(8, 0., 1)],
        materials: vec![unlit([1., 0., 0., 0.5]), unlit([0., 1., 0., 1.])],
        ..Scene::default()
    };
    let mut studio = Renderer::new(scene, Lights::default()).unwrap();
    let mut shot = job();
    shot.settings.denoise = true;
    shot.denoise = true;
    let map = studio.lightmap(&shot, |_, _| true).unwrap().unwrap();
    let original = map.pixels(&LightMix::default()).unwrap();
    let mix: LightMix = serde_json::from_str(r#"{"objects":{"7":{"emission":[0,0,0]}}}"#).unwrap();
    let archive = map.archive_exr(&mix).unwrap();
    let restored = FrameLightmap::from_archive(&archive).unwrap();
    assert_eq!(restored.pixels(&LightMix::default()).unwrap(), original);
    assert_eq!(restored.pixels(&mix).unwrap(), map.pixels(&mix).unwrap());
    let layer = decode(restored.exr(&mix).unwrap());
    assert!(channel(&layer, "CryptoObject00.A").iter().any(|&v| v > 0.));
    for (i, p) in original.iter().enumerate() {
        assert_eq!(channel(&layer, "R")[i], 0.);
        assert_eq!(channel(&layer, "G")[i], p[1]);
        assert_eq!(channel(&layer, "raw.R")[i], p[0]);
        assert_eq!(channel(&layer, "A")[i], 1.);
    }
    for bad in [
        r#"{"indirect":-1}"#,
        r#"{"sources":{"environment":[-1,1,1]}}"#,
        r#"{"exposure_stops":500}"#,
    ] {
        assert!(map.pixels(&serde_json::from_str(bad).unwrap()).is_err());
    }
}

#[test]
fn named_groups_share_temperature_and_intensity_without_mutating_the_capture() {
    let mut studio = renderer(20.);
    let map = studio.lightmap(&job(), |_, _| true).unwrap().unwrap();
    let group = |json: &str| serde_json::from_str::<LightMix>(json).unwrap();
    let dim = group(r#"{"groups":{"key":{"sources":["lamp_0"],"intensity":0.5}}}"#);
    let mut half = renderer(10.);
    let reference = half.render(&job(), |_, _| true).unwrap().unwrap();
    compare(
        &map.pixels(&dim).unwrap(),
        &reference.pixels().collect::<Vec<_>>(),
        2e-5,
    );
    let dark = group(
        r#"{"groups":{"off":{"sources":["environment","emission","lamp_0"],"enabled":false}}}"#,
    );
    assert!(
        map.pixels(&dark)
            .unwrap()
            .iter()
            .all(|p| *p == [0., 0., 0., 1.])
    );
    let warm = group(
        r#"{"groups":{"key":{"sources":["lamp_0"],"temperature_kelvin":1900,"indirect":0}}}"#,
    );
    let cool = group(
        r#"{"groups":{"key":{"sources":["lamp_0"],"temperature_kelvin":12000,"indirect":0}}}"#,
    );
    for (w, c) in map
        .pixels(&warm)
        .unwrap()
        .iter()
        .zip(map.pixels(&cool).unwrap())
    {
        assert!(w[0] > c[0] && w[2] < c[2]);
    }
    for bad in [
        r#"{"groups":{"empty":{}}}"#,
        r#"{"groups":{"key":{"sources":["lamp_0"],"temperature_kelvin":999}}}"#,
        r#"{"groups":{"key":{"sources":["lamp_0"]},"other":{"sources":["lamp_0"]}}}"#,
        r#"{"groups":{"key":{"sources":["lamp_0"],"position":[0,0,0]}}}"#,
        r#"{"groups":{"key":{"sources":["sun"]}}}"#,
    ] {
        assert!(
            serde_json::from_str::<LightMix>(bad).map_or(true, |mix| map.pixels(&mix).is_err())
        );
    }
}

#[test]
fn first_event_layers_reconstruct_and_isolate_diffuse_specular_and_transmission() {
    for (name, metallic, transmission) in [
        ("diffuse", 0., 0.),
        ("specular", 1., 0.),
        ("transmission", 0., 1.),
    ] {
        let scene = Scene {
            meshes: vec![Mesh {
                id: 77,
                positions: vec![[-6., -6., 0.], [6., -6., 0.], [0., 6., 0.]],
                indices: vec![0, 1, 2],
                ..Mesh::default()
            }],
            materials: vec![Material {
                metallic,
                transmission,
                ior: 1.,
                roughness: 0.25,
                dielectric_f0: [0.; 3],
                base_color: [0.6, 0.3, 0.9, 1.],
                ..Material::default()
            }],
            ..Scene::default()
        };
        let mut renderer = Renderer::new(
            scene,
            Lights {
                // A directional source at normal incidence avoids the grazing
                // Fresnel tail that exists even at zero normal reflectivity.
                environment: if name == "diffuse" {
                    [0.; 3]
                } else {
                    [0.8, 0.7, 0.6]
                },
                sources: if name == "diffuse" {
                    vec![Light::Directional {
                        direction: [0., 0., 1.],
                        color: [1.; 3],
                        intensity: std::f32::consts::PI,
                        shadows: true,
                    }]
                } else {
                    vec![]
                },
            },
        )
        .unwrap();
        let raw = renderer
            .render(&job(), |_, _| true)
            .unwrap()
            .unwrap()
            .pixels()
            .collect::<Vec<_>>();
        let map = renderer.lightmap(&job(), |_, _| true).unwrap().unwrap();
        let disabled = serde_json::from_value(serde_json::json!({(name):0})).unwrap();
        let half = serde_json::from_value(serde_json::json!({(name):0.5})).unwrap();
        let dark = map.pixels(&disabled).unwrap();
        let dim = map.pixels(&half).unwrap();
        let file = decode(map.exr(&disabled).unwrap());
        let plane = |prefix: &str| channel(&file, prefix);
        assert!(raw.iter().any(|v| v[0] > 0.1), "{name}");
        for (i, pixel) in raw.iter().enumerate() {
            for (c, component) in ["R", "G", "B"].iter().enumerate() {
                close(dark[i][c], 0., 2e-6);
                close(dim[i][c], pixel[c] * 0.5, 2e-6);
                let direct = plane(&format!("{name}.direct.{component}"))[i];
                let indirect = plane(&format!("{name}.indirect.{component}"))[i];
                close(direct + indirect, pixel[c], 2e-6);
            }
        }
    }
}

#[test]
fn lobe_layers_include_each_camera_event_once() {
    let map = renderer(3.).lightmap(&job(), |_, _| true).unwrap().unwrap();
    let file = decode(map.exr(&LightMix::default()).unwrap());
    let names = [
        "fixed",
        "visible",
        "diffuse.direct",
        "diffuse.indirect",
        "specular.direct",
        "specular.indirect",
        "transmission.direct",
        "transmission.indirect",
    ];
    for c in ["R", "G", "B"] {
        for (i, expected) in channel(&file, c).iter().enumerate() {
            let layers: f32 = names
                .iter()
                .map(|name| channel(&file, &format!("{name}.{c}"))[i])
                .sum();
            close(layers, *expected, 3e-6);
        }
    }
    for invalid in [
        r#"{"specular":-1}"#,
        r#"{"diffuse":-0.3}"#,
        r#"{"transmission":-2}"#,
    ] {
        assert!(map.pixels(&serde_json::from_str(invalid).unwrap()).is_err());
    }
}

#[test]
fn archived_frame_retains_original_working_space_and_relit_contributions() {
    let mut shot = job();
    shot.output_space = ColorSpace::Aces2065_1;
    let frame = renderer(3.0).lightmap(&shot, |_, _| true).unwrap().unwrap();
    let view = graded();
    let bytes = frame.archive_exr(&view).unwrap();
    assert!(FrameLightmap::from_archive(&bytes[..bytes.len() / 2]).is_err());
    assert!(FrameLightmap::from_archive(&frame.exr(&view).unwrap()).is_err());
    let restored = FrameLightmap::from_archive(&bytes).unwrap();
    assert_eq!(restored.report.paths, frame.report.paths);
    assert_eq!(restored.report.working_space, frame.report.working_space);
    assert_eq!(restored.report.output_space, frame.report.output_space);
    assert_eq!(restored.sources(), frame.sources());
    let group = serde_json::from_str(
        r#"{"diffuse":0.3,"indirect":1.5,"objects":{"1":{"lamp_0":[1,0.25,0.5]}}}"#,
    )
    .unwrap();
    for mix in [LightMix::default(), view, group] {
        assert_eq!(restored.pixels(&mix).unwrap(), frame.pixels(&mix).unwrap());
    }
}

#[test]
fn a_mix_is_shown_like_a_picture_with_these_lights() {
    let mut shot = job();
    shot.settings.exposure = 0.3;
    shot.view.tone = Some(ToneMapping::Aces);
    let mut base = renderer(20.);
    let map = base.lightmap(&shot, |_, _| true).unwrap().unwrap();
    let shown = |mix: &LightMix| map.rgba8(mix, false).unwrap();
    let raw = base.render(&shot, |_, _| true).unwrap().unwrap();
    assert_eq!(shown(&LightMix::default()), raw.rgba8().unwrap());
    let twice: LightMix = serde_json::from_str(r#"{"sources":{"lamp_0":[2,2,2]}}"#).unwrap();
    let reference = renderer(40.).render(&shot, |_, _| true).unwrap().unwrap();
    let mut bytes = shown(&twice).into_iter().zip(reference.rgba8().unwrap());
    assert!(bytes.all(|(a, b)| a.abs_diff(b) <= 1));
    // Without noise the picture keeps its size and its background.
    let clean = map.rgba8(&twice, true).unwrap();
    assert_eq!(clean.len(), shown(&twice).len());
    // An archive holds the light, but not the camera with its exposure.
    let archive = map.archive_exr(&LightMix::default()).unwrap();
    let loaded = FrameLightmap::from_archive(&archive).unwrap();
    assert!(loaded.rgba8(&LightMix::default(), false).is_err());
}
