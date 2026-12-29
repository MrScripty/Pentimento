//! The native file path owns its destination from admission until publication.
use super::*;
use crate::OutboundUiMessages;
use crate::import::tests::Folder;
use crate::project::{ProjectState, finish_project_operation, wait_for_project_operation};
use std::fs;

fn studio() -> World {
    let mut world = World::new();
    world.init_resource::<SceneLook>();
    world.init_resource::<Assets<Image>>();
    world.init_resource::<OutboundUiMessages>();
    world.init_resource::<area_shadows::Shaders>();
    world.spawn((MainCamera, OrbitCamera::default(), Transform::default()));
    world
}

fn request(path: &Path) -> PictureRequest {
    PictureRequest {
        path: path.to_str().unwrap().to_owned(),
        width: 41,
        height: 17,
        transparent: true,
        replace: true,
    }
}

fn receipts(world: &mut World) -> Vec<(bool, String)> {
    world
        .resource_mut::<OutboundUiMessages>()
        .drain()
        .into_iter()
        .filter_map(|m| match m {
            BevyToUi::ProjectOperationFinished {
                operation,
                success,
                message,
            } if operation == OPERATION => Some((success, message)),
            _ => None,
        })
        .collect()
}

fn camera(world: &mut World, request: PictureRequest) {
    begin(world, request);
    let since = Instant::now();
    while !busy(world) && world.resource::<ProjectState>().file_operation_pending() {
        finish_project_operation(world);
        assert!(since.elapsed() < Duration::from_secs(10));
        std::thread::yield_now();
    }
    let sent = receipts(world);
    assert!(sent.is_empty(), "{sent:?}");
    assert!(busy(world));
    assert!(world.resource::<ProjectState>().file_operation_pending());
}

fn frame(world: &mut World) -> (bool, String) {
    let task = world.resource::<Task>();
    let w = task.request.width * task.scale;
    let h = task.request.height * task.scale;
    let mut image = target(w, h, task.kind);
    image.data = Some(vec![255; (w * h * 4) as usize]);
    save(world, image);
    assert!(!busy(world));
    assert!(world.resource::<ProjectState>().file_operation_pending());
    wait_for_project_operation(world);
    let [receipt] = receipts(world).try_into().unwrap();
    receipt
}

#[test]
fn viewport_honours_the_approved_contents_through_retry_and_publication() {
    let dir = Folder::new();
    let path = dir.file("studio.png", "before");
    let mut world = studio();
    camera(&mut world, request(&path));
    fs::write(&path, "edited").unwrap();
    #[cfg(feature = "mesh_painting")]
    retry_unscaled(&mut world);
    let (ok, message) = frame(&mut world);
    assert!(
        !ok && message.contains("changed during export"),
        "{message}"
    );
    assert_eq!(fs::read(&path).unwrap(), b"edited");
    assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 1);

    camera(&mut world, request(&path));
    fail(&mut world, "Device lost".into());
    wait_for_project_operation(&mut world);
    assert_eq!(receipts(&mut world), vec![(false, "Device lost".into())]);
    assert_eq!(fs::read(&path).unwrap(), b"edited");
    assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 1);

    camera(&mut world, request(&path));
    let (ok, message) = frame(&mut world);
    assert!(ok, "{message}");
    let rendered = image::load_from_memory(&fs::read(&path).unwrap()).unwrap();
    assert_eq!((rendered.width(), rendered.height()), (41, 17));
    assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 1);
}

#[test]
fn viewport_refuses_existing_files_before_drawing_and_survives_shutdown() {
    let dir = Folder::new();
    let path = dir.file("private.png", "mine");
    let mut world = studio();
    let before = world.resource::<SceneLook>().render;
    begin(
        &mut world,
        PictureRequest {
            replace: false,
            ..request(&path)
        },
    );
    wait_for_project_operation(&mut world);
    assert!(!busy(&world));
    assert_eq!(world.resource::<SceneLook>().render, before);
    assert!(matches!(receipts(&mut world).as_slice(), [(false, _)]));
    camera(&mut world, request(&path));
    drop(world);
    assert_eq!(fs::read(&path).unwrap(), b"mine");
    assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 1);
}

#[test]
fn native_cpu_picture_uses_memory_and_pixel_dimensions() {
    let dir = Folder::new();
    let path = dir.0.join("strip.png");
    let mut world = studio();
    world.resource_mut::<SceneLook>().render.renderer = pentimento_ipc::Renderer::PathTracer;
    world.resource_mut::<SceneLook>().render.samples = 1;
    begin(
        &mut world,
        PictureRequest {
            width: 9001,
            height: 1,
            ..request(&path)
        },
    );
    wait_for_project_operation(&mut world);
    let sent = receipts(&mut world);
    assert!(matches!(sent.as_slice(), [(true, _)]), "{sent:?}");
    let bytes = fs::read(&path).unwrap();
    let rendered = image::load_from_memory(&bytes).unwrap();
    assert_eq!((rendered.width(), rendered.height()), (9001, 1));
    let settings = world.resource::<SceneLook>().render;
    assert_eq!((settings.width, settings.height), (9001, 1));
    begin(
        &mut world,
        PictureRequest {
            width: u32::MAX,
            height: u32::MAX,
            ..request(&path)
        },
    );
    wait_for_project_operation(&mut world);
    assert!(matches!(receipts(&mut world).as_slice(), [(false, _)]));
    assert_eq!(world.resource::<SceneLook>().render, settings);
    assert_eq!(fs::read(path).unwrap(), bytes);
}
