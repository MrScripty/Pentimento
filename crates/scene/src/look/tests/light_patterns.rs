//! Patterns of lights through the commands of the interface.

use super::*;
use crate::import::png;
use pentimento_ipc::{LightPattern, LightPatternKind};

fn add(app: &mut App, kind: LightKind) -> pentimento_ipc::SceneLightInfo {
    send(app, LookCommand::AddLight { kind });
    let lights = state(app).lights;
    lights.into_iter().find(|light| light.selected).unwrap()
}

fn load(app: &mut App, id: u32, path: &Path) {
    let path = path.to_string_lossy().into_owned();
    send(app, LookCommand::LoadLightPicture { id, path });
    crate::project::wait_for_project_operation(app.world_mut());
}

#[test]
fn a_pattern_is_changed_undone_copied_saved_and_opened() {
    let folder = Folder::new();
    let leaves = folder.file(
        "leaves.png",
        png(8, 4, |x, _| [0, 90, 0, (x % 2) as u8 * 255]),
    );
    let mut app = studio();
    let light = add(&mut app, LightKind::Directional);
    assert_eq!((&light.light.pattern, &light.picture), (&None, &None));
    let mut settings = light.light.clone();
    let caustics = LightPattern::new(LightPatternKind::Caustics, LightKind::Directional);
    settings.pattern = Some(caustics.clone());
    let set = LookCommand::SetLight {
        id: light.id,
        light: settings,
    };
    send(&mut app, set);
    assert_eq!(
        state(&mut app).lights[0].light.pattern,
        Some(caustics.clone())
    );
    object(&mut app, SceneObjectCommand::Undo);
    assert_eq!(state(&mut app).lights[0], light);
    object(&mut app, SceneObjectCommand::Redo);

    load(&mut app, light.id, &leaves);
    std::fs::remove_file(&leaves).unwrap();
    let with = state(&mut app).lights[0].clone();
    assert_eq!(with.picture.as_deref(), Some("leaves.png"));
    let shown = LightPattern {
        kind: LightPatternKind::Picture,
        ..caustics
    };
    assert_eq!(with.light.pattern, Some(shown), "the rest stays as it was");
    object(&mut app, SceneObjectCommand::Duplicate);
    assert_eq!(state(&mut app).lights[1].picture, with.picture);
    let path = folder.0.join("patterns.pentimento");
    assert!(save(&mut app, &path));

    let mut other = studio();
    assert!(open(&mut other, &path));
    let opened = state(&mut other).lights;
    assert_eq!(opened[0].light, with.light);
    let world = other.world_mut();
    let mut slides = world.query::<&SceneLight>();
    let slides: Vec<_> = slides.iter(world).flat_map(|l| l.slide.clone()).collect();
    assert!(
        std::sync::Arc::ptr_eq(&slides[0], &slides[1]),
        "one picture"
    );
    object(&mut app, SceneObjectCommand::Undo);
    object(&mut app, SceneObjectCommand::Undo);
    assert_eq!(state(&mut app).lights[0].picture, None);
}

#[test]
fn signed_acescg_lights_round_trip_in_the_binary_project() {
    use pentimento_color::ColorSpace;
    let value = Vec3::new(-0.1234567, 3.141521, 1.12543);
    let bytes = environment::tests::aces_exr(value.extend(1.));
    let folder = Folder::new();
    let mut original = studio();
    let lamp = add(&mut original, LightKind::Directional);
    use_panorama_bytes(original.world_mut(), "sun.exr", &bytes).unwrap();
    use_slide_bytes(original.world_mut(), lamp.id, "gel.exr", &bytes).unwrap();
    let document = capture(original.world_mut()).unwrap();
    assert_eq!(document.byte_count(), 2 * 8 * 4 * 12);
    let path = folder.0.join("managed-light.pentimento");
    assert!(save(&mut original, &path));
    let mut restored = studio();
    assert!(open(&mut restored, &path));
    let world = restored.world_mut();
    let reopened = capture(world).unwrap();
    assert_eq!(document, reopened);
    let to_aces = ColorSpace::AcesCg.from_rec709();
    let sky = world.resource::<SceneLook>().panorama.as_ref().unwrap();
    let sample = sky.light.at(Vec3::Y);
    assert!(sample.x < 0. && (to_aces * sample).abs_diff_eq(value, 1e-6));
    let light = world.query::<&SceneLight>().single(world).unwrap();
    let slide = light.slide.as_ref().unwrap();
    assert!((to_aces * slide.mean()).abs_diff_eq(value, 1e-6));
}

