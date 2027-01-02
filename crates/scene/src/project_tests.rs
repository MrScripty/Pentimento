use super::*;
use crate::projection_painting::tests::{output, set_canvas, test_app};
use std::sync::atomic::{AtomicU64, Ordering};
static OWNED: AtomicU64 = AtomicU64::new(0);
struct OwnedDirectory(PathBuf);
impl OwnedDirectory {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "pentimento-project-v1-{}-{}",
            std::process::id(),
            OWNED.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn file(&self, name: &str) -> PathBuf {
        self.0.join(format!("{name}.pentimento"))
    }
}
impl Drop for OwnedDirectory {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).unwrap();
    }
}
/// Pixels a receiver shows through its bound material.
fn displayed(app: &App, target: Entity) -> Vec<u8> {
    let world = app.world();
    let handle = &world
        .get::<MeshMaterial3d<StandardMaterial>>(target)
        .unwrap()
        .0;
    let material = world
        .resource::<Assets<StandardMaterial>>()
        .get(handle)
        .unwrap();
    match &material.base_color_texture {
        Some(image) => world
            .resource::<Assets<Image>>()
            .get(image)
            .unwrap()
            .data
            .clone()
            .unwrap(),
        None => material.base_color.to_srgba().to_u8_array().to_vec(),
    }
}
pub(crate) fn editor() -> (App, Entity) {
    let (mut app, target, _) = test_app();
    app.init_resource::<ProjectState>()
        .init_resource::<OutboundUiMessages>()
        .init_resource::<CanvasPlaneIdGenerator>()
        .init_resource::<crate::StrokeIdGenerator>();
    #[cfg(feature = "sculpting")]
    app.init_resource::<crate::SculptState>()
        .init_resource::<crate::sculpt_mode::SculptingData>();
    let canvas = app
        .world()
        .resource::<crate::ActiveCanvasPlane>()
        .entity
        .unwrap();
    let mh = app
        .world_mut()
        .resource_mut::<Assets<Mesh>>()
        .add(Rectangle::new(2., 2.));
    let mat = app
        .world_mut()
        .resource_mut::<Assets<StandardMaterial>>()
        .add(StandardMaterial {
            unlit: true,
            alpha_mode: AlphaMode::Blend,
            cull_mode: None,
            double_sided: true,
            ..default()
        });
    app.world_mut().entity_mut(canvas).insert((
        Mesh3d(mh),
        MeshMaterial3d(mat),
        Visibility::Visible,
    ));
    app.world_mut()
        .entity_mut(target)
        .insert(Name::new("Receiver"));
    app.world_mut()
        .resource_mut::<crate::ProjectionMode>()
        .live_projection = false;
    (app, target)
}
fn command(app: &mut App, c: ProjectCommand) -> bool {
    assert!(crate::dispatch_brush_ui_command(
        app.world_mut(),
        &pentimento_ipc::UiToBevy::ProjectCommand(c)
    ));
    wait_for_project_operation(app.world_mut());
    app.world()
        .resource::<OutboundUiMessages>()
        .messages
        .iter()
        .rev()
        .find_map(|m| {
            if let BevyToUi::ProjectOperationFinished { success, .. } = m {
                Some(*success)
            } else {
                None
            }
        })
        .unwrap()
}
pub(crate) fn save(app: &mut App, path: &Path) -> bool {
    command(
        app,
        ProjectCommand::Save {
            path: path.to_string_lossy().into_owned(),
        },
    )
}
pub(crate) fn open(app: &mut App, path: &Path) -> bool {
    command(
        app,
        ProjectCommand::Open {
            path: path.to_string_lossy().into_owned(),
        },
    )
}
fn document(app: &mut App) -> ProjectDocument {
    capture(app.world_mut()).unwrap().0
}
/// Every value of a document, to compare and to edit.
fn text(document: &ProjectDocument) -> Vec<u8> {
    document.validate().unwrap();
    serde_json::to_vec(document).unwrap()
}
fn read(path: &Path) -> Vec<u8> {
    std::fs::read(path).unwrap()
}
fn receiver(app: &mut App) -> Entity {
    app.world_mut()
        .query::<(Entity, &Name)>()
        .iter(app.world())
        .find(|(_, n)| n.as_str() == "Receiver")
        .unwrap()
        .0
}
fn counts(app: &App) -> (usize, usize, usize) {
    (
        app.world().resource::<Assets<Mesh>>().len(),
        app.world().resource::<Assets<Image>>().len(),
        app.world().resource::<Assets<StandardMaterial>>().len(),
    )
}
fn pixels(app: &App) -> Vec<[f32; 4]> {
    app.world()
        .resource::<PaintingResource>()
        .get_pipeline(0)
        .unwrap()
        .layers
        .active_layer()
        .unwrap()
        .surface
        .surface()
        .pixels()
        .to_vec()
}

#[test]
fn unsupported_version_is_clear() {
    let error =
        parse(br#"{"format":"pentimento-project","version":500,"future":true}"#).unwrap_err();
    assert!(error.contains("Unsupported Pentimento project version 500"));
}

#[test]
fn owned_file_roundtrip_keeps_layer_identity_bits_and_real_first_edit_history() {
    let dir = OwnedDirectory::new();
    let path = dir.file("layers");
    let (mut app, _) = editor();
    {
        let mut p = app.world_mut().resource_mut::<PaintingResource>();
        let pipeline = p.get_pipeline_mut(0).unwrap();
        let removed = pipeline.layers.add_layer("deleted".into()).unwrap();
        assert!(pipeline.layers.remove_layer(removed));
        let top = pipeline
            .layers
            .add_layer("exact float pixels".into())
            .unwrap();
        pipeline.layers.reorder(top, 0);
        pipeline.layers.set_opacity(top, 0.375);
        pipeline
            .layers
            .active_layer_mut()
            .unwrap()
            .surface
            .surface_mut()
            .pixels_mut()[0] = [-0.0, f32::from_bits(1), f32::from_bits(0x3eaaaaab), 0.5];
        pipeline.begin_stroke(0, 91, 0);
        pipeline.stroke_to(1., 1., 1.);
        pipeline.end_stroke();
        assert!(pipeline.can_undo());
        pipeline
            .layers
            .active_layer_mut()
            .unwrap()
            .surface
            .surface_mut()
            .pixels_mut()[0] = [-0.0, f32::from_bits(1), f32::from_bits(0x3eaaaaab), 0.5];
        pipeline.layers.composite();
    }
    let before = document(&mut app);
    let ids = before
        .objects
        .iter()
        .find_map(|o| o.canvas.as_ref())
        .unwrap()
        .layers
        .clone();
    assert_eq!(ids.next_id, 3);
    assert_eq!(ids.active_layer_id, 2);
    assert!(save(&mut app, &path));
    let (mut reopened, _) = editor();
    let camera = reopened
        .world_mut()
        .spawn((crate::MainCamera, Transform::default()))
        .id();
    assert!(open(&mut reopened, &path));
    assert!(reopened.world().get_entity(camera).is_ok());
    let after = document(&mut reopened);
    assert_eq!(text(&before), text(&after));
    let baseline = pixels(&reopened);
    let mut p = reopened.world_mut().resource_mut::<PaintingResource>();
    let pipeline = p.get_pipeline_mut(0).unwrap();
    assert!(!pipeline.can_undo() && !pipeline.can_redo());
    assert!(pipeline.log().total_packet_count() == 0);
    pipeline.set_color([0., 1., 0., 1.]);
    pipeline.begin_stroke(0, 92, 0);
    pipeline.stroke_to(0., 0., 1.);
    pipeline.end_stroke();
    let edited = pipeline
        .layers
        .active_layer()
        .unwrap()
        .surface
        .surface()
        .pixels()
        .to_vec();
    assert_ne!(baseline, edited);
    assert!(pipeline.undo());
    assert_eq!(
        baseline,
        pipeline
            .layers
            .active_layer()
            .unwrap()
            .surface
            .surface()
            .pixels()
    );
    assert!(pipeline.redo());
    assert_eq!(
        edited,
        pipeline
            .layers
            .active_layer()
            .unwrap()
            .surface
            .surface()
            .pixels()
    );
    assert_eq!(
        read_project(&path)
            .unwrap()
            .0
            .objects
            .iter()
            .find_map(|o| o.document.canvas.as_ref())
            .unwrap()
            .layers
            .next_id,
        3
    );
}

#[test]
fn raw_attributes_index_width_order_and_missing_assets_are_explicit() {
    use bevy::mesh::{Indices, VertexAttributeValues};
    let (mut app, target) = editor();
    let handle = app.world().get::<Mesh3d>(target).unwrap().0.clone();
    {
        let mut meshes = app.world_mut().resource_mut::<Assets<Mesh>>();
        let mut mesh = meshes.get_mut(&handle).unwrap();
        mesh.insert_attribute(Mesh::ATTRIBUTE_TANGENT, vec![[1., 0., 0., -1.]; 4]);
        mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, vec![[0.1, 0.2, 0.3, 0.4]; 4]);
        mesh.insert_attribute(Mesh::ATTRIBUTE_UV_1, vec![[0.25, 0.75]; 4]);
        mesh.insert_indices(Indices::U16(vec![2, 0, 1, 3, 0, 2]));
    }
    let raw = MeshDocument::capture(app.world().resource::<Assets<Mesh>>().get(&handle).unwrap())
        .unwrap();
    let bytes = serde_json::to_vec(&raw).unwrap();
    let restored: MeshDocument = serde_json::from_slice(&bytes).unwrap();
    restored.validate().unwrap();
    let mesh = restored.restore();
    assert!(raw.matches(&mesh));
    assert_eq!(raw.byte_count(), crate::surface_cache::size(&mesh));
    assert!(matches!(mesh.indices(), Some(Indices::U16(_))));
    assert!(matches!(
        mesh.attribute(Mesh::ATTRIBUTE_UV_1),
        Some(VertexAttributeValues::Float32x2(_))
    ));
    app.world_mut()
        .resource_mut::<Assets<Mesh>>()
        .remove(handle.id());
    assert!(
        capture(app.world_mut())
            .unwrap_err()
            .contains("Missing project mesh asset")
    );
}

