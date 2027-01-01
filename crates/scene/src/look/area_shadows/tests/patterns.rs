//! Patterns of spot and sun lights as the renderer shows them.
//!
//! `PENTIMENTO_SHADOW_PICTURES` keeps the pictures.

use super::editor::look;
use super::*;
use crate::import::png;
use crate::look::light_pattern::ready_for_picture;
use pentimento_ipc::{LightPattern, LightPatternKind, LookCommand, PictureRequest, SceneLightInfo};

/// A wall stands on a wide floor, seen from above.
pub(super) fn yard(eye: Vec3) -> Scene {
    Scene {
        shapes: vec![
            Shape::Floor,
            Shape::Block {
                at: Vec3::new(2.0, 1.0, 0.0),
                half: Vec3::new(0.5, 1.0, 2.0),
                turn: 0.0,
            },
        ],
        lights: Vec::new(),
        eye,
        target: Vec3::ZERO,
    }
}

impl Studio {
    /// Add a light with a pattern through the commands of the interface.
    pub(super) fn patterned(
        &mut self,
        kind: LightKind,
        place: Transform,
        intensity: f32,
    ) -> SceneLightInfo {
        look(&mut self.app, LookCommand::AddLight { kind });
        let world = self.app.world_mut();
        let mut lights = world.query::<(&mut Transform, &SceneLight)>();
        let (mut now, light) = lights.single_mut(world).unwrap();
        *now = place;
        let mut light = SceneLightInfo {
            id: light.id,
            name: String::new(),
            selected: true,
            light: light.settings.clone(),
            picture: None,
        };
        light.light.intensity = intensity;
        self.set(&light, None);
        light
    }

    pub(super) fn set(&mut self, light: &SceneLightInfo, pattern: Option<LightPattern>) {
        let light = LookCommand::SetLight {
            id: light.id,
            light: LightSettings {
                pattern,
                ..light.light.clone()
            },
        };
        look(&mut self.app, light);
    }

    /// The light once every pattern is there.
    pub(super) fn patterns(&mut self) -> Vec<f32> {
        let started = web_time::Instant::now();
        while !ready_for_picture(self.app.world_mut()) {
            assert!(started.elapsed().as_secs() < 60, "a pattern is never ready");
            self.app.update();
        }
        self.frames(8);
        self.light()
    }

    /// Save a picture to look at, if pictures are kept.
    pub(super) fn save(&mut self, name: &str) {
        if let Some(folder) = std::env::var_os("PENTIMENTO_SHADOW_PICTURES") {
            let path = std::path::Path::new(&folder).join(format!("{name}.png"));
            self.save_to(&path, UVec2::new(960, 540));
        }
    }

    pub(super) fn save_to(&mut self, path: &std::path::Path, size: UVec2) {
        let request = PictureRequest {
            path: path.to_string_lossy().into_owned(),
            width: size.x,
            height: size.y,
            transparent: false,
            replace: true,
        };
        look(&mut self.app, LookCommand::SavePicture(request));
        while crate::look::picture::busy(self.app.world()) {
            self.app.update();
        }
        crate::project::wait_for_project_operation(self.app.world_mut());
        assert!(path.exists(), "no picture was saved");
    }
}

pub(super) fn mean(values: impl IntoIterator<Item = f32>) -> f32 {
    let (sum, count) = values
        .into_iter()
        .fold((0.0, 0), |(sum, count), v| (sum + v, count + 1));
    sum / count as f32
}

#[test]
#[ignore = "needs a graphics adapter"]
fn caustics_are_a_key_light_that_keeps_its_shadows() {
    let size = UVec2::new(480, 480);
    let mut studio = Studio::editor(&yard(Vec3::new(0.0, 14.0, 0.01)), size);
    let sun = Transform::from_xyz(8.0, 10.0, 1.0).looking_at(Vec3::ZERO, Vec3::Y);
    let sun = studio.patterned(LightKind::Directional, sun, 1500.0);
    let even = studio.patterns();
    let caustics = LightPattern::new(LightPatternKind::Caustics, LightKind::Directional);
    let asked = web_time::Instant::now();
    studio.set(&sun, Some(caustics.clone()));
    let net = studio.patterns();
    println!("seen after {} ms", asked.elapsed().as_millis());
    keep("caustics-above", size, &[&even, &net]);

    let brightest = even.iter().copied().fold(0.0, f32::max);
    let lit = |i: &usize| even[*i] > brightest * 0.5;
    let mut parts: Vec<f32> = (0..net.len())
        .filter(lit)
        .map(|i| net[i] / even[i])
        .collect();
    parts.sort_by(f32::total_cmp);
    let at = |share: f32| parts[(parts.len() as f32 * share) as usize];
    let average = mean(parts.iter().copied());
    println!(
        "mean {average}, of 100: {:?}",
        [5, 50, 95, 99].map(|i| at(i as f32 / 100.0))
    );
    assert!((average - 1.0).abs() < 0.06, "{average}");
    assert!(at(0.05) < 0.4 && at(0.5) < 0.8, "cells are dark");
    assert!(at(0.99) > 3.0, "lines are much brighter than an even light");
    let shaded = (0..net.len()).filter(|i| even[*i] < brightest * 1.0e-3);
    let shaded: Vec<f32> = shaded.map(|i| net[i]).collect();
    assert!(shaded.len() > 2000, "the wall has a shadow");
    let most = shaded.iter().copied().fold(0.0, f32::max);
    assert!(
        most < brightest * 0.05,
        "nothing shines into shadows: {most}"
    );

    let half = LightPattern {
        strength: 0.0,
        ..caustics.clone()
    };
    studio.set(&sun, Some(half));
    let none = studio.patterns();
    let apart = none.iter().zip(&even).map(|(a, b)| (a - b).abs());
    assert!(
        apart.fold(0.0, f32::max) < 1.0e-3,
        "no strength is an even light"
    );

    // It moves only when it is asked to.
    studio.set(&sun, Some(caustics.clone()));
    let first = studio.patterns();
    studio.frames(20);
    assert_eq!(first, studio.light());
    let moving = LightPattern {
        drift: 5.0,
        ..caustics
    };
    studio.set(&sun, Some(moving));
    let before = studio.light();
    studio.frames(30);
    assert_ne!(before, studio.light());
}

