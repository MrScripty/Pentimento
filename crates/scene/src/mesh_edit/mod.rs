//! Mesh edit mode: modeling an object with polygons.
//!
//! The object is hidden while it is edited, and [`display`] shows its polygons
//! instead. [`session`] holds the polygons, the selection and the steps for undoing,
//! [`control`] turns keys, pointer and commands into operations, and [`object`]
//! writes the result back to the mesh asset when the mode ends or the project is
//! saved. What takes long is done by a [`Job`], and the window goes on.

mod control;
#[cfg(all(feature = "agent", not(target_arch = "wasm32")))]
pub(crate) mod detached;
mod detail;
mod dirty;
mod display;
mod drag;
mod group_mesh;
mod lines;
mod object;
mod overlay;
mod session;
#[cfg(all(test, feature = "sculpting"))]
mod tests;
mod view;

pub use object::ModelPolygons;
#[cfg(feature = "mesh_painting")]
pub(crate) use object::lay_out;

use crate::background::Job;
use crate::canvas_plane::ActiveCanvasPlane;
use crate::edit_mode::EditModeState;
use crate::frontend_input::FrontendInputBlockState;
use crate::selection::Selected;
use crate::{OutboundUiMessages, camera::ViewHold};
use bevy::ecs::message::{Message, MessageCursor};
use bevy::input::mouse::MouseWheel;
use bevy::prelude::*;
use control::{Controls, Input, Press, element, mode};
use display::Display;
use object::{Finished, Publication, Published, Source};
use painting::poly_mesh::Links;
use painting::poly_mesh::search::{Finder, Tree};
use pentimento_ipc::{
    BevyToUi, EditMode, MeshEditTool, MeshSelectionMode, ModelingCommand, ModelingState,
};
use session::{LARGE, Session, Space, Stage};
use view::Sighting;
use web_time::{Duration, Instant};

/// Opening an object with more triangles takes long enough to say so first.
const LONG_OPENING: usize = 500_000;
/// Time for the interfaces to show that before the work begins.
const NOTICE: Duration = Duration::from_millis(50);
/// Seconds of work after which commands are refused instead of kept for later.
const PATIENCE: f32 = 1.0;

/// Shows a part of the edited object. Such entities are not scene objects.
#[derive(Component)]
pub(crate) struct ModelDisplay;

/// State of mesh edit mode.
#[derive(Resource, Default)]
pub struct MeshEditState {
    /// Kind of element that is selected
    pub selection_mode: MeshSelectionMode,
    /// Object being edited
    pub target_entity: Option<Entity>,
    session: Option<Session>,
    controls: Controls,
    display: Display,
    /// What the interfaces know.
    sent: Option<Report>,
    /// A large object that is opened after the interfaces have said so.
    opening: Option<Opening>,
    /// The object is getting its new mesh.
    writing: Option<Writing>,
    /// Why that failed, for a save that waited for it.
    not_written: Option<String>,
    /// Commands for when the running work is done, oldest first.
    waiting: Vec<MeshEditEvent>,
}

struct Opening {
    entity: Entity,
    triangles: usize,
    since: Instant,
    reading: Option<Reading>,
    /// What the interfaces show.
    said: String,
}

struct Reading {
    job: Job<Result<Opened, String>>,
    /// Identity of the asset that it began with.
    contents: Option<[usize; 4]>,
}

/// An object as it is edited.
struct Opened {
    stage: Stage,
    finder: Finder,
}

impl Opened {
    fn new(source: Source, mode: MeshSelectionMode) -> Result<Self, String> {
        let kind = element(mode);
        let (stage, finder) = match source {
            Source::Known(last) => {
                let (stage, finder) = *last;
                let stage = stage.without_selection(kind);
                let finder = session::follow(finder, &stage);
                (stage, finder)
            }
            source => {
                let mesh = source.polygons()?;
                let (links, tree) = rayon::join(|| Links::new(&mesh), || Tree::new(&mesh));
                let stage = Stage::linked(mesh, links, kind);
                let finder = Finder::with(stage.topology(), tree);
                (stage, finder)
            }
        };
        stage.prepare();
        Ok(Self { stage, finder })
    }
}

