//! Water and haze as the renderer shows them.
//!
//! `PENTIMENTO_SHADOW_PICTURES` keeps the pictures.

use super::editor::look;
use super::patterns::{mean, yard};
use super::*;
use pentimento_ipc::{
    LightPattern, LightPatternKind, LookCommand, Medium, MediumKind, Surroundings,
    SurroundingsKind, ViewSettings,
};

/// Even grey water without particles and shafts.
fn plain() -> Medium {
    Medium {
        tint: [1.0; 3],
        visibility: 12.0,
        start: 0.0,
        color: Some([0.1; 3]),
        shafts: 0.0,
        specks: 0.0,
        ..Medium::new(MediumKind::MurkyWater)
    }
}

impl Studio {
    fn fill(&mut self, medium: Option<Medium>) -> Vec<f32> {
        look(&mut self.app, LookCommand::SetMedium(medium));
        self.patterns()
    }

    fn view(&mut self, change: impl FnOnce(&mut ViewSettings)) {
        let mut view = self
            .app
            .world()
            .resource::<crate::look::SceneLook>()
            .view
            .clone();
        change(&mut view);
        look(&mut self.app, LookCommand::SetView(view));
    }

    /// Light the scene with a dim studio, as under water.
    fn surround(&mut self, brightness: f32) {
        let around = Surroundings {
            kind: SurroundingsKind::SoftBox,
            brightness,
            background: true,
            ..default()
        };
        look(&mut self.app, LookCommand::SetSurroundings(around));
        self.frames(120);
    }

    fn sun(&mut self, intensity: f32) -> pentimento_ipc::SceneLightInfo {
        let place = Transform::from_xyz(-3.0, 9.0, -4.0).looking_at(Vec3::ZERO, Vec3::Y);
        self.patterned(LightKind::Directional, place, intensity)
    }

    fn row(&self, picture: &[f32], y: u32) -> f32 {
        let row = (y * self.size.x) as usize..((y + 1) * self.size.x) as usize;
        mean(picture[row].iter().copied())
    }
}

#[test]
#[ignore = "needs a graphics adapter"]
fn a_floor_joins_its_horizon_in_water_and_the_light_is_the_one_worked_out() {
    let size = UVec2::new(640, 360);
    let mut studio = Studio::editor(&yard(Vec3::new(0.0, 1.6, 12.0)), size);
    studio.sun(1500.0);
    let clear = studio.patterns();
    let horizon = (0..size.y)
        .find(|y| clear[(y * size.x) as usize] > 0.0)
        .unwrap();
    for msaa in [Msaa::Off, Msaa::Sample4] {
        let world = studio.app.world_mut();
        let mut cameras = world.query_filtered::<&mut Msaa, With<MainCamera>>();
        *cameras.single_mut(world).unwrap() = msaa;
        let water = Medium {
            visibility: 8.0,
            glow: 0.0,
            ..plain()
        };
        let foggy = studio.fill(Some(water.clone()));
        keep(&format!("medium-join-{msaa:?}"), size, &[&clear, &foggy]);
        let (above, below) = (
            studio.row(&foggy, horizon - 3),
            studio.row(&foggy, horizon + 3),
        );
        println!("{msaa:?}: above {above}, below {below}");
        assert!((above / below - 1.0).abs() < 0.02, "an edge is seen");
        // The lowest row in the middle, by hand.
        let (x, y) = (size.x / 2, size.y - 1);
        let index = (y * size.x + x) as usize;
        let down = ((y as f32 + 0.5) / size.y as f32 * 2.0 - 1.0) * (FIELD / 2.0).tan();
        let eye = Transform::from_xyz(0.0, 1.6, 12.0).looking_at(Vec3::ZERO, Vec3::Y);
        let ray = eye.rotation * Vec3::new(0.0, -down, -1.0).normalize();
        let away = 1.6 / -ray.y;
        let path = away * away / (away + 0.8);
        let left = (-3.912 / 8.0 * path).exp();
        let wanted = clear[index] * left + above * (1.0 - left);
        println!("{} is {} m away and should be {wanted}", foggy[index], away);
        assert!((foggy[index] / wanted - 1.0).abs() < 0.03);
    }
    let none = studio.fill(None);
    let apart = none.iter().zip(&clear).map(|(a, b)| (a - b).abs());
    let apart = mean(apart);
    assert!(apart < 1.0e-3, "without water all is as before: {apart}");
}