#[test]
fn patterns_that_cannot_be_shown_change_nothing() {
    let folder = Folder::new();
    let mut app = studio();
    let lamp = add(&mut app, LightKind::Point);
    let spot = add(&mut app, LightKind::Spot);
    let before = state(&mut app);
    let mut ask = |light: &pentimento_ipc::SceneLightInfo, change: fn(&mut LightPattern)| {
        let mut settings = light.light.clone();
        let mut pattern = LightPattern::new(LightPatternKind::Caustics, settings.kind);
        change(&mut pattern);
        settings.pattern = Some(pattern);
        let id = light.id;
        let light = settings;
        refusal(&mut app, LookCommand::SetLight { id, light })
    };
    assert!(ask(&lamp, |_| {}).contains("Only spot and directional"));
    assert!(ask(&spot, |p| p.kind = LightPatternKind::Picture).contains("Choose a picture"));
    ask(&spot, |p| p.size = 0.0);
    ask(&spot, |p| p.strength = f32::NAN);
    ask(&spot, |p| p.drift = -1.0);
    let path = "/tmp/leaves.png".to_owned();
    refusal(
        &mut app,
        LookCommand::LoadLightPicture { id: lamp.id, path },
    );
    load(
        &mut app,
        spot.id,
        &folder.file("broken.png", "not a picture"),
    );
    assert_eq!(state(&mut app), before);
}

#[test]
fn damaged_patterns_are_refused_when_a_project_is_opened() {
    let folder = Folder::new();
    let mut app = studio();
    let spot = add(&mut app, LightKind::Spot);
    load(
        &mut app,
        spot.id,
        &folder.file("dot.png", png(2, 2, |_, _| [9; 4])),
    );
    let good = serde_json::to_value(capture(app.world_mut()).unwrap()).unwrap();
    let read = |value: &serde_json::Value| {
        serde_json::from_value::<LookDocument>(value.clone())
            .map_err(|e| e.to_string())
            .and_then(|d| d.validate())
    };
    read(&good).unwrap();
    type Change = fn(&mut serde_json::Value);
    let damages: [Change; 5] = [
        |v| v["lights"][0]["picture"] = 1.into(),
        |v| v["lights"][0]["picture"] = serde_json::Value::Null,
        |v| v["lights"][0]["light"]["pattern"]["size"] = (-1.0).into(),
        |v| v["pictures"][0]["width"] = 3.into(),
        |v| v["pictures"][0]["width"] = u32::MAX.into(),
    ];
    for damage in damages {
        let mut damaged = good.clone();
        damage(&mut damaged);
        assert!(read(&damaged).is_err(), "{damaged}");
    }
}

#[test]
fn a_project_can_have_more_distinct_slides_than_a_single_binding_array() {
    let folder = Folder::new();
    let mut app = studio();
    for i in 0..12u8 {
        let light = add(&mut app, LightKind::Spot);
        let file = folder.file(
            &format!("slide-{i}.png"),
            png(5, 3, |_, _| [i * 19, i, 80, 255]),
        );
        load(&mut app, light.id, &file);
        std::fs::remove_file(&file).unwrap();
    }
    let before = capture(app.world_mut()).unwrap();
    assert_eq!(
        state(&mut app)
            .lights
            .iter()
            .filter(|l| l.picture.is_some())
            .count(),
        12
    );
    let path = folder.0.join("many-slides.pentimento");
    assert!(save(&mut app, &path));
    drop(app);
    let mut other = studio();
    assert!(open(&mut other, &path));
    let reopened = capture(other.world_mut()).unwrap();
    assert_eq!(
        serde_json::to_value(before).unwrap(),
        serde_json::to_value(reopened).unwrap()
    );
    let last = state(&mut other).lights.pop().unwrap();
    let mut light = last.light.clone();
    light.pattern.as_mut().unwrap().turn = -30.;
    send(
        &mut other,
        LookCommand::SetLight {
            id: last.id,
            light: light.clone(),
        },
    );
    assert_eq!(state(&mut other).lights.last().unwrap().light, light);
    object(&mut other, SceneObjectCommand::Undo);
    assert_eq!(state(&mut other).lights.last().unwrap().light, last.light);
}