struct Writing {
    job: Job<Result<Finished, String>>,
    then: Then,
}

/// What follows when an object has its new mesh.
enum Then {
    Stay,
    Leave,
    Enter(Entity),
}

/// Everything about this mode that interfaces show.
#[derive(Clone, PartialEq)]
struct Report {
    mode: MeshSelectionMode,
    tool: MeshEditTool,
    selected: [usize; 3],
    state: ModelingState,
}

impl MeshEditState {
    /// The active tool.
    pub fn tool(&self) -> MeshEditTool {
        self.controls.tool
    }
}

/// Transitions and commands of mesh edit mode
#[derive(Message, Debug, Clone)]
pub enum MeshEditEvent {
    /// Edit this object
    Enter { entity: Entity },
    /// Finish editing
    Exit,
    /// Select vertices, edges or faces
    SetSelectionMode(MeshSelectionMode),
    /// Choose a tool
    SetTool(MeshEditTool),
    /// Select everything
    SelectAll,
    /// Select nothing
    DeselectAll,
    /// Select what is not selected
    InvertSelection,
    /// Run an operation or change an option
    Command(ModelingCommand),
}

/// Plugin for mesh edit mode
pub struct MeshEditModePlugin;

impl Plugin for MeshEditModePlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<MeshEditState>()
            .init_resource::<ViewHold>()
            .add_message::<MeshEditEvent>()
            .add_plugins(overlay::plugin)
            .add_systems(
                Update,
                (
                    handle_tab_key,
                    handle_events,
                    open_announced.run_if(|state: Res<MeshEditState>| state.opening.is_some()),
                    finish_writing.run_if(|state: Res<MeshEditState>| state.writing.is_some()),
                    handle_input,
                    display::show,
                    lines::draw_lines.run_if(resource_exists::<GizmoConfigStore>),
                    report,
                )
                    .chain(),
            );
    }
}

/// Tab enters and leaves mesh edit mode, unless the canvas or sculpting uses it.
fn handle_tab_key(
    keys: crate::frontend_input::ModeKeys,
    edit_mode: Res<EditModeState>,
    active_plane: Res<ActiveCanvasPlane>,
    input_blocks: Res<FrontendInputBlockState>,
    selected_meshes: Query<Entity, (With<Selected>, With<Mesh3d>)>,
    mut events: MessageWriter<MeshEditEvent>,
) {
    // Sculpt owns the target until its own exit commits it. Ctrl+Tab and Shift+Tab
    // belong to sculpting and painting.
    if input_blocks.blocks_keyboard() || edit_mode.mode == EditMode::Sculpt || !keys.plain_tab() {
        return;
    }
    // On a canvas Tab locks the view.
    if edit_mode.mode == EditMode::Paint && active_plane.entity.is_some() {
        return;
    }
    if edit_mode.mode == EditMode::MeshEdit {
        events.write(MeshEditEvent::Exit);
    } else if let Ok(entity) = selected_meshes.single()
        && active_plane.entity != Some(entity)
    {
        events.write(MeshEditEvent::Enter { entity });
    }
}

fn fail(world: &mut World, code: &str, message: impl Into<String>) {
    let message = message.into();
    warn!("Mesh edit: {message}");
    if let Some(mut outbound) = world.get_resource_mut::<OutboundUiMessages>() {
        outbound.send(BevyToUi::Error {
            code: code.into(),
            message,
        });
    }
}

