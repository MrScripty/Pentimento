//! Mesh edit mode: modeling an object with polygons.
//!
//! The object is hidden while it is edited, and [`display`] shows its polygons
//! instead. [`session`] holds the polygons, the selection and the steps for undoing,
//! [`control`] turns keys, pointer and commands into operations, and [`object`]
//! writes the result back to the mesh asset when the mode ends or the project is
//! saved.

mod control;
mod display;
mod drag;
mod object;
mod overlay;
mod session;
#[cfg(all(test, feature = "sculpting"))]
mod tests;
mod view;

pub use object::ModelPolygons;
#[cfg(feature = "mesh_painting")]
pub(crate) use object::lay_out;

use crate::canvas_plane::ActiveCanvasPlane;
use crate::edit_mode::EditModeState;
use crate::frontend_input::FrontendInputBlockState;
use crate::selection::Selected;
use crate::{OutboundUiMessages, camera::ViewHold};
use bevy::ecs::message::{Message, MessageCursor};
use bevy::input::mouse::MouseWheel;
use bevy::prelude::*;
use control::{Controls, Input, element, mode};
use display::Display;
use object::Published;
use pentimento_ipc::{
    BevyToUi, EditMode, MeshEditTool, MeshSelectionMode, ModelingCommand, ModelingState,
};
use session::{Session, Space};
use std::time::{Duration, Instant};
use view::Sighting;

/// Opening an object with more triangles takes long enough to say so first.
const LONG_OPENING: usize = 500_000;
/// Time for the interfaces to show that before the work begins.
const NOTICE: Duration = Duration::from_millis(250);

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
    /// A large object that is opened after the interfaces have said so, and since when.
    opening: Option<(Entity, Instant)>,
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
                    handle_input,
                    display::show,
                    display::draw_lines.run_if(resource_exists::<GizmoConfigStore>),
                    report,
                )
                    .chain(),
            );
    }
}

