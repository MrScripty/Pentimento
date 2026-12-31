use super::*;

fn square(id: u64, x: f32) -> Mesh {
    Mesh {
        id,
        positions: vec![[x, 0., 0.], [x + 1., 0., 0.], [x + 1., 1., 0.], [x, 1., 0.]],
        uvs: vec![[0., 0.], [1., 0.], [1., 1.], [0., 1.]],
        indices: vec![0, 1, 2, 0, 2, 3],
        ..Default::default()
    }
}

fn scene(meshes: Vec<Mesh>, sources: Vec<Light>) -> Renderer {
    Renderer::new(
        Scene {
            meshes,
            materials: vec![Material::default()],
            ..Default::default()
        },
        Lights {
            sources,
            environment: [0.; 3],
        },
    )
    .unwrap()
}

fn dimensions() -> AtlasSettings {
    AtlasSettings {
        width: 32,
        height: 20,
        padding: 2,
        texels_per_meter: Some(8.),
        ..Default::default()
    }
}

fn direct() -> BakeSettings {
    BakeSettings {
        samples: 1,
        bounces: 0,
        ..Default::default()
    }
}

fn bounds(layout: &AtlasLayout, obj: &AtlasObject) -> (DVec2, DVec2) {
    let scale = DVec2::new(layout.width as f64, layout.height as f64);
    obj.uvs
        .iter()
        .map(|&v| Vec2::from(v).as_dvec2() * scale)
        .fold((DVec2::INFINITY, DVec2::ZERO), |(lo, hi), v| {
            (lo.min(v), hi.max(v))
        })
}

#[test]
fn opposing_receivers_keep_world_density_and_independent_gutters() {
    let mut red = square(1, 0.);
    red.uvs.clear();
    let mut blue = square(2, 2.);
    blue.transform = glam::Affine3A::from_scale(Vec3::splat(2.));
    blue.indices.reverse();
    let lamp = |sign: f32, color: [f32; 3]| Light::Directional {
        direction: [0., 0., sign],
        color,
        intensity: PI,
        shadows: true,
    };
    let mut renderer = scene(
        vec![blue, red],
        vec![lamp(1., [1., 0., 0.]), lamp(-1., [0., 0., 2.])],
    );
    let layout = renderer.atlas(&dimensions()).unwrap();
    assert_eq!(layout.texels_per_meter, 8.);
    assert_eq!(layout.objects.len(), 2);
    assert!(layout.objects[0].generated);
    assert!(!layout.objects[1].generated);
    let mut reversed = dimensions();
    reversed.objects = vec![2, 1];
    assert_eq!(renderer.atlas(&reversed).unwrap(), layout);
    let stored = serde_json::to_string(&layout).unwrap();
    let reloaded: AtlasLayout = serde_json::from_str(&stored).unwrap();
    assert_eq!(layout, reloaded);
    let map = renderer
        .bake_atlas(&reloaded, &direct(), |_, _| true)
        .unwrap()
        .unwrap();
    assert_eq!(map.paths(), 8 * 8 + 16 * 16);
    assert_eq!((map.width(), map.height()), (32, 20));
    for obj in &layout.objects {
        let (lo, hi) = bounds(&layout, obj);
        let side = if obj.object == 1 { 8. } else { 16. };
        assert!((hi - lo).abs_diff_eq(DVec2::splat(side), 1e-5));
        let expected = if obj.object == 1 {
            Vec3::X
        } else {
            Vec3::Z * 2.
        };
        for y in lo.y.floor() as usize - 2..hi.y.ceil() as usize + 2 {
            for x in lo.x.floor() as usize - 2..hi.x.ceil() as usize + 2 {
                let i = y * layout.width as usize + x;
                let center = DVec2::new(x as f64 + 0.5, y as f64 + 0.5);
                let inside = center.cmpgt(lo).all() && center.cmplt(hi).all();
                assert!(Vec3::from(map.pixels()[i]).abs_diff_eq(expected, 1e-5));
                assert_eq!(map.coverage()[i] > 0., inside);
            }
        }
    }
    assert!(
        renderer
            .bake_atlas(&layout, &direct(), |_, _| false)
            .unwrap()
            .is_none()
    );
}