fn handle_events(world: &mut World, mut cursor: Local<MessageCursor<MeshEditEvent>>) {
    let mut events = std::mem::take(&mut world.resource_mut::<MeshEditState>().waiting);
    let kept = events.len();
    let messages = world.resource::<Messages<MeshEditEvent>>();
    events.extend(cursor.read(messages).cloned());
    for (i, event) in events.into_iter().enumerate() {
        let Some(event) = unless_it_waits(world, event, i < kept) else {
            continue;
        };
        match event {
            MeshEditEvent::Enter { entity } => enter(world, entity),
            MeshEditEvent::Exit => leave(world),
            event => with_session(world, |controls, session| match event {
                MeshEditEvent::SetSelectionMode(mode) => controls.set_mode(session, mode),
                MeshEditEvent::SetTool(tool) => controls.set_tool(session, tool),
                MeshEditEvent::SelectAll => controls.select_all(session, true),
                MeshEditEvent::DeselectAll => controls.select_all(session, false),
                MeshEditEvent::InvertSelection => controls.invert(session),
                MeshEditEvent::Command(command) => controls.command(session, command),
                MeshEditEvent::Enter { .. } | MeshEditEvent::Exit => {}
            }),
        }
    }
}

/// Keep an event for later while something else is worked out. If that has taken long
/// already when the event comes, say so instead.
fn unless_it_waits(
    world: &mut World,
    event: MeshEditEvent,
    is_kept: bool,
) -> Option<MeshEditEvent> {
    use ModelingCommand::{Adjust, Cancel};
    let state = &mut *world.resource_mut::<MeshEditState>();
    if let Some(writing) = &mut state.writing {
        match event {
            MeshEditEvent::Exit => writing.then = Then::Leave,
            MeshEditEvent::Enter { entity } => writing.then = Then::Enter(entity),
            event => state.waiting.push(event),
        }
        return None;
    }
    let working = state
        .session
        .as_ref()
        .filter(|session| session.is_working());
    let Some(session) = working else {
        return Some(event);
    };
    match event {
        MeshEditEvent::Command(Cancel) => {
            state.waiting.clear();
            state.controls.forget_waiting();
            return Some(event);
        }
        // Of several numbers for the same operation only the last one counts.
        MeshEditEvent::Command(Adjust(_)) => {
            let is_adjust = |e: &MeshEditEvent| matches!(e, MeshEditEvent::Command(Adjust(_)));
            if state.waiting.last().is_some_and(is_adjust) {
                state.waiting.pop();
            }
            state.waiting.push(event);
        }
        event if is_kept || session.waited() < PATIENCE => state.waiting.push(event),
        _ => {
            let message = session.is_running();
            fail(world, "mesh_edit", message);
        }
    }
    None
}

/// Work on the open session, if there is one.
fn with_session(world: &mut World, work: impl FnOnce(&mut Controls, &mut Session)) {
    let mut state = world.resource_mut::<MeshEditState>();
    let state = &mut *state;
    if let Some(session) = &mut state.session {
        work(&mut state.controls, session);
        state.selection_mode = mode(session.now().selection.kind());
    }
    let messages = std::mem::take(&mut state.controls.messages);
    for message in messages {
        fail(world, "mesh_edit", message);
    }
}

/// Whether other modes allow to begin. Tells the user if not.
fn may_enter(world: &mut World) -> bool {
    if world.resource::<EditModeState>().mode == EditMode::Sculpt {
        fail(
            world,
            "sculpt_session_active",
            "Exit sculpt mode with Ctrl+Tab before entering mesh edit mode.",
        );
        return false;
    }
    if crate::brush_presets::active(world) {
        fail(
            world,
            "mesh_edit",
            "Finish the brush stroke before editing the mesh.",
        );
        return false;
    }
    true
}