/// Tab enters and leaves mesh edit mode, unless the canvas or sculpting uses it.
fn handle_tab_key(
    keys: Res<ButtonInput<KeyCode>>,
    edit_mode: Res<EditModeState>,
    active_plane: Res<ActiveCanvasPlane>,
    input_blocks: Res<FrontendInputBlockState>,
    selected_meshes: Query<Entity, (With<Selected>, With<Mesh3d>)>,
    mut events: MessageWriter<MeshEditEvent>,
) {
    // Sculpt owns the target until its own exit commits it. Ctrl+Tab and Shift+Tab
    // belong to sculpting and painting.
    let modified = keys.any_pressed([
        KeyCode::ControlLeft,
        KeyCode::ControlRight,
        KeyCode::ShiftLeft,
        KeyCode::ShiftRight,
        KeyCode::AltLeft,
        KeyCode::AltRight,
    ]);
    if input_blocks.blocks_keyboard()
        || edit_mode.mode == EditMode::Sculpt
        || !keys.just_pressed(KeyCode::Tab)
        || modified
    {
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
    let events: Vec<MeshEditEvent> = {
        let messages = world.resource::<Messages<MeshEditEvent>>();
        cursor.read(messages).cloned().collect()
    };
    for event in events {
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
    if !may_enter(world) {
        return;
    }
    let open = world.resource::<MeshEditState>().target_entity;
    if open == Some(entity) {
        return;
    }
    if open.is_some() {
        leave(world);
        if world.resource::<MeshEditState>().target_entity.is_some() {
            return;
        }
    }
    let waiting = world.resource::<MeshEditState>().opening;
    if waiting.is_some_and(|(waiting, _)| waiting == entity) {
        return;
    }
    let triangles = object::triangles(world, entity);
    if triangles > LONG_OPENING && triangles <= object::MOST_TRIANGLES {
        announce(world, entity, triangles);
    } else {
        world.resource_mut::<MeshEditState>().opening = None;
        begin(world, entity);
    }
}

/// Say that an object is being opened. [`open_announced`] does it.
fn announce(world: &mut World, entity: Entity, triangles: usize) {
    let mut state = world.resource_mut::<MeshEditState>();
    state.opening = Some((entity, Instant::now()));
    let selection_mode = state.selection_mode;
    let tool = state.controls.tool;
    let running = format!(
        "Opening {:.1} million triangles. This takes a few seconds.",
        triangles as f64 / 1.0e6
    );
    let Some(mut outbound) = world.get_resource_mut::<OutboundUiMessages>() else {
        return;
    };
    outbound.send(BevyToUi::EditModeChanged {
        mode: EditMode::MeshEdit,
    });
    outbound.send(BevyToUi::MeshEditModeChanged {
        active: true,
        selection_mode,
        tool,
    });
    outbound.send(BevyToUi::ModelingStateChanged(ModelingState {
        running: Some(running),
        ..default()
    }));
}

/// Open the announced object once the interfaces had time to say so.
fn open_announced(world: &mut World) {
    let mut state = world.resource_mut::<MeshEditState>();
    let Some((entity, _)) = state.opening.filter(|(_, since)| since.elapsed() >= NOTICE) else {
        return;
    };
    state.opening = None;
    // Another mode may have begun in the meantime.
    if world.get_entity(entity).is_ok() && may_enter(world) {
        begin(world, entity);
    }
    if world.resource::<MeshEditState>().session.is_none() {
        withdraw(world);
    }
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
fn begin(world: &mut World, entity: Entity) {
    let mesh = match object::open(world, entity) {
        Ok(mesh) => mesh,
        Err(message) => return fail(world, "mesh_edit", message),
    };
    crate::edit_mode::stop_painting(world);
    let transform = world.get::<GlobalTransform>(entity);
    let space = Space::new(transform.unwrap_or(&GlobalTransform::IDENTITY));
    let history = world.entity_mut(entity).take::<session::History>();
    let mut state = world.resource_mut::<MeshEditState>();
    let mut session = Session::new(entity, space, mesh, element(state.selection_mode));
    if let Some(history) = history {
        session.resume(history);
    }
    let counts = session.now().topology();
    info!(
        "Mesh edit mode: {} vertices, {} edges, {} faces",
        counts.mesh.vertex_count(),
        counts.edge_count(),
        counts.mesh.face_count()
    );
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

/// Give the edited polygons to their object. The mode stays as it is.
fn publish(world: &mut World) -> Result<(), String> {
    let mut state = world.resource_mut::<MeshEditState>();
    let state = &mut *state;
    let Some(session) = &mut state.session else {
        return Ok(());
    };
    state.controls.cancel(session);
    if !session.edited {
        return Ok(());
    }
    let (entity, mesh) = (session.entity, session.now().mesh.clone());
    let started = std::time::Instant::now();
    let published = object::publish(world, entity, &mesh)?;
    info!(
        "Mesh edit wrote {} faces in {} ms",
        mesh.face_count(),
        started.elapsed().as_millis()
    );
    if let Some(session) = &mut world.resource_mut::<MeshEditState>().session {
        match published {
            Published::Kept(mesh) => session.published(mesh, false),
            Published::LaidOut(mesh) => session.published(mesh, true),
        }
    }
    Ok(())
}

/// Bring the object up to date before it is saved.
pub(crate) fn prepare_save(world: &mut World) -> Result<(), String> {
    let state = world.get_resource::<MeshEditState>();
    if state.is_none_or(|state| state.session.is_none()) {
        return Ok(());
    }
    if is_busy(world) {
        return Err("Apply or cancel the running tool before saving.".into());
    }
    publish(world)
}

/// A tool of this mode is in the middle of a change.
pub(crate) fn is_busy(world: &World) -> bool {
    world
        .get_resource::<MeshEditState>()
        .is_some_and(|state| state.controls.is_busy())
}

fn leave(world: &mut World) {
    if world
        .resource_mut::<MeshEditState>()
        .opening
        .take()
        .is_some()
    {
        withdraw(world);
    }
    if world.resource::<MeshEditState>().target_entity.is_none() {
        return;
    }
    if let Err(message) = publish(world) {
        return fail(world, "mesh_edit", message);
    }
    close(world);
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
        .map_or(0.0, |messages| wheel.read(messages).map(|e| e.y).sum());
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
        if !no_keys {
            input.keys = keys.get_just_pressed().copied().collect();
            // Keys of one frame have no order. A number belongs before the end.
            input
                .keys
                .sort_by_key(|key| matches!(key, KeyCode::Enter | KeyCode::NumpadEnter));
        }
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
    with_session(world, |controls, session| {
        if session.space != space {
            session.space = space;
            controls.place_handles(session);
        }
        if let Some(view) = &sighting {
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
            running: controls.describe(),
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