#[test]
#[ignore = "needs a graphics adapter"]
fn a_wide_floor_under_water_shows_no_repetition_and_no_grain() {
    let size = UVec2::new(960, 540);
    let mut studio = Studio::editor(&yard(Vec3::new(0.0, 2.2, 14.0)), size);
    let sun = Transform::from_xyz(-3.0, 10.0, 4.0).looking_at(Vec3::ZERO, Vec3::Y);
    let sun = studio.patterned(LightKind::Directional, sun, 1500.0);
    let even = studio.patterns();
    for (name, sharpness) in [("soft", 0.0), ("usual", 0.6), ("sharp", 1.0)] {
        let pattern = LightPattern {
            sharpness,
            ..LightPattern::new(LightPatternKind::Caustics, LightKind::Directional)
        };
        studio.set(&sun, Some(pattern));
        let net = studio.patterns();
        keep(&format!("caustics-wide-{name}"), size, &[&net]);
        // Far away the lines are thinner than a pixel, and their light stays.
        let row = |y: u32| {
            let row = (y * size.x) as usize..((y + 6) * size.x) as usize;
            mean(net[row.clone()].iter().copied()) / mean(even[row].iter().copied())
        };
        let horizon = (0..size.y)
            .find(|y| even[(y * size.x) as usize] > 0.0)
            .unwrap();
        let (far, near) = (row(horizon + 4), row(size.y - 100));
        println!("{name}: far {far}, near {near}");
        assert!((far - 1.0).abs() < 0.15 && (near - 1.0).abs() < 0.25);
    }
    studio.save("caustics-saved");
}

#[test]
#[ignore = "needs a graphics adapter"]
fn a_spot_light_shows_its_picture_upright_and_only_once() {
    let folder = crate::import::tests::Folder::new();
    // Red above, and blue below on the right. The rest is black.
    let file = folder.file(
        "flag.png",
        png(64, 64, |x, y| match (x < 32, y < 32) {
            (_, true) => [255, 0, 0, 255],
            (false, false) => [255; 4],
            _ => [0, 0, 0, 255],
        }),
    );
    let size = UVec2::new(384, 384);
    let mut studio = Studio::editor(&yard(Vec3::new(0.0, 14.0, 0.01)), size);
    // Seen from above, up in the picture is up on the screen.
    let lamp = Transform::from_xyz(-2.0, 4.0, 0.0).looking_to(Vec3::NEG_Y, Vec3::NEG_Z);
    let mut lamp = studio.patterned(LightKind::Spot, lamp, 60_000.0);
    (lamp.light.cone, lamp.light.blend) = (50.0, 0.0);
    studio.set(&lamp, None);
    let even = studio.patterns();
    let path = file.to_string_lossy().into_owned();
    look(
        &mut studio.app,
        LookCommand::LoadLightPicture { id: lamp.id, path },
    );
    crate::project::wait_for_project_operation(studio.app.world_mut());
    let small = LightPattern {
        size: 0.5,
        ..LightPattern::new(LightPatternKind::Picture, LightKind::Spot)
    };
    studio.set(&lamp, Some(small.clone()));
    let picture = studio.patterns();
    keep("spot-picture", size, &[&even, &picture]);
    // Metres on the floor become pixels, and only red is read.
    let pixel = |x: f32, z: f32| {
        let scale = size.y as f32 / (2.0 * 14.0 * (FIELD / 2.0).tan());
        let at = Vec2::new(x, z) * scale + size.as_vec2() / 2.0;
        at.y as usize * size.x as usize + at.x as usize
    };
    let part = |values: &[f32], x: f32, z: f32| values[pixel(x, z)] / even[pixel(x, z)];
    let near = |a: f32, b: f32| assert!((a - b).abs() < 0.05, "{a} {b}");
    near(part(&picture, -2.4, -0.4), 1.0);
    near(part(&picture, -1.6, 0.4), 1.0);
    near(part(&picture, -2.4, 0.4), 0.0);
    near(part(&picture, -2.0, -1.3), 0.0);
    let repeated = LightPattern {
        repeat: true,
        ..small
    };
    studio.set(&lamp, Some(repeated));
    let picture = studio.patterns();
    near(part(&picture, -2.4, 1.3), 1.0);

    // The same lamp must switch from an sRGB slide to a floating-point
    // texture. The AP1 file represents twice the unfiltered red radiance.
    let linear = Vec3::new(2., 0.25, 0.5);
    let ap1 = pentimento_color::ColorSpace::AcesCg.from_rec709() * linear;
    let exr = crate::look::environment::tests::aces_exr(ap1.extend(1.));
    crate::look::use_slide_bytes(studio.app.world_mut(), lamp.id, "hdr.exr", &exr).unwrap();
    studio.app.update();
    let picture = studio.patterns();
    near(part(&picture, -2.0, 0.0), linear.x);
}