fn enter(world: &mut World, entity: Entity) {
    if world.get::<crate::animation::Animation>(entity).is_some() {
        fail(world, "animated_mesh", crate::animation::DETACH);
        return;
    }
    if crate::editable::protected(world, entity) {
        fail(world, "mesh_attributes", crate::editable::PROTECTED);
        return;
    }
    if !may_enter(world) {
        return;
    }
    let open = world.resource::<MeshEditState>().target_entity;
    if open == Some(entity) {
        return;
    }
    if open.is_some() {
        leave(world);
        let mut state = world.resource_mut::<MeshEditState>();
        if let Some(writing) = &mut state.writing {
            writing.then = Then::Enter(entity);
            return;
        }
        if state.target_entity.is_some() {
            return;
        }
    }
    let waiting = world.resource::<MeshEditState>().opening.as_ref();
    if waiting.is_some_and(|waiting| waiting.entity == entity) {
        return;
    }
    let triangles = object::triangles(world, entity);
    if triangles > LONG_OPENING {
        announce(world, entity, triangles);
        return;
    }
    let mode = {
        let mut state = world.resource_mut::<MeshEditState>();
        state.opening = None;
        state.selection_mode
    };
    let opened = Source::read(world, entity).and_then(|source| Opened::new(source, mode));
    match opened {
        Ok(opened) => begin(world, entity, opened),
        Err(message) => fail(world, "mesh_edit", message),
    }
}

/// Say that an object is being opened. [`open_announced`] does it.
fn announce(world: &mut World, entity: Entity, triangles: usize) {
    let mut state = world.resource_mut::<MeshEditState>();
    state.opening = Some(Opening {
        entity,
        triangles,
        since: Instant::now(),
        reading: None,
        said: String::new(),
    });
    let selection_mode = state.selection_mode;
    let tool = state.controls.tool;
    if let Some(mut outbound) = world.get_resource_mut::<OutboundUiMessages>() {
        outbound.send(BevyToUi::EditModeChanged {
            mode: EditMode::MeshEdit,
        });
        outbound.send(BevyToUi::MeshEditModeChanged {
            active: true,
            selection_mode,
            tool,
        });
        // They may still show the selection of an earlier object.
        outbound.send(BevyToUi::MeshEditSelectionChanged {
            vertex_count: 0,
            edge_count: 0,
            face_count: 0,
        });
    }
    tell_opening(world);
}

/// Say how long the opening object has taken already.
fn tell_opening(world: &mut World) {
    let mut state = world.resource_mut::<MeshEditState>();
    let Some(opening) = &mut state.opening else {
        return;
    };
    let millions = opening.triangles as f64 / 1.0e6;
    let said = match opening.since.elapsed().as_secs() {
        0 => format!("Opening {millions:.1} million triangles..."),
        seconds => {
            format!("Opening {millions:.1} million triangles... {seconds} s. Esc to cancel.")
        }
    };
    if opening.said == said {
        return;
    }
    opening.said.clone_from(&said);
    if let Some(mut outbound) = world.get_resource_mut::<OutboundUiMessages>() {
        outbound.send(BevyToUi::ModelingStateChanged(ModelingState {
            running: Some(said),
            ..default()
        }));
    }
}

/// Open the announced object once the interfaces had time to say so.
fn open_announced(world: &mut World) {
    match go_on_opening(world) {
        Ok(true) => {
            tell_opening(world);
            return;
        }
        Ok(false) => {}
        Err(message) => fail(world, "mesh_edit", message),
    }
    let mut state = world.resource_mut::<MeshEditState>();
    state.opening = None;
    if state.session.is_none() {
        withdraw(world);
    }
}

