//! Operations on the whole object. They work on a copy in the background, so the
//! view stays responsive; strokes and history wait for the result.

use super::preview::Before;
use super::{SculptState, SculptingData, outcome};
use crate::OutboundUiMessages;
use bevy::prelude::*;
use pentimento_ipc::{
    BevyToUi, SculptAxis, SculptCommand, SculptFilter, SculptFlowCommand, SculptFlowSettings,
    SculptLevelChange, SculptLevels, SculptMeshInfo, SculptOperation as Request, SculptRebuild,
};
use sculpting::operations::most_faces;
use sculpting::{
    Cancel, ChunkedMesh, FLOW_FACES, Filter, FlowSettings, GuideCurve, LevelChange, MaskOperation,
    Operation, OperationError, Original, Rebuild, Rebuilt, ReduceSettings, flow_from, reduce_from,
};
#[cfg(feature = "mesh_painting")]
use sculpting::{Displacement, operations::bake_height};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::{Arc, Mutex};
use std::time::Instant;

const REMESHING: &str = "Remeshing to quads";
const REDUCING: &str = "Reducing the faces";
/// Surfaces up to this many faces are changed while the editor waits.
const QUICK_FACES: usize = 20_000;

/// The new surface, and where its texture comes from if it has a layout of its own.
struct Made {
    mesh: ChunkedMesh,
    /// What was reached, for the user.
    outcome: Option<String>,
    /// The object that a rebuild was made from, and whether that reduces.
    source: Option<(ChunkedMesh, bool)>,
    /// A preview showed this already.
    tried: bool,
    #[cfg(feature = "mesh_painting")]
    carried: Option<super::layout::Carried>,
    /// The painted height is in the geometry now: the layout before, and whether to
    /// keep the height on its layers.
    #[cfg(feature = "mesh_painting")]
    baked: Option<(u32, bool)>,
}

impl From<ChunkedMesh> for Made {
    fn from(mesh: ChunkedMesh) -> Self {
        Self {
            mesh,
            outcome: None,
            source: None,
            tried: false,
            #[cfg(feature = "mesh_painting")]
            carried: None,
            #[cfg(feature = "mesh_painting")]
            baked: None,
        }
    }
}

type Outcome = Result<Made, OperationError>;

/// What the background thread does to the surface.
enum Task {
    Plain(Operation),
    /// New faces along the shape and the guides, or fewer from those that are there.
    Rebuild(Rebuild),
    /// A rebuild that a preview has made, and what it reached.
    Tried(Arc<Rebuilt>, String, bool),
    /// Painted height becomes geometry.
    #[cfg(feature = "mesh_painting")]
    Height(Bake),
}

#[cfg(feature = "mesh_painting")]
struct Bake {
    displacement: Displacement,
    splits: u32,
    keep: bool,
    /// Number of the layout in which that height is gone.
    layout: u32,
}

impl Task {
    fn apply(&self, mesh: &ChunkedMesh, cancel: &Cancel) -> Result<Made, OperationError> {
        let made = match self {
            Self::Plain(operation) => operation.apply(mesh),
            Self::Rebuild(rebuild) => {
                let original = Original::of(mesh)?;
                let made = match rebuild {
                    Rebuild::Flow(settings, guides) => {
                        flow_from(&original, settings, guides, cancel)?
                    }
                    Rebuild::Reduce(settings) => reduce_from(&original, settings, cancel)?,
                };
                return Ok(Made {
                    outcome: Some(outcome::describe(&made, rebuild, mesh.total_face_count())),
                    source: Some((mesh.clone(), matches!(rebuild, Rebuild::Reduce(_)))),
                    ..made.mesh.into()
                });
            }
            Self::Tried(made, text, reduces) => {
                return Ok(Made {
                    outcome: Some(text.clone()),
                    source: Some((mesh.clone(), *reduces)),
                    tried: true,
                    ..made.mesh.clone().into()
                });
            }
            #[cfg(feature = "mesh_painting")]
            Self::Height(bake) => {
                let mut baked = bake_height(mesh, &bake.displacement, bake.splits)?;
                baked.uv_layout = bake.layout;
                Ok(baked)
            }
        };
        made.map(Made::from)
    }

    /// Whether the work can take long even for a small surface.
    fn searches(&self) -> bool {
        match self {
            Self::Rebuild(Rebuild::Reduce(settings)) => {
                settings.quads || settings.deviation.is_some()
            }
            Self::Tried(..) => true,
            _ => false,
        }
    }

