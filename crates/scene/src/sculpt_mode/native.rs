//! Ordering of native input between sculpting and painting.
//!
//! Every event of a frame is resolved in order against the mode that the events
//! before it left behind.

use super::SculptEvent;
use super::passage::{self, Asked};
use super::session::apply_sculpt_event;
use crate::edit_mode::EditModeState;
use bevy::input::mouse::MouseButton;
use bevy::prelude::*;
use bevy::window::WindowEvent;
use pentimento_ipc::{BevyToUi, EditMode};

/// Internal frame buffer is separate from public SculptEvent messages. Idle
/// hover/frame bookkeeping must not make document operations appear pending.
#[derive(Resource, Default)]
pub(super) struct NativeSculptFrame {
    pub(super) generation: u64,
    pub(super) origin: (bool, bool, Option<Vec2>),
    pub(super) events: Vec<NativeSceneEvent>,
}

pub(super) struct NativeSceneEvent {
    pub(super) raw: Option<WindowEvent>,
    pub(super) sculpt: Option<NativeAction>,
}

pub(super) enum NativeAction {
    Command(SculptEvent),
    Shortcut {
        code: KeyCode,
        shift: bool,
        cursor: Option<Vec2>,
    },
    Pointer(crate::frontend_input::brush::Sample),
}

impl NativeAction {
    fn resolve(self, world: &mut World, cursor: Option<Vec2>) -> Option<Asked> {
        match self {
            Self::Command(command) => Some(Asked::Event(command)),
            Self::Shortcut {
                code,
                shift,
                cursor,
            } => Some(Asked::Shortcut {
                code,
                shift,
                cursor,
            }),
            // Earlier keys can enter, leave or fail to enter sculpting. Only
            // the resulting owner should allocate a document stroke ID.
            Self::Pointer(sample) if world.resource::<EditModeState>().mode == EditMode::Sculpt => {
                Some(Asked::Event(super::input::pointer_action(
                    sample,
                    cursor,
                    &mut world.resource_mut::<crate::StrokeIdGenerator>(),
                )))
            }
            Self::Pointer(_) => None,
        }
    }
}

#[derive(Default)]
pub(super) struct NativePaintOwnership {
    generation: u64,
    canvas: Option<(Entity, u64)>,
    direct: Option<(Entity, u64)>,
    sample: Option<Entity>,
    canvas_sampled: bool,
    reset_direct_contact: bool,
}

/// Observe public lifecycle provenance without consuming another owner's queue.
#[derive(Default)]
pub(super) struct NativePaintPublicCursor {
    canvas: bevy::ecs::message::MessageCursor<crate::PaintEvent>,
    #[cfg(feature = "mesh_painting")]
    direct: bevy::ecs::message::MessageCursor<crate::MeshPaintEvent>,
}

fn flush_native_paint(world: &mut World) {
    if world.contains_resource::<crate::PaintingResource>()
        && world.contains_resource::<Messages<crate::PaintEvent>>()
    {
        crate::painting_system::process_paint_events(world);
    }
    #[cfg(feature = "mesh_painting")]
    if world.contains_resource::<crate::MeshPaintingResource>()
        && world.contains_resource::<Messages<crate::MeshPaintEvent>>()
    {
        crate::mesh_painting_system::process_mesh_paint_events(world);
    }
}

