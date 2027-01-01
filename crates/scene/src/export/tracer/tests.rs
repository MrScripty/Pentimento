//! Small scenes with a result that is known beforehand.
use super::*;
use crate::look::illumination::{Illumination, Setup};
use pentimento_renderer::{ColorSpace, ProbeScene};
use std::f32::consts::PI;

struct Studio {
    rays: ProbeScene,
    lights: Illumination,
}
use pentimento_ipc::{LightKind, LightSettings, SurroundingsKind};

struct Scenery {
    pieces: Vec<Piece>,
    looks: Vec<Look>,
    world: World,
}

fn square(at: Vec3, size: f32, material: usize) -> Piece {
    let h = size / 2.;
    let corners = [[-h, -h], [h, -h], [h, h], [-h, h]];
    Piece {
        name: "Square".into(),
        place: Transform::from_translation(at),
        positions: corners.map(|[x, z]| [x, 0., z]).to_vec(),
        normals: vec![[0., 1., 0.]; 4],
        uvs: vec![[0., 0.], [1., 0.], [1., 1.], [0., 1.]],
        indices: vec![0, 2, 1, 0, 3, 2],
        material,
        ..default()
    }
}

impl Scenery {
    fn new(brightness: f32) -> Self {
        let mut world = World::new();
        let mut look = crate::look::SceneLook::default();
        look.surroundings.kind = SurroundingsKind::SoftBox;
        look.surroundings.brightness = brightness;
        world.insert_resource(look);
        Self {
            pieces: Vec::new(),
            looks: Vec::new(),
            world,
        }
    }

    fn look(&mut self, from: StandardMaterial, body: finish::body::Body) -> usize {
        self.looks.push(Look {
            finish: Finish {
                amounts: [0.; 4],
                map: None,
                waves: Default::default(),
                body,
            },
            from,
            color: None,
            surface: None,
            normal: None,
            occlusion: None,
            emissive: None,
        });
        self.looks.len() - 1
    }

    fn lamp(&mut self, settings: LightSettings, place: Transform) {
        let light = crate::look::SceneLight {
            id: 1,
            settings,
            slide: None,
        };
        self.world.spawn((light, place));
    }

    fn studio(self) -> Studio {
        self.at_exposure(1.)
    }

    fn at_exposure(mut self, unit: f32) -> Studio {
        let lights = Setup::capture(&mut self.world).prepare(0., false);
        let scene = Scene {
            pieces: self.pieces,
            looks: self.looks,
            ..default()
        };
        let mut trace_lights = Setup::capture(&mut self.world).prepare(0., false);
        trace_lights.exposure_unit = unit;
        let rays = ProbeScene::for_rays(
            input::convert(scene, vec![]).unwrap(),
            trace_lights,
            ColorSpace::Rec709,
        )
        .unwrap();
        Studio { rays, lights }
    }
}

impl Studio {
    fn mean(&self, from: Vec3, dir: Vec3, bounces: u32, count: u64) -> Vec3 {
        let mut sum = Vec3::ZERO;
        for i in 0..count {
            sum += self
                .rays
                .radiance(from, dir, bounces, i)
                .unwrap()
                .truncate();
        }
        sum / count as f32
    }
}

fn body(amounts: [f32; 4], reach: Vec3, far_color: Vec3) -> finish::body::Body {
    finish::body::Body::of(amounts, reach, far_color)
}

fn stone(roughness: f32) -> StandardMaterial {
    StandardMaterial {
        base_color: Color::BLACK,
        perceptual_roughness: roughness,
        ..default()
    }
}

/// Varnish and wet stone show their surroundings, most of all at grazing angles.
#[test]
fn polished_stone_reflects_its_surroundings() {
    let mut scenery = Scenery::new(1.);
    let black = scenery.look(stone(0.), body([0.5, 0., 0., 0.], Vec3::ZERO, Vec3::ZERO));
    scenery.pieces.push(square(Vec3::ZERO, 10., black));
    let studio = scenery.studio();
    for (dir, share) in [
        (Vec3::new(0.1, -1., 0.), 0.04),
        (Vec3::new(1., -0.1, 0.), 0.61),
    ] {
        let dir = dir.normalize();
        let mirrored = dir * Vec3::new(1., -1., 1.);
        let around = studio.lights.environment(mirrored, false, Vec2::ZERO);
        let got = studio.mean(-dir, dir, 2, 20_000);
        let expected = around * share;
        assert!(
            (got - expected).abs().max_element() < 0.12 * expected.max_element(),
            "{dir}: {got} instead of {expected}"
        );
    }
}