    /// Whether the result has no usable texture coordinates.
    fn replaces(&self) -> bool {
        matches!(
            self,
            Self::Rebuild(Rebuild::Flow(..))
                | Self::Plain(Operation::Remesh { .. } | Operation::Symmetrize { .. })
        )
    }
}

/// Perform an operation. With `texture`, a size and a number for a new layout, the
/// result can be painted wherever the surface was.
fn perform(
    task: &Task,
    mesh: &ChunkedMesh,
    texture: Option<((u32, u32), u32)>,
    cancel: &Cancel,
) -> Outcome {
    let made = task.apply(mesh, cancel)?;
    #[cfg(feature = "mesh_painting")]
    if let Some((size, layout)) = texture
        && let Some((mesh, carried)) = super::layout::lay_out(mesh, &made.mesh, size, layout)
            .map_err(OperationError::Invalid)?
    {
        return Ok(Made {
            carried: Some(carried),
            outcome: made.outcome,
            source: made.source,
            tried: made.tried,
            ..mesh.into()
        });
    }
    let _ = texture;
    #[cfg(feature = "mesh_painting")]
    if let Task::Height(bake) = task {
        return Ok(Made {
            baked: Some((mesh.uv_layout, bake.keep)),
            ..made
        });
    }
    Ok(made)
}

/// An operation in progress.
pub(crate) struct Running {
    title: &'static str,
    started: Instant,
    result: Mutex<Receiver<Outcome>>,
    pub(super) cancel: Cancel,
}

impl Running {
    pub fn title(&self) -> &'static str {
        self.title
    }
}

