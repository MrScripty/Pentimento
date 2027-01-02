use super::*;

fn surface() -> Hit {
    Hit {
        hair: None,
        moment: 0.,
        diffuse_bsdf: None,
        object: 0,
        sheet: (0., Vec3::ZERO),
        below: None,
        offset_normal: Vec3::ZERO,
        position: Vec3::ZERO,
        normal: Vec3::Z,
        light_cosine: 0.,
        unlit: false,
        entering: true,
        opacity: 1.,
        two_sided: false,
        occlusion: 1.,
        ior: 1.5,
        dielectric_f0: Vec3::splat(0.04),
        transmission_color: Vec3::ONE,
        coat_roughness: 0.55,
        glass: 0.,
        coat: 0.,
        sheen: 0.,
        share: Vec3::ONE,
        fuzz: None,
        clear: false,
        patchy: false,
        color: Vec3::ONE,
        emission: Vec3::ZERO,
        metallic: 0.,
        roughness: 0.6,
        stretch: None,
        film: None,
        dispersion: 0.,
    }
}

fn sampled_reflection(hit: &Hit, view: Vec3) -> (Vec3, f32) {
    let mut random = Random::seeded(932);
    let mut sum = Vec3::ZERO;
    let mut reflected = 0;
    let paths = 100_000;
    for _ in 0..paths {
        if let Some((dir, weight)) = hit.scatter(view, &mut random) {
            assert!((dir.length_squared() - 1.).abs() < 2e-5);
            assert!(weight.is_finite() && weight.min_element() >= 0.);
            if dir.dot(hit.normal) > 0. {
                sum += weight;
                reflected += 1;
            }
        }
    }
    (sum / paths as f32, reflected as f32 / paths as f32)
}

#[test]
fn white_rough_metal_returns_the_known_single_scattering_loss() {
    let metal = Hit {
        metallic: 1.,
        roughness: 1.,
        ..surface()
    };
    // At normal incidence with alpha = F0 = 1, f = 1 / (2π (1 + cos_l)).
    // Integrating f cos_l over the hemisphere yields 1 - ln(2).
    let l = Vec3::new(0.8, 0., 0.6);
    let expected = Vec3::splat(1. / (TAU * (1. + l.z)));
    let half = (Vec3::Z + l).normalize();
    let bare = Ggx::new(Vec3::Z, 1.).reflection(half, Vec3::Z, l);
    assert!(Vec3::splat(bare).abs_diff_eq(expected, 1e-6));
    assert!(metal.brdf(Vec3::Z, l).min_element() > bare);
    let integral = Vec3::ONE;
    let (sampled, probability) = sampled_reflection(&metal, Vec3::Z);
    assert!(sampled.abs_diff_eq(integral, 0.005));
    // Single scattering is uniform over the sphere. The missing energy
    // (ln 2) returns on the hemisphere with cosine density.
    let multiple = 2f32.ln();
    assert!((probability - 0.5 * (1. + multiple)).abs() < 0.005);
    let density = (1. - multiple) / (4. * PI) + multiple * l.z / PI;
    assert!((metal.reflection_pdf(Vec3::Z, l) - density).abs() < 1e-4);
}

/// Integrate over the hemisphere, and compare with what sampling finds.
fn assert_consistent(hit: &Hit, view: Vec3) -> Vec3 {
    let mut integral = Vec3::ZERO;
    let mut probability = 0.;
    let steps = 128;
    for i in 0..steps {
        let z = (i as f32 + 0.5) / steps as f32;
        let radius = (1. - z * z).sqrt();
        for j in 0..steps {
            let (s, c) = (TAU * j as f32 / steps as f32).sin_cos();
            let dir = Vec3::new(c * radius, s * radius, z);
            let (forward, back) = (hit.brdf(view, dir), hit.brdf(dir, view));
            assert!(
                (forward - back).abs().max_element() < 2e-5 * (1. + forward.max_element()),
                "{forward} {back}"
            );
            integral += forward * z;
            probability += hit.reflection_pdf(view, dir);
        }
    }
    integral *= TAU / (steps * steps) as f32;
    probability *= TAU / (steps * steps) as f32;
    let (sampled, frequency) = sampled_reflection(hit, view);
    assert!(
        (probability - frequency).abs() < 0.005,
        "{probability} vs {frequency}"
    );
    assert!(
        sampled.abs_diff_eq(integral, 0.01),
        "{sampled} vs {integral}"
    );
    integral
}