fn dispatch_native_paint(
    world: &mut World,
    ownership: &mut NativePaintOwnership,
    events: Vec<WindowEvent>,
    focused: bool,
    left_down: bool,
    cursor: Option<Vec2>,
    finish: bool,
) {
    use pentimento_ipc::PaintTarget;
    let paint = world.resource::<crate::PaintMode>();
    let canvas = world.resource::<crate::ActiveCanvasPlane>().entity;
    let owns_canvas = ownership.canvas.is_some_and(|(entity, id)| {
        canvas == Some(entity)
            && paint
                .current_stroke
                .as_ref()
                .is_some_and(|stroke| stroke.stroke_id == id)
    });
    let owns_sample =
        ownership.sample.is_some() && ownership.sample == canvas && paint.sample_press_owned;
    #[cfg(feature = "mesh_painting")]
    let owns_direct = ownership.direct.is_some_and(|(entity, id)| {
        world.resource::<crate::MeshPaintState>().active_mesh == Some(entity)
            && world
                .resource::<crate::MeshPaintState>()
                .current_stroke
                .as_ref()
                .is_some_and(|stroke| stroke.stroke_id == id)
    });
    if !owns_canvas {
        ownership.canvas = None;
    }
    if !owns_sample {
        ownership.sample = None;
    }
    #[cfg(feature = "mesh_painting")]
    if !owns_direct {
        ownership.direct = None;
    }
    let canvas_admitted = owns_canvas
        || owns_sample
        || (!finish
            && paint.active
            && paint.target == PaintTarget::Canvas
            && paint.current_stroke.is_none()
            && world
                .get_resource::<crate::PaintingResource>()
                .is_some_and(|paint| !paint.has_active_stroke()));
    #[cfg(feature = "mesh_painting")]
    let direct_admitted = owns_direct
        || (!finish
            && paint.active
            && paint.target == PaintTarget::DirectUv
            && world
                .resource::<crate::MeshPaintState>()
                .current_stroke
                .is_none()
            && !world
                .resource::<crate::MeshPaintingResource>()
                .has_active_stroke());
    world.insert_resource(crate::frontend_input::NativePointerSegment {
        events,
        focused,
        left_down,
        cursor,
        finish,
        sampled: ownership.canvas_sampled,
        reset_direct_contact: ownership.reset_direct_contact,
    });
    if canvas_admitted {
        crate::paint_mode::handle_paint_input(world);
        ownership.canvas_sampled = world
            .resource::<crate::frontend_input::NativePointerSegment>()
            .sampled;
        let paint = world.resource::<crate::PaintMode>();
        ownership.canvas = canvas.and_then(|entity| {
            paint
                .current_stroke
                .as_ref()
                .map(|stroke| (entity, stroke.stroke_id))
        });
        ownership.sample = paint.sample_press_owned.then_some(canvas).flatten();
    }
    #[cfg(feature = "mesh_painting")]
    if direct_admitted {
        crate::mesh_paint_mode::handle_mesh_paint_input(world);
        ownership.reset_direct_contact = false;
        let paint = world.resource::<crate::MeshPaintState>();
        ownership.direct = paint.active_mesh.and_then(|entity| {
            paint
                .current_stroke
                .as_ref()
                .map(|stroke| (entity, stroke.stroke_id))
        });
    }
    world.remove_resource::<crate::frontend_input::NativePointerSegment>();
    // One cached reader per public queue is shared with its scheduled wrapper.
    // Earlier native strokes must commit before any following history/mode intent.
    flush_native_paint(world);
}

fn native_has_public_paint_stroke(world: &World, ownership: &NativePaintOwnership) -> bool {
    let native_canvas = ownership
        .canvas
        .filter(|(entity, id)| {
            world.resource::<crate::ActiveCanvasPlane>().entity == Some(*entity)
                && world
                    .resource::<crate::PaintMode>()
                    .current_stroke
                    .as_ref()
                    .is_some_and(|stroke| stroke.stroke_id == *id)
        })
        .and_then(|(entity, _)| {
            world
                .get::<crate::CanvasPlane>(entity)
                .map(|plane| plane.plane_id)
        });
    if world
        .get_resource::<crate::PaintingResource>()
        .is_some_and(|paint| paint.has_unowned_active_stroke(native_canvas))
    {
        return true;
    }
    #[cfg(feature = "mesh_painting")]
    if world
        .get_resource::<crate::MeshPaintingResource>()
        .is_some_and(|paint| paint.has_active_stroke())
    {
        return !ownership.direct.is_some_and(|(entity, id)| {
            world.resource::<crate::MeshPaintState>().active_mesh == Some(entity)
                && world
                    .resource::<crate::MeshPaintState>()
                    .current_stroke
                    .as_ref()
                    .is_some_and(|stroke| stroke.stroke_id == id)
        });
    }
    false
}