#[test]
fn repair_preserves_original_uvs_and_supplies_a_reusable_secondary_layout() {
    let mut folded = square(7, 0.);
    folded.uvs[3] = folded.uvs[1];
    let mut renderer = scene(vec![folded], vec![]);
    let original = renderer.studio.objects[0].surface.face_uvs(1);
    let preserve = AtlasSettings {
        mode: AtlasMode::Preserve,
        ..dimensions()
    };
    assert!(
        renderer
            .atlas(&preserve)
            .unwrap_err()
            .contains("overlapping")
    );
    let layout = renderer.atlas(&dimensions()).unwrap();
    let object = &layout.objects[0];
    assert!(object.generated);
    assert_eq!(object.charts, [0, 0]);
    assert_eq!(object.uvs.len(), 6);
    let mut settings = BakeSettings {
        object: 7,
        width: layout.width,
        height: layout.height,
        ..direct()
    };
    assert!(
        renderer
            .bake(&settings, |_, _| true)
            .unwrap_err()
            .contains("overlap")
    );
    settings.uvs = object.uvs.clone();
    let single = renderer.bake(&settings, |_, _| true).unwrap().unwrap();
    let shared = renderer
        .bake_atlas(&layout, &direct(), |_, _| true)
        .unwrap()
        .unwrap();
    assert_eq!(single.coverage(), shared.coverage());
    assert_eq!(renderer.studio.objects[0].surface.face_uvs(1), original);
}

#[test]
fn a_cube_generates_six_connected_charts_with_one_uv_pair_per_corner() {
    let cube = Mesh {
        positions: vec![
            [0., 0., 0.],
            [1., 0., 0.],
            [1., 1., 0.],
            [0., 1., 0.],
            [0., 0., 1.],
            [1., 0., 1.],
            [1., 1., 1.],
            [0., 1., 1.],
        ],
        indices: vec![
            0, 2, 1, 0, 3, 2, 4, 5, 6, 4, 6, 7, 0, 1, 5, 0, 5, 4, 1, 2, 6, 1, 6, 5, 2, 3, 7, 2, 7,
            6, 3, 0, 4, 3, 4, 7,
        ],
        ..Default::default()
    };
    let mut renderer = scene(vec![cube], vec![]);
    let request = AtlasSettings {
        width: 60,
        height: 40,
        texels_per_meter: None,
        ..dimensions()
    };
    let layout = renderer.atlas(&request).unwrap();
    assert!((layout.texels_per_meter - 16.).abs() < 1e-4);
    let obj = &layout.objects[0];
    assert_eq!(obj.uvs.len(), 36);
    assert_eq!(obj.charts.iter().copied().collect::<HashSet<_>>().len(), 6);
    for pair in obj.charts.as_chunks::<2>().0 {
        assert_eq!(pair[0], pair[1]);
    }
    let map = renderer
        .bake_atlas(&layout, &direct(), |_, _| true)
        .unwrap()
        .unwrap();
    assert_eq!(map.paths(), 6 * 16 * 16);
    let area = map.coverage().iter().map(|&v| v as f64).sum::<f64>();
    assert!((area - 1536.).abs() < 0.001, "{area}");
    assert!(
        renderer
            .atlas(&AtlasSettings {
                texels_per_meter: Some(17.),
                ..request
            })
            .is_err()
    );
}

