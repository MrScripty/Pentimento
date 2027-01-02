//! Object mode: material, lights, surroundings and camera.
use super::*;
use pentimento_ipc::{Hair, Smoke};

pub(super) fn look() -> LookState {
    LookState {
        lights: vec![
            SceneLightInfo {
                id: 4,
                name: "Lamp".into(),
                selected: true,
                light: LightSettings::new(LightKind::Spot),
                picture: None,
            },
            SceneLightInfo {
                id: 5,
                name: "Window".into(),
                selected: false,
                light: LightSettings::new(LightKind::Area),
                picture: None,
            },
        ],
        surroundings: Surroundings::default(),
        panorama: None,
        ground: true,
        view: ViewSettings::default(),
        render: Default::default(),
        bounce: Default::default(),
        bounce_status: Default::default(),
        sky: LightingSettings::default(),
        ambient_occlusion: AmbientOcclusionSettings::default(),
        material: Some(SelectedMaterial {
            owner: Some("22".into()),
            name: "Chair".into(),
            material: ObjectMaterial {
                color: [0.7; 3],
                opacity: 1.0,
                metallic: 0.0,
                roughness: 0.5,
                reflectance: 0.5,
                emissive: [1.0; 3],
                emissive_strength: 0.0,
                clearcoat: 0.0,
                clearcoat_roughness: 0.5,
                double_sided: false,
                optics: Default::default(),
            },
            surface: None,
        }),
        selected: 2,
        can_undo: true,
        can_redo: false,
        picking_focus: false,
        turntable: None,
        busy: false,
        light_patterns: true,
        medium: None,
        cameras: Vec::new(),
    }
}
fn with(change: impl FnOnce(&mut LookState)) -> Harness {
    let mut h = Harness::new();
    h.project();
    let mode = EditMode::Render;
    h.tell(BevyToUi::EditModeChanged { mode });
    h.tell(super::render::page(Default::default()));
    let mut state = look();
    change(&mut state);
    h.tell(BevyToUi::LookStateChanged(Box::new(state)));
    h.settle();
    h
}
fn asked(commands: Vec<UiToBevy>) -> LookCommand {
    match <[_; 1]>::try_from(commands) {
        Ok([UiToBevy::LookCommand(command)]) => command,
        other => panic!("{other:?}"),
    }
}

#[test]
fn the_material_of_the_selected_object_changes_one_value_at_a_time() {
    let mut h = with(|_| {});
    let old = look().material.unwrap().material;
    let set = |h: &mut Harness, name: &str, text: &str| match asked(h.number(name, text)) {
        LookCommand::SetMaterial(material) => material,
        other => panic!("{other:?}"),
    };
    let new = set(&mut h, "Metallic", "0.8");
    let metallic = 0.8;
    assert_eq!(
        new,
        ObjectMaterial {
            metallic,
            ..old.clone()
        }
    );
    let new = set(&mut h, "Glow", "12.5");
    let emissive_strength = 12.5;
    assert_eq!(
        new,
        ObjectMaterial {
            emissive_strength,
            ..old.clone()
        }
    );
    assert!(!h.has("Coat roughness"), "there is no coat");
    match asked(h.click("Visible from both sides")) {
        LookCommand::SetMaterial(new) => assert!(new.double_sided),
        other => panic!("{other:?}"),
    }
    let mut h = with(|look| look.material = None);
    assert!(h.shows("Select a single object to change its material."));
    let coated = |look: &mut LookState| {
        look.material.as_mut().unwrap().material.clearcoat = 1.0;
    };
    h = with(coated);
    assert!(h.has("Coat roughness"));
}

#[test]
fn an_object_is_filled_with_smoke_and_becomes_solid_again() {
    let set = |commands| match asked(commands) {
        LookCommand::SetMaterial(material) => material,
        other => panic!("{other:?}"),
    };
    let mut h = with(|_| {});
    assert!(!h.has("Thickness") && !h.has("Billows"));
    let filled = set(h.click("Smoke"));
    let smoke = filled.optics.smoke.unwrap();
    assert!(smoke == Smoke::default() && filled.opacity < 1.0);

    let mut h = with(|look| look.material.as_mut().unwrap().material = filled.clone());
    let thicker = set(h.number("Smoke detail", "128")).optics.smoke.unwrap();
    assert_eq!(
        thicker,
        Smoke {
            detail: 128,
            ..smoke
        }
    );
    let other = set(h.click("Other billows")).optics.smoke.unwrap();
    assert_ne!(other.seed, smoke.seed);
    let solid = set(h.click("Smoke"));
    assert!(solid.optics.smoke.is_none() && solid.opacity == 1.0);
}

