use super::super::tests::plane;
use super::*;

fn scene(lamps: [bool; 2], background: bool) -> Renderer {
    // One lamp reaches the receiver directly, the second shines up onto a
    // ceiling. Disable shadows to isolate the two response paths.
    let mut ceiling = plane(3, 0.75);
    ceiling.material = 1;
    ceiling.indices.reverse();
    for p in &mut ceiling.positions {
        p[0] = p[0] * 5. + 0.5;
        p[1] = p[1] * 8. - 3.5;
    }
    let mut second = plane(2, 0.);
    for p in &mut second.positions {
        p[0] += 2.;
    }
    let lamp = |index: usize, z: f32, color| Light::Directional {
        direction: [0., 0., z],
        color,
        intensity: if lamps[index] { PI } else { 0. },
        shadows: false,
    };
    Renderer::new(
        Scene {
            meshes: vec![plane(1, 0.), second, ceiling],
            materials: vec![
                Material::default(),
                Material {
                    emission: if background {
                        [0.025, 0.04, 0.12]
                    } else {
                        [0.; 3]
                    },
                    ..Default::default()
                },
            ],
            ..Default::default()
        },
        Lights {
            environment: if background {
                [0.13, 0.11, 0.1]
            } else {
                [0.; 3]
            },
            sources: vec![lamp(0, 1., [0.85, 0.5, 0.1]), lamp(1, -1., [0.3, 0.7, 0.4])],
        },
    )
    .unwrap()
}

fn settings() -> BakeSettings {
    BakeSettings {
        object: 1,
        width: 3,
        height: 2,
        padding: 0,
        samples: 128,
        bounces: 1,
        ..Default::default()
    }
}

fn assert_partition(map: &BakedLightmap) {
    for (i, &rgb) in map.pixels().iter().enumerate() {
        let sum: Vec3 = map
            .light_groups()
            .iter()
            .map(|g| Vec3::from(g.direct[i]) + Vec3::from(g.indirect[i]))
            .sum();
        assert!(
            sum.abs_diff_eq(rgb.into(), 1e-5),
            "texel {i} got {sum} vs {rgb:?}"
        );
    }
}

#[test]
fn isolated_lamps_match_the_direct_and_bounced_layers() {
    let job = BakeSettings {
        per_light: true,
        ..settings()
    };
    let map = scene([true, true], false)
        .bake(&job, |_, _| true)
        .unwrap()
        .unwrap();
    assert_partition(&map);
    let groups = map.light_groups();
    assert_eq!(groups.len(), 4);
    let key = &groups[2];
    let bounce = &groups[3];
    assert_eq!(key.name, "lamp_0");
    assert_eq!(bounce.name, "lamp_1");
    let key_only = scene([true, false], false)
        .bake(&settings(), |_, _| true)
        .unwrap()
        .unwrap();
    let bounce_only = scene([false, true], false)
        .bake(&settings(), |_, _| true)
        .unwrap()
        .unwrap();
    assert!(key_only.light_groups().is_empty());
    assert_eq!(key_only.paths(), map.paths());
    assert_eq!(key.direct, key_only.pixels());
    assert!(key.indirect.iter().all(|&p| p == [0.; 3]));
    assert!(bounce.direct.iter().all(|&p| p == [0.; 3]));
    assert!(bounce.indirect.iter().any(|p| p[1] > 0.25));
    for (actual, expected) in bounce.indirect.iter().zip(bounce_only.pixels()) {
        assert!(Vec3::from(*actual).abs_diff_eq((*expected).into(), 1e-5));
    }
}

#[test]
fn sky_and_emission_are_direct_until_an_intervening_surface() {
    let mut renderer = scene([false, false], true);
    for bounces in [0, 1, 3] {
        let job = BakeSettings {
            per_light: true,
            bounces,
            ..settings()
        };
        let map = renderer.bake(&job, |_, _| true).unwrap().unwrap();
        assert_partition(&map);
        let sky = &map.light_groups()[0];
        let emit = &map.light_groups()[1];
        assert_eq!(sky.name, "environment");
        assert_eq!(emit.name, "emission");
        for i in 0..map.pixels().len() {
            // Every sampled direction either escapes or sees the emitting ceiling.
            let total = sky.direct[i][0] / 0.13 + emit.direct[i][2] / 0.12;
            assert!((total - 1.).abs() < 1e-4, "{total}");
        }
        if bounces == 0 {
            assert!(
                map.light_groups()
                    .iter()
                    .all(|g| g.indirect.iter().all(|&p| p == [0.; 3]))
            );
        } else {
            assert!(sky.indirect.iter().any(|p| p[0] > 0.001));
        }
    }
}