/// Take the next step of opening an object. Returns whether there is more to do.
fn go_on_opening(world: &mut World) -> Result<bool, String> {
    let no_keys = world
        .get_resource::<FrontendInputBlockState>()
        .is_some_and(|blocks| blocks.blocks_keyboard());
    let is_cancelled = !no_keys
        && match world
            .get_resource::<crate::FrontendSceneKeyboardInput>()
            .and_then(|native| native.editing_keys(crate::project_generation(world)))
        {
            Some(mut keys) => keys.any(|(code, _, _)| code == KeyCode::Escape),
            None => world
                .get_resource::<ButtonInput<KeyCode>>()
                .is_some_and(|keys| keys.just_pressed(KeyCode::Escape)),
        };
    let mut state = world.resource_mut::<MeshEditState>();
    let mode = state.selection_mode;
    let Some(opening) = &mut state.opening else {
        return Ok(false);
    };
    let entity = opening.entity;
    let result = match &opening.reading {
        None if opening.since.elapsed() < NOTICE => return Ok(!is_cancelled),
        None => None,
        Some(Reading { job, contents }) => match job.poll() {
            Ok(None) => return Ok(!is_cancelled && world.get_entity(entity).is_ok()),
            Ok(Some(opened)) => Some((opened?, *contents)),
            Err(stopped) => return Err(stopped.to_string()),
        },
    };
    // Another mode may have begun in the meantime.
    if is_cancelled || world.get_entity(entity).is_err() || !may_enter(world) {
        return Ok(false);
    }
    let contents = object::identity(world, entity);
    if let Some((opened, before)) = result
        && before == contents
    {
        begin(world, entity, opened);
        return Ok(false);
    }
    // Begin, or begin again if the object was changed meanwhile.
    let source = Source::read(world, entity)?;
    let job = Job::start("Opening", move || Opened::new(source, mode));
    if let Some(opening) = &mut world.resource_mut::<MeshEditState>().opening {
        opening.reading = Some(Reading { job, contents });
    }
    Ok(true)
}

/// Tell the interfaces that the announced object is not open after all.
fn withdraw(world: &mut World) {
    let state = world.resource::<MeshEditState>();
    let (selection_mode, tool) = (state.selection_mode, state.controls.tool);
    let mode = world.resource::<EditModeState>().mode;
    if let Some(mut outbound) = world.get_resource_mut::<OutboundUiMessages>() {
        outbound.send(BevyToUi::EditModeChanged { mode });
        outbound.send(BevyToUi::MeshEditModeChanged {
            active: false,
            selection_mode,
            tool,
        });
    }
}

/// Begin to edit an object.
fn begin(world: &mut World, entity: Entity, opened: Opened) {
    crate::edit_mode::stop_painting(world);
    let transform = world.get::<GlobalTransform>(entity);
    let space = Space::new(transform.unwrap_or(&GlobalTransform::IDENTITY));
    let history = world.entity_mut(entity).take::<session::History>();
    let mut state = world.resource_mut::<MeshEditState>();
    let mut session = Session::open(entity, space, opened.stage, opened.finder);
    if let Some(history) = history {
        session.resume(history);
    }
    let [vertices, edges, faces] = session.now().totals();
    info!("Mesh edit mode: {vertices} vertices, {edges} edges, {faces} faces");
    state.session = Some(session);
    state.target_entity = Some(entity);
    let mut mode = world.resource_mut::<EditModeState>();
    mode.mode = EditMode::MeshEdit;
    mode.target_entity = Some(entity);
    if let Some(mut outbound) = world.get_resource_mut::<OutboundUiMessages>() {
        outbound.send(BevyToUi::EditModeChanged {
            mode: EditMode::MeshEdit,
        });
    }
}

/// The edited polygons, if their object does not have them yet. Ends the running tool,
/// unless that still waits for its first click.
fn unpublished(world: &mut World) -> Result<Option<Publication>, String> {
    let state = &mut *world.resource_mut::<MeshEditState>();
    let Some(session) = &mut state.session else {
        return Ok(None);
    };
    if !state.controls.is_waiting() {
        state.controls.cancel(session);
    }
    if !session.edited {
        return Ok(None);
    }
    let (entity, stage) = (session.entity, session.now().clone());
    let before = session.given().clone();
    Publication::read(world, entity, stage.mesh, stage.links, &before).map(Some)
}