fn detach_public_paint_ownership(
    world: &mut World,
    ownership: &mut NativePaintOwnership,
    cursor: &mut NativePaintPublicCursor,
) {
    if let Some(messages) = world.get_resource::<Messages<crate::PaintEvent>>() {
        let detached = cursor.canvas.read(messages).any(|event| match event {
            crate::PaintEvent::StrokeStart { plane_entity, .. } => ownership
                .canvas
                .is_some_and(|(entity, _)| entity == *plane_entity),
            crate::PaintEvent::StrokeEnd | crate::PaintEvent::StrokeCancel => {
                ownership.canvas.is_some_and(|(entity, _)| {
                    world.resource::<crate::ActiveCanvasPlane>().entity == Some(entity)
                })
            }
            _ => false,
        });
        // Finish reading even after any() finds a takeover, preserving provenance.
        cursor.canvas.read(messages).for_each(drop);
        if detached && let Some((_, id)) = ownership.canvas.take() {
            let mut paint = world.resource_mut::<crate::PaintMode>();
            let stroke = paint.current_stroke.as_ref();
            if stroke.is_some_and(|stroke| stroke.stroke_id == id) {
                paint.current_stroke = None;
            }
        }
    }
    #[cfg(feature = "mesh_painting")]
    if let Some(messages) = world.get_resource::<Messages<crate::MeshPaintEvent>>() {
        let detached = cursor.direct.read(messages).any(|event| {
            matches!(
                event,
                crate::MeshPaintEvent::StrokeEnd | crate::MeshPaintEvent::StrokeCancel
            )
        });
        cursor.direct.read(messages).for_each(drop);
        if detached && let Some((entity, id)) = ownership.direct.take() {
            ownership.reset_direct_contact = true;
            let mut paint = world.resource_mut::<crate::MeshPaintState>();
            let stroke = paint.current_stroke.as_ref();
            if paint.active_mesh == Some(entity)
                && stroke.is_some_and(|stroke| stroke.stroke_id == id)
            {
                paint.current_stroke = None;
                paint.active_mesh = None;
            }
        }
    }
}

/// The pointer as the native events of a frame leave it.
struct Pointer {
    focused: bool,
    left_down: bool,
    cursor: Option<Vec2>,
}

impl Pointer {
    fn follow(&mut self, event: &WindowEvent) {
        match event {
            WindowEvent::CursorMoved(event) => self.cursor = Some(event.position),
            WindowEvent::MouseButtonInput(event) if event.button == MouseButton::Left => {
                self.left_down = event.state.is_pressed()
            }
            WindowEvent::WindowFocused(event) => {
                self.focused = event.focused;
                if !self.focused {
                    self.cursor = None;
                    self.left_down = false;
                }
            }
            _ => {}
        }
    }

    fn paint(
        &self,
        world: &mut World,
        ownership: &mut NativePaintOwnership,
        events: Vec<WindowEvent>,
        finish: bool,
    ) {
        dispatch_native_paint(
            world,
            ownership,
            events,
            self.focused,
            self.left_down,
            self.cursor,
            finish,
        );
    }
}

/// Carry out one event, or begin with it if that takes long.
fn perform(world: &mut World, event: SculptEvent) {
    if passage::begin(world, &event) {
        return;
    }
    world
        .run_system_cached_with(apply_sculpt_event, event)
        .expect("Sculpt event owner resources available");
}

/// Undo or redo a paint stroke, or without a brush what was done to the scene.
fn restore_outside(world: &mut World, redo: bool, was_held: bool) {
    if !world.resource::<crate::PaintMode>().active {
        // Held commands can complete before the gizmo becomes visible again.
        #[cfg(feature = "atmosphere")]
        if was_held && crate::edit_mode::current(world) == EditMode::None {
            match redo {
                true => crate::look::redo(world),
                false => crate::look::undo(world),
            };
        }
        #[cfg(feature = "atmosphere")]
        if !was_held && crate::frontend_input::native_scene_managed(world) {
            crate::look::object_key(world, KeyCode::KeyZ, true, redo);
        }
        let _ = was_held;
        return;
    }
    match world.resource::<crate::PaintMode>().target {
        pentimento_ipc::PaintTarget::Canvas => {
            if let Some(id) = world
                .resource::<crate::ActiveCanvasPlane>()
                .entity
                .and_then(|entity| world.get::<crate::CanvasPlane>(entity))
                .map(|canvas| canvas.plane_id)
                && let Some(mut paint) = world.get_resource_mut::<crate::PaintingResource>()
            {
                if redo {
                    paint.redo(id);
                } else {
                    paint.undo(id);
                }
            }
        }
        #[cfg(feature = "mesh_painting")]
        pentimento_ipc::PaintTarget::DirectUv => {
            if let Some(entity) = world.resource::<crate::PaintMode>().direct_target {
                if redo {
                    crate::redo_mesh_paint(world, entity);
                } else {
                    crate::undo_mesh_paint(world, entity);
                }
            }
        }
        #[cfg(not(feature = "mesh_painting"))]
        pentimento_ipc::PaintTarget::DirectUv => {}
    }
}