#[test]
fn hair_grows_on_an_object_but_not_on_smoke() {
    let set = |commands| match asked(commands) {
        LookCommand::SetMaterial(material) => material,
        other => panic!("{other:?}"),
    };
    let mut h = with(|_| {});
    assert!(!h.has("Strands"));
    let grown = set(h.click("Hair"));
    assert_eq!(grown.optics.hair, Some(Hair::default()));
    let mut h = with(|look| look.material.as_mut().unwrap().material = grown.clone());
    let more = set(h.number("Strands", "50000")).optics.hair.unwrap();
    assert_eq!(more.count, 50_000);
    let other = set(h.click("Other hair")).optics.hair.unwrap();
    assert_ne!(other.seed, more.seed);
    assert!(set(h.click("Hair")).optics.hair.is_none());
    let mut h = with(|look| {
        let material = &mut look.material.as_mut().unwrap().material;
        *material = grown;
        material.optics.smoke = Some(Smoke::default());
    });
    assert!(!h.has("Strands"));
}

#[test]
fn a_material_is_made_of_nodes_below_the_object() {
    let mut h = with(|_| {});
    h.materials();
    let sent = asked(h.choose("Make it of nodes", "Skin and wax"));
    let LookCommand::SetSurface {
        owner: Some(owner),
        graph: Some(graph),
        edit: 1,
    } = sent
    else {
        panic!("{sent:?}");
    };
    assert_eq!(owner, "22");
    assert_eq!(graph["nodes"][1]["kind"], "SkinSurface");
    assert!(
        !h.has("Nodes and links"),
        "the renderer has not taken it yet"
    );
    let mut state = look();
    state.material.as_mut().unwrap().surface = Some(SurfaceState { graph, edit: 1 });
    h.tell(BevyToUi::LookStateChanged(Box::new(state.clone())));
    assert_eq!(
        asked(h.frame(vec![])),
        LookCommand::ShowSurface { shown: true }
    );
    h.settle();
    assert!(h.has("Nodes and links") && !h.has("Metallic"));

    // Undoing belongs to the objects, and another mode closes the graph.
    let pane = h.control("Nodes and links").rect;
    h.press(pane.left_top() + egui::vec2(12.0, 12.0));
    let undone = asked(h.key_with(egui::Key::Z, COMMAND));
    assert_eq!(undone, LookCommand::Object(SceneObjectCommand::Undo));
    assert_eq!(
        asked(h.click("Remove the nodes")),
        LookCommand::SetSurface {
            owner: Some("22".into()),
            graph: None,
            edit: 2
        }
    );
    state.material.as_mut().unwrap().surface = None;
    h.tell(BevyToUi::LookStateChanged(Box::new(state)));
    h.settle();
    assert!(h.has("Metallic") && !h.has("Nodes and links"));
}

#[test]
fn a_color_is_mixed_beside_its_field() {
    let mut h = with(|_| {});
    let mut named = |start: &str| {
        h.settle();
        let found = h.controls.iter().filter(|c| c.name.starts_with(start));
        let mut rects: Vec<_> = found.map(|c| c.rect).collect();
        rects.sort_by(|a, b| a.top().total_cmp(&b.top()));
        rects
    };
    let swatches = named("Color: #");
    assert_eq!(swatches.len(), 2, "of the light and of the material");
    let field = named("Color as hex")[1];
    assert!(h.press(swatches[1].center()).is_empty());
    h.settle();
    match asked(h.number("Saturation", "1")) {
        LookCommand::SetMaterial(new) => {
            assert_ne!(new.color, look().material.unwrap().material.color)
        }
        other => panic!("{other:?}"),
    }
    h.press(field.center());
    h.frame(vec![]);
    match asked(h.enter("#4080c0")) {
        LookCommand::SetMaterial(new) => assert_eq!(new.color, [64., 128., 192.].map(|v| v / 255.)),
        other => panic!("{other:?}"),
    }
}

