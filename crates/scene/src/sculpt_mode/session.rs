//! Entering and leaving sculpt mode, strokes and history.

use super::brush::{configure_brush, configure_detail, configured_sculpt_preset};
use super::guides::{GuideSession, SculptGuides};
use super::input::{sampled_radius, stroke_modifiers};
use super::passage::{Opened, Passage, Written};
use super::{BrushAdjustMode, SculptEvent, SculptState, SculptingData};
use crate::OutboundUiMessages;
use crate::background::discard;
use crate::camera::MainCamera;
use crate::edit_mode::EditModeState;
use crate::sculpt_picking::{PointerView, StrokeTrace};
use bevy::math::Affine3A;
use bevy::prelude::*;
use pentimento_ipc::{BevyToUi, EditMode};
use sculpting::{BrushInput, ChunkedMesh, SculptingPipeline};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

/// The sculpted surface behind an object's mesh asset. It keeps what the asset
/// cannot hold, and saves rebuilding it when sculpting continues.
#[derive(Component, Clone)]
pub(crate) struct SculptSurface {
    mesh: ChunkedMesh,
    /// Contents of the asset made from `mesh`.
    asset: u64,
    /// The asset was just written from `mesh`, and that change is still to be
    /// announced.
    announced: bool,
}

impl SculptSurface {
    /// `asset` is what identifies the joined mesh of `mesh`, which is written now.
    fn written(mesh: ChunkedMesh, asset: u64) -> Self {
        Self {
            mesh,
            asset,
            announced: false,
        }
    }

    /// `asset` must be the joined mesh of `mesh`.
    pub fn new(mesh: ChunkedMesh, asset: &Mesh) -> Self {
        let asset = crate::surface_cache::fingerprint(asset);
        Self {
            mesh,
            asset,
            announced: true,
        }
    }

    pub fn mesh(&self) -> &ChunkedMesh {
        &self.mesh
    }

    /// The surface, unless something else changed the asset since.
    pub fn current(&self, asset: &Mesh) -> Option<&ChunkedMesh> {
        (crate::surface_cache::fingerprint(asset) == self.asset).then_some(&self.mesh)
    }
}

/// Drop the surfaces of objects whose mesh asset was changed by something else.
pub(super) fn drop_outdated_surfaces(
    mut events: MessageReader<AssetEvent<Mesh>>,
    meshes: Res<Assets<Mesh>>,
    mut surfaces: Query<(Entity, &Mesh3d, &mut SculptSurface)>,
    mut commands: Commands,
    mut outbound: ResMut<OutboundUiMessages>,
) {
    for event in events.read() {
        let AssetEvent::Modified { id } = event else {
            continue;
        };
        for (entity, handle, mut surface) in &mut surfaces {
            if handle.0.id() != *id || !std::mem::replace(&mut surface.announced, true) {
                continue;
            }
            let asset = meshes.get(*id);
            if asset.is_none_or(|asset| surface.current(asset).is_none()) {
                commands.entity(entity).remove::<SculptSurface>();
                if surface.mesh.level_count() > 1 {
                    outbound.send(BevyToUi::Error {
                        code: "sculpt_levels_removed".into(),
                        message: "Editing the mesh removed the sculpting levels of this object. \
                                  It keeps its present shape."
                            .into(),
                    });
                }
            }
        }
    }
}

/// Faces from which on it takes long to free the memory of a mesh.
const LARGE: usize = 200_000;

/// How close the pointer has to come to a guide to remove it.
const ERASER_PIXELS: f32 = 12.0;

/// The surface of a mesh that was not sculpted before.
pub(super) fn read(asset: &Mesh) -> Result<ChunkedMesh, String> {
    ChunkedMesh::from_bevy_mesh(asset).map_err(|error| format!("Cannot sculpt this mesh: {error}"))
}