/// Shift+Tab begins or ends painting.
fn toggle_paint(world: &mut World, ownership: &mut NativePaintOwnership, pointer: &Pointer) {
    if matches!(
        world.resource::<EditModeState>().mode,
        EditMode::Sculpt | EditMode::MeshEdit
    ) {
        return;
    }
    let active = !world.resource::<crate::PaintMode>().active;
    world.resource_mut::<crate::PaintMode>().active = active;
    world
        .resource_mut::<crate::OutboundUiMessages>()
        .send(BevyToUi::EditModeChanged {
            mode: if active {
                EditMode::Paint
            } else {
                EditMode::None
            },
        });
    if !active {
        if ownership.canvas.is_some() {
            world.resource_mut::<crate::PaintMode>().current_stroke = None;
            world.write_message(crate::PaintEvent::StrokeCancel);
        }
        world.resource_mut::<crate::PaintMode>().sample_color = false;
        pointer.paint(world, ownership, Vec::new(), false);
    }
}

/// Resolve one event of the native frame, or one that had to wait.
fn handle_event(
    world: &mut World,
    ownership: &mut NativePaintOwnership,
    pointer: &mut Pointer,
    event: SculptEvent,
    was_held: bool,
) {
    if matches!(event, SculptEvent::NativeFrameBegin { .. }) {
        ownership.canvas_sampled = false;
    }
    if let SculptEvent::NativeFrameEnd { left_down } = event {
        pointer.left_down &= left_down;
        // This reconciliation only touches strokes claimed by native admission.
        pointer.paint(world, ownership, Vec::new(), true);
    }
    let mode = world.resource::<EditModeState>().mode;
    match event {
        SculptEvent::KeyboardPaintToggle | SculptEvent::KeyboardToggle { .. }
            if mode != EditMode::Sculpt && native_has_public_paint_stroke(world, ownership) =>
        {
            world
                .resource_mut::<crate::OutboundUiMessages>()
                .send(BevyToUi::Error {
                    code: "native_mode_change_rejected".into(),
                    message:
                        "Finish or cancel the programmatic paint stroke before changing modes."
                            .into(),
                });
            return;
        }
        SculptEvent::KeyboardPaintToggle => return toggle_paint(world, ownership, pointer),
        SculptEvent::KeyboardUndo | SculptEvent::KeyboardRedo if mode != EditMode::Sculpt => {
            let redo = matches!(event, SculptEvent::KeyboardRedo);
            return restore_outside(world, redo, was_held);
        }
        _ => {}
    }
    perform(world, event);
    entered(world, ownership, pointer, mode);
    flush_native_paint(world);
}

/// Hand the pointer over if sculpting began since `before`.
fn entered(
    world: &mut World,
    ownership: &mut NativePaintOwnership,
    pointer: &Pointer,
    before: EditMode,
) {
    if before != EditMode::Sculpt && world.resource::<EditModeState>().mode == EditMode::Sculpt {
        // A successful Enter closes an interrupted native paint gesture through
        // its existing cancellation route. Rejected Enter preserves that owner.
        pointer.paint(world, ownership, Vec::new(), false);
        world
            .resource_mut::<crate::ActiveCanvasPlane>()
            .camera_locked = false;
    }
}

/// Finish entering or leaving with a large object, and then do what was asked for since.
fn follow_passage(world: &mut World, ownership: &mut NativePaintOwnership, pointer: &mut Pointer) {
    let (completed, held) = passage::advance(world);
    if let Some(event) = completed {
        let before = world.resource::<EditModeState>().mode;
        passage::complete(world, event);
        entered(world, ownership, pointer, before);
        flush_native_paint(world);
    }
    for asked in held {
        dispatch(world, ownership, pointer, asked, true);
    }
}