/// The floor of a scene alone.
fn floor_of(scene: &Scene) -> Scene {
    Scene {
        shapes: vec![Shape::Floor],
        ..scene.clone()
    }
}

#[test]
#[ignore = "needs a graphics adapter"]
fn glass_goes_through_water_by_its_own_distance() {
    let size = UVec2::new(320, 180);
    let scene = |holes| Scene {
        shapes: vec![
            Shape::Floor,
            Shape::Sheet {
                at: Vec3::new(0.0, 1.0, 0.0),
                half: 2.0,
                holes,
            },
        ],
        lights: Vec::new(),
        eye: Vec3::new(0.0, 4.0, 7.0),
        target: Vec3::new(0.0, 0.5, 0.0),
    };
    let draw = |scene: &Scene| {
        let mut studio = Studio::editor(scene, size);
        let sun = studio.sun(1500.0);
        let light = LightSettings {
            shadows: false,
            ..sun.light
        };
        look(&mut studio.app, LookCommand::SetLight { id: sun.id, light });
        studio.fill(Some(plain()))
    };
    let glass = draw(&scene(Holes::Glass));
    let closed = draw(&scene(Holes::Fields { closed: 5 }));
    let open = draw(&floor_of(&scene(Holes::Glass)));
    keep("medium-glass", size, &[&glass, &closed, &open]);
    let halves = closed.iter().zip(&open).map(|(a, b)| 0.5 * (a + b));
    let apart = glass.iter().zip(halves).map(|(a, b)| (a - b).abs());
    let apart = apart.fold(0.0, f32::max);
    let most = open.iter().copied().fold(0.0, f32::max);
    println!("glass differs by {apart} of {most}");
    assert!(apart < most * 0.03);
}

#[test]
#[ignore = "needs a graphics adapter"]
fn a_wall_throws_a_shaft_of_shadow_and_the_light_stays_the_same() {
    let size = UVec2::new(640, 360);
    let mut studio = Studio::editor(&yard(Vec3::new(3.0, 1.5, 9.0)), size);
    let sun = studio.sun(4000.0);
    let water = |shafts| Medium {
        color: Some([0.05; 3]),
        shafts,
        ..plain()
    };
    let even = studio.fill(Some(water(0.0)));
    let shafts = studio.fill(Some(water(1.0)));
    let least = even
        .iter()
        .zip(&shafts)
        .map(|(a, b)| b / a.max(1.0e-6))
        .fold(1.0, f32::min);
    let light = LightSettings {
        shadows: false,
        ..sun.light.clone()
    };
    look(&mut studio.app, LookCommand::SetLight { id: sun.id, light });
    let open = studio.fill(Some(water(1.0)));
    let analytic = studio.fill(Some(water(0.0)));
    keep("medium-shafts", size, &[&even, &shafts, &open]);
    let (marched, exact) = (mean(open), mean(analytic));
    println!("darkest {least}; marched {marched}, exact {exact}");
    assert!(least < 0.8, "the shadow is seen in the water");
    assert!((marched / exact - 1.0).abs() < 0.03);

    let net = LightPattern::new(LightPatternKind::Caustics, LightKind::Directional);
    studio.set(&sun, Some(net));
    let caustic = studio.fill(Some(water(1.0)));
    keep("medium-shafts-caustics", size, &[&caustic]);
}