#[test]
fn reciprocal_layered_reflection_matches_independent_hemisphere_quadrature() {
    let layered = Hit {
        metallic: 0.3,
        coat: 0.7,
        glass: 0.25,
        sheen: 0.9,
        color: Vec3::new(0.95, 0.27, 0.04),
        dielectric_f0: Vec3::new(0.05, 0.13, 0.08),
        ..surface()
    };
    let view = Vec3::new(0., 0.8, 0.6);
    let integral = assert_consistent(&layered, view);
    assert!(integral.min_element() > 0. && integral.max_element() <= 1.);
    assert_eq!(layered.brdf(view, Vec3::NEG_Z), Vec3::ZERO);
}

/// Brushed along a slanted direction.
fn brushed(roughness: f32, amount: f32) -> Hit {
    let along = Vec3::new(0.8, 0.6, 0.);
    let (stretch, roughness) = Stretch::new(roughness, amount, along);
    Hit {
        roughness,
        stretch: Some(stretch),
        ..surface()
    }
}

#[test]
fn a_stretched_highlight_is_reciprocal_and_loses_little() {
    let directions = [Vec3::new(0.6, 0., 0.8), Vec3::new(-0.48, 0.64, 0.6)];
    for (roughness, amount) in [(0.45, 0.4), (0.6, 0.7), (0.5, 1.)] {
        for view in directions {
            let metal = Hit {
                metallic: 1.,
                ..brushed(roughness, amount)
            };
            let white = assert_consistent(&metal, view);
            assert!(
                white.abs_diff_eq(Vec3::ONE, 0.02),
                "{roughness} {amount} {view}: {white}"
            );
            let plastic = Hit {
                coat: 0.5,
                ..brushed(roughness, amount)
            };
            let white = assert_consistent(&plastic, view);
            assert!(
                white.abs_diff_eq(Vec3::ONE, 0.02),
                "{roughness} {amount} {view}: {white}"
            );
        }
    }
}

#[test]
fn a_highlight_is_wider_along_its_direction_and_as_before_without_one() {
    let hit = Hit {
        metallic: 1.,
        ..brushed(0.3, 0.8)
    };
    let along = Vec3::new(0.8, 0.6, 0.);
    let across = Vec3::new(-0.6, 0.8, 0.);
    let tilted = |side: Vec3| (side * 0.6 + Vec3::Z * 0.8).normalize();
    // Without the light that bounces between the grooves, which leaves in all directions.
    let once = |side: Vec3| {
        let light = tilted(side);
        let half = (Vec3::Z + light).normalize();
        hit.lobe(0.).reflection(half, Vec3::Z, light)
    };
    assert!(once(along) > 20. * once(across));
    assert!(hit.shine(Vec3::Z, tilted(along)).x > 4. * hit.shine(Vec3::Z, tilted(across)).x);
    let round = Hit {
        roughness: 0.3,
        metallic: 1.,
        ..surface()
    };
    let (stretch, _) = Stretch::new(0.3, 0., along);
    let same = Hit {
        stretch: Some(stretch),
        ..round.clone()
    };
    let view = Vec3::new(0.3, 0.2, 0.9).normalize();
    for dir in [
        tilted(along),
        tilted(across),
        Vec3::Z,
        -view.reflect(Vec3::Z),
    ] {
        let (a, b) = (round.brdf(view, dir), same.brdf(view, dir));
        assert!(
            (a - b).abs().max_element() < 1e-3 * (a.max_element() + 1.),
            "{a} {b}"
        );
        let (a, b) = (
            round.reflection_pdf(view, dir),
            same.reflection_pdf(view, dir),
        );
        assert!((a - b).abs() < 1e-3 * (a + 1e-3), "{a} {b}");
    }
}