/// The strength of reflections can be painted, and is nothing at zero.
#[test]
fn reflections_follow_the_material() {
    let of = |reflections| {
        let mut scenery = Scenery::new(1.);
        let numbers = body([reflections, 0., 0., 0.], Vec3::ZERO, Vec3::ZERO);
        let black = scenery.look(stone(0.1), numbers);
        scenery.pieces.push(square(Vec3::ZERO, 10., black));
        let studio = scenery.studio();
        studio.mean(Vec3::Y, Vec3::new(0.05, -1., 0.), 2, 20_000).x
    };
    let (none, usual, strong) = (of(0.), of(0.5), of(1.));
    assert!(none < 0.05 * usual, "{none} {usual}");
    assert!((strong / usual - 4.).abs() < 0.4, "{strong} {usual}");
}

/// A rough and a smooth surface show a large lamp without grain and in the same amount,
/// whichever way the light is found.
#[test]
fn a_large_lamp_in_a_mirror_is_as_bright_as_the_lamp() {
    let mut scenery = Scenery::new(0.);
    let mirror = StandardMaterial {
        base_color: Color::WHITE,
        metallic: 1.,
        perceptual_roughness: 0.03,
        ..default()
    };
    let mirror = scenery.look(mirror, body([0.5, 0., 0., 0.], Vec3::ZERO, Vec3::ZERO));
    scenery.pieces.push(square(Vec3::ZERO, 10., mirror));
    let mut lamp = LightSettings::new(LightKind::Area);
    (lamp.size, lamp.intensity, lamp.color) = ([2., 1.], 1000., [1.; 3]);
    let place = Transform::from_xyz(0., 2., 0.).looking_at(Vec3::ZERO, Vec3::Z);
    scenery.lamp(lamp, place);
    let studio = scenery.studio();
    let expected = 1000. / (PI * 2.);
    let start = Vec3::new(0.01, 1., 0.);
    for count in [16, 4000] {
        let got = studio.mean(start, Vec3::NEG_Y, 0, count).x;
        assert!(
            (got / expected - 1.).abs() < 0.1,
            "{got} instead of {expected}"
        );
    }
}

/// Light that falls beside a point still reaches it below the surface, red the farthest.
#[test]
fn skin_carries_light_into_a_shadow_and_loses_none() {
    let of = |scatter: f32, x: f32| {
        let mut scenery = Scenery::new(0.);
        let white = StandardMaterial {
            perceptual_roughness: 1.,
            ..default()
        };
        let reach = Vec3::new(0.4, 0.2, 0.1);
        let skin = scenery.look(
            white,
            body([0., scatter, 0., 0.], reach * scatter, Vec3::ZERO),
        );
        let wall = scenery.look(stone(1.), body([0.; 4], Vec3::ZERO, Vec3::ZERO));
        scenery.pieces.push(square(Vec3::ZERO, 20., skin));
        // Everything with a positive x lies in the shadow.
        scenery
            .pieces
            .push(square(Vec3::new(10., 1., 0.), 20., wall));
        let mut sun = LightSettings::new(LightKind::Directional);
        (sun.intensity, sun.color) = (PI, [1.; 3]);
        scenery.lamp(sun, Transform::default().looking_to(Vec3::NEG_Y, Vec3::Z));
        let studio = scenery.studio();
        let from = Vec3::new(x, 0.5, 0.);
        studio.mean(from, Vec3::NEG_Y, 0, 40_000)
    };
    assert_eq!(of(0., 0.05), Vec3::ZERO, "stone is dark there");
    let near = of(1., 0.05);
    assert!(
        near.x > near.y && near.y > near.z && near.z > 0.01,
        "{near}"
    );
    assert!(near.x < 0.5, "{near}");
    // A point as far on the other side misses just what this one gets.
    let lit = of(1., -0.05);
    assert!(
        ((near + lit) - 1.).abs().max_element() < 0.03,
        "{near} {lit}"
    );
    let far = of(1., -5.);
    assert!((far - 1.).abs().max_element() < 0.02, "{far}");
}

