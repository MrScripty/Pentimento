//! Operations on the whole object. They work on a copy in the background, so the
//! view stays responsive; strokes and history wait for the result.

use super::{SculptState, SculptingData};
use crate::OutboundUiMessages;
use bevy::prelude::*;
use pentimento_ipc::{
    BevyToUi, SculptAxis, SculptFilter, SculptMeshInfo, SculptOperation as Request,
};
use sculpting::{ChunkedMesh, Filter, MaskOperation, Operation, OperationError};
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::Instant;

/// Surfaces up to this many faces are changed while the editor waits.
const QUICK_FACES: usize = 20_000;

type Outcome = Result<ChunkedMesh, OperationError>;

/// An operation in progress.
pub(crate) struct Running {
    title: &'static str,
    started: Instant,
    result: Mutex<Receiver<Outcome>>,
}

fn describe(request: Request) -> (&'static str, Operation) {
    let mask = Operation::Mask;
    let filtered = |filter, amount| Operation::Filter { filter, amount };
    match request {
        Request::ClearMask => ("Clearing the mask", mask(MaskOperation::Clear)),
        Request::FillMask => ("Filling the mask", mask(MaskOperation::Fill)),
        Request::InvertMask => ("Inverting the mask", mask(MaskOperation::Invert)),
        Request::BlurMask => ("Blurring the mask", mask(MaskOperation::Blur)),
        Request::SharpenMask => ("Sharpening the mask", mask(MaskOperation::Sharpen)),
        Request::GrowMask => ("Growing the mask", mask(MaskOperation::Grow)),
        Request::ShrinkMask => ("Shrinking the mask", mask(MaskOperation::Shrink)),
        Request::Subdivide => ("Subdividing", Operation::Subdivide),
        Request::Remesh { faces } => (
            "Remeshing",
            Operation::Remesh {
                faces: faces as usize,
            },
        ),
        Request::Decimate { ratio } => ("Reducing the faces", Operation::Decimate { ratio }),
        Request::Symmetrize { axis, positive } => (
            "Making both sides equal",
            Operation::Symmetrize {
                axis: match axis {
                    SculptAxis::X => 0,
                    SculptAxis::Y => 1,
                    SculptAxis::Z => 2,
                },
                positive,
            },
        ),
        Request::Filter { filter, amount } => match filter {
            SculptFilter::Smooth => ("Smoothing", filtered(Filter::Smooth, amount)),
            SculptFilter::Sharpen => ("Sharpening", filtered(Filter::Sharpen, amount)),
            SculptFilter::Inflate => ("Inflating", filtered(Filter::Inflate, amount)),
            SculptFilter::Relax => ("Relaxing", filtered(Filter::Relax, amount)),
            SculptFilter::Noise => ("Adding noise", filtered(Filter::Noise, amount)),
        },
    }
}

fn refuse(world: &mut World, message: String) {
    warn!("{message}");
    if let Some(mut outbound) = world.get_resource_mut::<OutboundUiMessages>() {
        outbound.send(BevyToUi::Error {
            code: "sculpt_operation_failed".into(),
            message,
        });
    }
}

/// Begin an operation asked for by a user interface.
pub(super) fn start(world: &mut World, request: Request) {
    let (title, operation) = describe(request);
    let Some(mut data) = world.get_resource_mut::<SculptingData>() else {
        return;
    };
    let stroking = data.pipeline.as_ref().is_some_and(|p| p.is_stroke_active());
    let Some(mesh) = data.chunked_mesh.clone() else {
        return refuse(world, "Enter sculpt mode to use this operation.".into());
    };
    if stroking {
        return refuse(
            world,
            "Finish the stroke before changing the object.".into(),
        );
    }
    if let Some(running) = &data.running {
        let message = format!("Wait for the running operation: {}.", running.title);
        return refuse(world, message);
    }
    let started = Instant::now();
    if mesh.total_face_count() <= QUICK_FACES && !matches!(operation, Operation::Remesh { .. }) {
        return complete(world, title, started, operation.apply(&mesh));
    }
    let (sender, result) = std::sync::mpsc::channel();
    let spawned = std::thread::Builder::new()
        .name("sculpt operation".into())
        .spawn(move || {
            // Nobody listens any more if sculpt mode ended meanwhile.
            let _ = sender.send(operation.apply(&mesh));
        });
    match spawned {
        Ok(_) => {
            data.running = Some(Running {
                title,
                started,
                result: Mutex::new(result),
            });
        }
        Err(error) => refuse(world, format!("Cannot start the operation: {error}")),
    }
}