#[test]
fn preparing_a_second_world_counts_the_copies_that_a_file_open_can_move() {
    let (mut app, _) = editor();
    let mut doc = document(&mut app);
    doc.textures
        .push(ImageDocument::capture(&Image::default()).unwrap());
    let from_file = doc.workspace();
    let meshes = doc.objects.iter().filter_map(|o| o.mesh.as_ref());
    let bytes: u64 = meshes.map(|mesh| mesh.byte_count()).sum();
    assert!(bytes > 0);
    let second = doc.clone();
    let shared = second.workspace();
    assert_eq!(shared.retained, from_file.retained + bytes + 4);
    assert_eq!(shared.temporary, from_file.temporary);
    drop(second);
    assert_eq!(doc.workspace(), from_file);
    let mesh = doc.objects.iter().find_map(|o| o.mesh.clone()).unwrap();
    assert_eq!(
        doc.workspace().retained,
        from_file.retained + mesh.byte_count()
    );
}

#[test]
fn rejected_parse_budget_and_reference_loads_leave_document_assets_path_and_history() {
    let dir = OwnedDirectory::new();
    let good = dir.file("good");
    let bad = dir.file("bad");
    let (mut app, _) = editor();
    assert!(save(&mut app, &good));
    let before = text(&document(&mut app));
    let assets = counts(&app);
    let generation = project_generation(app.world());
    for mutate in [0, 1, 2, 3, 4] {
        let mut value: serde_json::Value = serde_json::from_slice(&before).unwrap();
        match mutate {
            0 => value["version"] = 99.into(),
            1 => value["objects"][0]["mesh"]["positions"] = serde_json::json!([]),
            2 => value["next_plane_id"] = u32::MAX.into(),
            3 => {
                let i = value["objects"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .position(|o| !o["canvas"].is_null())
                    .unwrap();
                value["objects"][i]["canvas"]["layers"]["width"] = u32::MAX.into();
            }
            _ => value["unknown_required"] = "extension".into(),
        };
        std::fs::write(&bad, serde_json::to_vec(&value).unwrap()).unwrap();
        assert!(!open(&mut app, &bad));
        assert_eq!(counts(&app), assets);
        assert_eq!(project_generation(app.world()), generation);
        assert_eq!(
            app.world().resource::<ProjectState>().path.as_ref(),
            Some(&good)
        );
        assert_eq!(text(&document(&mut app)), before);
    }
}

#[test]
fn active_pipeline_and_scene_ownership_refuse_save_open_without_abandoning_stroke() {
    let dir = OwnedDirectory::new();
    let path = dir.file("active");
    let (mut app, _) = editor();
    assert!(save(&mut app, &path));
    let saved = read(&path);
    app.world_mut()
        .resource_mut::<PaintingResource>()
        .get_pipeline_mut(0)
        .unwrap()
        .begin_stroke(0, 55, 0);
    assert!(!save(&mut app, &path));
    assert!(!open(&mut app, &path));
    assert_eq!(read(&path), saved);
    assert!(
        app.world()
            .resource::<PaintingResource>()
            .get_pipeline(0)
            .unwrap()
            .is_stroking()
    );
    app.world_mut()
        .resource_mut::<PaintingResource>()
        .get_pipeline_mut(0)
        .unwrap()
        .cancel_stroke();
    app.world_mut().insert_resource(crate::PaintMode {
        current_stroke: Some(crate::StrokeState {
            stroke_id: 4,
            space_id: 0,
            start_time: 0,
            last_world_pos: None,
            last_time: 0.,
        }),
        ..default()
    });
    assert!(!open(&mut app, &path));
    assert!(
        app.world()
            .resource::<crate::PaintMode>()
            .current_stroke
            .is_some()
    );
}

#[test]
fn a_save_right_after_a_command_waits_until_it_is_carried_out() {
    let dir = OwnedDirectory::new();
    let path = dir.file("waits");
    let (mut app, _) = editor();
    app.add_message::<crate::PaintEvent>();
    app.world_mut()
        .write_message(crate::PaintEvent::StrokeCancel);
    let command = ProjectCommand::Save {
        path: path.to_string_lossy().into_owned(),
    };
    dispatch(app.world_mut(), &command);
    finish_project_operation(app.world_mut());
    assert!(!path.exists());
    // Nothing else may touch project files meanwhile.
    assert!(idle(app.world()).is_err());
    app.world_mut()
        .resource_mut::<Messages<crate::PaintEvent>>()
        .clear();
    finish_project_operation(app.world_mut());
    wait_for_project_operation(app.world_mut());
    assert!(path.exists() && idle(app.world()).is_ok());
}

fn write(
    path: &Path,
    bytes: &[u8],
    expected: Option<&FileIdentity>,
) -> Result<FileIdentity, String> {
    use std::io::Write;
    project_file::replace(path, expected, |mut file| {
        file.write_all(bytes).map_err(|e| e.to_string())?;
        Ok(file)
    })
}

#[test]
fn failed_or_interrupted_save_keeps_original_and_cleans_temporary_files() {
    let dir = OwnedDirectory::new();
    let path = dir.file("atomic");
    let old = write(&path, b"old", None).unwrap();
    let interrupted = project_file::replace(&path, Some(&old), |_| Err("interruption".into()));
    assert!(interrupted.is_err());
    assert_eq!(read(&path), b"old");
    let leftover = |entry: std::io::Result<std::fs::DirEntry>| {
        let path = entry.unwrap().path();
        path.extension().is_some_and(|e| e == "tmp")
    };
    assert!(!std::fs::read_dir(&dir.0).unwrap().any(leftover));
    write(&path, b"new", Some(&old)).unwrap();
    assert_eq!(read(&path), b"new");
    assert!(write(&path, b"overwrite", None).is_err());
    assert!(write(&dir.file("absent/subdir"), b"new", None).is_err());
    assert_eq!(read(&path), b"new");
}

#[cfg(unix)]
#[test]
fn owned_atomic_replacement_preserves_private_file_permissions() {
    use std::os::unix::fs::PermissionsExt;
    let dir = OwnedDirectory::new();
    let path = dir.file("private");
    let old = write(&path, b"old", None).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    write(&path, b"new", Some(&old)).unwrap();
    assert_eq!(read(&path), b"new");
    assert_eq!(
        std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
}

#[test]
fn external_edit_conflict_blocks_same_file_and_save_as_recovers_without_overwrite() {
    let dir = OwnedDirectory::new();
    let path = dir.file("owned");
    let other = dir.file("recovery");
    let (mut app, _) = editor();
    assert!(save(&mut app, &path));
    std::fs::write(&path, b"external edit").unwrap();
    assert!(!save(&mut app, &path));
    assert!(app.world().resource::<ProjectState>().blocked);
    assert_eq!(read(&path), b"external edit");
    assert!(save(&mut app, &other));
    assert!(!app.world().resource::<ProjectState>().blocked);
    assert_eq!(read(&path), b"external edit");
}

#[test]
fn project_io_rejects_nonregular_large_and_symbolic_destinations() {
    let dir = OwnedDirectory::new();
    let refused = |path: &Path| read_project(path).err().unwrap();
    assert!(refused(&dir.0).contains("not a regular file"));
    let path = dir.file("large");
    let file = std::fs::File::create(&path).unwrap();
    file.set_len(project_file::MAX_TEXT_BYTES + 1).unwrap();
    assert!(refused(&path).contains("64 MiB"));
    #[cfg(unix)]
    {
        let link = dir.file("link");
        std::os::unix::fs::symlink(&path, &link).unwrap();
        assert!(refused(&link).contains("not a regular file"));
        assert!(write(&link, b"no", None).is_err());
    }
}

#[test]
fn a_wide_projection_is_editable_after_reopening_and_owns_its_snapshot() {
    use painting::ProjectionTargetStorage;
    let (mut app, entity) = editor();
    let extent = (8192, 8);
    app.world_mut()
        .entity_mut(entity)
        .insert(ProjectionTarget::uv_atlas(extent));
    set_canvas(&mut app, &[[0.75, 0.25, 0., 1.]; 4]);
    app.world_mut()
        .write_message(crate::ProjectionEvent::ProjectToScene);
    app.update();
    app.world_mut()
        .resource_mut::<Messages<crate::ProjectionEvent>>()
        .clear();
    let snapshot = app
        .world()
        .resource::<ProjectionTargets>()
        .document_layers(entity);
    let another = app
        .world()
        .resource::<ProjectionTargets>()
        .document_layers(entity);
    assert_eq!(snapshot.len(), 1);
    let pixels = &snapshot[0].1;
    assert_eq!(pixels.len(), 8192 * 8);
    assert!(pixels.shares(&another[0].1));
    assert!(pixels.iter().any(|p| p[0] > 0.5));
    let before = displayed(&app, entity);
    let bytes = project_bytes(app.world_mut()).unwrap();
    set_canvas(&mut app, &[[0., 0., 1., 1.]; 4]);
    app.world_mut()
        .write_message(crate::ProjectionEvent::ProjectToScene);
    app.update();
    let after = displayed(&app, entity);
    assert_ne!(before, after);
    assert!(pixels.iter().all(|p| p[2] == 0.));
    drop(app);
    let (mut reopened, _) = editor();
    open_project_bytes(reopened.world_mut(), bytes).unwrap();
    let entity = receiver(&mut reopened);
    assert!(
        reopened
            .world()
            .get::<InheritedVisibility>(entity)
            .unwrap()
            .get()
    );
    reopened.update();
    assert_eq!(displayed(&reopened, entity), before);
    let restored = reopened.world().resource::<ProjectionTargets>();
    assert_eq!(restored.get(entity).unwrap().resolution(), extent);
    assert_eq!(
        restored.projection_layer_pixels(0, entity).unwrap(),
        &pixels[..]
    );
    set_canvas(&mut reopened, &[[0., 0., 1., 1.]; 4]);
    reopened
        .world_mut()
        .write_message(crate::ProjectionEvent::ProjectToScene);
    reopened.update();
    let changed = displayed(&reopened, entity);
    assert_eq!(changed.len(), after.len());
    assert!(changed == after, "projected pixels differ after reopening");
}

#[test]
fn projection_layers_original_appearance_accepted_material_edits_and_clear_reopen_exactly() {
    for clear in [false, true] {
        let dir = OwnedDirectory::new();
        let path = dir.file("projected");
        let (mut app, target) = editor();
        app.world_mut()
            .resource_mut::<crate::ProjectionMode>()
            .live_projection = true;
        set_canvas(&mut app, &[[0.2, 0.4, 0.8, 0.5]; 4]);
        app.update();
        let bound = app
            .world()
            .get::<MeshMaterial3d<StandardMaterial>>(target)
            .unwrap()
            .0
            .clone();
        app.world_mut()
            .resource_mut::<Assets<StandardMaterial>>()
            .get_mut(&bound)
            .unwrap()
            .perceptual_roughness = 0.3125;
        if clear {
            app.world_mut()
                .write_message(crate::ProjectionEvent::ClearAllProjections);
            app.update();
            app.world_mut()
                .resource_mut::<Messages<crate::ProjectionEvent>>()
                .clear();
        }
        let expected = displayed(&app, target);
        assert!(save(&mut app, &path));
        let (mut reopened, _) = editor();
        assert!(open(&mut reopened, &path));
        let target = receiver(&mut reopened);
        assert!(
            !reopened
                .world()
                .resource::<crate::ProjectionMode>()
                .live_projection
        );
        reopened.update();
        assert_eq!(expected, displayed(&reopened, target));
        reopened.update();
        assert_eq!(
            expected,
            displayed(&reopened, target),
            "open must not reproject or double-blend"
        );
        if !clear {
            let handle = &reopened
                .world()
                .get::<MeshMaterial3d<StandardMaterial>>(target)
                .unwrap()
                .0;
            assert_eq!(
                reopened
                    .world()
                    .resource::<Assets<StandardMaterial>>()
                    .get(handle)
                    .unwrap()
                    .perceptual_roughness,
                0.3125
            );
        }
    }
}

#[test]
fn live_undo_save_waits_for_receiver_then_reopens_exact_source_and_rendered_pixels() {
    let dir = OwnedDirectory::new();
    let path = dir.file("live-undo");
    let (mut app, target) = editor();
    app.world_mut()
        .resource_mut::<crate::ProjectionMode>()
        .live_projection = true;
    {
        let mut painting = app.world_mut().resource_mut::<PaintingResource>();
        let pipeline = painting.get_pipeline_mut(0).unwrap();
        pipeline.set_color([1., 0., 0., 1.]);
        pipeline.begin_stroke(0, 1, 0);
        pipeline.stroke_to(0.5, 0.5, 1.);
        pipeline.end_stroke();
    }
    app.update();
    let painted = output(&app, target);
    assert!(save(&mut app, &path));
    let previous = read(&path);
    assert!(crate::dispatch_brush_ui_command(
        app.world_mut(),
        &pentimento_ipc::UiToBevy::PaintCommand(pentimento_ipc::PaintCommand::Undo)
    ));
    assert!(
        !save(&mut app, &path),
        "Save cannot freeze a receiver from before Undo"
    );
    assert_eq!(read(&path), previous);
    assert_eq!(output(&app, target), painted);
    app.update();
    let expected = output(&app, target);
    assert_ne!(expected, painted);
    let source = app
        .world()
        .resource::<PaintingResource>()
        .get_pipeline(0)
        .unwrap()
        .layers
        .document();
    assert!(save(&mut app, &path));
    let (mut reopened, _) = editor();
    assert!(open(&mut reopened, &path));
    reopened.update();
    let target = receiver(&mut reopened);
    assert_eq!(expected, output(&reopened, target));
    assert_eq!(
        serde_json::to_vec(&source).unwrap(),
        serde_json::to_vec(
            &reopened
                .world()
                .resource::<PaintingResource>()
                .get_pipeline(0)
                .unwrap()
                .layers
                .document()
        )
        .unwrap()
    );
    assert!(
        !reopened
            .world()
            .resource::<crate::ProjectionMode>()
            .live_projection
    );
}

#[test]
fn live_mapping_changes_refuse_save_until_projection_matches_current_authoring_inputs() {
    for change in [
        "transform",
        "visibility",
        "camera",
        "cull",
        "delete",
        "vertices",
        "uv",
    ] {
        let dir = OwnedDirectory::new();
        let path = dir.file(change);
        let (mut app, target) = editor();
        let camera = app
            .world_mut()
            .query_filtered::<Entity, With<crate::MainCamera>>()
            .single(app.world())
            .unwrap();
        app.world_mut()
            .entity_mut(camera)
            .insert(crate::OrbitCamera {
                distance: 2.,
                yaw: 0.,
                pitch: 0.,
                ..default()
            });
        app.world_mut()
            .resource_mut::<crate::ProjectionMode>()
            .live_projection = true;
        set_canvas(&mut app, &[[1., 0., 0., 1.]; 4]);
        app.update();
        assert!(save(&mut app, &path));
        let previous = read(&path);
        match change {
            "transform" => {
                app.world_mut()
                    .get_mut::<Transform>(target)
                    .unwrap()
                    .translation
                    .x = 10.
            }
            "visibility" => {
                app.world_mut()
                    .entity_mut(target)
                    .insert(Visibility::Hidden);
            }
            "camera" => {
                app.world_mut()
                    .get_mut::<crate::OrbitCamera>(camera)
                    .unwrap()
                    .yaw = 0.8
            }
            "cull" => {
                let handle = app
                    .world()
                    .get::<MeshMaterial3d<StandardMaterial>>(target)
                    .unwrap()
                    .0
                    .clone();
                app.world_mut()
                    .resource_mut::<Assets<StandardMaterial>>()
                    .get_mut(&handle)
                    .unwrap()
                    .cull_mode = None;
            }
            "delete" => {
                app.world_mut().despawn(target);
            }
            "vertices" | "uv" => {
                let handle = app.world().get::<Mesh3d>(target).unwrap().0.clone();
                let mut meshes = app.world_mut().resource_mut::<Assets<Mesh>>();
                let mut mesh = meshes.get_mut(&handle).unwrap();
                if change == "vertices" {
                    let Some(bevy::mesh::VertexAttributeValues::Float32x3(positions)) =
                        mesh.attribute_mut(Mesh::ATTRIBUTE_POSITION)
                    else {
                        panic!("positions");
                    };
                    positions[0][0] += 0.5;
                } else {
                    let Some(bevy::mesh::VertexAttributeValues::Float32x2(uv)) =
                        mesh.attribute_mut(Mesh::ATTRIBUTE_UV_0)
                    else {
                        panic!("UV0");
                    };
                    uv[0][0] = 0.25;
                }
            }
            _ => unreachable!(),
        }
        assert!(
            !save(&mut app, &path),
            "{change} cannot freeze an older live mapping"
        );
        assert_eq!(read(&path), previous);
        // This headless fixture installs TransformPlugin; mirror the production
        // camera/visibility systems before the actual projection PostUpdate runs.
        if change == "camera" {
            let orbit = app.world().get::<crate::OrbitCamera>(camera).unwrap();
            let transform = Transform::from_translation(orbit.calculate_position())
                .looking_at(orbit.target, Vec3::Y);
            *app.world_mut().get_mut::<Transform>(camera).unwrap() = transform;
        }
        if change == "visibility" {
            app.world_mut()
                .entity_mut(target)
                .insert(InheritedVisibility::HIDDEN);
        }
        for _ in 0..6 {
            app.update();
        }
        assert!(
            save(&mut app, &path),
            "{change} must save once settled: {:?}",
            app.world().resource::<ProjectState>().notice
        );
        let expected = document(&mut app);
        let expected_pixels = (change != "delete").then(|| displayed(&app, target));
        let (mut reopened, _) = editor();
        assert!(open(&mut reopened, &path));
        reopened.update();
        let actual = document(&mut reopened);
        assert_eq!(expected.objects.len(), actual.objects.len());
        if let Some(pixels) = expected_pixels {
            let receiver = receiver(&mut reopened);
            assert_eq!(
                pixels,
                displayed(&reopened, receiver),
                "{change} rendered pixels"
            );
        }
    }
}

#[test]
fn multiple_canvas_projection_layers_and_inactive_source_identities_roundtrip() {
    let dir = OwnedDirectory::new();
    let path = dir.file("multiple");
    let (mut app, target) = editor();
    app.world_mut()
        .resource_mut::<crate::ProjectionMode>()
        .live_projection = true;
    set_canvas(&mut app, &[[1., 0., 0., 0.5]; 4]);
    app.update();
    let mesh = app
        .world_mut()
        .resource_mut::<Assets<Mesh>>()
        .add(Rectangle::new(2., 2.));
    let mat = app
        .world_mut()
        .resource_mut::<Assets<StandardMaterial>>()
        .add(StandardMaterial {
            unlit: true,
            alpha_mode: AlphaMode::Blend,
            cull_mode: None,
            ..default()
        });
    let second = app
        .world_mut()
        .spawn((
            CanvasPlane::new(1, 2, 2, 2., 2.),
            Mesh3d(mesh),
            MeshMaterial3d(mat),
            Transform::from_xyz(0., 0., 1.),
            Visibility::Hidden,
        ))
        .id();
    app.world_mut()
        .resource_mut::<PaintingResource>()
        .get_or_create_pipeline(1, 2, 2)
        .layers
        .active_layer_mut()
        .unwrap()
        .surface
        .surface_mut()
        .clear([0., 0., 1., 0.5]);
    app.world_mut()
        .resource_mut::<crate::ActiveCanvasPlane>()
        .entity = Some(second);
    app.update();
    assert_eq!(
        app.world()
            .resource::<ProjectionTargets>()
            .document_layers(target)
            .len(),
        2
    );
    let expected = output(&app, target);
    assert!(save(&mut app, &path));
    let (mut fresh, _) = editor();
    assert!(open(&mut fresh, &path));
    let target = receiver(&mut fresh);
    fresh.update();
    assert_eq!(output(&fresh, target), expected);
    assert_eq!(
        fresh
            .world()
            .resource::<ProjectionTargets>()
            .document_layers(target)
            .len(),
        2
    );
    assert!(
        fresh
            .world()
            .resource::<PaintingResource>()
            .get_pipeline(0)
            .is_some()
    );
    assert!(
        fresh
            .world()
            .resource::<PaintingResource>()
            .get_pipeline(1)
            .is_some()
    );
    let active = fresh
        .world()
        .resource::<crate::ActiveCanvasPlane>()
        .entity
        .unwrap();
    assert_eq!(
        fresh.world().get::<CanvasPlane>(active).unwrap().plane_id,
        1
    );
    assert_eq!(
        *fresh.world().get::<Visibility>(active).unwrap(),
        Visibility::Hidden
    );
}

#[test]
fn open_discards_pending_input_and_publishes_new_document_state_even_when_brush_unchanged() {
    use bevy::input::mouse::{MouseMotion, MouseWheel};
    let dir = OwnedDirectory::new();
    let path = dir.file("input");
    let (mut app, _) = editor();
    app.add_plugins(bevy::input::InputPlugin);
    app.add_message::<crate::CanvasPlaneEvent>()
        .add_message::<crate::PaintEvent>()
        .add_plugins(crate::AddObjectPlugin);
    assert!(save(&mut app, &path));
    app.world_mut()
        .resource_mut::<ButtonInput<KeyCode>>()
        .press(KeyCode::Tab);
    app.world_mut()
        .resource_mut::<ButtonInput<KeyCode>>()
        .press(KeyCode::ShiftLeft);
    app.world_mut()
        .resource_mut::<ButtonInput<MouseButton>>()
        .press(MouseButton::Left);
    app.world_mut().write_message(MouseMotion {
        delta: Vec2::splat(500.),
    });
    app.world_mut()
        .write_message(crate::CanvasPlaneEvent::CreateInFrontOfCamera {
            width: 2,
            height: 2,
        });
    app.world_mut()
        .resource_mut::<OutboundUiMessages>()
        .send(BevyToUi::EditModeChanged {
            mode: pentimento_ipc::EditMode::Sculpt,
        });
    assert!(open(&mut app, &path));
    assert!(app.world().resource::<Messages<MouseMotion>>().is_empty());
    assert!(app.world().resource::<Messages<MouseWheel>>().is_empty());
    assert!(
        app.world()
            .resource::<Messages<crate::CanvasPlaneEvent>>()
            .is_empty()
    );
    assert!(
        !app.world()
            .resource::<ButtonInput<KeyCode>>()
            .pressed(KeyCode::Tab)
    );
    assert!(
        !app.world()
            .resource::<ButtonInput<MouseButton>>()
            .pressed(MouseButton::Left)
    );
    let messages = &app.world().resource::<OutboundUiMessages>().messages;
    assert!(!messages.iter().any(|m| matches!(
        m,
        BevyToUi::EditModeChanged {
            mode: pentimento_ipc::EditMode::Sculpt
        }
    )));
    assert!(messages.iter().any(|m| matches!(
        m,
        BevyToUi::EditModeChanged {
            mode: pentimento_ipc::EditMode::None
        }
    )));
    assert!(messages.iter().any(|m| matches!(
        m,
        BevyToUi::ProjectionModeChanged {
            live_projection: false
        }
    )));
    assert!(messages.iter().any(|m| matches!(
        m,
        BevyToUi::PaintBrushStateChanged {
            can_undo: false,
            can_redo: false,
            ..
        }
    )));
    assert!(
        messages
            .iter()
            .any(|m| matches!(m,BevyToUi::LayerStateChanged{layers} if !layers.is_empty()))
    );
}

#[cfg(feature = "selection")]
#[test]
fn opened_primitive_selection_ids_are_reseeded_before_real_add_object() {
    let dir = OwnedDirectory::new();
    let path = dir.file("ids");
    let (mut app, target) = editor();
    app.world_mut()
        .entity_mut(target)
        .insert(crate::Selectable {
            id: "object_4294967295".into(),
        });
    assert!(save(&mut app, &path));
    let (mut reopened, _) = editor();
    reopened.add_plugins(crate::AddObjectPlugin);
    assert!(open(&mut reopened, &path));
    reopened
        .world_mut()
        .write_message(crate::AddObjectEvent(pentimento_ipc::AddObjectRequest {
            primitive_type: pentimento_ipc::PrimitiveType::Cube,
            position: None,
            name: Some("Added after Open".into()),
        }));
    reopened.update();
    let ids: Vec<_> = reopened
        .world_mut()
        .query::<&crate::Selectable>()
        .iter(reopened.world())
        .map(|s| s.id.clone())
        .collect();
    assert!(ids.contains(&"object_4294967295".into()));
    assert!(ids.contains(&"object_4294967296".into()));
    assert_eq!(ids.iter().collect::<HashSet<_>>().len(), ids.len());
}

/// Cross the former 2,048-entry texture limit with distinct material maps.
#[cfg(all(feature = "atmosphere", not(target_arch = "wasm32")))]
fn add_texture_maps(world: &mut World) {
    let entities = document_entities(world);
    world.resource_scope(|world, mut images: Mut<Assets<Image>>| {
        let mut texture = |index: u32| {
            let image = Image {
                data: Some(index.to_le_bytes().to_vec()),
                ..default()
            };
            Some(images.add(image))
        };
        for (i, entity) in entities.into_iter().enumerate() {
            let first = i as u32 * 3;
            let id = world
                .get::<MeshMaterial3d<StandardMaterial>>(entity)
                .unwrap()
                .0
                .id();
            let mut materials = world.resource_mut::<Assets<StandardMaterial>>();
            let mut material = materials.get_mut(id).unwrap();
            material.normal_map_texture = texture(first);
            material.metallic_roughness_texture = texture(first + 1);
            material.occlusion_texture = texture(first + 2);
        }
    });
}

/// The writer exits before the reader opens the project. Only the project and
/// an independent record of the expected document survive the process boundary.
#[cfg(all(feature = "atmosphere", not(target_arch = "wasm32")))]
#[test]
fn many_objects_stay_independent_and_editable_after_restart() {
    use crate::look::history;
    use pentimento_ipc::{AddObjectRequest, PrimitiveType};

    const WRITER: &str = "PENTIMENTO_TEST_MANY_OBJECTS_WRITER";
    const SCENES: [(&str, usize); 4] = [
        ("primitive", 257),
        ("duplicate", 512),
        ("import", 300),
        ("large", 1024),
    ];
    let empty = || {
        let (mut app, _) = editor();
        app.add_plugins(crate::AddObjectPlugin).insert_resource(
            bevy::time::TimeUpdateStrategy::ManualDuration(std::time::Duration::from_millis(20)),
        );
        assert!(new(&mut app, 0, true));
        app
    };
    let edit_last = |app: &mut App, count: usize, height: f32| {
        let world = app.world_mut();
        let id = format!("object_{count}");
        let mut objects = world.query::<(&crate::Selectable, &mut Transform)>();
        let (_, mut place) = objects.iter_mut(world).find(|(s, _)| s.id == id).unwrap();
        place.translation.y = height;
    };
    if let Some(folder) = std::env::var_os(WRITER) {
        let folder = PathBuf::from(folder);
        std::fs::create_dir(&folder).unwrap();
        for (case, count) in SCENES {
            let mut app = empty();
            if case == "import" {
                let path = folder.join("parts.obj");
                let mut model = String::from("v 0 0 0\nv 1 0 0\nv 0 1 0\n");
                for _ in 0..count {
                    model.push_str("o Part\nf 1 2 3\n");
                }
                std::fs::write(&path, model).unwrap();
                crate::import::tests::import(&mut app, &path).unwrap();
                std::fs::remove_file(path).unwrap();
            } else {
                let primitives = if case == "duplicate" {
                    count / 2
                } else {
                    count
                };
                for i in 0..primitives {
                    app.world_mut()
                        .write_message(crate::AddObjectEvent(AddObjectRequest {
                            primitive_type: PrimitiveType::Cube,
                            position: Some([i as f32, 0.0, 0.0]),
                            name: Some(format!("Cube {i}")),
                        }));
                }
                // Advance the fixed clock so Bevy retires the consumed messages.
                for _ in 0..4 {
                    app.update();
                }
                if case == "duplicate" {
                    let originals = document_entities(app.world_mut());
                    crate::duplicate_objects(app.world_mut(), &originals).unwrap();
                }
            }
            assert_eq!(document_entities(app.world_mut()).len(), count, "{case}");
            assert_eq!(
                app.world().resource::<ProjectionTargets>().iter().count(),
                0
            );
            assert!(history::undo(app.world_mut()));
            let remaining = match case {
                "import" => 0,
                "duplicate" => count / 2,
                _ => count - 1,
            };
            assert_eq!(document_entities(app.world_mut()).len(), remaining);
            assert!(history::redo(app.world_mut()));
            edit_last(&mut app, count, 17.0);
            if case == "large" {
                add_texture_maps(app.world_mut());
                assert_eq!(document(&mut app).textures.len(), count * 3);
            }
            let expected = text(&document(&mut app));
            std::fs::write(folder.join(format!("{case}.json")), expected).unwrap();
            assert!(
                save(&mut app, &folder.join(format!("{case}.pentimento"))),
                "{case} failed to save with {:?}",
                app.world().resource::<ProjectState>().notice
            );
        }
        return;
    }
    let parent = OwnedDirectory::new();
    let folder = parent.0.join("writer");
    let writer = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", std::thread::current().name().unwrap()])
        .env(WRITER, &folder)
        .output()
        .unwrap();
    assert!(
        writer.status.success(),
        "{}{}",
        String::from_utf8_lossy(&writer.stdout),
        String::from_utf8_lossy(&writer.stderr)
    );
    for (case, count) in SCENES {
        let mut app = empty();
        let path = folder.join(format!("{case}.pentimento"));
        assert!(open(&mut app, &path), "{case}");
        assert_eq!(
            app.world().resource::<ProjectionTargets>().iter().count(),
            0
        );
        let expected = read(&folder.join(format!("{case}.json")));
        assert!(
            text(&document(&mut app)) == expected,
            "{case} changed on open"
        );
        edit_last(&mut app, count, 23.0);
        let edited = text(&document(&mut app));
        assert!(edited != expected);
        assert!(save(&mut app, &path));
        assert!(open(&mut app, &path));
        assert!(text(&document(&mut app)) == edited, "{case} lost the edit");
    }
}

#[test]
fn finite_but_overflowing_pixels_camera_and_lighting_are_rejected_before_install() {
    let (mut app, _) = editor();
    let mut doc = document(&mut app);
    let canvas = doc
        .objects
        .iter_mut()
        .find_map(|o| Arc::make_mut(o).canvas.as_mut())
        .unwrap();
    canvas.layers.layers[0].pixels[0][3] = f32::MAX;
    assert!(doc.prepare().is_err());
    let mut doc = document(&mut app);
    let mut lighting = pentimento_ipc::LightingSettings::default();
    lighting.sun_direction = [0.; 3];
    doc.lighting = Some(lighting);
    assert!(doc.prepare().is_err());
    let mut doc = document(&mut app);
    let mut view = ViewDocument::capture(&crate::OrbitCamera::default());
    view.target = [f32::MAX; 3];
    view.distance = f32::MAX;
    view.max_distance = f32::MAX;
    doc.view = Some(view);
    assert!(doc.prepare().is_err());
}

#[test]
fn missing_material_component_and_unsupported_feature_refuse_save() {
    let dir = OwnedDirectory::new();
    let path = dir.file("missing");
    let (mut app, target) = editor();
    let handle = app
        .world()
        .get::<MeshMaterial3d<StandardMaterial>>(target)
        .unwrap()
        .0
        .clone();
    app.world_mut()
        .entity_mut(target)
        .remove::<MeshMaterial3d<StandardMaterial>>();
    assert!(!save(&mut app, &path));
    assert!(!path.exists());
    assert!(
        app.world()
            .resource::<ProjectState>()
            .notice
            .as_ref()
            .unwrap()
            .contains("material component")
    );
    app.world_mut()
        .entity_mut(target)
        .insert(MeshMaterial3d(handle.clone()));
    app.world_mut()
        .resource_mut::<Assets<StandardMaterial>>()
        .get_mut(&handle)
        .unwrap()
        .thickness = 2.0;
    assert!(!save(&mut app, &path));
    assert!(!path.exists());
    assert!(
        app.world()
            .resource::<ProjectState>()
            .notice
            .as_ref()
            .unwrap()
            .contains("material feature")
    );
}

#[cfg(feature = "sculpting")]
#[test]
fn idle_active_sculpt_save_preserves_live_raw_render_and_reentered_authoring_identity() {
    let dir = OwnedDirectory::new();
    let path = dir.file("active-sculpt");
    let mut app = crate::sculpt_mode::tests::project_sculpt_app();
    app.init_resource::<Assets<Image>>()
        .init_resource::<PaintingResource>()
        .init_resource::<ProjectState>()
        .init_resource::<ProjectionTargets>();
    let h = app
        .world_mut()
        .resource_mut::<Assets<Mesh>>()
        .add(Sphere::new(1.).mesh().uv(16, 8));
    let mat = app
        .world_mut()
        .resource_mut::<Assets<StandardMaterial>>()
        .add(StandardMaterial::default());
    let entity = app
        .world_mut()
        .spawn((
            Mesh3d(h.clone()),
            MeshMaterial3d(mat),
            GlobalTransform::IDENTITY,
            Transform::default(),
            Name::new("Receiver"),
        ))
        .id();
    app.world_mut()
        .write_message(crate::SculptEvent::Enter { entity });
    app.update();
    assert!(app.world().resource::<crate::SculptState>().active);
    let chunks = app
        .world()
        .resource::<crate::sculpt_mode::SculptingData>()
        .chunked_mesh
        .as_ref()
        .unwrap()
        .clone();
    let live = MeshDocument::capture(&chunks.to_bevy_mesh()).unwrap();
    app.world_mut()
        .resource_mut::<Messages<crate::SculptEvent>>()
        .clear();
    assert!(
        save(&mut app, &path),
        "{:?}",
        app.world().resource::<ProjectState>().notice
    );
    let (mut fresh, _) = editor();
    assert!(open(&mut fresh, &path));
    let target = receiver(&mut fresh);
    let loaded = surface(&fresh, target);
    assert!(loaded.same_authoritative_state(&chunks));
    let raw = fresh
        .world()
        .resource::<Assets<Mesh>>()
        .get(&fresh.world().get::<Mesh3d>(target).unwrap().0)
        .unwrap();
    assert!(live.matches(raw));
    assert!(open(&mut app, &path));
    let target = receiver(&mut app);
    app.world_mut()
        .write_message(crate::SculptEvent::Enter { entity: target });
    app.update();
    assert!(
        app.world()
            .resource::<crate::sculpt_mode::SculptingData>()
            .chunked_mesh
            .as_ref()
            .unwrap()
            .same_authoritative_state(&chunks)
    );
}

/// What a preview shows is not the object: it is not saved, and a new project ends it.
#[cfg(feature = "sculpting")]
#[test]
fn a_rebuild_that_is_only_tried_is_not_saved_and_ends_with_the_project() {
    use crate::sculpt_mode::{SculptChunkDisplay, SculptingData, apply_sculpt_command, preview};
    use pentimento_ipc::{
        SculptCommand, SculptFlowSettings, SculptPreviewCommand, SculptPreviewStage, SculptRebuild,
    };
    let dir = OwnedDirectory::new();
    let path = dir.file("tried");
    let mut app = crate::sculpt_mode::tests::project_sculpt_app();
    app.init_resource::<Assets<Image>>()
        .init_resource::<PaintingResource>()
        .init_resource::<ProjectState>()
        .init_resource::<ProjectionTargets>()
        .add_systems(PostUpdate, preview::follow);
    let mesh = Sphere::new(1.).mesh().uv(48, 32);
    let mesh = app.world_mut().resource_mut::<Assets<Mesh>>().add(mesh);
    let looks = StandardMaterial::default();
    let looks = app
        .world_mut()
        .resource_mut::<Assets<StandardMaterial>>()
        .add(looks);
    let shown = (Mesh3d(mesh), MeshMaterial3d(looks), Transform::default());
    let named = (GlobalTransform::IDENTITY, Name::new("Receiver"));
    let entity = app.world_mut().spawn((shown, named)).id();
    app.world_mut()
        .write_message(crate::SculptEvent::Enter { entity });
    app.update();
    let object = |app: &App| {
        let data = app.world().resource::<SculptingData>();
        data.chunked_mesh.as_ref().unwrap().clone()
    };
    let before = object(&app);
    let settings = SculptFlowSettings {
        faces: 300,
        ..Default::default()
    };
    let rebuild = SculptRebuild::Flow { settings };
    let command = SculptPreviewCommand::Show { rebuild };
    apply_sculpt_command(app.world_mut(), &SculptCommand::Preview { command });
    let started = std::time::Instant::now();
    loop {
        app.update();
        let preview = &app.world().resource::<SculptingData>().preview;
        if preview.as_ref().unwrap().info().stage == SculptPreviewStage::Ready {
            break;
        }
        assert!(started.elapsed().as_secs() < 60);
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    app.world_mut()
        .resource_mut::<Messages<crate::SculptEvent>>()
        .clear();
    assert!(
        save(&mut app, &path),
        "{:?}",
        app.world().resource::<ProjectState>().notice
    );
    let (mut reopened, _) = editor();
    assert!(open(&mut reopened, &path));
    let target = receiver(&mut reopened);
    assert!(surface(&reopened, target).same_authoritative_state(&before));

    let generation = project_generation(app.world());
    assert!(new(&mut app, generation, true));
    app.update();
    let data = app.world().resource::<SculptingData>();
    assert!(data.preview.is_none() && data.chunked_mesh.is_none());
    let mut left = app
        .world_mut()
        .query_filtered::<(), With<SculptChunkDisplay>>();
    assert_eq!(left.iter(app.world()).count(), 0);
}

#[cfg(feature = "sculpting")]
fn sculpt_fixture() -> sculpting::ChunkedMesh {
    let source = Sphere::new(1.).mesh().uv(16, 8);
    let config = sculpting::ChunkConfig {
        min_faces: 1,
        target_faces: 80,
        max_faces: 150,
    };
    let surface = sculpting::SurfaceMesh::from_bevy_mesh(&source.into(), true).unwrap();
    surface.into_chunks(config).unwrap()
}

#[cfg(feature = "sculpting")]
#[test]
fn reopening_sculpts_counts_each_display_and_reuses_temporary_arrays() {
    let (mut app, target) = editor();
    let surface = sculpt_fixture();
    let expected = surface.render_workspace();
    assert!(expected.retained >= crate::surface_cache::size(&surface.to_bevy_mesh()));
    assert!(expected.temporary > 0);
    insert_sculpt(&mut app, target, &surface);
    let mut doc = document(&mut app);
    doc.objects.retain(|o| o.surface.is_some());
    assert_eq!(doc.objects.len(), 1);
    let first = doc.workspace();
    assert!(first.retained >= expected.retained);
    assert!(first.temporary >= expected.temporary);
    doc.objects.push(doc.objects[0].clone());
    let twice = doc.workspace();
    assert_eq!(twice.retained, 2 * first.retained);
    assert_eq!(twice.temporary, first.temporary);
}
/// Give an object a sculpted surface.
#[cfg(feature = "sculpting")]
fn insert_sculpt(app: &mut App, target: Entity, surface: &sculpting::ChunkedMesh) {
    let mesh = surface.to_bevy_mesh();
    let geometry = crate::sculpt_mode::SculptSurface::new(surface.clone(), &mesh);
    let handle = app.world_mut().resource_mut::<Assets<Mesh>>().add(mesh);
    app.world_mut()
        .entity_mut(target)
        .insert((Mesh3d(handle), geometry));
}
/// The sculpted surface of an object whose mesh asset still shows it.
#[cfg(feature = "sculpting")]
fn surface(app: &App, target: Entity) -> sculpting::ChunkedMesh {
    let world = app.world();
    let mesh = &world.get::<Mesh3d>(target).unwrap().0;
    let mesh = world.resource::<Assets<Mesh>>().get(mesh).unwrap();
    let surface = world.get::<crate::sculpt_mode::SculptSurface>(target);
    surface.unwrap().current(mesh).unwrap().clone()
}
#[cfg(feature = "sculpting")]
#[test]
fn sculpt_topology_uv_chunks_and_first_real_history_roundtrip() {
    let dir = OwnedDirectory::new();
    let path = dir.file("sculpt");
    let (mut app, target) = editor();
    let original = sculpt_fixture();
    assert!(original.chunk_count() > 1);
    insert_sculpt(&mut app, target, &original);
    assert!(save(&mut app, &path));
    let (mut reopened, _) = editor();
    assert!(open(&mut reopened, &path));
    let target = receiver(&mut reopened);
    let mut geometry = surface(&reopened, target);
    assert!(geometry.same_authoritative_state(&original));
    let preset = sculpting::BrushPreset {
        radius: 0.75,
        strength: 0.015,
        spacing: 0.,
        autosmooth: 0.,
        ..sculpting::BrushPreset::push()
    };
    let config = sculpting::PipelineConfig {
        tessellation_enabled: false,
        rebalance_after_stroke: false,
        ..default()
    };
    let mut pipeline = sculpting::SculptingPipeline::with_config(preset, config);
    pipeline.reset_history(7, &mut geometry, None).unwrap();
    assert_eq!(pipeline.history_status().undo_strokes, 0);
    let input = |x| sculpting::BrushInput {
        position: Vec3::new(x, 0., 1.),
        normal: Vec3::Z,
        pressure: 1.,
        timestamp_ms: 1,
    };
    pipeline.begin_stroke(7, input(0.));
    assert!(
        pipeline
            .process_input(input(0.01), &mut geometry)
            .rejected
            .is_none()
    );
    assert!(pipeline.end_stroke(&mut geometry).rejected.is_none());
    let after = geometry.clone();
    assert!(!after.same_authoritative_state(&original));
    assert!(pipeline.restore_history(&mut geometry, false).unwrap());
    assert!(geometry.same_authoritative_state(&original));
    assert!(pipeline.restore_history(&mut geometry, true).unwrap());
    assert!(geometry.same_authoritative_state(&after));
    assert!(pipeline.end_stroke(&mut geometry).packets.is_empty());
    let raw = MeshDocument::capture(
        reopened
            .world()
            .resource::<Assets<Mesh>>()
            .get(&reopened.world().get::<Mesh3d>(target).unwrap().0)
            .unwrap(),
    )
    .unwrap();
    let original_target = receiver(&mut app);
    assert!(
        raw.matches(
            app.world()
                .resource::<Assets<Mesh>>()
                .get(&app.world().get::<Mesh3d>(original_target).unwrap().0)
                .unwrap()
        )
    );
}

#[cfg(feature = "sculpting")]
#[test]
fn sculpting_levels_roundtrip_and_objects_without_them_are_saved_as_before() {
    use sculpting::{Filter, LevelChange, Operation};
    let dir = OwnedDirectory::new();
    let (mut app, target) = editor();
    let plain = sculpt_fixture();
    let written = serde_json::to_string(&plain.data()).unwrap();
    assert!(!written.contains("levels"));

    let mut layered = plain;
    for operation in [
        Operation::Level(LevelChange::Add),
        Operation::Level(LevelChange::Add),
        Operation::Filter {
            filter: Filter::Noise,
            amount: 0.5,
        },
        Operation::Level(LevelChange::Go(1)),
    ] {
        layered = operation.apply(&layered).unwrap();
    }
    insert_sculpt(&mut app, target, &layered);
    let path = dir.file("levels");
    assert!(save(&mut app, &path));
    let (mut reopened, _) = editor();
    assert!(open(&mut reopened, &path));
    let target = receiver(&mut reopened);
    let read = surface(&reopened, target);
    assert!(read.same_authoritative_state(&layered));
    assert_eq!((read.level(), read.level_count()), (1, 3));
    let top = Operation::Level(LevelChange::Go(2));
    let [read, kept] = [&read, &layered].map(|mesh| top.apply(mesh).unwrap());
    assert!(read.same_authoritative_state(&kept));
}

#[cfg(feature = "sculpting")]
#[test]
fn malformed_chunk_references_and_geometric_degeneracy_never_replace_document() {
    let dir = OwnedDirectory::new();
    let path = dir.file("bad-sculpt");
    let (mut app, target) = editor();
    let original = sculpt_fixture();
    insert_sculpt(&mut app, target, &original);
    let doc = document(&mut app);
    let pristine = text(&doc);
    for kind in 0..5 {
        let mut value: serde_json::Value = serde_json::from_slice(&pristine).unwrap();
        let object = value["objects"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|o| !o["surface"].is_null())
            .unwrap();
        let sculpt = &mut object["surface"];
        match kind {
            0 => sculpt["triangles"][0][1] = u32::MAX.into(),
            1 => sculpt["next_chunk_id"] = 0.into(),
            2 => sculpt["positions"][0] = sculpt["positions"][1].clone(),
            3 => sculpt["seams"][0][2] = u32::MAX.into(),
            _ => object["mesh"] = serde_json::json!({"positions": [], "indices": "None"}),
        }
        std::fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
        let assets = counts(&app);
        assert!(!open(&mut app, &path));
        assert_eq!(counts(&app), assets);
        assert_eq!(text(&document(&mut app)), pristine);
    }
}

fn new(app: &mut App, generation: u64, confirmed: bool) -> bool {
    command(
        app,
        ProjectCommand::New {
            expected_generation: generation.to_string(),
            confirm_discard: confirmed,
        },
    )
}

#[test]
fn new_cancel_stale_pending_and_active_refusal_preserve_owned_document_and_history() {
    let dir = OwnedDirectory::new();
    let path = dir.file("old");
    let (mut app, _) = editor();
    {
        let mut p = app.world_mut().resource_mut::<PaintingResource>();
        let p = p.get_pipeline_mut(0).unwrap();
        p.begin_stroke(0, 91, 0);
        p.stroke_to(1., 1., 1.);
        p.end_stroke();
        p.set_color([0., 1., 0., 1.]);
        p.begin_stroke(0, 92, 0);
        p.stroke_to(1., 1., 1.);
        p.end_stroke();
        assert!(p.undo());
        assert!(p.can_undo() && p.can_redo());
    }
    assert!(save(&mut app, &path));
    let before = text(&document(&mut app));
    let assets = counts(&app);
    let bytes = read(&path);
    let owned = app.world().resource::<ProjectState>().owned;
    assert!(owned.is_some());
    for (generation, confirmed) in [(0, false), (1, true)] {
        assert!(!new(&mut app, generation, confirmed));
        assert_eq!(text(&document(&mut app)), before);
        assert_eq!(counts(&app), assets);
        assert_eq!(app.world().resource::<ProjectState>().owned, owned);
    }
    app.add_message::<crate::CanvasPlaneEvent>();
    app.world_mut()
        .write_message(crate::CanvasPlaneEvent::CreateInFrontOfCamera {
            width: 2,
            height: 2,
        });
    assert!(!new(&mut app, 0, true));
    clear_messages::<crate::CanvasPlaneEvent>(app.world_mut());
    let window = app.world_mut().spawn_empty().id();
    app.init_resource::<crate::FrontendScenePointerInput>();
    app.world_mut()
        .resource_mut::<crate::FrontendScenePointerInput>()
        .publish(
            window,
            vec![bevy::window::WindowEvent::MouseButtonInput(
                bevy::input::mouse::MouseButtonInput {
                    window,
                    button: MouseButton::Left,
                    state: bevy::input::ButtonState::Pressed,
                },
            )],
        );
    assert!(!new(&mut app, 0, true));
    app.world_mut()
        .resource_mut::<crate::FrontendScenePointerInput>()
        .clear();
    app.world_mut()
        .resource_mut::<PaintingResource>()
        .get_pipeline_mut(0)
        .unwrap()
        .begin_stroke(0, 92, 0);
    assert!(!new(&mut app, 0, true));
    assert!(
        app.world()
            .resource::<PaintingResource>()
            .get_pipeline(0)
            .unwrap()
            .is_stroking()
    );
    app.world_mut()
        .resource_mut::<PaintingResource>()
        .get_pipeline_mut(0)
        .unwrap()
        .cancel_stroke();
    assert_eq!(text(&document(&mut app)), before);
    assert!(
        app.world()
            .resource::<PaintingResource>()
            .get_pipeline(0)
            .unwrap()
            .can_undo()
    );
    assert_eq!(
        app.world().resource::<ProjectState>().path.as_ref(),
        Some(&path)
    );
    assert!(
        app.world()
            .resource::<PaintingResource>()
            .get_pipeline(0)
            .unwrap()
            .can_redo()
    );
    assert_eq!(read(&path), bytes);
    assert_eq!(project_generation(app.world()), 0);
}

#[test]
fn confirmed_new_resets_owner_defaults_history_and_identities_and_save_as_works() {
    let dir = OwnedDirectory::new();
    let old = dir.file("old");
    let fresh = dir.file("fresh");
    let (mut app, _) = editor();
    {
        let mut p = app.world_mut().resource_mut::<PaintingResource>();
        let p = p.get_pipeline_mut(0).unwrap();
        p.begin_stroke(0, 9, 0);
        p.stroke_to(1., 1., 1.);
        p.end_stroke();
        assert!(p.can_undo());
    }
    let camera = app
        .world_mut()
        .query_filtered::<Entity, With<crate::MainCamera>>()
        .single(app.world())
        .unwrap();
    app.world_mut()
        .entity_mut(camera)
        .insert(crate::OrbitCamera {
            distance: 37.,
            ..default()
        });
    app.init_resource::<crate::SceneLighting>()
        .init_resource::<crate::SceneAmbientOcclusion>();
    assert!(save(&mut app, &old));
    let bytes = read(&old);
    // A blocked external file owner must not prevent starting a separate document.
    app.world_mut().resource_mut::<ProjectState>().blocked = true;
    assert!(new(&mut app, 0, true));
    assert_eq!(project_generation(app.world()), 1);
    let state = app.world().resource::<ProjectState>();
    assert!(state.path.is_none() && state.owned.is_none() && !state.blocked);
    assert!(document_entities(app.world_mut()).is_empty());
    assert_eq!(
        app.world()
            .get::<crate::OrbitCamera>(camera)
            .unwrap()
            .distance,
        crate::OrbitCamera::default().distance
    );
    let doc = document(&mut app);
    assert!(doc.objects.is_empty());
    assert_eq!(
        (
            doc.next_object_id,
            doc.next_plane_id,
            doc.next_mesh_id,
            doc.next_stroke_id,
            doc.object_counter
        ),
        (1, 0, 0, 0, 0)
    );
    assert!(
        app.world()
            .resource::<PaintingResource>()
            .get_pipeline(0)
            .is_none()
    );
    let messages = &app.world().resource::<OutboundUiMessages>().messages;
    assert!(messages.iter().any(|m| matches!(
        m,
        BevyToUi::PaintBrushStateChanged {
            can_undo: false,
            can_redo: false,
            ..
        }
    )));
    #[cfg(feature = "sculpting")]
    assert!(messages.iter().any(|m| matches!(
        m,
        BevyToUi::SculptHistoryChanged {
            undo_strokes: 0,
            redo_strokes: 0,
            active: false,
            ..
        }
    )));
    assert!(!new(&mut app, 0, true)); // an old still-open confirmation cannot replace again
    assert!(save(&mut app, &fresh));
    assert_eq!(read(&old), bytes);
    assert!(read_project(&fresh).unwrap().0.objects.is_empty());
    assert!(open(&mut app, &fresh));
    assert_eq!(project_generation(app.world()), 2);
}

#[test]
fn new_preflight_failure_keeps_document_owner_generation_and_assets() {
    let (mut app, _) = editor();
    let before = text(&document(&mut app));
    let assets = app.world_mut().remove_resource::<Assets<Image>>().unwrap();
    assert!(!new(&mut app, 0, true));
    assert_eq!(project_generation(app.world()), 0);
    app.world_mut().insert_resource(assets);
    assert_eq!(text(&document(&mut app)), before);
}

#[cfg(feature = "sculpting")]
#[test]
fn new_cancel_preserves_genuine_sculpt_redo_and_confirmed_new_releases_geometry_and_history() {
    let (mut app, target) = editor();
    let mut geometry = sculpt_fixture();
    let original = geometry.clone();
    let mut pipeline = sculpting::SculptingPipeline::with_config(
        sculpting::BrushPreset {
            radius: 0.75,
            strength: 0.015,
            spacing: 0.,
            autosmooth: 0.,
            ..sculpting::BrushPreset::push()
        },
        sculpting::PipelineConfig {
            tessellation_enabled: false,
            rebalance_after_stroke: false,
            ..default()
        },
    );
    pipeline.reset_history(7, &mut geometry, None).unwrap();
    let input = |x| sculpting::BrushInput {
        position: Vec3::new(x, 0., 1.),
        normal: Vec3::Z,
        pressure: 1.,
        timestamp_ms: 1,
    };
    pipeline.begin_stroke(7, input(0.));
    assert!(
        pipeline
            .process_input(input(0.01), &mut geometry)
            .rejected
            .is_none()
    );
    assert!(pipeline.end_stroke(&mut geometry).rejected.is_none());
    assert_eq!(pipeline.history_status().undo_strokes, 1);
    assert!(pipeline.restore_history(&mut geometry, false).unwrap());
    assert_eq!(pipeline.history_status().redo_strokes, 1);
    assert!(geometry.same_authoritative_state(&original));
    insert_sculpt(&mut app, target, &geometry);
    let chunk = app
        .world_mut()
        .spawn((ChildOf(target), crate::sculpt_mode::SculptChunkDisplay))
        .id();
    *app.world_mut()
        .resource_mut::<crate::sculpt_mode::SculptingData>() = crate::sculpt_mode::SculptingData {
        chunked_mesh: Some(geometry),
        pipeline: Some(pipeline),
        ..default()
    };
    assert!(!new(&mut app, 0, false));
    let sculpt = app.world().resource::<crate::sculpt_mode::SculptingData>();
    assert_eq!(
        sculpt
            .pipeline
            .as_ref()
            .unwrap()
            .history_status()
            .redo_strokes,
        1
    );
    assert!(
        sculpt
            .chunked_mesh
            .as_ref()
            .unwrap()
            .same_authoritative_state(&original)
    );
    assert!(new(&mut app, 0, true));
    let sculpt = app.world().resource::<crate::sculpt_mode::SculptingData>();
    assert!(sculpt.pipeline.is_none() && sculpt.chunked_mesh.is_none());
    assert!(app.world().get_entity(chunk).is_err() && app.world().get_entity(target).is_err());
}

/// Versions 1 to 3 were written by earlier builds. These files are from the build
/// before the container was introduced.
#[cfg(feature = "sculpting")]
#[test]
fn sculpt_projects_of_earlier_versions_open_and_save_in_the_current_format() {
    let dir = OwnedDirectory::new();
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data");
    for name in ["sculpt-sphere-v2", "sculpt-cube-v2"] {
        let old = fixtures.join(format!("{name}.pentimento.json"));
        let (project, _) = read_project(&old).unwrap();
        assert_eq!(project.document.version, 2);
        let object = project.objects.iter().find(|o| o.sculpt.is_some()).unwrap();
        let sculpt = object.sculpt.as_ref().unwrap();
        let sculpt = sculpt.current(&object.mesh).unwrap();
        sculpting::validate_sculpt_surface(sculpt).unwrap();

        // An open file is not overwritten in place: opening leaves it as it was.
        let copy = dir.0.join(format!("{name}.pentimento.json"));
        std::fs::copy(&old, &copy).unwrap();
        let (mut app, _) = editor();
        assert!(open(&mut app, &copy));
        assert_eq!(read(&copy), read(&old));
        let before = text(&document(&mut app));
        assert!(save(&mut app, &copy));
        let (mut again, _) = editor();
        assert!(open(&mut again, &copy));
        assert_eq!(text(&document(&mut again)), before);
        let (project, _) = read_project(&copy).unwrap();
        assert_eq!(project.document.version, RECIPES - 1);
        let saved = project.objects.iter().find_map(|o| o.sculpt.as_ref());
        let saved = saved
            .unwrap()
            .current(&project_mesh(&project))
            .unwrap()
            .clone();
        assert!(saved.same_authoritative_state(sculpt));
    }
}
#[cfg(feature = "sculpting")]
fn project_mesh(project: &PreparedProject) -> Mesh {
    let sculpted = project.objects.iter().find(|o| o.sculpt.is_some());
    sculpted.unwrap().mesh.clone()
}

/// Large projects are written and read by a thread of their own.
#[test]
fn a_large_project_saves_and_opens_in_the_background() {
    let dir = OwnedDirectory::new();
    let path = dir.file("large");
    let (mut app, target) = editor();
    let source = Mesh::from(Plane3d::default().mesh().size(2., 2.).subdivisions(1100));
    let vertices = source.count_vertices();
    assert!(vertices > QUICK_ELEMENTS);
    let handle = app.world_mut().resource_mut::<Assets<Mesh>>().add(source);
    app.world_mut().entity_mut(target).insert(Mesh3d(handle));
    let path_text = path.to_string_lossy().into_owned();
    let finished = |app: &App| {
        let messages = &app.world().resource::<OutboundUiMessages>().messages;
        messages.iter().find_map(|m| match m {
            BevyToUi::ProjectOperationFinished {
                operation, success, ..
            } => Some((operation.clone(), *success)),
            _ => None,
        })
    };
    let run = |app: &mut App, command: ProjectCommand, operation: &str| {
        app.world_mut().resource_mut::<OutboundUiMessages>().drain();
        dispatch(app.world_mut(), &command);
        assert_eq!(finished(app), None, "the editor does not wait");
        assert!(
            app.world()
                .resource::<OutboundUiMessages>()
                .messages
                .iter()
                .any(|m| matches!(
                    m,
                    BevyToUi::ProjectStateChanged {
                        active: true,
                        notice: Some(_),
                        ..
                    }
                ))
        );
        // Nothing else may touch project files meanwhile.
        let other = ProjectCommand::Save {
            path: path_text.clone(),
        };
        dispatch(app.world_mut(), &other);
        assert_eq!(finished(app), Some(("Save".into(), false)));
        app.world_mut().resource_mut::<OutboundUiMessages>().drain();
        let started = std::time::Instant::now();
        while finished(app).is_none() {
            assert!(started.elapsed().as_secs() < 100);
            std::thread::sleep(std::time::Duration::from_millis(5));
            finish_project_operation(app.world_mut());
        }
        assert_eq!(finished(app), Some((operation.into(), true)));
    };
    let save = ProjectCommand::Save {
        path: path_text.clone(),
    };
    run(&mut app, save, "Save");
    let (mut reopened, _) = editor();
    let command = ProjectCommand::Open {
        path: path_text.clone(),
    };
    if std::fs::metadata(&path).unwrap().len() > QUICK_BYTES {
        run(&mut reopened, command, "Open");
    } else {
        dispatch(reopened.world_mut(), &command);
    }
    let target = receiver(&mut reopened);
    let mesh = &reopened.world().get::<Mesh3d>(target).unwrap().0;
    let mesh = reopened.world().resource::<Assets<Mesh>>().get(mesh);
    assert_eq!(mesh.unwrap().count_vertices(), vertices);
}

/// `BENCH_FACES` sets the size. Prints milliseconds.
#[cfg(feature = "sculpting")]
#[test]
#[ignore = "manual CPU benchmark; run with --release --ignored --nocapture"]
fn benchmark_large_sculpt_file() {
    fn timed<T>(name: &str, work: impl FnOnce() -> T) -> T {
        let started = std::time::Instant::now();
        let result = work();
        println!("{name:<24}{:>8}", started.elapsed().as_millis());
        result
    }
    let faces = std::env::var("BENCH_FACES").ok();
    let faces: f32 = faces.and_then(|n| n.parse().ok()).unwrap_or(5e6);
    let rings = (faces / 4.).sqrt() as u32;
    let dir = OwnedDirectory::new();
    let path = dir.file("large");
    let (mut app, target) = editor();
    let source = Sphere::new(1.).mesh().uv(rings * 2, rings);
    let sphere = sculpting::ChunkedMesh::from_bevy_mesh(&source).unwrap();
    drop(source);
    println!("{} faces", sphere.total_face_count());
    let mesh = timed("leave: join", || sphere.to_bevy_mesh());
    let geometry = timed("leave: fingerprint", || {
        crate::sculpt_mode::SculptSurface::new(sphere.clone(), &mesh)
    });
    let handle = app.world_mut().resource_mut::<Assets<Mesh>>().add(mesh);
    let components = (Mesh3d(handle), geometry);
    app.world_mut().entity_mut(target).insert(components);
    let (document, _) = timed("save: capture", || capture(app.world_mut()).unwrap());
    drop(document);
    assert!(timed("save: whole", || save(&mut app, &path)));
    let bytes = std::fs::metadata(&path).unwrap().len();
    println!("{:<24}{:>8} MiB", "file", bytes >> 20);
    let (mut fresh, _) = editor();
    assert!(timed("open: whole", || open(&mut fresh, &path)));
    let target = receiver(&mut fresh);
    assert!(surface(&fresh, target).same_authoritative_state(&sphere));
    let ray = Ray3d::new(Vec3::new(0.1, 0.2, 5.), Dir3::NEG_Z);
    timed("pick 1000 times", || {
        for _ in 0..1000 {
            let hit = crate::sculpt_picking::pick(&ray, &sphere, None, &GlobalTransform::IDENTITY);
            assert!(hit.is_some());
        }
    });
}

#[test]
fn background_save_acknowledges_only_its_captured_revision() {
    let dir = OwnedDirectory::new();
    let path = dir.file("saved");
    let (mut app, target) = editor();
    let world = app.world_mut();
    let (snapshot, assigned) = capture(world).unwrap();
    let revision = project_revision(world).unwrap();
    let destination = path.clone();
    run_in_background(world, "Save", "Saving", move || Finished::Saved {
        file: write_project(&snapshot, &destination, None).map(|file| (file, revision)),
        path: destination,
        assigned,
        next_object_id: snapshot.next_object_id,
        in_background: true,
    })
    .unwrap();
    let original = *world.get::<Transform>(target).unwrap();
    world.get_mut::<Transform>(target).unwrap().translation.x += 7.;
    wait_for_project_operation(world);
    let state = world.resource::<ProjectState>();
    assert_eq!(state.saved_revision(), Some(revision));
    assert!(state.notice.as_ref().unwrap().contains("unsaved"));
    assert!(project_has_unsaved_changes(world).unwrap());
    *world.get_mut::<Transform>(target).unwrap() = original;
    assert!(!project_has_unsaved_changes(world).unwrap());
    assert_eq!(
        project_file_as_json(&path).unwrap(),
        serde_json::to_value(document(&mut app)).unwrap()
    );
}

#[test]
fn background_open_does_not_erase_an_edit_made_during_read() {
    let dir = OwnedDirectory::new();
    let path = dir.file("read");
    let (mut app, target) = editor();
    assert!(save(&mut app, &path));
    let world = app.world_mut();
    let replacing = Some(project_revision(world));
    run_in_background(world, "Open", "Opening", move || Finished::Opened {
        project: read_project(&path).map(|(project, file)| (Box::new(project), file)),
        path,
        replacing,
    })
    .unwrap();
    world.get_mut::<Transform>(target).unwrap().translation.x = 51.;
    wait_for_project_operation(world);
    assert_eq!(world.get::<Transform>(target).unwrap().translation.x, 51.);
    assert!(
        world
            .resource::<ProjectState>()
            .notice
            .as_ref()
            .unwrap()
            .contains("changed while opening")
    );
    assert!(project_has_unsaved_changes(world).unwrap());
}

#[test]
fn dropping_the_project_owner_finishes_a_pending_write() {
    let dir = OwnedDirectory::new();
    let path = dir.file("exit");
    let (mut app, _) = editor();
    let world = app.world_mut();
    let (snapshot, assigned) = capture(world).unwrap();
    let revision = project_revision(world).unwrap();
    let destination = path.clone();
    run_in_background(world, "Save", "Saving", move || Finished::Saved {
        file: write_project(&snapshot, &destination, None).map(|file| (file, revision)),
        path: destination,
        assigned,
        next_object_id: snapshot.next_object_id,
        in_background: true,
    })
    .unwrap();
    drop(app);
    assert!(read_project(&path).is_ok());
}

#[test]
fn host_snapshot_acknowledgments_cannot_clear_new_edits_or_a_new_generation() {
    let (mut app, target) = editor();
    let world = app.world_mut();
    let (bytes, captured) = project_snapshot(world).unwrap();
    assert_eq!(captured, project_revision(world).unwrap());
    world.get_mut::<Transform>(target).unwrap().translation.x += 1.;
    world
        .resource_mut::<ProjectState>()
        .acknowledge_save(captured)
        .unwrap();
    assert!(project_has_unsaved_changes(world).unwrap());
    let (_, edited) = project_snapshot(world).unwrap();
    world
        .resource_mut::<ProjectState>()
        .acknowledge_save(edited)
        .unwrap();
    assert!(!project_has_unsaved_changes(world).unwrap());
    open_project_bytes(world, bytes).unwrap();
    let new = project_revision(world).unwrap();
    assert_ne!(new.generation(), captured.generation());
    assert_eq!(new.content_id(), captured.content_id());
    let mut owner = world.resource_mut::<ProjectState>();
    assert!(owner.acknowledge_save(edited).is_err());
    assert_eq!(owner.saved_revision(), Some(new));
    owner.mark_recovered();
    assert!(project_has_unsaved_changes(world).unwrap());
}

#[test]
fn host_owned_project_bytes_interoperate_with_disk_and_reject_damage() {
    let dir = OwnedDirectory::new();
    let path = dir.file("portable");
    let (mut source, _) = editor();
    let bytes = project_bytes(source.world_mut()).unwrap();
    let original = text(&document(&mut source));
    std::fs::write(&path, &bytes).unwrap();
    let (mut desktop, _) = editor();
    assert!(open(&mut desktop, &path));
    assert_eq!(text(&document(&mut desktop)), original);
    assert!(save(&mut desktop, &path));
    let saved = std::fs::read(&path).unwrap();
    let (mut host, _) = editor();
    open_project_bytes(host.world_mut(), saved).unwrap();
    assert_eq!(text(&document(&mut host)), original);
    assert!(host.world().resource::<ProjectState>().path.is_none());
    let before = project_revision(host.world_mut()).unwrap();
    assert!(open_project_bytes(host.world_mut(), bytes[..bytes.len() - 1].to_vec()).is_err());
    assert_eq!(before, project_revision(host.world_mut()).unwrap());
}

#[test]
fn a_display_component_cannot_dirty_a_project_or_renumber_unsaved_objects() {
    #[derive(Component)]
    struct Overlay;
    let (mut app, original) = editor();
    let world = app.world_mut();
    let handle = world.get::<Mesh3d>(original).unwrap().clone();
    let material = world
        .get::<MeshMaterial3d<StandardMaterial>>(original)
        .unwrap()
        .clone();
    let first = world
        .spawn((
            Name::new("First"),
            handle.clone(),
            material.clone(),
            Transform::default(),
        ))
        .id();
    world.spawn((Name::new("Second"), handle, material, Transform::default()));
    let before = project_revision(world).unwrap();
    let (_, ids) = capture(world).unwrap();
    world.entity_mut(first).insert(Overlay);
    assert_eq!(ids, capture(world).unwrap().1);
    assert_eq!(before, project_revision(world).unwrap());
    world.entity_mut(first).remove::<Overlay>();
    assert_eq!(before, project_revision(world).unwrap());
    world.get_mut::<Transform>(first).unwrap().translation.x = 0.5;
    assert_ne!(before, project_revision(world).unwrap());
}

#[test]
fn looking_around_and_choosing_a_brush_are_no_edits() {
    let (mut app, target) = editor();
    let world = app.world_mut();
    let first = begin_project(world).unwrap();
    assert!(!project_has_unsaved_changes(world).unwrap());
    let camera = world.query_filtered::<Entity, With<crate::MainCamera>>();
    let camera = { camera }.iter(world).next();
    let camera = camera.unwrap_or_else(|| {
        let parts = (crate::MainCamera, crate::OrbitCamera::default());
        world.spawn(parts).id()
    });
    world.entity_mut(camera).insert(crate::OrbitCamera {
        yaw: 1.25,
        distance: 7.,
        ..default()
    });
    world.resource_mut::<PaintingResource>().brush_color = [0.1, 0.2, 0.3, 1.];
    assert_eq!(project_revision(world).unwrap(), first);
    assert!(!project_has_unsaved_changes(world).unwrap());
    // They are still part of what a save writes.
    let (saved, _) = capture(world).unwrap();
    assert_eq!(saved.view.unwrap().yaw, 1.25);
    assert_eq!(saved.brush.color, [0.1, 0.2, 0.3, 1.]);
    world.get_mut::<Transform>(target).unwrap().translation.x += 1.;
    assert!(project_has_unsaved_changes(world).unwrap());
    // Only the scene as it was at first is taken for unchanged.
    assert_ne!(begin_project(world), Some(first));
    assert!(project_has_unsaved_changes(world).unwrap());
}