#[test]
fn a_film_colors_every_surface_without_making_light() {
    for thickness in [120., 400., 900.] {
        for (metallic, glass) in [(0., 0.), (1., 0.), (0., 1.)] {
            let mut hit = Hit {
                metallic,
                glass,
                roughness: 0.4,
                color: Vec3::new(0.9, 0.7, 0.4),
                ..surface()
            };
            let bare = hit.brdf(Vec3::Z, Vec3::Z);
            hit.film = Film::new(
                thickness,
                1.4,
                hit.dielectric_f0,
                hit.color,
                glam::Mat3::IDENTITY,
            );
            assert!(!hit.brdf(Vec3::Z, Vec3::Z).abs_diff_eq(bare, 1e-3));
            for view in [view(0.9), view(0.35)] {
                let light = assert_consistent(&hit, view);
                assert!(
                    light.min_element() > 0. && light.max_element() < 1.01,
                    "{light}"
                );
            }
        }
    }
}

#[test]
fn a_film_on_glass_reflects_the_same_from_both_sides() {
    let mut hit = Hit {
        glass: 1.,
        ..surface()
    };
    hit.film = Film::new(
        300.,
        1.35,
        hit.dielectric_f0,
        hit.color,
        glam::Mat3::IDENTITY,
    );
    let outside = 0.6f32;
    let inside = (1. - (1. - outside * outside) / 2.25).sqrt();
    let entering = hit.glass_reflection(outside);
    hit.entering = false;
    assert!(entering.abs_diff_eq(hit.glass_reflection(inside), 1e-4));
    assert_eq!(hit.glass_reflection(0.5), Vec3::ONE);
}

#[test]
fn clear_glass_scales_radiance_and_tints_only_on_entry() {
    let mut glass = Hit {
        transmission_color: Vec3::new(0.8, 0.3, 0.1),
        glass: 1.,
        roughness: 0.,
        ..surface()
    };
    let mut random = Random::seeded(123);
    let view = Vec3::new(0.6, 0., 0.8);
    let (dir, entering) = glass.scatter(view, &mut random).unwrap();
    assert!(dir.z < 0. && (dir.x + 0.4).abs() < 0.005);
    assert!(entering.abs_diff_eq(glass.transmission_color / 2.25, 1e-4));
    glass.entering = false;
    let (dir, leaving) = glass.scatter(-dir, &mut random).unwrap();
    assert!(dir.z < 0. && (dir.x + 0.6).abs() < 0.01);
    assert!((entering * leaving).abs_diff_eq(glass.transmission_color, 1e-4));
    // Above the critical angle, the polished exit face reflects instead.
    let (dir, weight) = glass.scatter(Vec3::new(0.8, 0., 0.6), &mut random).unwrap();
    assert!(dir.z > 0. && weight.abs_diff_eq(Vec3::ONE, 1e-4));
}

#[test]
fn index_matched_glass_at_grazing_is_invisible_even_when_rough() {
    let matched = Hit {
        glass: 1.,
        roughness: 1.,
        ior: 1.,
        dielectric_f0: Vec3::ZERO,
        ..surface()
    };
    let view = Vec3::new(1., 0., 0.0001).normalize();
    let mut random = Random::seeded(516);
    let mirror = (-view).reflect(matched.normal);
    assert_eq!(matched.brdf(view, mirror), Vec3::ZERO);
    assert_eq!(matched.scatter(view, &mut random), Some((-view, Vec3::ONE)));
}

#[test]
fn extreme_authored_ior_does_not_poison_a_highlight() {
    let glass = Hit {
        glass: 1.,
        ior: f32::MAX,
        ..surface()
    };
    assert!(glass.brdf(Vec3::Z, Vec3::Z).is_finite());
}