#[test]
fn lights_are_added_chosen_named_and_switched() {
    let mut h = with(|_| {});
    for (label, kind) in pentimento_frontend_core::look::LIGHTS.map(|(k, l)| (l, k)) {
        assert!(
            matches!(asked(h.choose("Add light", label)), LookCommand::AddLight { kind: k } if k == kind)
        );
    }
    assert!(matches!(
        asked(h.click("Window")),
        LookCommand::SelectLight { id: 5 }
    ));
    match asked(h.click("Switch off Lamp")) {
        LookCommand::SetLight { id: 4, light } => assert!(!light.enabled),
        other => panic!("{other:?}"),
    }
    // Two quick clicks open the name.
    let lamp = h.control("Lamp").rect.center();
    h.press(lamp);
    h.press(lamp);
    h.settle();
    match asked(h.enter("Desk lamp")) {
        LookCommand::RenameLight { id: 4, name } => assert_eq!(name, "Desk lamp"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn each_kind_of_light_has_its_own_settings() {
    let names = |kind| {
        let h = with(|look| {
            look.lights.truncate(1);
            look.lights[0].light = LightSettings::new(kind);
            look.material = None;
        });
        ["Size", "Cone", "Soft edge", "Width", "Shadows"].map(|name| h.has(name))
    };
    assert_eq!(names(LightKind::Point), [true, false, false, false, true]);
    assert_eq!(names(LightKind::Spot), [true, true, true, false, true]);
    assert_eq!(
        names(LightKind::Directional),
        [false, false, false, false, true]
    );
    assert_eq!(names(LightKind::Area), [false, false, false, true, true]);
    let mut h = with(|_| {});
    match asked(h.number("Intensity", "12.5")) {
        LookCommand::SetLight { id: 4, light } => assert_eq!(light.intensity, 12_500.0),
        other => panic!("{other:?}"),
    }
    match asked(h.click("Color by temperature")) {
        LookCommand::SetLight { light, .. } => assert_eq!(light.temperature, Some(5000.0)),
        other => panic!("{other:?}"),
    }
}

#[test]
fn shadows_of_an_area_light_are_switched_and_too_many_are_told() {
    let windows = |count: u32, shadows| {
        with(move |look| {
            let mut light = LightSettings::new(LightKind::Area);
            light.shadows = shadows;
            let lights = (0..count).map(|id| SceneLightInfo {
                id,
                name: format!("Window {id}"),
                selected: id == 0,
                light: light.clone(),
                picture: None,
            });
            look.lights = lights.collect();
        })
    };
    let told = "17 area lights have shadows switched on, but only 16 can cast them at once: those that light the middle of the view most. To choose yourself, switch off the shadows of others.";
    assert!(windows(17, true).shows(told));
    assert!(!windows(17, false).shows(told));
    let sixteen = windows(16, true);
    assert!(
        !sixteen
            .texts
            .iter()
            .any(|(text, _)| text.contains("at once"))
    );
    for on in [false, true] {
        match asked(windows(1, !on).click("Shadows")) {
            LookCommand::SetLight { id: 0, light } => assert_eq!(light.shadows, on),
            other => panic!("{other:?}"),
        }
    }
}

#[test]
fn surroundings_offer_what_their_kind_has() {
    let mut h = with(|look| look.surroundings.kind = SurroundingsKind::Sky);
    let commands = h.number("Time of day", "18.5");
    assert!(
        matches!(&commands[..], [UiToBevy::UpdateLighting(sky)] if sky.time_of_day == 18.5 && sky.use_time_of_day)
    );
    assert!(!h.has("Rotation"));
    match asked(h.click("Ground")) {
        LookCommand::ShowGround { visible } => assert!(!visible),
        other => panic!("{other:?}"),
    }
    let mut h = with(|look| {
        look.surroundings.kind = SurroundingsKind::Image;
        look.surroundings.background = true;
        look.panorama = Some("studio.hdr".into());
    });
    assert!(h.has("Surroundings: Panorama: studio.hdr"));
    match asked(h.number("Rotation", "90")) {
        LookCommand::SetSurroundings(new) => assert_eq!(new.rotation, 90.0),
        other => panic!("{other:?}"),
    }
    assert!(h.has("Blur"));
    h.click("Choose another panorama…");
    h.settle();
    let commands = h.enter("/tmp/forest.exr");
    assert!(
        matches!(asked(commands), LookCommand::LoadSurroundings { path } if path == "/tmp/forest.exr")
    );
}

#[test]
fn the_camera_and_the_turntable_are_set() {
    let mut h = with(|look| look.view.depth_of_field = true);
    match asked(h.number("Exposure value", "9")) {
        LookCommand::SetView(view) => assert_eq!(view.exposure, 9.0),
        other => panic!("{other:?}"),
    }
    assert!(matches!(
        asked(h.click("Pick focus")),
        LookCommand::PickFocus { active: true }
    ));
    match asked(h.click("Motion blur")) {
        LookCommand::SetView(view) => assert_eq!(view.shutter, 1.0 / 48.0),
        other => panic!("{other:?}"),
    }
    let mut h = with(|look| look.view.shutter = 0.01);
    match asked(h.number("Shutter", "40")) {
        LookCommand::SetView(view) => assert!((view.shutter - 0.04).abs() < 1e-6),
        other => panic!("{other:?}"),
    }
    // With fewer values of the lens the rest of the dock is in view.
    let mut h = with(|_| {});
    h.unfold("Present");
    // The length of a turn is kept until the turntable starts.
    assert!(h.number("One turn takes", "30").is_empty());
    match asked(h.click("Turntable")) {
        LookCommand::SetTurntable(Some(table)) => assert_eq!(table.seconds, 30.0),
        other => panic!("{other:?}"),
    }
    let mut h = with(|look| look.ambient_occlusion.enabled = false);
    assert!(!h.has("Thickness"));
    let commands = h.click("Shade corners");
    assert!(matches!(&commands[..], [UiToBevy::UpdateAmbientOcclusion(shade)] if shade.enabled));
}

#[test]
fn a_spot_light_shines_through_water_or_a_picture() {
    let changed = |commands| match asked(commands) {
        LookCommand::SetLight { id: 4, light } => light.pattern.unwrap(),
        other => panic!("{other:?}"),
    };
    let net = LightPattern::new(LightPatternKind::Caustics, LightKind::Spot);
    let mut h = with(|look| look.lights[0].light.pattern = Some(net.clone()));
    assert_eq!(changed(h.number("Pattern size", "50")).size, 0.5);
    assert_eq!(changed(h.number("Pattern drift", "2")).drift, 2.0);
    assert!(h.has("Pattern sharpness") && !h.has("Repeat the picture"));
    h.click("Choose a picture…");
    h.settle();
    let commands = h.enter("/tmp/leaves.png");
    assert!(
        matches!(asked(commands), LookCommand::LoadLightPicture { id: 4, path } if path == "/tmp/leaves.png")
    );
    let mut h = with(|look| {
        look.lights[0].light.pattern = Some(LightPattern {
            kind: LightPatternKind::Picture,
            ..net
        });
        look.lights[0].picture = Some("leaves.png".into());
    });
    assert!(h.has("Pattern: Pattern: leaves.png"));
    assert!(changed(h.click("Repeat the picture")).repeat);
    assert!(!h.has("Pattern sharpness") && !h.has("Pattern drift"));
    let h = with(|look| look.light_patterns = false);
    assert!(
        !h.has("Pattern: Pattern: none"),
        "nothing is offered in vain"
    );
}

#[test]
fn water_and_haze_start_from_a_kind_and_are_changed_from_there() {
    let changed = |commands| match asked(commands) {
        LookCommand::SetMedium(Some(medium)) => medium,
        other => panic!("{other:?}"),
    };
    let h = with(|_| {});
    assert!(h.has("Water and haze: None") && !h.has("Visibility"));
    let dust = Medium::new(MediumKind::Dust);
    let mut h = with(|look| look.medium = Some(dust.clone()));
    assert_eq!(changed(h.number("Visibility", "12")).visibility, 12.0);
    assert_eq!(changed(h.number("Light shafts", "20")).shafts, 0.2);
    let own = changed(h.click("Light of the surroundings"));
    assert_eq!(own.color, Some(dust.tint));
    let h = with(|look| {
        look.medium = Some(Medium {
            specks: 0.0,
            ..dust
        });
    });
    assert!(!h.has("Particle size"));
}