#[test]
fn a_leaf_shows_light_from_behind_in_its_own_colour() {
    let of = |through: f32| {
        let mut scenery = Scenery::new(0.);
        let green = Vec3::new(0.2, 0.8, 0.1);
        let leaf = scenery.look(
            stone(1.),
            body([0., 0., 0., through], Vec3::ZERO, green * through),
        );
        scenery.pieces.push(square(Vec3::ZERO, 1., leaf));
        let mut sun = LightSettings::new(LightKind::Directional);
        (sun.intensity, sun.color) = (PI, [1.; 3]);
        scenery.lamp(sun, Transform::default().looking_to(Vec3::Y, Vec3::Z));
        let studio = scenery.studio();
        studio.mean(Vec3::Y, Vec3::NEG_Y, 0, 200)
    };
    assert_eq!(of(0.), Vec3::ZERO);
    let half = of(0.5);
    let expected = Vec3::new(0.1, 0.4, 0.05);
    assert!((half - expected).abs().max_element() < 0.02, "{half}");
}

/// What a mirror shows lies behind as much haze as the whole way through it.
#[test]
fn haze_goes_on_behind_a_mirror() {
    let mut scenery = Scenery::new(1.);
    scenery
        .world
        .resource_mut::<crate::look::SceneLook>()
        .medium = Some(pentimento_ipc::Medium {
        visibility: 5.,
        start: 1.,
        ..pentimento_ipc::Medium::new(pentimento_ipc::MediumKind::Mist)
    });
    let studio = scenery.studio();
    let one = studio.lights.through_medium(Vec3::X, 0., 4.).0;
    let first = studio.lights.through_medium(Vec3::X, 0., 2.5).0;
    let second = studio.lights.through_medium(Vec3::X, 2.5, 1.5).0;
    assert!((one - first * second).abs().max_element() < 1e-5);
    assert!(one.max_element() < 0.9);
}

/// Glow is as bright to the camera at every exposure, as in the viewport.
#[test]
fn glow_does_not_depend_on_the_exposure() {
    let of = |weight: f32, unit: f32| {
        let mut scenery = Scenery::new(0.);
        let lamp = StandardMaterial {
            emissive: LinearRgba::rgb(2., 1., 0.5),
            emissive_exposure_weight: weight,
            ..stone(1.)
        };
        let lamp = scenery.look(lamp, body([0.; 4], Vec3::ZERO, Vec3::ZERO));
        scenery.pieces.push(square(Vec3::ZERO, 1., lamp));
        let studio = scenery.at_exposure(unit);
        // What the camera makes of it.
        studio.mean(Vec3::Y, Vec3::NEG_Y, 0, 1) / unit
    };
    let seen = Vec3::new(2., 1., 0.5);
    assert!(of(0., 1.).abs_diff_eq(seen, 1e-5));
    assert!(of(0., 5000.).abs_diff_eq(seen, 1e-3));
    assert!(
        of(1., 5000.).abs_diff_eq(seen / 5000., 1e-5),
        "all of it real light"
    );
}

#[test]
fn the_ground_is_traced_while_it_shows_and_is_never_exported() {
    let mut world = World::new();
    let plane = |shown| (Mesh3d::default(), crate::Ground, shown);
    let ground = world.spawn(plane(Visibility::Visible)).id();
    let object = world
        .spawn((Mesh3d::default(), crate::Selectable { id: String::new() }))
        .id();
    let both = shown(&mut world);
    assert!(both.len() == 2 && both.contains(&ground) && both.contains(&object));
    assert_eq!(exported(&mut world, false), [object]);
    world.entity_mut(ground).insert(Visibility::Hidden);
    assert_eq!(shown(&mut world), [object]);
}

