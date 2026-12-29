//! Object commands as sent by an embedded workspace.
use super::*;
use pentimento_ipc::{ObjectCommand, Transform3D};

fn edit(app: &mut App, command: ObjectCommand) {
    crate::dispatch_ui_commands(app.world_mut(), [UiToBevy::ObjectCommand(command)]);
    app.update();
}

fn placement() -> Transform3D {
    Transform3D {
        position: [-1.5, 0.25, 4.],
        rotation: Quat::from_rotation_y(0.57).to_array(),
        scale: [1.5, 2., -0.5],
    }
}

#[test]
fn object_properties_have_history_and_survive_reopening() {
    let mut app = studio();
    let mesh = select(&mut app, "Receiver");
    let id = app
        .world()
        .get::<crate::Selectable>(mesh)
        .unwrap()
        .id
        .clone();
    let original = *app.world().get::<Transform>(mesh).unwrap();
    let name = "猫 • Receiver".to_string();
    edit(
        &mut app,
        ObjectCommand::Rename {
            id: id.clone(),
            name: name.clone(),
        },
    );
    edit(
        &mut app,
        ObjectCommand::SetVisibility {
            id: id.clone(),
            visible: false,
        },
    );
    edit(
        &mut app,
        ObjectCommand::Transform {
            id: id.clone(),
            transform: placement(),
        },
    );
    let changed = *app.world().get::<Transform>(mesh).unwrap();
    assert_eq!(changed.translation, Vec3::from(placement().position));
    assert_eq!(changed.rotation.to_array(), placement().rotation);
    assert_eq!(changed.scale, Vec3::from(placement().scale));
    // Repeating the committed value is inert.
    edit(
        &mut app,
        ObjectCommand::Transform {
            id: id.clone(),
            transform: placement(),
        },
    );
    object(&mut app, SceneObjectCommand::Undo);
    assert_eq!(*app.world().get::<Transform>(mesh).unwrap(), original);
    assert_eq!(
        app.world().get::<Visibility>(mesh),
        Some(&Visibility::Hidden)
    );
    object(&mut app, SceneObjectCommand::Undo);
    assert_ne!(
        app.world().get::<Visibility>(mesh),
        Some(&Visibility::Hidden)
    );
    object(&mut app, SceneObjectCommand::Undo);
    assert_eq!(named(&mut app, "Receiver"), mesh);
    for _ in 0..3 {
        object(&mut app, SceneObjectCommand::Redo);
    }
    let folder = Folder::new();
    let path = folder.0.join("properties.pentimento");
    assert!(save(&mut app, &path));
    let mut second = studio();
    assert!(open(&mut second, &path));
    let found = named(&mut second, &name);
    assert_eq!(second.world().get::<Transform>(found), Some(&changed));
    assert_eq!(
        second.world().get::<Visibility>(found),
        Some(&Visibility::Hidden)
    );
    assert_eq!(
        &second.world().get::<crate::Selectable>(found).unwrap().id,
        &id
    );
    edit(
        &mut second,
        ObjectCommand::SetVisibility { id, visible: true },
    );
    assert_ne!(
        second.world().get::<Visibility>(found),
        Some(&Visibility::Hidden)
    );
}

fn rejected(app: &mut App, command: ObjectCommand) {
    app.world_mut()
        .resource_mut::<crate::OutboundUiMessages>()
        .drain();
    edit(app, command);
    assert!(app.world_mut().resource_mut::<crate::OutboundUiMessages>().drain().iter()
        .any(|m| matches!(m,BevyToUi::Error{code,message} if code=="object_rejected" && !message.is_empty())));
}

#[test]
fn invalid_object_commands_preserve_the_scene_and_its_selection() {
    let mut app = studio();
    let mesh = select(&mut app, "Receiver");
    let id = app
        .world()
        .get::<crate::Selectable>(mesh)
        .unwrap()
        .id
        .clone();
    let original = *app.world().get::<Transform>(mesh).unwrap();
    for transform in [
        Transform3D {
            scale: [0., 1., 1.],
            ..placement()
        },
        Transform3D {
            scale: [f32::MAX; 3],
            ..placement()
        },
        Transform3D {
            position: [f32::NAN, 0., 0.],
            ..placement()
        },
        Transform3D {
            rotation: [0.; 4],
            ..placement()
        },
    ] {
        rejected(
            &mut app,
            ObjectCommand::Transform {
                id: id.clone(),
                transform,
            },
        );
        assert_eq!(*app.world().get::<Transform>(mesh).unwrap(), original);
    }
    for name in ["  ", "bad\0name"] {
        rejected(
            &mut app,
            ObjectCommand::Rename {
                id: id.clone(),
                name: name.into(),
            },
        );
    }
    rejected(
        &mut app,
        ObjectCommand::Select {
            ids: vec!["missing".into()],
        },
    );
    rejected(
        &mut app,
        ObjectCommand::Delete {
            ids: vec![id, "missing".into()],
        },
    );
    assert_eq!(named(&mut app, "Receiver"), mesh);
    assert!(app.world().get::<crate::Selected>(mesh).is_some());
    assert!(!state(&mut app).can_undo);
    assert!(save(&mut app, &Folder::new().0.join("intact.pentimento")));
}