/// Tell the user that an object cannot be sculpted.
pub(super) fn refuse_target(world: &mut World, message: String) {
    warn!("{message}");
    if let Some(mut outbound) = world.get_resource_mut::<OutboundUiMessages>() {
        outbound.send(BevyToUi::Error {
            code: "sculpt_target_unavailable".into(),
            message,
        });
    }
}

/// Prepare sculpting of an object without changing anything. `opened` is what was read
/// of it already.
fn open_session(
    entity: Entity,
    handle: &Mesh3d,
    transform: &GlobalTransform,
    saved: Option<&SculptSurface>,
    meshes: &Assets<Mesh>,
    state: &SculptState,
    opened: Option<Opened>,
) -> Result<SculptingData, String> {
    let started = Instant::now();
    let asset = meshes
        .get(&handle.0)
        .ok_or("The sculpt target mesh is not loaded.")?;
    let affine = transform.affine();
    if !affine.is_finite() || affine.matrix3.determinant().abs() < 1e-10 {
        return Err("The sculpt target has a non-invertible transform.".into());
    }
    let mesh_id = entity.index().index();
    let (mesh, mut pipeline, published, first) = match opened {
        Some(opened) => {
            let Opened {
                mesh,
                pipeline,
                published,
                first,
                ..
            } = opened;
            (mesh, pipeline, published, Some(first))
        }
        None => {
            let published = saved.and_then(|saved| saved.current(asset)).cloned();
            let mut mesh = match &published {
                Some(mesh) => mesh.clone(),
                None => read(asset)?,
            };
            let mut pipeline = SculptingPipeline::new(configured_sculpt_preset(state));
            // Both sources above validated the surface.
            pipeline.start_history(mesh_id, &mut mesh, None);
            (mesh, pipeline, published, None)
        }
    };
    // The selected tool and its settings survive leaving sculpt mode.
    configure_brush(state, &mut pipeline);
    configure_detail(state, &mut pipeline);
    info!(
        "Sculpt session opened: faces={}, chunks={}, reused={}, elapsed_ms={}",
        mesh.total_face_count(),
        mesh.chunk_count(),
        published.is_some(),
        started.elapsed().as_millis()
    );
    Ok(SculptingData {
        #[cfg(feature = "mesh_painting")]
        layouts: super::layout::Layouts::starting_with(mesh.uv_layout),
        #[cfg(feature = "mesh_painting")]
        height: super::height::SculptHeight::starting_with(
            mesh.uv_layout,
            first.as_ref().and_then(|first| first.moving.clone()),
        ),
        displacement: first.as_ref().and_then(|first| first.displacement.clone()),
        first,
        chunked_mesh: Some(mesh),
        pipeline: Some(pipeline),
        original_mesh_handle: Some(handle.0.clone()),
        mesh_id,
        inverse_transform: Some(affine.inverse()),
        model_matrix: Some(transform.to_matrix()),
        published,
        ..Default::default()
    })
}

/// Write the surface of a finished session to the mesh asset of its object. `written`
/// holds what was made for that already.
fn publish_session(
    mut session: SculptingData,
    target: Option<Entity>,
    written: Option<Written>,
    meshes: &mut Assets<Mesh>,
    commands: &mut Commands,
) {
    let mesh = session.chunked_mesh.take();
    let (Some(mesh), Some(handle)) = (mesh, session.original_mesh_handle.take()) else {
        return;
    };
    let unchanged = session.published.as_ref();
    let unchanged = unchanged.is_some_and(|known| known.same_authoritative_state(&mesh));
    if written.is_some() {
        // The history of a large object takes long to free.
        discard(session);
    }
    if unchanged {
        return;
    }
    let started = Instant::now();
    let Some(mut asset) = meshes.get_mut(&handle) else {
        return;
    };
    let (joined, contents) = written
        .and_then(|written| written.of(&mesh))
        .unwrap_or_else(|| {
            let joined = mesh.to_bevy_mesh();
            let contents = crate::surface_cache::fingerprint(&joined);
            (joined, contents)
        });
    let before = std::mem::replace(&mut *asset, joined);
    if mesh.total_face_count() > LARGE {
        discard(before);
    }
    info!(
        "Joined {} sculpted chunks with {} faces, elapsed_ms={}",
        mesh.chunk_count(),
        mesh.total_face_count(),
        started.elapsed().as_millis()
    );
    if let Some(target) = target {
        let surface = SculptSurface::written(mesh, contents);
        commands.entity(target).try_insert(surface);
    }
}

