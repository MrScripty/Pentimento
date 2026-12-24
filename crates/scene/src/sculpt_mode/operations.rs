//! Operations on the whole object. They work on a copy in the background, so the
//! view stays responsive; strokes and history wait for the result.

use super::{SculptState, SculptingData};
use crate::OutboundUiMessages;
use bevy::prelude::*;
use pentimento_ipc::{
    BevyToUi, SculptAxis, SculptCommand, SculptFilter, SculptLevelChange, SculptLevels,
    SculptMeshInfo, SculptOperation as Request,
};
use sculpting::operations::MAX_FACES;
use sculpting::{ChunkedMesh, Filter, LevelChange, MaskOperation, Operation, OperationError};
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::Instant;

/// Surfaces up to this many faces are changed while the editor waits.
const QUICK_FACES: usize = 20_000;

/// The new surface, and where its texture comes from if it has a layout of its own.
struct Made {
    mesh: ChunkedMesh,
    #[cfg(feature = "mesh_painting")]
    carried: Option<super::layout::Carried>,
}

type Outcome = Result<Made, OperationError>;

/// Perform an operation. With `texture`, a size and a number for a new layout, the
/// result can be painted wherever the surface was.
fn perform(
    operation: Operation,
    mesh: &ChunkedMesh,
    texture: Option<((u32, u32), u32)>,
) -> Outcome {
    let made = operation.apply(mesh)?;
    #[cfg(feature = "mesh_painting")]
    if let Some((size, layout)) = texture
        && let Some((mesh, carried)) =
            super::layout::lay_out(mesh, &made, size, layout).map_err(OperationError::Invalid)?
    {
        let carried = Some(carried);
        return Ok(Made { mesh, carried });
    }
    let _ = texture;
    Ok(Made {
        mesh: made,
        #[cfg(feature = "mesh_painting")]
        carried: None,
    })
}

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

pub(super) fn refuse(world: &mut World, message: String) {
    warn!("{message}");
    if let Some(mut outbound) = world.get_resource_mut::<OutboundUiMessages>() {
        outbound.send(BevyToUi::Error {
            code: "sculpt_operation_failed".into(),
            message,
        });
    }
}

/// Size of the texture on the sculpted object and a number for a new layout.
fn new_texture(world: &mut World) -> Option<((u32, u32), u32)> {
    #[cfg(feature = "mesh_painting")]
    {
        let entity = world.resource::<SculptState>().target_entity?;
        let size = super::layout::texture_size(world, entity)?;
        let mut data = world.resource_mut::<SculptingData>();
        Some((size, data.layouts.next()))
    }
    #[cfg(not(feature = "mesh_painting"))]
    {
        let _ = world;
        None
    }
}

/// Begin an operation asked for by a user interface.
pub(super) fn start(world: &mut World, request: Request) {
    let (title, operation) = describe(request);
    run(world, title, operation);
}

/// Change the detail levels as asked for by a user interface.
pub(super) fn change_level(world: &mut World, change: SculptLevelChange) {
    let (title, change) = match change {
        SculptLevelChange::Show { level } => {
            // Level 0 does not exist for users; nor does the one it becomes here.
            let level = (level as usize).wrapping_sub(1);
            ("Changing the level", LevelChange::Go(level))
        }
        SculptLevelChange::Add => ("Adding a level", LevelChange::Add),
        SculptLevelChange::DeleteHigher => ("Deleting higher levels", LevelChange::DeleteHigher),
        SculptLevelChange::DeleteLower => ("Deleting lower levels", LevelChange::DeleteLower),
    };
    run(world, title, Operation::Level(change));
}

/// The command to show the next higher or lower detail level, if there is one.
pub(super) fn next_level(world: &World, up: bool) -> Option<SculptCommand> {
    let mesh = world
        .get_resource::<SculptingData>()?
        .chunked_mesh
        .as_ref()?;
    let level = match up {
        true => mesh.level() + 1,
        false => mesh.level().checked_sub(1)?,
    };
    (level < mesh.level_count()).then_some(SculptCommand::Level {
        change: SculptLevelChange::Show {
            level: level as u32 + 1,
        },
    })
}

/// Faces that one more detail level would have.
fn faces_of_a_new_level(mesh: &ChunkedMesh) -> usize {
    mesh.total_face_count() << (2 * (mesh.level_count() - mesh.level()))
}

/// Go back to a level through the history if the last step only left it.
fn step_to_level(data: &mut SculptingData, level: usize) -> bool {
    let (Some(pipeline), Some(mesh)) = (&mut data.pipeline, &mut data.chunked_mesh) else {
        return false;
    };
    let redo = pipeline.step_to_level(mesh, level);
    redo.is_some_and(|redo| matches!(pipeline.restore_history(mesh, redo), Ok(true)))
}

fn run(world: &mut World, title: &'static str, operation: Operation) {
    let Some(data) = world.get_resource::<SculptingData>() else {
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
    if let Operation::Level(LevelChange::Go(level)) = operation
        && step_to_level(&mut world.resource_mut::<SculptingData>(), level)
    {
        return;
    }
    let started = Instant::now();
    // These leave no usable texture coordinates.
    let replaces = matches!(
        operation,
        Operation::Remesh { .. } | Operation::Symmetrize { .. }
    );
    let texture = if replaces { new_texture(world) } else { None };
    // Every level may have to be worked out, whichever is shown.
    let faces = match operation {
        Operation::Level(_) => faces_of_a_new_level(&mesh),
        _ => mesh.total_face_count(),
    };
    if faces <= QUICK_FACES && !replaces {
        return complete(world, title, started, perform(operation, &mesh, texture));
    }
    let (sender, result) = std::sync::mpsc::channel();
    let spawned = std::thread::Builder::new()
        .name("sculpt operation".into())
        .spawn(move || {
            // Nobody listens any more if sculpt mode ended meanwhile.
            let _ = sender.send(perform(operation, &mesh, texture));
        });
    match spawned {
        Ok(_) => {
            let mut data = world.resource_mut::<SculptingData>();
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
    let installed = outcome.map_err(|e| e.to_string()).and_then(|made| {
        let installed = pipeline.install(mesh, made.mesh);
        installed.map_err(|e| e.to_string())?;
        #[cfg(feature = "mesh_painting")]
        if let Some(carried) = made.carried {
            data.layouts.arrive(carried);
        }
        Ok(())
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
        levels: SculptLevels {
            current: mesh.level() as u32 + 1,
            total: mesh.level_count() as u32,
            next_faces: faces_of_a_new_level(mesh),
            max_faces: MAX_FACES,
        },
    })
}

pub(crate) fn mesh_message(world: &World) -> Option<BevyToUi> {
    let state = world.get_resource::<SculptState>()?;
    let data = world.get_resource::<SculptingData>()?;
    let name = state.target_entity.and_then(|e| world.get::<Name>(e));
    let mesh = describe_mesh(state, data, name);
    Some(BevyToUi::SculptMeshChanged { mesh })
}

/// What the last description was made from: object, revision, detail level and number
/// of levels, operation running.
type Described = (Option<Entity>, u64, [usize; 2], bool);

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
    // Deleting levels leaves the shown surface as it is.
    let mesh = data.chunked_mesh.as_ref();
    let levels = mesh.map_or([0; 2], |mesh| [mesh.level(), mesh.level_count()]);
    let revision = data.geometry_revision;
    let key = (target, revision, levels, data.running.is_some());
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