impl Drop for Running {
    /// Sculpt mode ended, or the result is there.
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

fn describe(request: Request) -> (&'static str, Task) {
    let (title, operation) = match request {
        Request::Decimate {
            ratio,
            quads,
            deviation,
        } => {
            let settings = ReduceSettings {
                keep: ratio,
                deviation,
                quads,
            };
            return (REDUCING, Task::Rebuild(Rebuild::Reduce(settings)));
        }
        other => describe_plain(other),
    };
    (title, Task::Plain(operation))
}

fn describe_plain(request: Request) -> (&'static str, Operation) {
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
        Request::Decimate { ratio, .. } => ("Reducing the faces", Operation::Decimate { ratio }),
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
    let (title, task) = describe(request);
    begin(world, title, task);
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
    begin(world, title, Task::Plain(Operation::Level(change)));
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

/// A number for people, of which only the first two digits count.
fn rounded(number: usize) -> usize {
    let unit = 10usize.pow(number.max(1).ilog10().saturating_sub(1));
    number / unit * unit
}

/// Go back to a level through the history if the last step only left it.
fn step_to_level(data: &mut SculptingData, level: usize) -> bool {
    let (Some(pipeline), Some(mesh)) = (&mut data.pipeline, &mut data.chunked_mesh) else {
        return false;
    };
    let redo = pipeline.step_to_level(mesh, level);
    redo.is_some_and(|redo| matches!(pipeline.restore_history(mesh, redo), Ok(true)))
}

/// Apply a command about four-sided faces or the guides for them.
pub(super) fn apply_flow_command(world: &mut World, command: SculptFlowCommand) {
    let active = world
        .get_resource::<SculptState>()
        .is_some_and(|s| s.active);
    let Some(data) = world.get_resource_mut::<SculptingData>() else {
        return;
    };
    let data = data.into_inner();
    if !active {
        return refuse(world, "Enter sculpt mode to draw guides or remesh.".into());
    }
    let guides = &mut data.guides;
    let stroking = data.pipeline.as_ref().is_some_and(|p| p.is_stroke_active());
    if stroking || guides.is_stroke_active() {
        let message = "Finish the stroke before changing the guides or the object.";
        return refuse(world, message.into());
    }
    match command {
        SculptFlowCommand::SetDrawing { enabled } => guides.set_drawing(enabled),
        SculptFlowCommand::RemoveLast => guides.remove_last(),
        SculptFlowCommand::ClearGuides => guides.clear(),
        SculptFlowCommand::Remesh { settings } => {
            let curves = guides.curves(settings.reach);
            match rebuild(SculptRebuild::Flow { settings }, curves) {
                Some(rebuild) => begin(world, REMESHING, Task::Rebuild(rebuild)),
                None => refuse(world, "The settings for remeshing are invalid.".into()),
            }
        }
    }
}

/// A rebuild as the engine takes it, or `None` if a number in it means nothing.
pub(super) fn rebuild(asked: SculptRebuild, guides: Vec<GuideCurve>) -> Option<Rebuild> {
    let distance = |share: Option<f32>| share.map(|share| share.clamp(1e-6, 1.0));
    match asked {
        SculptRebuild::Flow { settings } => {
            let numbers = [
                settings.curvature,
                settings.adapt,
                settings.largest,
                settings.reach,
                settings.deviation.unwrap_or(0.0),
            ];
            let faces = settings.faces as usize;
            let flow = FlowSettings {
                faces: faces.clamp(*FLOW_FACES.start(), *FLOW_FACES.end()),
                deviation: distance(settings.deviation),
                curvature: settings.curvature.clamp(0.0, 1.0),
                adapt: settings.adapt.clamp(0.0, 1.0),
                largest: settings.largest.clamp(1.0, 100.0),
                finer_at_edges: settings.finer_at_edges,
                finer_in_mask: settings.finer_in_mask,
                sharp_edges: settings.sharp_edges,
            };
            let valid = numbers.iter().all(|n| n.is_finite());
            valid.then_some(Rebuild::Flow(flow, guides))
        }
        SculptRebuild::Reduce {
            ratio,
            quads,
            deviation,
        } => {
            let valid = ratio.is_finite() && deviation.is_none_or(f32::is_finite);
            valid.then_some(Rebuild::Reduce(ReduceSettings {
                keep: ratio,
                deviation: distance(deviation),
                quads,
            }))
        }
    }
}

/// Make the result of a preview the object.
pub(super) fn apply_tried(world: &mut World, made: Arc<Rebuilt>, text: String, reduces: bool) {
    let title = if reduces { REDUCING } else { REMESHING };
    begin(world, title, Task::Tried(made, text, reduces));
}

/// Turn painted height into geometry, for the painted_height module.
#[cfg(feature = "mesh_painting")]
pub(crate) fn bake_painted_height(
    world: &mut World,
    displacement: Displacement,
    splits: u32,
    keep: bool,
) {
    let layout = world.resource_mut::<SculptingData>().layouts.next();
    let bake = Bake {
        displacement,
        splits,
        keep,
        layout,
    };
    begin(world, "Baking the painted height", Task::Height(bake));
}

/// What the running operation does, if there is one.
#[cfg(feature = "mesh_painting")]
pub(crate) fn running(world: &World) -> Option<&'static str> {
    let data = world.get_resource::<SculptingData>()?;
    data.running.as_ref().map(|running| running.title)
}

/// Whether the shown level is the highest, so that finer triangles can be added.
#[cfg(feature = "mesh_painting")]
pub(crate) fn at_highest_level(world: &World) -> bool {
    let data = world.get_resource::<SculptingData>();
    let mesh = data.and_then(|data| data.chunked_mesh.as_ref());
    mesh.is_none_or(|mesh| mesh.level() + 1 == mesh.level_count())
}

fn begin(world: &mut World, title: &'static str, task: Task) {
    if !matches!(task, Task::Tried(..)) {
        // The object changes, so what was tried on it is out of date.
        super::preview::close(world);
    }
    let Some(data) = world.get_resource::<SculptingData>() else {
        return;
    };
    let stroking = data.pipeline.as_ref().is_some_and(|p| p.is_stroke_active())
        || data.guides.is_stroke_active();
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
    if let Task::Plain(Operation::Level(LevelChange::Go(level))) = task
        && step_to_level(&mut world.resource_mut::<SculptingData>(), level)
    {
        return;
    }
    let started = Instant::now();
    let replaces = task.replaces();
    let texture = if replaces { new_texture(world) } else { None };
    // A preview may have started from the object before its last rebuild.
    let source = match &task {
        Task::Tried(..) => super::preview::source(world).unwrap_or(mesh),
        _ => mesh,
    };
    let mesh = source;
    // Every level may have to be worked out, whichever is shown.
    let faces = match &task {
        Task::Plain(Operation::Level(_)) => faces_of_a_new_level(&mesh),
        #[cfg(feature = "mesh_painting")]
        Task::Height(Bake { splits, .. }) => faces_of_a_new_level(&mesh) << (2 * splits),
        _ => mesh.total_face_count(),
    };
    let cancel = Cancel::default();
    if faces <= QUICK_FACES && !replaces && !task.searches() {
        let made = perform(&task, &mesh, texture, &cancel);
        return complete(world, title, started, made);
    }
    let own = cancel.clone();
    let (sender, result) = std::sync::mpsc::channel();
    let spawned = std::thread::Builder::new()
        .name("sculpt operation".into())
        .spawn(move || {
            // Nobody listens any more if sculpt mode ended meanwhile.
            let _ = sender.send(perform(&task, &mesh, texture, &own));
        });
    match spawned {
        Ok(_) => {
            let mut data = world.resource_mut::<SculptingData>();
            data.running = Some(Running {
                title,
                started,
                result: Mutex::new(result),
                cancel,
            });
            // Undo is for the operation now.
            data.guides.set_drawing(false);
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

/// Undo or redo the last step together with the paint.
fn step(world: &mut World, redo: bool) {
    let data = world.resource_mut::<SculptingData>().into_inner();
    if let (Some(pipeline), Some(mesh)) = (&mut data.pipeline, &mut data.chunked_mesh) {
        // Without such a step everything stays as it is.
        let _ = pipeline.restore_history(mesh, redo);
    }
    #[cfg(feature = "mesh_painting")]
    super::layout::follow(world);
}

fn complete(world: &mut World, title: &'static str, started: Instant, outcome: Outcome) {
    let installed = outcome.map_err(|e| e.to_string()).and_then(|made| {
        let tried = made.tried;
        // This takes the place of the last rebuild, which started from the same object.
        let again = tried && super::preview::is_again(world);
        if again {
            step(world, false);
        }
        let installed = install(world, made);
        if installed.is_err() && again {
            step(world, true);
        }
        if installed.is_ok() && tried {
            super::preview::close(world);
        }
        installed
    });
    match installed {
        Ok(faces) => info!(
            "{title}: faces={faces}, elapsed_ms={}",
            started.elapsed().as_millis()
        ),
        Err(message) => refuse(world, format!("{title} failed. {message}")),
    }
}

/// Make a new surface the object as one step of the history. Tells its faces.
fn install(world: &mut World, made: Made) -> Result<usize, String> {
    let data = world.resource_mut::<SculptingData>().into_inner();
    let (Some(pipeline), Some(mesh)) = (&mut data.pipeline, &mut data.chunked_mesh) else {
        return Err("Sculpt mode has ended.".into());
    };
    let installed = pipeline.install(mesh, made.mesh);
    installed.map_err(|e| e.to_string())?;
    let after = outcome::state(pipeline, mesh);
    data.outcome = made.outcome.map(|text| (text, after));
    data.before = made.source.map(|(mesh, reduces)| Before {
        mesh,
        reduces,
        after,
    });
    #[cfg(feature = "mesh_painting")]
    if let Some(carried) = made.carried {
        data.layouts.arrive(carried, &mut data.height);
    }
    #[cfg(feature = "mesh_painting")]
    if let Some((from, keep)) = made.baked {
        let layout = mesh.uv_layout;
        data.layouts.baked(layout, from, keep);
        data.height.same_borders(from, layout);
    }
    Ok(mesh.total_face_count())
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
        quads: mesh.quad_count(),
        guides: data.guides.info(),
        outcome: data.outcome.as_ref().and_then(|(text, state)| {
            let now = outcome::state(data.pipeline.as_ref()?, mesh);
            (*state == now).then(|| text.clone())
        }),
        preview: data.preview.as_ref().map(|preview| preview.info()),
        levels: SculptLevels {
            current: mesh.level() as u32 + 1,
            total: mesh.level_count() as u32,
            next_faces: faces_of_a_new_level(mesh),
            max_faces: rounded(most_faces()),
        },
    })
}

/// Triangles of an object that is being sculpted.
pub(crate) fn face_count(world: &World, object: Entity) -> Option<usize> {
    let state = world.get_resource::<SculptState>()?;
    let mesh = world
        .get_resource::<SculptingData>()?
        .chunked_mesh
        .as_ref()?;
    (state.active && state.target_entity == Some(object)).then(|| mesh.total_face_count())
}

pub(crate) fn mesh_message(world: &World) -> Option<BevyToUi> {
    let state = world.get_resource::<SculptState>()?;
    let data = world.get_resource::<SculptingData>()?;
    let name = state.target_entity.and_then(|e| world.get::<Name>(e));
    let mesh = describe_mesh(state, data, name);
    Some(BevyToUi::SculptMeshChanged { mesh })
}

/// What the last description was made from: object, revision, detail level and number
/// of levels, operation running, revisions of the guides and of a preview.
type Described = (Option<Entity>, u64, [usize; 2], bool, [u64; 2]);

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
    let (revision, guides) = (data.geometry_revision, data.guides.revision());
    let preview = data.preview.as_ref();
    let preview = preview.map_or(data.preview_revision, |preview| preview.revision());
    let key = (
        target,
        revision,
        levels,
        data.running.is_some(),
        [guides, preview],
    );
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