#[test]
fn cylinder_uses_connected_strips_with_bounded_local_distortion() {
    let mut cylinder = Mesh::default();
    let segments = 48;
    for i in 0..segments {
        let (y, x) = (2. * PI * i as f32 / segments as f32).sin_cos();
        cylinder.positions.extend([[x, y, 0.], [x, y, 1.]]);
        let a = 2 * i;
        let b = 2 * ((i + 1) % segments);
        cylinder.indices.extend([a, b, b + 1, a, b + 1, a + 1]);
    }
    let renderer = scene(vec![cylinder], vec![]);
    let layout = renderer
        .atlas(&AtlasSettings {
            width: 128,
            height: 96,
            mode: AtlasMode::Generate,
            texels_per_meter: None,
            ..dimensions()
        })
        .unwrap();
    let obj = &layout.objects[0];
    let charts = obj.charts.iter().copied().collect::<HashSet<_>>();
    assert!((5..=14).contains(&charts.len()));
    let size = Vec2::new(layout.width as f32, layout.height as f32);
    let chord = 2. * (PI / segments as f32).sin();
    let target = chord * layout.texels_per_meter.powi(2);
    let mut area = 0.;
    for triangle in obj.uvs.as_chunks::<3>().0 {
        let [a, b, c] = triangle.map(|uv| Vec2::from(uv) * size);
        let ratio = (b - a).perp_dot(c - a).abs() / target;
        assert!((0.8..=1.25).contains(&ratio), "{ratio}");
        area += ratio;
    }
    assert!((area - (2 * segments) as f32).abs() < 0.001);
}

#[test]
fn packed_point_light_energy_matches_each_receivers_solid_angle() {
    let lamp = Light::Point {
        position: [-0.5, 0.5, 1.],
        color: [1., 0.5, 0.25],
        intensity: 4. * PI * PI,
        shadows: true,
    };
    let mut renderer = scene(vec![square(1, -1.), square(2, 0.)], vec![lamp]);
    let request = AtlasSettings {
        width: 43,
        height: 21,
        texels_per_meter: Some(16.),
        ..dimensions()
    };
    let layout = renderer.atlas(&request).unwrap();
    let options = BakeSettings {
        samples: 32,
        ..direct()
    };
    let map = renderer
        .bake_atlas(&layout, &options, |_, _| true)
        .unwrap()
        .unwrap();
    for object in &layout.objects {
        let (lo, hi) = bounds(&layout, object);
        let mut sum = Vec3::ZERO;
        for y in lo.y.floor() as usize..hi.y.ceil() as usize {
            for x in lo.x.floor() as usize..hi.x.ceil() as usize {
                let i = y * layout.width as usize + x;
                sum += Vec3::from(map.pixels()[i]) * map.coverage()[i];
            }
        }
        // Unit height and unit surface area. Integrate cos(theta)/r²
        // analytically over each square using the rectangle corner formula.
        let left = if object.object == 1 { -0.5f32 } else { 0.5 };
        let corner = |x: f32| (x * 0.5).atan2((1.25 + x * x).sqrt());
        let expected = 2. * (corner(left + 1.) - corner(left)) * Vec3::new(1., 0.5, 0.25);
        assert!(
            (sum / 256.).abs_diff_eq(expected, 0.001),
            "{sum} / 256 vs {expected}"
        );
    }
}

#[test]
fn invalid_selection_density_and_reloaded_overlaps_fail_cleanly() {
    let mut r = scene(vec![square(1, 0.), square(2, 2.)], vec![]);
    for s in [
        AtlasSettings {
            objects: vec![99],
            ..dimensions()
        },
        AtlasSettings {
            objects: vec![1, 1],
            ..dimensions()
        },
        AtlasSettings {
            texels_per_meter: Some(f32::INFINITY),
            ..dimensions()
        },
        AtlasSettings {
            width: 4,
            ..dimensions()
        },
    ] {
        assert!(r.atlas(&s).is_err());
    }
    let mut layout = r.atlas(&dimensions()).unwrap();
    layout.objects[1].uvs = layout.objects[0].uvs.clone();
    assert!(
        r.bake_atlas(&layout, &direct(), |_, _| true)
            .unwrap_err()
            .contains("overlap")
    );
    layout.objects[1].uvs.clear();
    assert!(layout.validate().is_err());
}