#[test]
fn translated_thin_sheets_keep_the_next_interface_and_avoid_grazing_self_hits() {
    let center = Vec3::new(100_000., 0., 0.);
    let sheet = [
        center - Vec3::X - Vec3::Y,
        center + Vec3::X - Vec3::Y,
        center + Vec3::Y,
    ];
    let mut vertices = sheet.to_vec();
    vertices.extend(sheet.map(|p| p - Vec3::Z * 0.1));
    let mesh = painting::RayMesh::new(vertices, vec![[0, 1, 2], [3, 4, 5]], vec![]).unwrap();
    let ray = |origin, dir| mesh.raycast(origin, dir, 1., painting::FaceSides::Both);
    let first = ray(center + Vec3::Z * 0.5, Vec3::NEG_Z).unwrap().point;
    let mut hit = Hit {
        position: first.position,
        ..surface()
    };
    hit.set_geometry(sheet, first.barycentric, Vec3::NEG_Z, None);

    let grazing = Vec3::new(0., 1., 0.00001).normalize();
    let reflected = hit.continuation_origin(grazing).unwrap();
    assert!(reflected.z > 0. && ray(reflected, grazing).is_none());
    let transmitted = hit.continuation_origin(Vec3::NEG_Z).unwrap();
    assert!(transmitted.z < 0.);
    assert_eq!(ray(transmitted, Vec3::NEG_Z).unwrap().point.face, 1);

    // Reverse side and winding both leave the offset facing the incident ray.
    hit.set_geometry(sheet, first.barycentric, Vec3::Z, None);
    assert!(hit.offset_normal.z < 0.);
    hit.set_geometry(
        [sheet[1], sheet[0], sheet[2]],
        first.barycentric,
        Vec3::NEG_Z,
        None,
    );
    assert!(hit.offset_normal.z > 0.);
}

#[test]
fn a_steep_normal_map_cannot_reflect_light_below_the_face() {
    let mut hit = Hit {
        normal: Vec3::new(0.8, 0., 0.6),
        ..surface()
    };
    hit.set_geometry([Vec3::ZERO, Vec3::X, Vec3::Y], Vec3::X, Vec3::NEG_Z, None);
    let wrong_side = Vec3::new(0.8, 0., -0.6);
    assert!(wrong_side.dot(hit.normal) > 0.);
    assert!(!hit.reflects(wrong_side));
    assert!(hit.continuation_origin(wrong_side).is_none());
    assert!(hit.continuation_origin(-wrong_side).is_none());
    assert!(hit.reflects(Vec3::Z));
}

fn view(facing: f32) -> Vec3 {
    Vec3::new((1. - facing * facing).sqrt(), 0., facing)
}

/// Compare energy across a glass interface in the same optical medium.
fn furnace(hit: &Hit, facing: f32) -> Vec3 {
    let mut random = Random::seeded(7);
    let count = 60_000;
    let mut sum = Vec3::ZERO;
    for _ in 0..count {
        if let Some((dir, mut weight)) = hit.scatter(view(facing), &mut random) {
            if hit.glass == 1. && hit.normal.dot(dir) < 0. {
                weight /= hit.eta().powi(2);
            }
            sum += weight;
        }
    }
    sum / count as f32
}
#[test]
fn white_surfaces_neither_lose_nor_make_light() {
    for facing in [0.2, 0.6, 1.] {
        for roughness in [0.05, 0.4, 0.7, 1.] {
            for (metallic, coat, glass, sheet) in [
                (0., 0., 0., 0.),
                (1., 0., 0., 0.),
                (0.5, 0., 0., 0.),
                (0., 1., 0., 0.),
                (1., 1., 0., 0.),
                (0., 0., 1., 0.),
                (0., 0., 0., 0.6),
            ] {
                let mut hit = Hit {
                    metallic,
                    roughness,
                    coat_roughness: 0.1,
                    ..surface()
                };
                (hit.coat, hit.glass, hit.sheet) = (coat, glass, (sheet, Vec3::ONE));
                let got = furnace(&hit, facing).x;
                let lost = if glass > 0. && roughness > 0.3 {
                    0.2
                } else {
                    0.025
                };
                assert!(
                    got < 1.025 && got > 1. - lost,
                    "facing {facing}, roughness {roughness}, metal {metallic}, coat {coat}, \
                         glass {glass}, sheet {sheet}: {got}"
                );
            }
        }
    }
}

/// Lamps are looked up and paths are chosen by different formulas. Both have to
/// describe the same surface.
#[test]
fn cloth_returns_the_fiber_light_the_viewport_shows() {
    for (color, bright) in [(0.09, false), (0.25, false), (0.9, true)] {
        let cloth = |sheen| Hit {
            color: Vec3::splat(color),
            dielectric_f0: Vec3::ZERO,
            roughness: 1.,
            sheen,
            ..surface()
        };
        for facing in [0.2, 0.5, 0.9] {
            let plain = furnace(&cloth(0.), facing).x;
            let gained = furnace(&cloth(1.), facing).x - plain;
            let expected = color.sqrt() * (1. - facing).powi(2) * plain / color;
            if bright {
                assert!(gained >= 0. && furnace(&cloth(1.), facing).x <= 1.01);
            } else {
                // Edge reflections take some of the grazing light that fibers
                // respond to most. They can only lower the result.
                assert!(
                    gained < expected * 1.03 + 0.002 && gained > expected * 0.84 - 0.002,
                    "{facing}: {gained} {expected}"
                );
            }
        }
    }
}