fn dispatch(
    world: &mut World,
    ownership: &mut NativePaintOwnership,
    pointer: &mut Pointer,
    asked: Asked,
    was_held: bool,
) {
    match passage::admit(world, asked) {
        Some(Asked::Event(event)) => handle_event(world, ownership, pointer, event, was_held),
        Some(Asked::Command(command)) => super::apply_sculpt_command(world, &command),
        Some(Asked::Shortcut {
            code,
            shift,
            cursor,
        }) => {
            if world.resource::<EditModeState>().mode == EditMode::Sculpt {
                if code == KeyCode::KeyF {
                    perform(
                        world,
                        SculptEvent::KeyboardAdjustStart {
                            strength: shift,
                            cursor,
                        },
                    );
                } else if !shift && let Some(command) = super::brush::shortcut(world, code) {
                    super::apply_sculpt_command(world, &command);
                }
            } else if world.resource::<crate::PaintMode>().active {
                #[cfg(feature = "mesh_painting")]
                crate::paint_cursor::apply_shortcut(world, code, shift);
            } else {
                #[cfg(feature = "atmosphere")]
                crate::look::object_key(world, code, false, shift);
            }
        }
        None => {}
    }
}

/// Handle sculpt mode events
pub(super) fn handle_sculpt_events(
    world: &mut World,
    mut reader: Local<bevy::ecs::message::MessageCursor<SculptEvent>>,
    mut ownership: Local<NativePaintOwnership>,
    mut paint_cursor: Local<NativePaintPublicCursor>,
) {
    let public = reader
        .read(world.resource::<Messages<SculptEvent>>())
        .cloned()
        .collect::<Vec<_>>();
    let generation = crate::project_generation(world);
    let (origin, mut native) = world.get_resource_mut::<NativeSculptFrame>().map_or_else(
        || ((false, false, None), Vec::new()),
        |mut frame| {
            if frame.generation == generation {
                (frame.origin, std::mem::take(&mut frame.events))
            } else {
                frame.events.clear();
                ((false, false, None), Vec::new())
            }
        },
    );
    detach_public_paint_ownership(world, &mut ownership, &mut paint_cursor);
    if ownership.generation != generation {
        *ownership = NativePaintOwnership {
            generation,
            ..default()
        };
    }
    // Public paint/sculpt commands remain owned by their original processors.
    // Settle them before admitting a native press; never steal a public stroke.
    flush_native_paint(world);
    let (focused, left_down, cursor) = origin;
    let mut pointer = Pointer {
        focused,
        left_down,
        cursor,
    };
    follow_passage(world, &mut ownership, &mut pointer);
    for event in public {
        if let Some(Asked::Event(event)) = passage::admit(world, Asked::Event(event)) {
            perform(world, event);
        }
        flush_native_paint(world);
    }
    for item in native.drain(..) {
        if let Some(raw) = item.raw {
            pointer.follow(&raw);
            // Strokes wait until the object that is being opened belongs to sculpting.
            if world.resource::<EditModeState>().mode != EditMode::Sculpt
                && !passage::is_opening(world)
            {
                pointer.paint(world, &mut ownership, vec![raw], false);
            }
        }
        if let Some(asked) = item
            .sculpt
            .and_then(|action| action.resolve(world, pointer.cursor))
        {
            dispatch(world, &mut ownership, &mut pointer, asked, false);
        }
    }
    // Everything appended during this exclusive dispatcher is its own output.
    // Advance the observer so native Starts cannot masquerade as public next frame.
    if let Some(messages) = world.get_resource::<Messages<crate::PaintEvent>>() {
        paint_cursor.canvas.read(messages).for_each(drop);
    }
    #[cfg(feature = "mesh_painting")]
    if let Some(messages) = world.get_resource::<Messages<crate::MeshPaintEvent>>() {
        paint_cursor.direct.read(messages).for_each(drop);
    }
    if let Some(mut frame) = world.get_resource_mut::<NativeSculptFrame>() {
        frame.events = native;
    }
}
