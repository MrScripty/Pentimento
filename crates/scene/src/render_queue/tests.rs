use super::*;
use crate::import::tests::Folder;
use pentimento_ipc::{BakeCoordinates, BakeRequest};
use std::time::{Duration, Instant};

fn app() -> App {
    let mut app = App::new();
    app.init_resource::<OutboundUiMessages>()
        .add_plugins(RenderQueuePlugin);
    app
}

fn add(app: &mut App, name: &str, work: Work) -> u32 {
    let mut queue = app.world_mut().resource_mut::<RenderQueue>();
    let path = PathBuf::from("/work").join(name);
    queue.add(QueuedKind::Picture, path, work).unwrap();
    queue.last_id
}

fn phase(app: &App, id: u32) -> Option<QueuedPhase> {
    let state = app.world().resource::<RenderQueue>().state();
    let job = state.jobs.into_iter().find(|job| job.id == id);
    job.map(|job| job.phase)
}

/// Update until something holds.
fn until(app: &mut App, done: impl Fn(&App) -> bool) {
    let begun = Instant::now();
    while !done(app) {
        assert!(
            begun.elapsed() < Duration::from_secs(60),
            "It takes too long"
        );
        app.update();
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// Work that goes on until it is given up.
fn endless() -> Work {
    Box::new(|progress| {
        while progress(1, 2) {
            std::thread::sleep(Duration::from_millis(1));
        }
        Ok(None)
    })
}

#[test]
fn later_jobs_run_after_one_failed_or_broke() {
    let mut app = app();
    let failed = add(&mut app, "a.png", Box::new(|_| Err("full".into())));
    let broken = add(&mut app, "b.png", Box::new(|_| panic!("on purpose")));
    let good = add(&mut app, "c.png", Box::new(|_| Ok(Some("Saved".into()))));
    assert_eq!(phase(&app, good), Some(QueuedPhase::Waiting));
    until(&mut app, |app| phase(app, good) == Some(QueuedPhase::Done));
    assert_eq!(phase(&app, failed), Some(QueuedPhase::Failed));
    assert_eq!(phase(&app, broken), Some(QueuedPhase::Failed));
    let mut queue = app.world_mut().resource_mut::<RenderQueue>();
    assert_eq!(queue.jobs[0].message.as_deref(), Some("full"));
    change(&mut queue, &RenderQueueCommand::Clear);
    assert!(queue.jobs.is_empty());
}

#[test]
fn a_job_is_paused_and_given_up_while_the_next_waits() {
    let mut app = app();
    let first = add(&mut app, "a.png", endless());
    let second = add(&mut app, "b.png", Box::new(|_| Ok(Some("Saved".into()))));
    let command = |app: &mut App, command| {
        change(&mut app.world_mut().resource_mut::<RenderQueue>(), &command);
    };
    let half = |app: &App| matches!(phase(app, first), Some(QueuedPhase::Running { share, .. }) if share == 0.5);
    until(&mut app, half);
    command(&mut app, RenderQueueCommand::Pause(true));
    command(&mut app, RenderQueueCommand::Remove { id: first });
    until(&mut app, |app| {
        phase(app, first) == Some(QueuedPhase::Cancelled)
    });
    app.update();
    assert_eq!(phase(&app, second), Some(QueuedPhase::Waiting));
    command(&mut app, RenderQueueCommand::Pause(false));
    until(&mut app, |app| {
        phase(app, second) == Some(QueuedPhase::Done)
    });
}

#[test]
fn two_jobs_cannot_save_the_same_file() {
    let mut app = app();
    add(&mut app, "a.png", endless());
    let mut queue = app.world_mut().resource_mut::<RenderQueue>();
    let again = queue.add(QueuedKind::Picture, "/work/a.png".into(), endless());
    assert!(again.unwrap_err().contains("another name"));
    change(&mut queue, &RenderQueueCommand::Remove { id: 1 });
    let again = queue.add(QueuedKind::Picture, "/work/a.png".into(), endless());
    assert!(again.is_ok(), "it was taken off the list");
}

#[test]
fn a_light_map_is_baked_onto_the_selected_object_and_saved() {
    let folder = Folder::new();
    let mut app = app();
    let world = app.world_mut();
    world.init_resource::<crate::look::SceneLook>();
    world.init_resource::<Assets<Image>>();
    let camera = (crate::MainCamera, crate::OrbitCamera::default());
    world.spawn(camera);
    let mut meshes = Assets::<Mesh>::default();
    let mesh = meshes.add(Plane3d::default().mesh().size(2., 2.));
    let mut materials = Assets::<StandardMaterial>::default();
    let material = materials.add(StandardMaterial::default());
    world.insert_resource(meshes);
    world.insert_resource(materials);
    let object = (
        Mesh3d(mesh),
        MeshMaterial3d(material),
        Transform::default(),
        Name::new("Floor"),
        crate::Selectable { id: "floor".into() },
    );
    let object = world.spawn(object).id();
    let path = folder.0.join("light.exr");
    let request = |coordinates| {
        RenderQueueCommand::AddBake(BakeRequest {
            path: path.to_string_lossy().into_owned(),
            size: 16,
            samples: 1,
            padding: 2,
            coordinates,
            directional: false,
            openness: None,
            replace: false,
        })
    };
    let told = |world: &mut World| {
        let told = world.resource_mut::<OutboundUiMessages>().drain();
        match &told[..] {
            [
                BevyToUi::ProjectOperationFinished {
                    operation, success, ..
                },
            ] if operation == "BakeLight" => *success,
            other => panic!("{other:?}"),
        }
    };
    dispatch(world, &request(BakeCoordinates::Own));
    assert!(!told(world), "nothing is selected");
    world.entity_mut(object).insert(crate::selection::Selected);
    dispatch(world, &request(BakeCoordinates::Own));
    assert!(told(world));
    until(&mut app, |app| {
        !matches!(
            phase(app, 1),
            Some(QueuedPhase::Waiting | QueuedPhase::Running { .. })
        )
    });
    let queue = app.world().resource::<RenderQueue>();
    assert_eq!(
        queue.jobs[0].phase,
        QueuedPhase::Done,
        "{:?}",
        queue.jobs[0].message
    );
    let map = image::open(&path).unwrap().into_rgb32f();
    assert_eq!(map.dimensions(), (16, 16));
    assert!(map.pixels().any(|p| p.0.iter().any(|v| *v > 0.)));
    // The file is there now, and nobody agreed to replace it.
    dispatch(app.world_mut(), &request(BakeCoordinates::Shared));
    until(&mut app, |app| phase(app, 2) == Some(QueuedPhase::Failed));

    // A sheet with two sides that share their coordinates.
    std::fs::remove_file(&path).unwrap();
    let world = app.world_mut();
    let mut sheet = Plane3d::default().mesh().size(2., 2.).build();
    sheet.merge(&sheet.clone().translated_by(Vec3::Y)).unwrap();
    let sheet = world.resource_mut::<Assets<Mesh>>().add(sheet);
    world.entity_mut(object).insert(Mesh3d(sheet));
    dispatch(world, &request(BakeCoordinates::Own));
    until(&mut app, |app| phase(app, 3) == Some(QueuedPhase::Failed));
    let queue = app.world().resource::<RenderQueue>();
    let message = queue.jobs[2].message.as_deref().unwrap();
    assert!(
        message.contains("coordinates of Floor overlap"),
        "{message}"
    );
}