#[test]
fn lamps_and_paths_agree_on_reflections() {
    for (roughness, coat) in [(0.5, 0.), (0.8, 0.), (0.6, 1.)] {
        let mut hit = Hit {
            color: Vec3::new(0.9, 0.5, 0.2),
            metallic: 1.,
            roughness,
            ..surface()
        };
        (hit.coat, hit.coat_roughness) = (coat, 0.5);
        let view = view(0.7);
        let mut random = Random::seeded(3);
        let count = 400_000;
        let (mut looked, mut chosen) = (Vec3::ZERO, Vec3::ZERO);
        // Light from one half of the sky only, so that directions matter.
        let sky = |d: Vec3| if d.x < -0.3 { 1. } else { 0. };
        for _ in 0..count {
            let d = random.cosine_hemisphere(Vec3::Z);
            looked += hit.shine(view, d) * PI * sky(d);
            if let Some((dir, weight)) = hit.scatter(view, &mut random) {
                chosen += weight * sky(dir);
            }
        }
        let (looked, chosen) = (looked / count as f32, chosen / count as f32);
        assert!(
            (looked - chosen).abs().max_element() < 0.02 && looked.x > 0.1,
            "{roughness} {coat}: {looked} {chosen}"
        );
    }
}

#[test]
fn clear_glass_reflects_as_fresnel_says() {
    let mut hit = surface();
    assert!((hit.glass_reflection(1.).x - 0.04).abs() < 1e-4);
    assert!(hit.glass_reflection(0.01).x > 0.9);
    hit.entering = false;
    assert!((hit.glass_reflection(1.).x - 0.04).abs() < 1e-4);
    assert_eq!(
        hit.glass_reflection(0.5),
        Vec3::ONE,
        "all of it beyond the critical angle"
    );
}

#[test]
fn leaf_backlighting_agrees_with_transmission_events() {
    let leaf = Hit {
        sheet: (0.6, Vec3::new(0.1, 0.8, 0.4)),
        roughness: 0.7,
        ..surface()
    };
    let view = view(0.5);
    let mut random = Random::seeded(123);
    let mut direct = Vec3::ZERO;
    let mut indirect = Vec3::ZERO;
    let count = 50_000;
    for _ in 0..count {
        let dir = random.cosine_hemisphere(-leaf.normal);
        direct += leaf.sheet_brdf(view, dir) * PI;
        if let Some((dir, weight, sharp, body)) = leaf.scatter_event(view, &mut random)
            && dir.z < 0.
        {
            assert!(!sharp && !body);
            assert_eq!(leaf.reflection_pdf(view, dir), 0.);
            indirect += weight;
        }
    }
    assert!(direct.y > 0.4 * count as f32);
    assert!(indirect.abs_diff_eq(direct, 0.01 * count as f32));
}

#[test]
fn extended_lamp_density_matches_both_reflection_widths() {
    let hit = Hit {
        coat: 0.8,
        coat_roughness: 0.5,
        roughness: 0.9,
        ..surface()
    };
    let view = view(0.7);
    let mut random = Random::seeded(923);
    let mut integrated = 0.;
    let mut hits = 0;
    let count = 100_000;
    for _ in 0..count {
        let z = random.next();
        let (a, b) = (TAU * random.next()).sin_cos();
        let r = (1. - z * z).sqrt();
        let dir = Vec3::new(r * a, r * b, z);
        if dir.x < -0.3 {
            integrated += hit.glance_density(view, dir) * TAU;
        }
        if hit.glance(view, &mut random).is_some_and(|d| d.x < -0.3) {
            hits += 1;
        }
    }
    assert!(hits > count / 5);
    assert!((integrated - hits as f32).abs() < 0.01 * count as f32);
}