fn updates(app: &mut App) -> Vec<BevyToUi> {
    app.world_mut()
        .resource_mut::<crate::OutboundUiMessages>()
        .drain()
        .into_iter()
        .filter(|m| matches!(m, BevyToUi::ObjectsChanged { .. } | BevyToUi::Error { .. }))
        .collect()
}

fn watch(app: &mut App, enabled: bool) {
    crate::dispatch_ui_commands(app.world_mut(), [UiToBevy::WatchObjects { enabled }]);
    app.update();
}

#[test]
fn object_browser_tracks_independent_objects_and_rejects_old_project_actions() {
    let mut app = studio();
    app.add_systems(Last, crate::object_edit::publish);
    let receiver = select(&mut app, "Receiver");
    let id = app
        .world()
        .get::<crate::Selectable>(receiver)
        .unwrap()
        .id
        .clone();
    for n in 0..301 {
        app.world_mut().spawn((
            crate::Selectable {
                id: format!("temp-{n}"),
            },
            Name::new("Part"),
            Mesh3d::default(),
            Transform::default(),
        ));
    }
    app.update();
    assert!(updates(&mut app).is_empty());
    watch(&mut app, true);
    let list = updates(&mut app);
    let [
        BevyToUi::ObjectsChanged {
            generation,
            reset: true,
            updated,
            selected_ids: Some(selected_ids),
            ..
        },
    ] = list.as_slice()
    else {
        panic!("initial scene missing")
    };
    assert_eq!(selected_ids, std::slice::from_ref(&id));
    assert_eq!(updated.iter().filter(|o| o.name == "Part").count(), 301);
    app.update();
    assert!(updates(&mut app).is_empty());
    let target = "temp-300".to_string();
    let send = |app: &mut App, command| {
        crate::dispatch_ui_commands(
            app.world_mut(),
            [UiToBevy::EditObjects {
                expected_generation: generation.clone(),
                command,
            }],
        );
        app.update();
        updates(app)
    };
    let selected = send(
        &mut app,
        ObjectCommand::Select {
            ids: vec![target.clone()],
        },
    );
    assert!(
        matches!(selected.as_slice(),[BevyToUi::ObjectsChanged{reset:false,updated,selected_ids:Some(ids),..}] if updated.is_empty() && ids==std::slice::from_ref(&target))
    );
    let renamed = send(
        &mut app,
        ObjectCommand::Rename {
            id: target.clone(),
            name: "Tip".into(),
        },
    );
    assert!(
        matches!(renamed.as_slice(),[BevyToUi::ObjectsChanged{reset:false,updated,selected_ids:None,..}] if updated.len()==1 && updated[0].name=="Tip" && updated[0].id==target)
    );
    let gone = send(
        &mut app,
        ObjectCommand::Delete {
            ids: vec![target.clone()],
        },
    );
    assert!(
        matches!(gone.as_slice(),[BevyToUi::ObjectsChanged{removed, ..}] if removed==std::slice::from_ref(&target))
    );
    object(&mut app, SceneObjectCommand::Undo);
    assert!(
        matches!(updates(&mut app).as_slice(),[BevyToUi::ObjectsChanged{updated,..}] if updated.len()==1 && updated[0].id==target)
    );
    app.world_mut()
        .resource_mut::<crate::project::ProjectState>()
        .generation += 1;
    app.update();
    assert!(
        matches!(updates(&mut app).as_slice(),[BevyToUi::ObjectsChanged{reset:true,generation:g,..}] if g!=generation)
    );
    let stale = send(
        &mut app,
        ObjectCommand::Rename {
            id,
            name: "Stale".into(),
        },
    );
    assert!(matches!(stale.as_slice(),[BevyToUi::Error{code,..}] if code=="object_rejected"));
    assert_eq!(named(&mut app, "Receiver"), receiver);
    watch(&mut app, false);
    app.world_mut()
        .entity_mut(receiver)
        .insert(Name::new("Stop listening"));
    app.update();
    assert!(updates(&mut app).is_empty());
}