/// Lamps, patterns, haze, surroundings and canvases reach the graphics card as data. It
/// must find the same light in them as the processor, which calls the functions.
#[cfg(not(target_arch = "wasm32"))]
#[test]
#[ignore = "requires a hardware compute adapter"]
fn the_graphics_card_sees_the_light_of_the_scene() {
    use pentimento_ipc::{LightPattern, LightPatternKind, Medium, MediumKind};
    use pentimento_renderer::{Job, RenderDevice, Renderer, View};
    let spot = |radius| {
        let mut spot = LightSettings::new(LightKind::Spot);
        (spot.intensity, spot.radius) = (60., radius);
        spot.pattern = Some(LightPattern {
            size: 0.6,
            ..LightPattern::new(LightPatternKind::Caustics, LightKind::Spot)
        });
        spot
    };
    let mut area = LightSettings::new(LightKind::Area);
    (area.size, area.intensity) = ([1.2, 0.4], 25.);
    let mut sun = LightSettings::new(LightKind::Directional);
    sun.intensity = 2.;
    let mut slide = LightSettings::new(LightKind::Directional);
    slide.intensity = 4.;
    slide.pattern = Some(LightPattern {
        repeat: true,
        ..LightPattern::new(LightPatternKind::Picture, LightKind::Directional)
    });
    let picture = crate::look::example_slide();
    let mut water = Medium::new(MediumKind::ClearWater);
    (water.visibility, water.glow) = (9., 0.8);
    let haze = Medium {
        color: Some([0.4, 0.5, 0.6]),
        start: 1.5,
        ..water.clone()
    };
    let mut own = water.clone();
    own.scattering = 0.;
    let kinds = [
        (SurroundingsKind::SoftBox, vec![spot(0.)], None),
        (
            SurroundingsKind::ThreePoint,
            vec![spot(0.2), area],
            Some(water),
        ),
        (SurroundingsKind::Sky, vec![], Some(haze)),
        (SurroundingsKind::Rim, vec![sun, slide], Some(own)),
    ];
    for (i, (kind, lamps, medium)) in kinds.into_iter().enumerate() {
        let trace = |device, samples| {
            let mut scenery = Scenery::new(0.8);
            let surface = scenery.look(
                StandardMaterial {
                    perceptual_roughness: 0.3,
                    ..default()
                },
                body([0.5, 0., 0., 0.], Vec3::ZERO, Vec3::ZERO),
            );
            scenery.pieces.push(square(Vec3::ZERO, 4., surface));
            scenery
                .pieces
                .push(square(Vec3::new(0.3, 0.5, 0.), 0.8, surface));
            for (j, lamp) in lamps.iter().enumerate() {
                let place = Transform::from_xyz(1.5 - 2. * j as f32, 2., 1.);
                scenery.world.spawn((
                    crate::look::SceneLight {
                        id: j as u32,
                        settings: lamp.clone(),
                        slide: Some(picture.clone()),
                    },
                    place.looking_at(Vec3::ZERO, Vec3::Y),
                ));
            }
            let mut look = scenery.world.resource_mut::<crate::look::SceneLook>();
            look.surroundings.kind = kind;
            look.surroundings.rotation = 40.;
            look.surroundings.blur = if i == 1 { 0.2 } else { 0. };
            look.surroundings.background = i != 3;
            look.medium = medium.clone();
            let mut lights = Setup::capture(&mut scenery.world).prepare(2.5, false);
            lights.exposure_unit = 0.7;
            lights.canvases = vec![
                canvases::example(Vec3::new(-0.6, 0.5, 1.2), false),
                canvases::example(Vec3::new(-0.3, 0.3, 1.6), true),
            ];
            let scene = Scene {
                pieces: scenery.pieces,
                looks: scenery.looks,
                ..default()
            };
            let scene = input::convert(scene, vec![]).unwrap();
            let mut renderer = Renderer::with_space(scene, lights, ColorSpace::AcesCg).unwrap();
            let job = Job {
                settings: RenderSettings {
                    width: 48,
                    height: 40,
                    eye: [0.3, 1.2, 3.5],
                    target: [0., 0.3, 0.],
                    samples,
                    bounces: 2,
                    denoise: false,
                    ..default()
                },
                view: View::default(),
                device,
                ..default()
            };
            let frame = match device {
                RenderDevice::Cpu => renderer.render(&job, |_, _| true).unwrap().unwrap(),
                RenderDevice::Gpu => {
                    let mut run = renderer.gpu_progressive(&job).unwrap();
                    while !run.step().unwrap().complete {}
                    run.preview().unwrap()
                }
            };
            // Means of blocks have little noise.
            let mut blocks = vec![Vec3::ZERO; 6 * 5];
            for (i, p) in frame.pixels().enumerate() {
                blocks[i / 48 / 8 * 6 + i % 48 / 8] += Vec3::new(p[0], p[1], p[2]) / 64.;
            }
            blocks
        };
        let (slow, fast) = (
            trace(RenderDevice::Cpu, 1024),
            trace(RenderDevice::Gpu, 4096),
        );
        let sums = [&slow, &fast].map(|v| v.iter().sum::<Vec3>() / v.len() as f32);
        let most = slow
            .iter()
            .zip(&fast)
            .map(|(a, b)| (a - b).abs().max_element());
        let (most, mean) = (most.fold(0., f32::max), sums[0].max_element());
        eprintln!("{kind:?}: {} {}, off by {most} at most", sums[0], sums[1]);
        assert!(sums[0].abs_diff_eq(sums[1], 0.006 * mean), "{kind:?}");
        assert!(mean > 0.01 && most < 0.05 * mean, "{kind:?}");
    }
}