#[test]
fn denser_surrounding_medium_can_cause_total_internal_reflection_on_entry() {
    let mut glass = Glass::default();
    glass.cross(&Hit {
        glass: 1.,
        ior: 1.5,
        ..surface()
    });
    let boundary = Hit {
        object: 1,
        glass: 1.,
        dielectric_f0: Vec3::ZERO,
        ior: 1.25,
        ..surface()
    };
    let relative = glass.relative(&boundary).unwrap();
    assert!((relative.eta() - 1.2).abs() < 1e-6);
    assert_eq!(relative.glass_reflection(0.5), Vec3::ONE);
    assert!(relative.glass_reflection(0.6).max_element() < 1.);
    // Reflection stays on the same side and preserves the surrounding IOR.
    let mut random = Random::seeded(7);
    let view = Vec3::new(0.96, 0., 0.28);
    let (reflected, _) = Hit {
        roughness: 0.,
        ..relative
    }
    .scatter(view, &mut random)
    .unwrap();
    assert!(reflected.z > 0.);
    assert!((glass.relative(&boundary).unwrap().eta() - 1.2).abs() < 1e-6);
}

#[test]
fn diffuse_closures_use_the_same_response_for_lights_and_cosine_sampling() {
    let view = Vec3::new(0.8, 0., 0.6);
    let mut random = Random::seeded(21);
    for (burley, roughness, expected) in [
        (false, 0., 1.),
        (
            false,
            0.5,
            1. - 0.125 / 0.58 + 0.45 * 0.25 / 0.34 * 0.64 / 0.6,
        ),
        (true, 0.75, (1. + 0.4f32.powi(5)).powi(2)),
    ] {
        let hit = Hit {
            diffuse_bsdf: Some(Diffuse {
                model: if burley { Rough::Burley } else { Rough::Oren },
                roughness,
                standalone: true,
            }),
            dielectric_f0: Vec3::ZERO,
            ..surface()
        };
        assert!((hit.brdf(view, view).x * PI - expected).abs() < 1e-5);
        assert_eq!(hit.shine(view, view), Vec3::ZERO);
        assert_eq!(hit.glance_density(view, view), 0.);
        for _ in 0..512 {
            let (dir, weight, sharp, body) = hit.scatter_event(view, &mut random).unwrap();
            assert!(!sharp && body);
            assert_eq!(hit.reflection_pdf(view, dir), dir.z / PI);
            assert!(weight.abs_diff_eq(hit.brdf(view, dir) * PI, 1e-5));
        }
    }
}

/// What the surface returns of even light, by adding up and by sampling.
fn returned(hit: &Hit, view: Vec3) -> [Vec3; 2] {
    let steps = 256;
    let (mut sum, mut chance) = (Vec3::ZERO, 0.);
    for i in 0..steps {
        // Denser along the surface, where fibers shine.
        let z = ((i as f32 + 0.5) / steps as f32).powi(2);
        let size = 2. * z.sqrt() * TAU / (steps * steps) as f32;
        let radius = (1. - z * z).sqrt();
        for j in 0..steps {
            let (s, c) = (TAU * (j as f32 + 0.5) / steps as f32).sin_cos();
            let dir = Vec3::new(c * radius, s * radius, z);
            sum += hit.brdf(view, dir) * (z * size);
            chance += hit.reflection_pdf(view, dir) * size;
        }
    }
    let (sampled, frequency) = sampled_reflection(hit, view);
    assert!((chance - frequency).abs() < 0.01, "{chance} {frequency}");
    [sum, sampled]
}