#[test]
fn shared_grouped_atlas_with_visibility_and_directions_survives_exr() {
    let mut renderer = scene([true, true], true);
    let layout = renderer
        .atlas(&AtlasSettings {
            objects: vec![1, 2],
            width: 12,
            height: 6,
            padding: 1,
            texels_per_meter: Some(4.),
            ..Default::default()
        })
        .unwrap();
    let mut job = BakeSettings {
        object: 0,
        directional: true,
        ao_distance: Some(1.5),
        output_space: ColorSpace::AcesCg,
        bounces: 2,
        samples: 16,
        ..settings()
    };
    let original = renderer
        .bake_atlas(&layout, &job, |_, _| true)
        .unwrap()
        .unwrap();
    job.light_groups
        .insert("day".into(), vec!["lamp_0".into(), "environment".into()]);
    let map = renderer
        .bake_atlas(&layout, &job, |_, _| true)
        .unwrap()
        .unwrap();
    assert_partition(&map);
    assert_eq!(original.pixels(), map.pixels());
    assert_eq!(original.directions(), map.directions());
    assert_eq!(original.visibility(), map.visibility());
    assert_eq!(original.coverage(), map.coverage());
    assert_eq!(map.coverage()[0], 0.);
    let groups = map.light_groups();
    assert_eq!(groups.len(), 2);
    assert_eq!(groups[0].name, "day");
    assert_eq!(groups[0].sources, ["environment", "lamp_0"]);
    assert_eq!(groups[1].name, "other");
    assert_eq!(groups[1].sources, ["emission", "lamp_1"]);

    use exr::prelude::{ReadChannels, ReadLayers, read};
    let image = read()
        .no_deep_data()
        .largest_resolution_level()
        .all_channels()
        .first_valid_layer()
        .all_attributes()
        .from_buffered(std::io::Cursor::new(map.exr().unwrap()))
        .unwrap();
    let channels = &image.layer_data.channel_data.list;
    assert_eq!(channels.len(), 17 + 2 * 6);
    for group in groups {
        for (kind, layer) in [("direct", &group.direct), ("indirect", &group.indirect)] {
            assert_eq!(layer[0], layer[13]);
            for (c, rgb) in ["R", "G", "B"].into_iter().enumerate() {
                let name = format!("light.{}.{kind}.{rgb}", group.name);
                let channel = channels
                    .iter()
                    .find(|v| v.name.to_string() == name)
                    .unwrap();
                let exr::image::FlatSamples::F32(values) = &channel.sample_data else {
                    panic!("Expected float data")
                };
                assert_eq!(values.len(), layer.len());
                for (&value, pixel) in values.iter().zip(layer) {
                    assert_eq!(value, pixel[c]);
                }
            }
        }
    }
    job.per_light = true;
    let separate = renderer
        .bake_atlas(&layout, &job, |_, _| true)
        .unwrap()
        .unwrap();
    assert_partition(&separate);
    let names: Vec<_> = separate
        .light_groups()
        .iter()
        .map(|g| g.name.as_str())
        .collect();
    assert_eq!(names, ["day", "emission", "lamp_1"]);
    assert_eq!(groups[0].direct, separate.light_groups()[0].direct);
}

#[test]
fn invalid_names_missing_or_repeated_sources_and_excessive_storage_are_rejected() {
    let mut renderer = scene([true, true], false);
    for (name, sources) in [
        ("other", vec!["lamp_0"]),
        ("lamp_1", vec!["lamp_0"]),
        ("bad.name", vec!["environment"]),
        ("empty", vec![]),
        ("unknown", vec!["lamp_2"]),
        ("repeated", vec!["lamp_0", "lamp_0"]),
    ] {
        let mut job = settings();
        job.light_groups
            .insert(name.into(), sources.into_iter().map(String::from).collect());
        assert!(renderer.bake(&job, |_, _| true).is_err(), "{name}");
    }
    let mut job = BakeSettings {
        per_light: true,
        ..settings()
    };
    assert!(Selection::new(&job, 31).is_err());
    assert!(Selection::new(&job, 1025).is_err());
    job.width = 4096;
    job.height = 4096;
    assert!(
        renderer
            .bake(&job, |_, _| true)
            .unwrap_err()
            .contains("16777216")
    );
}