/// Give the finished asset to the object and tell the session about it.
fn install(world: &mut World, finished: Finished) -> Result<(), String> {
    let published = finished.install(world)?;
    let state = &mut *world.resource_mut::<MeshEditState>();
    if let Some(session) = &mut state.session {
        match published {
            Published::Kept(mesh) => session.published(mesh, false),
            Published::LaidOut(mesh) => session.published(mesh, true),
        }
        state.controls.look_again(session);
    }
    Ok(())
}

/// Give the edited polygons to their object now. The mode stays as it is.
fn publish(world: &mut World) -> Result<(), String> {
    match unpublished(world)? {
        Some(publication) => install(world, publication.work()?),
        None => Ok(()),
    }
}

/// Give the edited polygons to their object in the background.
fn publish_later(world: &mut World, then: Then) -> Result<(), String> {
    if let Some(publication) = unpublished(world)? {
        let job = Job::start("Writing the object", move || publication.work());
        world.resource_mut::<MeshEditState>().writing = Some(Writing { job, then });
    }
    Ok(())
}

/// Take over the object that [`publish_later`] made.
fn finish_writing(world: &mut World) {
    let mut state = world.resource_mut::<MeshEditState>();
    let Some(writing) = state.writing.take() else {
        return;
    };
    let result = match writing.job.poll() {
        Ok(None) => {
            state.writing = Some(writing);
            return;
        }
        Ok(Some(finished)) => finished,
        Err(stopped) => Err(stopped.to_string()),
    };
    let result = result.and_then(|finished| install(world, finished));
    match (result, writing.then) {
        (Ok(()), Then::Stay) => {}
        (Ok(()), Then::Leave) => close(world),
        (Ok(()), Then::Enter(entity)) => {
            close(world);
            enter(world, entity);
        }
        (Err(message), Then::Stay) => {
            world.resource_mut::<MeshEditState>().not_written = Some(message);
        }
        (Err(message), _) => fail(world, "mesh_edit", message),
    }
}

/// Writing the edited object takes so long that it should not stop the window.
fn is_long_to_write(state: &MeshEditState) -> bool {
    let session = state.session.as_ref();
    session.is_some_and(|session| session.edited && session.now().mesh.face_count() > LARGE)
}

/// Whether a save has to wait for a large object to be brought up to date. Begins with
/// that if need be.
pub(crate) fn delays_save(world: &mut World) -> bool {
    let Some(state) = world.get_resource::<MeshEditState>() else {
        return false;
    };
    if state.writing.is_some() {
        return true;
    }
    if state.not_written.is_some() || !is_long_to_write(state) || is_busy(world) {
        return false;
    }
    if let Err(message) = publish_later(world, Then::Stay) {
        world.resource_mut::<MeshEditState>().not_written = Some(message);
        return false;
    }
    true
}

/// Bring the object up to date before it is saved.
pub(crate) fn prepare_save(world: &mut World) -> Result<(), String> {
    let Some(mut state) = world.get_resource_mut::<MeshEditState>() else {
        return Ok(());
    };
    if let Some(message) = state.not_written.take() {
        return Err(message);
    }
    if state.session.is_none() {
        return Ok(());
    }
    if is_busy(world) {
        return Err("Apply or cancel the running tool before saving.".into());
    }
    publish(world)
}

/// A large object is being brought up to date, to save it or to leave the mode.
pub(crate) fn is_writing(world: &World) -> bool {
    let state = world.get_resource::<MeshEditState>();
    state.is_some_and(|state| state.writing.is_some())
}

/// This mode is in the middle of a change.
pub(crate) fn is_busy(world: &World) -> bool {
    world.get_resource::<MeshEditState>().is_some_and(|state| {
        let working = state.session.as_ref().is_some_and(Session::is_working);
        state.controls.is_busy() || working || state.writing.is_some()
    })
}