#[test]
fn fibers_return_their_share_and_leave_the_rest_to_the_surface_below() {
    for zeltner in [false, true] {
        for roughness in [0.2, 0.5, 1.] {
            for facing in [0.15, 0.5, 1.] {
                let fuzz = |color| {
                    Some(Fuzz {
                        amount: 0.8,
                        color,
                        roughness,
                        zeltner,
                    })
                };
                let bare = Hit {
                    color: Vec3::ZERO,
                    diffuse_bsdf: Some(Diffuse {
                        model: Rough::Oren,
                        roughness: 0.,
                        standalone: true,
                    }),
                    fuzz: fuzz(Vec3::ONE),
                    ..surface()
                };
                let share = 0.8 * fiber_share(facing, roughness, zeltner);
                let [sum, sampled] = returned(&bare, view(facing));
                let label = format!("{zeltner} {roughness} {facing}: {share} {sum} {sampled}");
                // The fits of both papers are this good.
                assert!((sum.x - share).abs() < 0.02, "{label}");
                assert!((sum.x - sampled.x).abs() < 0.01, "{label}");
                // White fibers on white neither lose nor make light.
                let white = Hit {
                    color: Vec3::ONE,
                    ..bare.clone()
                };
                let [sum, sampled] = returned(&white, view(facing));
                assert!((sum.x - 1.).abs() < 0.02, "white {sum} {sampled}");
                assert!((sum.x - sampled.x).abs() < 0.01, "white {sum} {sampled}");
                // Lacquered metal below black fibers keeps what they leave.
                let metal = Hit {
                    metallic: 1.,
                    coat: 0.5,
                    roughness: 0.4,
                    ..surface()
                };
                let dusty = Hit {
                    fuzz: fuzz(Vec3::ZERO),
                    ..metal.clone()
                };
                let [all, _] = returned(&metal, view(facing));
                let [left, sampled] = returned(&dusty, view(facing));
                assert!(
                    left.abs_diff_eq(all * (1. - share), 1e-3),
                    "{left} {all} {share}"
                );
                assert!(left.abs_diff_eq(sampled, 0.01), "{left} {sampled}");
            }
        }
    }
}

#[test]
fn even_rough_bodies_neither_lose_nor_make_light() {
    for roughness in [0., 0.5, 1.] {
        for facing in [0.1, 0.5, 1.] {
            let body = Hit {
                diffuse_bsdf: Some(Diffuse {
                    model: Rough::Even,
                    roughness,
                    standalone: true,
                }),
                ..surface()
            };
            let [sum, sampled] = returned(&body, view(facing));
            assert!((sum.x - 1.).abs() < 0.005, "{roughness} {facing} {sum}");
            assert!(
                (sampled.x - 1.).abs() < 0.005,
                "{roughness} {facing} {sampled}"
            );
        }
    }
}

#[test]
fn a_film_with_holes_lies_between_the_bare_and_the_covered_surface() {
    let film = || {
        Film::new(
            380.,
            1.33,
            Vec3::splat(0.1),
            Vec3::splat(0.6),
            glam::Mat3::IDENTITY,
        )
        .unwrap()
    };
    let bare = [Vec3::splat(0.1), Vec3::splat(0.6)];
    for metallic in [0., 1.] {
        let hit = |film| Hit {
            metallic,
            dielectric_f0: bare[0],
            color: bare[1],
            film,
            ..surface()
        };
        let of = |hit: Hit| hit.brdf(view(0.7), view(0.7));
        let [none, half, full] = [
            of(hit(None)),
            of(hit(Some(film().covering(0.5, bare)))),
            of(hit(Some(film()))),
        ];
        assert!(
            half.abs_diff_eq((none + full) / 2., 0.01 * none.x),
            "{none} {half} {full}"
        );
        assert!(!full.abs_diff_eq(none, 0.01));
    }
}

#[test]
fn leaves_and_clear_glass_alone_pass_all_their_light() {
    let leaf = Hit {
        color: Vec3::ZERO,
        sheet: (1., Vec3::new(0.2, 0.9, 0.1)),
        diffuse_bsdf: Some(Diffuse {
            model: Rough::Oren,
            roughness: 0.,
            standalone: true,
        }),
        ..surface()
    };
    let clear = Hit {
        glass: 1.,
        clear: true,
        roughness: 0.1,
        share: Vec3::new(0.5, 1., 2.),
        ..surface()
    };
    let mut random = Random::seeded(3);
    let n = 20_000;
    let mut sums = [Vec3::ZERO; 2];
    for (hit, sum) in [&leaf, &clear].into_iter().zip(&mut sums) {
        assert_eq!(hit.shine(view(0.8), view(0.5)), Vec3::ZERO);
        for _ in 0..n {
            let (dir, weight) = hit.scatter(view(0.8), &mut random).unwrap();
            assert!(dir.z < 0.);
            *sum += weight / n as f32;
        }
    }
    assert!(sums[0].abs_diff_eq(leaf.sheet.1, 1e-4));
    let passed = clear.share * (1. - clear.glass_reflection(0.8).x) / 2.25;
    assert!(sums[1].abs_diff_eq(passed, 0.01), "{} {passed}", sums[1]);
}