/// Install the result of the running operation once it is there.
pub(super) fn finish(world: &mut World) {
    let Some(mut data) = world.get_resource_mut::<SculptingData>() else {
        return;
    };
    let Some(running) = &data.running else {
        return;
    };
    let received = running.result.lock().unwrap().try_recv();
    let (title, started) = (running.title, running.started);
    let outcome = match received {
        Err(TryRecvError::Empty) => return,
        Ok(outcome) => outcome,
        Err(TryRecvError::Disconnected) => Err(OperationError::Invalid(
            "the operation stopped unexpectedly".into(),
        )),
    };
    data.running = None;
    complete(world, title, started, outcome);
}

fn complete(world: &mut World, title: &'static str, started: Instant, outcome: Outcome) {
    let mut data = world.resource_mut::<SculptingData>();
    let data = &mut *data;
    let (Some(pipeline), Some(mesh)) = (&mut data.pipeline, &mut data.chunked_mesh) else {
        return;
    };
    let installed = outcome.map_err(|e| e.to_string()).and_then(|result| {
        let installed = pipeline.install(mesh, result);
        installed.map_err(|e| e.to_string())
    });
    match installed {
        Ok(()) => info!(
            "{title}: faces={}, elapsed_ms={}",
            mesh.total_face_count(),
            started.elapsed().as_millis()
        ),
        Err(message) => refuse(world, format!("{title} failed. {message}")),
    }
}

/// The object as described to the user interfaces; `None` outside sculpt mode.
fn describe_mesh(
    state: &SculptState,
    data: &SculptingData,
    name: Option<&Name>,
) -> Option<SculptMeshInfo> {
    let mesh = data.chunked_mesh.as_ref().filter(|_| state.active)?;
    Some(SculptMeshInfo {
        name: name.map(|name| name.to_string()),
        faces: mesh.total_face_count(),
        vertices: mesh.total_vertex_count(),
        masked: mesh.is_masked(),
        busy: data.running.as_ref().map(|running| running.title.into()),
    })
}

pub(crate) fn mesh_message(world: &World) -> Option<BevyToUi> {
    let state = world.get_resource::<SculptState>()?;
    let data = world.get_resource::<SculptingData>()?;
    let name = state.target_entity.and_then(|e| world.get::<Name>(e));
    let mesh = describe_mesh(state, data, name);
    Some(BevyToUi::SculptMeshChanged { mesh })
}

/// What the last description was made from: object, revision, operation running.
type Described = (Option<Entity>, u64, bool);

/// Tell the user interfaces when the described object changed.
pub(super) fn report_mesh(
    state: Res<SculptState>,
    data: Res<SculptingData>,
    names: Query<&Name>,
    mut outbound: ResMut<OutboundUiMessages>,
    mut last: Local<(Option<Described>, Option<SculptMeshInfo>)>,
) {
    // Counting visits every chunk, so look only when something could be different.
    let target = state.target_entity.filter(|_| state.active);
    let key = (target, data.geometry_revision, data.running.is_some());
    if last.0 == Some(key) || state.current_stroke_id.is_some() {
        return;
    }
    last.0 = Some(key);
    let name = state
        .target_entity
        .and_then(|entity| names.get(entity).ok());
    let mesh = describe_mesh(&state, &data, name);
    if last.1 != mesh {
        last.1.clone_from(&mesh);
        outbound.send(BevyToUi::SculptMeshChanged { mesh });
    }
}