#[test]
#[ignore = "needs a graphics adapter"]
fn every_projector_keeps_its_slide_when_the_binding_array_fills() {
    let mut studio = Studio::editor(&yard(Vec3::new(0., 14., 0.01)), UVec2::splat(192));
    let place = Transform::from_xyz(-2., 4., 0.).looking_to(Vec3::NEG_Y, Vec3::NEG_Z);
    let mut lamp = LightSettings::new(LightKind::Spot);
    lamp.shadows = false;
    lamp.intensity = 60_000.;
    let mut lights = Vec::new();
    for i in 0..12 {
        let world = studio.app.world_mut();
        let entity =
            crate::look::lights::spawn(world, lamp.clone(), None, format!("Lamp {i}"), place);
        lights.push(world.get::<SceneLight>(entity).unwrap().id);
    }
    studio.app.update();
    let energy = |studio: &mut Studio| studio.patterns().iter().sum::<f32>();
    let even = energy(&mut studio);
    assert!(even > 0.);
    let project = |studio: &mut Studio, i: usize, v| {
        // The square slide must cover the entire circular cone. A wide
        // slide would correctly block the top and bottom of the beam.
        let file = png(8, 8, |_, _| [v, v, v, 255]);
        crate::look::use_slide_bytes(
            studio.app.world_mut(),
            lights[i],
            &format!("{i}.png"),
            &file,
        )
        .unwrap();
    };
    for i in 0..12 {
        project(&mut studio, i, 0);
    }
    studio.app.update();
    let dark = energy(&mut studio) / even;
    assert!(dark < 0.001, "light leaked through black slides: {dark}");
    for i in [0, 6, 11] {
        project(&mut studio, i, 255);
        studio.app.update();
        let one = energy(&mut studio) / even;
        assert!((one - 1. / 12.).abs() < 0.002, "lamp {i} contributes {one}");
        project(&mut studio, i, 0);
    }
    // Returning to the device's ordinary binding path must also refresh the image.
    for &id in &lights[8..] {
        look(
            &mut studio.app,
            LookCommand::SetLight {
                id,
                light: lamp.clone(),
            },
        );
    }
    let four = energy(&mut studio) / even;
    assert!(
        (four - 4. / 12.).abs() < 0.002,
        "four lamps contribute {four}"
    );
}

#[test]
#[ignore = "needs a graphics adapter"]
fn a_supplementary_sun_keeps_the_native_brightness_and_wall_shadow() {
    let size = UVec2::splat(256);
    let scene = yard(Vec3::new(0., 14., 0.01));
    let mut studio = Studio::editor_on(&scene, size, device_for_test(true, false));
    studio
        .app
        .world_mut()
        .entity_mut(studio.parts[0])
        .insert(crate::Ground);
    let sun = Transform::from_xyz(8., 10., 1.).looking_at(Vec3::ZERO, Vec3::Y);
    let mut light = studio.patterned(LightKind::Directional, sun, 1500.);
    light.light.shadows = false;
    studio.set(&light, None);
    let even = studio.patterns();
    let first = even.iter().sum::<f32>();
    assert!(first > 0.);
    // The single-texture renderer receives the document light while its
    // cascaded slot is occupied by a different source.
    let extra = |studio: &mut Studio| {
        let world = studio.app.world_mut();
        let entity = world
            .query_filtered::<Entity, With<SceneLight>>()
            .single(world)
            .unwrap();
        world.entity_mut(entity).remove::<DirectionalLight>();
        studio.app.update();
        studio.patterns()
    };
    let other = extra(&mut studio);
    let ratio = other.iter().sum::<f32>() / first;
    assert!(
        (ratio - 1.).abs() < 0.003,
        "supplementary source power ratio {ratio}"
    );
    light.light.shadows = true;
    studio.set(&light, None);
    let shaded = extra(&mut studio);
    let dimmed = shaded
        .iter()
        .zip(&other)
        .filter(|(a, b)| **b > 0.01 && **a < 0.1 * **b)
        .count();
    assert!(
        dimmed > 500 && dimmed < 20000,
        "{dimmed} pixels under the wall"
    );
    let after = studio.light();
    assert!(
        after == shaded,
        "attaching the map must not invalidate its own shadow"
    );
}