/// End the open stroke, if any. A stroke that fails its last checks is rolled back.
fn finish_stroke(
    state: &mut SculptState,
    data: &mut SculptingData,
    outbound: &mut OutboundUiMessages,
) {
    let stroke_id = state.current_stroke_id.take();
    let (Some(pipeline), Some(mesh)) = (&mut data.pipeline, &mut data.chunked_mesh) else {
        return;
    };
    data.guides.finish(mesh, state.symmetry);
    if !pipeline.is_stroke_active() {
        return;
    }
    let started = Instant::now();
    let result = pipeline.end_stroke(mesh);
    let outcome = if result.rejected.is_some() {
        "rejected"
    } else if result.packets.is_empty() {
        "no_change"
    } else {
        "accepted"
    };
    if let Some(stroke_id) = stroke_id {
        info!(
            "Sculpt stroke completed: id={}, outcome={}, faces={}, elapsed_us={}",
            stroke_id,
            outcome,
            mesh.total_face_count(),
            started.elapsed().as_micros()
        );
    }
    if let Some(error) = &result.rejected {
        outbound.send(BevyToUi::Error {
            code: "sculpt_stroke_rejected".into(),
            message: format!("Sculpt stroke was rolled back: {error}"),
        });
    }
    if result.chunks_split > 0 || result.chunks_merged > 0 {
        info!(
            "Rebalanced: {} chunks split, {} chunks merged",
            result.chunks_split, result.chunks_merged
        );
    }
}

/// The same for a mode that is about to end.
pub(super) fn finish_last_stroke(world: &mut World) {
    let finish = |mut state: ResMut<SculptState>,
                  mut data: ResMut<SculptingData>,
                  mut outbound: ResMut<OutboundUiMessages>| {
        finish_stroke(&mut state, &mut data, &mut outbound);
    };
    if let Err(error) = world.run_system_cached(finish) {
        warn!("The last stroke could not be finished: {error}");
    }
}

/// Convert a surface sample to the mesh-local space of the pipeline.
fn local_input(data: &SculptingData, world_pos: Vec3, normal: Vec3, pressure: f32) -> BrushInput {
    let model = data.model_matrix.map(Affine3A::from_mat4);
    BrushInput {
        position: data
            .inverse_transform
            .map_or(world_pos, |inverse| inverse.transform_point3(world_pos)),
        // Normals return through the transpose of the forward transform.
        normal: model
            .and_then(|model| (model.matrix3.transpose() * normal).try_normalize())
            .unwrap_or(normal),
        pressure,
        timestamp_ms: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_millis() as u64),
    }
}

/// The pointer returned to the surface: do not work or draw the gap before.
fn lift_stroke(data: &mut SculptingData, position: Vec3) {
    data.guides.lift();
    if let Some(pipeline) = &mut data.pipeline {
        pipeline.lift_stroke_to(position);
    }
}