fn leave(world: &mut World) {
    let mut state = world.resource_mut::<MeshEditState>();
    if state.opening.take().is_some() {
        withdraw(world);
    }
    let state = world.resource::<MeshEditState>();
    if state.target_entity.is_none() {
        return;
    }
    let result = match is_long_to_write(state) {
        true => publish_later(world, Then::Leave),
        false => publish(world),
    };
    if let Err(message) = result {
        return fail(world, "mesh_edit", message);
    }
    if world.resource::<MeshEditState>().writing.is_none() {
        close(world);
    }
}

/// End the mode without looking at the mesh again.
fn close(world: &mut World) {
    let mut state = world.resource_mut::<MeshEditState>();
    let target = state.target_entity.take();
    let session = state.session.take();
    let mut display = std::mem::take(&mut state.display);
    state.sent = None;
    state.controls.running = None;
    state.controls.menu = None;
    state.controls.forget_waiting();
    state.waiting.clear();
    state.writing = None;
    state.not_written = None;
    let selection_mode = state.selection_mode;
    let tool = state.controls.tool;
    display.close(world, target);
    if let Some(target) = target
        && let Ok(mut object) = world.get_entity_mut(target)
        && let Some(session) = session
        && (session.can_undo() || session.can_redo())
    {
        object.insert(session.into_history());
    }
    world.insert_resource(ViewHold::default());
    let mut mode = world.resource_mut::<EditModeState>();
    if mode.mode == EditMode::MeshEdit {
        mode.mode = EditMode::None;
        mode.target_entity = None;
    }
    if let Some(mut outbound) = world.get_resource_mut::<OutboundUiMessages>() {
        outbound.send(BevyToUi::EditModeChanged {
            mode: EditMode::None,
        });
        outbound.send(BevyToUi::MeshEditModeChanged {
            active: false,
            selection_mode,
            tool,
        });
    }
}

fn read_input(world: &mut World, wheel: &mut MessageCursor<MouseWheel>) -> Input {
    let scrolled: f32 = world
        .get_resource::<Messages<MouseWheel>>()
        .map_or(0.0, |messages| {
            wheel
                .read(messages)
                .map(|e| {
                    let scale = world
                        .get::<Window>(e.window)
                        .map_or(1., Window::scale_factor);
                    crate::camera::wheel_lines(e.unit, e.y, scale)
                })
                .sum()
        });
    let blocks = world.get_resource::<FrontendInputBlockState>();
    let (no_keys, no_pointer) = blocks.map_or((false, false), |b| {
        (b.blocks_keyboard(), b.blocks_pointer())
    });
    let mut input = Input::default();
    if let Some(keys) = world.get_resource::<ButtonInput<KeyCode>>() {
        // A quick press may end in the frame that it began in.
        let held = |keys: &ButtonInput<KeyCode>, pair: [KeyCode; 2]| {
            keys.any_pressed(pair) || keys.any_just_released(pair)
        };
        input.shift = held(keys, [KeyCode::ShiftLeft, KeyCode::ShiftRight]);
        input.ctrl = held(keys, [KeyCode::ControlLeft, KeyCode::ControlRight]);
        input.alt = held(keys, [KeyCode::AltLeft, KeyCode::AltRight]);
    }
    if let Some(buttons) = world.get_resource::<ButtonInput<MouseButton>>() {
        input.released = buttons.just_released(MouseButton::Left);
        input.pressed = !no_pointer && buttons.just_pressed(MouseButton::Left);
        input.right = !no_pointer && buttons.just_pressed(MouseButton::Right);
    }
    if !no_pointer {
        input.pointer = view::pointer(world);
        input.wheel = scrolled.signum() as i32 * i32::from(scrolled != 0.0);
    }
    if !no_keys {
        if let Some(events) = world
            .get_resource::<crate::FrontendSceneKeyboardInput>()
            .and_then(|native| native.editing_keys(crate::project_generation(world)))
        {
            for (code, modifiers, cursor) in events {
                if modifiers.meta && !cfg!(target_os = "macos") {
                    continue;
                }
                input.keys.push(Press {
                    code,
                    shift: modifiers.shift,
                    ctrl: modifiers.ctrl || modifiers.meta,
                    alt: modifiers.alt,
                    pointer: cursor.filter(|_| !no_pointer),
                });
            }
        } else if let Some(keys) = world.get_resource::<ButtonInput<KeyCode>>() {
            input
                .keys
                .extend(keys.get_just_pressed().map(|&code| Press {
                    code,
                    shift: input.shift,
                    ctrl: input.ctrl,
                    alt: input.alt,
                    pointer: input.pointer,
                }));
            // Unordered raw keys can only put a number before the confirmation.
            input
                .keys
                .sort_by_key(|press| matches!(press.code, KeyCode::Enter | KeyCode::NumpadEnter));
        }
    }
    input
}