#[test]
#[ignore = "needs a graphics adapter"]
fn specks_hang_in_the_scene_and_hide_behind_things() {
    let size = UVec2::new(640, 360);
    let mut studio = Studio::editor(&yard(Vec3::new(0.0, 1.5, 6.0)), size);
    studio.sun(4000.0);
    let water = |specks, drift| {
        Some(Medium {
            specks,
            speck_size: 8.0,
            drift,
            ..plain()
        })
    };
    let without = studio.fill(water(0.0, 0.0));
    let with = studio.fill(water(1.0, 0.0));
    keep("medium-specks", size, &[&with]);
    let brighter = |a: &[f32]| {
        let more = a.iter().zip(&without).filter(|(a, b)| **a > **b * 1.02);
        more.count()
    };
    let count = brighter(&with);
    println!("{count} pixels are brighter");
    assert!(count > 500);
    assert!(with.iter().zip(&without).all(|(a, b)| *a > b - 1.0e-3));
    studio.frames(10);
    assert_eq!(with, studio.light(), "nothing moves without drift");
    studio.fill(water(1.0, 5.0));
    let before = studio.light();
    studio.frames(30);
    assert_ne!(before, studio.light());
    studio.fill(water(1.0, 0.0));
    studio.view(|view| (view.depth_of_field, view.aperture) = (true, 0.4));
    let blurred = studio.patterns();
    keep("medium-specks-lens", size, &[&blurred]);
}

/// Pictures to look at, as large as they are saved.
#[test]
#[ignore = "needs a graphics adapter"]
fn water_haze_and_the_sky_in_saved_pictures() {
    let size = UVec2::new(960, 540);
    let mut studio = Studio::editor(&yard(Vec3::new(2.0, 1.7, 11.0)), size);
    let sun = studio.sun(6000.0);
    let net = LightPattern {
        size: 2.0,
        ..LightPattern::new(LightPatternKind::Caustics, LightKind::Directional)
    };
    studio.set(&sun, Some(net));
    studio.surround(0.15);
    studio.view(|view| {
        view.exposure = 10.5;
        view.tone = pentimento_ipc::ToneMapping::Aces;
    });
    studio.patterns();
    studio.save("medium-none");
    for (name, kind) in [
        ("clear", MediumKind::ClearWater),
        ("murky", MediumKind::MurkyWater),
        ("mist", MediumKind::Mist),
        ("dust", MediumKind::Dust),
    ] {
        look(&mut studio.app, LookCommand::StartMedium(kind));
        studio.patterns();
        studio.save(&format!("medium-{name}"));
    }
    look(&mut studio.app, LookCommand::StartMedium(MediumKind::Mist));
    look(
        &mut studio.app,
        LookCommand::SetSurroundings(Surroundings::default()),
    );
    studio.view(|view| view.exposure = 13.0);
    studio.frames(300);
    studio.save("medium-sky");
}

/// What it costs, and that it costs nothing when it is off.
#[test]
#[ignore = "needs a graphics adapter"]
fn the_time_that_water_takes() {
    let size = UVec2::new(1920, 1080);
    let mut studio = Studio::editor(&yard(Vec3::new(0.0, 1.6, 12.0)), size);
    let sun = studio.sun(1500.0);
    let net = LightPattern::new(LightPatternKind::Caustics, LightKind::Directional);
    studio.set(&sun, Some(net));
    let spent = |studio: &mut Studio| {
        studio.frames(60);
        let store = studio.app.world().resource::<DiagnosticsStore>();
        let of = |name: &str| {
            let found = store.iter().find(|d| {
                let path = d.path().as_str();
                path.contains(&format!("{name}/")) && path.ends_with("elapsed_gpu")
            });
            found.and_then(|d| d.average())
        };
        (of("medium"), of("medium_specks"))
    };
    println!("off: {:?}", spent(&mut studio));
    for (name, msaa) in [("one sample", Msaa::Off), ("four samples", Msaa::Sample4)] {
        let world = studio.app.world_mut();
        let mut cameras = world.query_filtered::<&mut Msaa, With<MainCamera>>();
        *cameras.single_mut(world).unwrap() = msaa;
        for shafts in [0.0, 1.0] {
            let water = Medium {
                shafts,
                specks: 1.0,
                ..Medium::new(MediumKind::ClearWater)
            };
            studio.fill(Some(water));
            println!("{name}, shafts {shafts}: {:?} ms", spent(&mut studio));
        }
    }
}