/// Run one sample of the active stroke through the pipeline. A rejected stroke is
/// rolled back, reported and closed.
fn apply_stroke_input(
    input: BrushInput,
    state: &mut SculptState,
    data: &mut SculptingData,
    outbound: &mut OutboundUiMessages,
) {
    if data.guides.extend(input, state.guide_reach) {
        return;
    }
    let (Some(pipeline), Some(mesh)) = (&mut data.pipeline, &mut data.chunked_mesh) else {
        return;
    };
    let started = Instant::now();
    let result = pipeline.process_input(input, mesh);
    if std::env::var_os("PENTIMENTO_NATIVE_DIAGNOSTICS").is_some() {
        info!(
            "Sculpt input processed: id={}, vertices_modified={}, faces={}, elapsed_us={}, rejected={}",
            state.current_stroke_id.unwrap_or(u64::MAX),
            result.vertices_modified,
            mesh.total_face_count(),
            started.elapsed().as_micros(),
            result.rejected.is_some()
        );
    }
    if let Some(error) = result.rejected {
        outbound.send(BevyToUi::Error {
            code: "sculpt_stroke_rejected".into(),
            message: format!("Sculpt stroke was rolled back: {error}"),
        });
        pipeline.cancel_stroke(mesh);
        if let Some(id) = state.current_stroke_id {
            info!(
                "Sculpt stroke completed: id={}, outcome=rejected, faces={}",
                id,
                mesh.total_face_count()
            );
        }
        state.current_stroke_id = None;
        state.suppress_left_until_release = true;
    }
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub(super) fn apply_sculpt_event(
    In(event): In<SculptEvent>,
    mut edit_mode: ResMut<EditModeState>,
    mut sculpt_state: ResMut<SculptState>,
    mut sculpting_data: ResMut<SculptingData>,
    mut paint_mode: ResMut<crate::PaintMode>,
    mut paint_events: MessageWriter<crate::PaintEvent>,
    mut active_canvas: ResMut<crate::ActiveCanvasPlane>,
    mut outbound: ResMut<OutboundUiMessages>,
    mesh_query: Query<(
        &Mesh3d,
        &GlobalTransform,
        Option<&SculptSurface>,
        Option<&SculptGuides>,
    )>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut commands: Commands,
    time: Res<Time>,
    native_params: (
        Query<(&Camera, &GlobalTransform), With<MainCamera>>,
        Local<(u64, Option<u64>)>,
        Option<Res<ButtonInput<KeyCode>>>,
        Option<ResMut<Passage>>,
    ),
) {
    let (native_camera, mut native_stroke, keys, mut passage) = native_params;
    let mut entry = None;
    match &event {
        SculptEvent::NativePointerMove { position, pressure } => {
            if let Some((stroke_id, from)) = sculpt_state.approach
                && let Ok((camera, camera_transform)) = native_camera.single()
                && let Some(mesh) = &sculpting_data.chunked_mesh
                && let Some(target) = sculpt_state.target_entity
                && let Ok((_, transform, ..)) = mesh_query.get(target)
            {
                let view = PointerView {
                    camera,
                    camera_transform,
                    transform,
                    displacement: sculpting_data.displacement.as_deref(),
                };
                let reached = view.reach(from, *position, mesh);
                sculpt_state.approach = Some((stroke_id, *position));
                entry = reached.map(|cursor| SculptEvent::NativePointerPress {
                    position: Some(cursor),
                    pressure: *pressure,
                    stroke_id,
                });
            }
        }
        SculptEvent::NativeFrameBegin { .. } | SculptEvent::NativeFrameEnd { left_down: true } => {}
        // Whatever else happens ends the wait.
        _ => sculpt_state.approach = None,
    }
    for event in entry.iter().chain([&event]) {
        let resolved;
        let event = match event {
            SculptEvent::NativeFrameBegin { generation } => {
                if native_stroke.0 != *generation {
                    *native_stroke = (*generation, None);
                }
                continue;
            }
            SculptEvent::NativePointerPress {
                position,
                pressure,
                stroke_id,
            } => {
                if !sculpt_state.active {
                    continue;
                }
                if sculpt_state.adjust_mode != BrushAdjustMode::None {
                    sculpt_state.end_adjust();
                    sculpt_state.suppress_left_until_release = true;
                    continue;
                }
                if sculpt_state.suppress_left_until_release
                    || sculpt_state.current_stroke_id.is_some()
                    || sculpting_data.busy().is_some()
                {
                    continue;
                }
                let (Some(cursor), Ok((camera, camera_transform)), Some(mesh)) = (
                    position,
                    native_camera.single(),
                    &sculpting_data.chunked_mesh,
                ) else {
                    continue;
                };
                let Some((_, transform, ..)) = sculpt_state
                    .target_entity
                    .and_then(|e| mesh_query.get(e).ok())
                else {
                    continue;
                };
                let view = PointerView {
                    camera,
                    camera_transform,
                    transform,
                    displacement: sculpting_data.displacement.as_deref(),
                };
                let Some(hit) = view.hit(*cursor, mesh) else {
                    sculpt_state.approach = Some((*stroke_id, *cursor));
                    continue;
                };
                sculpt_state.approach = None;
                native_stroke.1 = Some(*stroke_id);
                let grab = sculpt_state.deformation_type.moves_freely()
                    && !stroke_modifiers(keys.as_deref()).smooth
                    && !sculpting_data.guides.is_drawing();
                sculpt_state.trace = Some(StrokeTrace::new(
                    *stroke_id,
                    *cursor,
                    hit,
                    grab,
                    sculpt_state.stabilizer,
                ));
                resolved = SculptEvent::StrokeStart {
                    world_pos: hit.position,
                    normal: hit.normal,
                    pressure: *pressure,
                    stroke_id: *stroke_id,
                };
                &resolved
            }
            SculptEvent::NativePointerMove { position, pressure } => {
                if !sculpt_state.active || sculpt_state.suppress_left_until_release {
                    continue;
                }
                if sculpt_state.adjust_mode != BrushAdjustMode::None {
                    sculpt_state.adjust_to(*position);
                    if let Some(pipeline) = &mut sculpting_data.pipeline {
                        configure_brush(&sculpt_state, pipeline);
                    }
                    continue;
                }
                if sculpt_state.current_stroke_id.is_none()
                    || native_stroke.1 != sculpt_state.current_stroke_id
                {
                    continue;
                }
                let Some(mut trace) = sculpt_state
                    .trace
                    .filter(|t| Some(t.stroke_id) == sculpt_state.current_stroke_id)
                else {
                    continue;
                };
                let (Ok((camera, camera_transform)), Some((_, transform, ..))) = (
                    native_camera.single(),
                    sculpt_state
                        .target_entity
                        .and_then(|e| mesh_query.get(e).ok()),
                ) else {
                    continue;
                };
                // Every sample sees the surface as the previous one left it.
                let displacement = sculpting_data.displacement.clone();
                let view = PointerView {
                    camera,
                    camera_transform,
                    transform,
                    displacement: displacement.as_deref(),
                };
                let radius = sampled_radius(&sculpt_state, &sculpting_data);
                for cursor in trace.path(*position, &view, radius) {
                    let Some(mesh) = &sculpting_data.chunked_mesh else {
                        break;
                    };
                    let Some(sample) = trace.sample(cursor, &view, mesh) else {
                        continue;
                    };
                    let input =
                        local_input(&sculpting_data, sample.world_pos, sample.normal, *pressure);
                    if sample.landed {
                        lift_stroke(&mut sculpting_data, input.position);
                    }
                    apply_stroke_input(
                        input,
                        &mut sculpt_state,
                        &mut sculpting_data,
                        &mut outbound,
                    );
                    sculpt_state.last_world_pos = Some(sample.world_pos);
                    if sculpt_state.current_stroke_id.is_none() {
                        break;
                    }
                }
                sculpt_state.trace = Some(trace);
                sculpt_state.last_time = time.elapsed_secs_f64();
                continue;
            }
            SculptEvent::NativePointerRelease => {
                sculpt_state.suppress_left_until_release = false;
                let owned = native_stroke.1.take();
                if owned.is_none() || owned != sculpt_state.current_stroke_id {
                    continue;
                }
                resolved = SculptEvent::StrokeEnd;
                &resolved
            }
            SculptEvent::NativeFrameEnd { left_down } => {
                if !left_down {
                    sculpt_state.suppress_left_until_release = false;
                }
                if native_stroke.1 != sculpt_state.current_stroke_id {
                    native_stroke.1 = None;
                }
                // A stationary cursor adds nothing: its dab is already on the surface.
                if *left_down
                    || native_stroke.1.is_none()
                    || !sculpt_state.active
                    || sculpt_state.suppress_left_until_release
                    || sculpt_state.adjust_mode != BrushAdjustMode::None
                    || sculpt_state.current_stroke_id.is_none()
                {
                    continue;
                }
                resolved = SculptEvent::StrokeEnd;
                &resolved
            }

            SculptEvent::KeyboardAdjustStart { strength, cursor } => {
                if sculpt_state.active && sculpt_state.adjust_mode == BrushAdjustMode::None {
                    let mode = if *strength {
                        BrushAdjustMode::Strength
                    } else {
                        BrushAdjustMode::Radius
                    };
                    sculpt_state.begin_adjust(mode, *cursor);
                    if sculpt_state.current_stroke_id.is_some() {
                        resolved = SculptEvent::StrokeEnd;
                        &resolved
                    } else {
                        continue;
                    }
                } else {
                    continue;
                }
            }
            SculptEvent::KeyboardAdjustConfirm => {
                if sculpt_state.active {
                    sculpt_state.end_adjust();
                }
                continue;
            }
            SculptEvent::KeyboardToggle { entity } => {
                resolved = if edit_mode.mode == EditMode::Sculpt {
                    SculptEvent::Exit
                } else if let Some(entity) = entity {
                    SculptEvent::Enter { entity: *entity }
                } else {
                    continue;
                };
                &resolved
            }
            SculptEvent::KeyboardCancel | SculptEvent::KeyboardUndo | SculptEvent::KeyboardRedo => {
                if edit_mode.mode != EditMode::Sculpt {
                    continue;
                }
                resolved = match event {
                    SculptEvent::KeyboardCancel => {
                        sculpt_state.cancel_adjust();
                        if let Some(pipeline) = &mut sculpting_data.pipeline {
                            configure_brush(&sculpt_state, pipeline);
                        }
                        SculptEvent::StrokeCancel
                    }
                    SculptEvent::KeyboardUndo => SculptEvent::Undo,
                    _ => SculptEvent::Redo,
                };
                &resolved
            }
            _ => event,
        };
        match event {
            SculptEvent::Enter { entity } => {
                // Prepare everything before changing either brush owner. A rejected
                // import must not abandon paint or claim that an unusable mesh is
                // being sculpted.
                let session = if sculpt_state.active {
                    Err("Exit the current sculpt session before entering another.".into())
                } else {
                    mesh_query
                        .get(*entity)
                        .map_err(|_| "The sculpt target has no available mesh transform.".into())
                        .and_then(|(handle, transform, saved, guides)| {
                            let opened = passage.as_mut().and_then(|p| p.take_opened(*entity));
                            let session = open_session(
                                *entity,
                                handle,
                                transform,
                                saved,
                                &meshes,
                                &sculpt_state,
                                opened,
                            );
                            session.map(|session| SculptingData {
                                guides: GuideSession::starting_with(guides),
                                ..session
                            })
                        })
                };
                let session = match session {
                    Ok(session) => session,
                    Err(message) => {
                        warn!("{message}");
                        outbound.send(BevyToUi::Error {
                            code: "sculpt_target_unavailable".into(),
                            message,
                        });
                        continue;
                    }
                };

                // Only one viewport brush can own a stroke at a time.
                paint_mode.active = false;
                if paint_mode.current_stroke.take().is_some() {
                    paint_events.write(crate::PaintEvent::StrokeCancel);
                }
                active_canvas.camera_locked = false;
                edit_mode.mode = EditMode::Sculpt;
                edit_mode.target_entity = Some(*entity);
                sculpt_state.active = true;
                sculpt_state.target_entity = Some(*entity);
                sculpt_state.current_stroke_id = None;
                sculpt_state.last_world_pos = None;
                sculpt_state.adjust_mode = BrushAdjustMode::None;
                sculpt_state.adjust_start_cursor = None;
                sculpt_state.suppress_left_until_release = false;
                *sculpting_data = session;

                info!("Entered sculpt mode for entity {:?}", entity);
                outbound.send(BevyToUi::EditModeChanged {
                    mode: EditMode::Sculpt,
                });
            }
            SculptEvent::Exit => {
                info!("Exited sculpt mode");
                // Commit the last stroke even when Exit and StrokeEnd arrive together.
                finish_stroke(&mut sculpt_state, &mut sculpting_data, &mut outbound);
                let mut session = std::mem::take(&mut *sculpting_data);
                session
                    .display
                    .close(sculpt_state.target_entity, &mut commands);
                session.guides.close(&mut commands);
                if let Some(preview) = session.preview.take() {
                    preview.close(&mut commands);
                    outbound.send(BevyToUi::Error {
                        code: "sculpt_preview_cancelled".into(),
                        message: super::preview::NOT_APPLIED.into(),
                    });
                }
                if let Some(target) = sculpt_state.target_entity {
                    session.guides.store(target, &mut commands);
                }
                publish_session(
                    session,
                    sculpt_state.target_entity,
                    passage.as_mut().and_then(|passage| passage.take_written()),
                    &mut meshes,
                    &mut commands,
                );

                edit_mode.mode = EditMode::None;
                edit_mode.target_entity = None;
                sculpt_state.active = false;
                sculpt_state.target_entity = None;
                sculpt_state.current_stroke_id = None;
                sculpt_state.last_world_pos = None;
                sculpt_state.trace = None;
                sculpt_state.suppress_left_until_release = false;

                // Notify UI
                outbound.send(BevyToUi::EditModeChanged {
                    mode: EditMode::None,
                });
            }
            SculptEvent::StrokeStart {
                world_pos,
                normal,
                pressure,
                stroke_id,
            } => {
                // An operation in progress replaces the surface when it ends.
                if sculpting_data.busy().is_some() {
                    continue;
                }
                // A preview hides the surface, so only guides can be drawn on it.
                if sculpting_data.preview.is_some() && !sculpting_data.guides.is_drawing() {
                    outbound.send(BevyToUi::Error {
                        code: "sculpt_preview".into(),
                        message: "Apply the preview or go back to the original before sculpting."
                            .into(),
                    });
                    continue;
                }
                sculpt_state.current_stroke_id = Some(*stroke_id);
                sculpt_state.last_world_pos = Some(*world_pos);
                sculpt_state.last_time = time.elapsed_secs_f64();

                info!(
                    "Sculpt stroke started: id={}, pos={:?}, normal={:?}",
                    stroke_id, world_pos, normal
                );

                let input = local_input(&sculpting_data, *world_pos, *normal, *pressure);
                if sculpting_data.guides.is_drawing() {
                    let transform = sculpt_state.target_entity.map(|e| mesh_query.get(e));
                    let reach = match (native_camera.single(), transform) {
                        (Ok((camera, camera_transform)), Some(Ok((_, transform, ..)))) => {
                            let view = PointerView {
                                camera,
                                camera_transform,
                                transform,
                                displacement: None,
                            };
                            view.length_of(ERASER_PIXELS, *world_pos)
                        }
                        _ => 0.0,
                    };
                    sculpt_state.guide_reach = reach;
                    let erase = stroke_modifiers(keys.as_deref()).invert;
                    sculpting_data.guides.begin(input, erase, reach);
                    continue;
                }
                let mesh_id = sculpting_data.mesh_id;
                if let Some(pipeline) = &mut sculpting_data.pipeline {
                    configure_brush(&sculpt_state, pipeline);
                    let mut modifiers = stroke_modifiers(keys.as_deref());
                    modifiers.invert ^= sculpt_state.subtract && !modifiers.smooth;
                    pipeline.begin_stroke_with(mesh_id, input, modifiers);
                }
                // The press itself is a dab: a click must leave a mark.
                apply_stroke_input(input, &mut sculpt_state, &mut sculpting_data, &mut outbound);
            }
            SculptEvent::StrokeLand { world_pos } => {
                let input = local_input(&sculpting_data, *world_pos, Vec3::Y, 1.);
                lift_stroke(&mut sculpting_data, input.position);
            }
            SculptEvent::StrokeMove {
                world_pos,
                normal,
                pressure,
            } => {
                let input = local_input(&sculpting_data, *world_pos, *normal, *pressure);
                apply_stroke_input(input, &mut sculpt_state, &mut sculpting_data, &mut outbound);
                sculpt_state.last_world_pos = Some(*world_pos);
                sculpt_state.last_time = time.elapsed_secs_f64();
            }
            SculptEvent::StrokeEnd => {
                finish_stroke(&mut sculpt_state, &mut sculpting_data, &mut outbound);
                sculpt_state.last_world_pos = None;
            }
            SculptEvent::StrokeCancel => {
                sculpting_data.guides.cancel();
                if let Some(stroke_id) = sculpt_state.current_stroke_id.take() {
                    info!("Sculpt stroke cancelled: id={}", stroke_id);

                    let SculptingData {
                        pipeline,
                        chunked_mesh,
                        ..
                    } = &mut *sculpting_data;
                    if let (Some(pipeline), Some(mesh)) = (pipeline, chunked_mesh) {
                        pipeline.cancel_stroke(mesh);
                        info!("Sculpt stroke rollback: faces={}", mesh.total_face_count());
                        info!(
                            "Sculpt stroke completed: id={}, outcome=cancelled, faces={}",
                            stroke_id,
                            mesh.total_face_count()
                        );
                    }
                }

                sculpt_state.last_world_pos = None;
                sculpt_state.suppress_left_until_release = true;
            }
            SculptEvent::NativeFrameBegin { .. }
            | SculptEvent::NativePointerPress { .. }
            | SculptEvent::NativePointerMove { .. }
            | SculptEvent::NativePointerRelease
            | SculptEvent::NativeFrameEnd { .. }
            | SculptEvent::KeyboardCancel
            | SculptEvent::KeyboardUndo
            | SculptEvent::KeyboardRedo
            | SculptEvent::KeyboardToggle { .. }
            | SculptEvent::KeyboardAdjustStart { .. }
            | SculptEvent::KeyboardAdjustConfirm
            | SculptEvent::KeyboardPaintToggle => {
                unreachable!("keyboard intents are resolved before dispatch")
            }
            SculptEvent::Undo | SculptEvent::Redo => {
                if !sculpt_state.active || sculpting_data.busy().is_some() {
                    continue;
                }
                if sculpting_data.guides.is_drawing() {
                    if !sculpting_data.guides.is_stroke_active() {
                        let redo = matches!(event, SculptEvent::Redo);
                        sculpting_data.guides.restore(redo);
                    }
                    continue;
                }
                // What is seen goes first: this ends the preview and nothing else.
                if let Some(preview) = sculpting_data.preview.take() {
                    sculpting_data.preview_revision = preview.revision() + 1;
                    sculpting_data.display.cover(false, &mut commands);
                    preview.close(&mut commands);
                    continue;
                }
                let SculptingData {
                    pipeline,
                    chunked_mesh,
                    ..
                } = &mut *sculpting_data;
                if let (Some(pipeline), Some(mesh)) = (pipeline, chunked_mesh) {
                    match pipeline.restore_history(mesh, matches!(event, SculptEvent::Redo)) {
                        Ok(true) => {
                            info!(
                                "Sculpt history restored: redo={}, faces={}",
                                matches!(event, SculptEvent::Redo),
                                mesh.total_face_count()
                            );
                        }
                        Ok(false) => {}
                        Err(error) => outbound.send(BevyToUi::Error {
                            code: "sculpt_history_rejected".into(),
                            message: format!("Sculpt history could not be restored: {error:?}"),
                        }),
                    }
                }
            }
        }
    }
}