fn handle_input(world: &mut World, mut wheel: Local<MessageCursor<MouseWheel>>) {
    let Some(target) = world.resource::<MeshEditState>().target_entity else {
        return;
    };
    let input = read_input(world, &mut wheel);
    if world.get::<Mesh3d>(target).is_none() {
        // The object was deleted, and the changes with it.
        return close(world);
    }
    let transform = world.get::<GlobalTransform>(target);
    let space = Space::new(transform.unwrap_or(&GlobalTransform::IDENTITY));
    let sighting = Sighting::of(world);
    let mut hold = ViewHold::default();
    let state = &mut *world.resource_mut::<MeshEditState>();
    let is_writing = state.writing.is_some();
    // Giving up the running work also gives up what was to follow it.
    let working = state.session.as_ref().is_some_and(Session::is_working);
    if working && input.has_key(KeyCode::Escape) {
        state.waiting.clear();
    }
    with_session(world, |controls, session| {
        controls.poll(session);
        if session.space != space {
            session.space = space;
            controls.place_handles(session);
        }
        if let Some(view) = sighting.as_ref().filter(|_| !is_writing) {
            controls.step(session, &input, view);
        }
        let (view, wheel) = controls.holds();
        hold = ViewHold {
            view,
            wheel,
            keys: controls.is_busy(),
        };
    });
    world.insert_resource(hold);
}

/// Tell the interfaces what changed.
fn report(world: &mut World) {
    let state = world.resource::<MeshEditState>();
    let Some(session) = &state.session else {
        return;
    };
    let controls = &state.controls;
    let shown = state.display.counts();
    let writing = state.writing.as_ref();
    let running = writing
        .and_then(|writing| writing.job.describe())
        .or_else(|| session.progress())
        .or_else(|| state.display.progress())
        .or_else(|| controls.describe());
    let report = Report {
        mode: state.selection_mode,
        tool: controls.tool,
        selected: shown.selected,
        state: ModelingState {
            totals: shown.totals,
            can_undo: session.can_undo(),
            can_redo: session.can_redo(),
            see_through: controls.see_through,
            soft_radius: controls.soft_radius,
            running,
            last: session.last(),
            menu: controls.menu,
        },
    };
    if state.sent.as_ref() == Some(&report) {
        return;
    }
    world.resource_mut::<MeshEditState>().sent = Some(report);
    send_state(world);
}

/// Send the complete state of this mode, for example to an interface that just
/// started.
pub(crate) fn send_state(world: &mut World) {
    let Some(report) = world
        .get_resource::<MeshEditState>()
        .and_then(|state| state.sent.clone())
    else {
        return;
    };
    let Some(mut outbound) = world.get_resource_mut::<OutboundUiMessages>() else {
        return;
    };
    outbound.send(BevyToUi::MeshEditModeChanged {
        active: true,
        selection_mode: report.mode,
        tool: report.tool,
    });
    let [vertex_count, edge_count, face_count] = report.selected;
    outbound.send(BevyToUi::MeshEditSelectionChanged {
        vertex_count,
        edge_count,
        face_count,
    });
    outbound.send(BevyToUi::ModelingStateChanged(report.state));
}
