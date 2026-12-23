//! Ordering of native input between sculpting and painting.
//!
//! Every event of a frame is resolved in order against the mode that the events
//! before it left behind.

use super::SculptEvent;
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

#[derive(Clone)]
pub(super) struct NativeSceneEvent {
    pub(super) raw: Option<WindowEvent>,
    pub(super) sculpt: Option<SculptEvent>,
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
        if detached {
            if let Some((_, id)) = ownership.canvas.take() {
                let mut paint = world.resource_mut::<crate::PaintMode>();
                if paint
                    .current_stroke
                    .as_ref()
                    .is_some_and(|stroke| stroke.stroke_id == id)
                {
                    paint.current_stroke = None;
                }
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
        if detached {
            if let Some((entity, id)) = ownership.direct.take() {
                ownership.reset_direct_contact = true;
                let mut paint = world.resource_mut::<crate::MeshPaintState>();
                if paint.active_mesh == Some(entity)
                    && paint
                        .current_stroke
                        .as_ref()
                        .is_some_and(|stroke| stroke.stroke_id == id)
                {
                    paint.current_stroke = None;
                    paint.active_mesh = None;
                }
            }
        }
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
    // Public paint/sculpt commands remain owned by their original processors.
    // Settle them before admitting a native press; never steal a public stroke.
    flush_native_paint(world);
    for event in public {
        world
            .run_system_cached_with(apply_sculpt_event, event)
            .expect("Sculpt event owner resources available");
        flush_native_paint(world);
    }
    if ownership.generation != generation {
        *ownership = NativePaintOwnership {
            generation,
            ..default()
        };
    }
    let (mut focused, mut left_down, mut cursor) = origin;
    for item in &native {
        if let Some(raw) = &item.raw {
            match raw {
                WindowEvent::CursorMoved(event) => cursor = Some(event.position),
                WindowEvent::MouseButtonInput(event) if event.button == MouseButton::Left => {
                    left_down = event.state.is_pressed()
                }
                WindowEvent::WindowFocused(event) => {
                    focused = event.focused;
                    if !focused {
                        cursor = None;
                        left_down = false;
                    }
                }
                _ => {}
            }
            if world.resource::<EditModeState>().mode != EditMode::Sculpt {
                dispatch_native_paint(
                    world,
                    &mut ownership,
                    vec![raw.clone()],
                    focused,
                    left_down,
                    cursor,
                    false,
                );
            }
        }
        let Some(event) = item.sculpt.as_ref() else {
            continue;
        };
        if matches!(event, SculptEvent::NativeFrameBegin { .. }) {
            ownership.canvas_sampled = false;
        }
        if let SculptEvent::NativeFrameEnd {
            left_down: final_down,
        } = event
        {
            left_down &= final_down;
            // This reconciliation only touches strokes claimed by native admission.
            dispatch_native_paint(
                world,
                &mut ownership,
                Vec::new(),
                focused,
                left_down,
                cursor,
                true,
            );
        }
        if matches!(
            event,
            SculptEvent::KeyboardPaintToggle | SculptEvent::KeyboardToggle { .. }
        ) && world.resource::<EditModeState>().mode != EditMode::Sculpt
            && native_has_public_paint_stroke(world, &ownership)
        {
            world
                .resource_mut::<crate::OutboundUiMessages>()
                .send(BevyToUi::Error {
                    code: "native_mode_change_rejected".into(),
                    message:
                        "Finish or cancel the programmatic paint stroke before changing modes."
                            .into(),
                });
            continue;
        }
        if matches!(event, SculptEvent::KeyboardPaintToggle) {
            if !matches!(
                world.resource::<EditModeState>().mode,
                EditMode::Sculpt | EditMode::MeshEdit
            ) {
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
                    dispatch_native_paint(
                        world,
                        &mut ownership,
                        Vec::new(),
                        focused,
                        left_down,
                        cursor,
                        false,
                    );
                }
            }
            continue;
        }
        if matches!(event, SculptEvent::KeyboardUndo | SculptEvent::KeyboardRedo)
            && world.resource::<EditModeState>().mode != EditMode::Sculpt
        {
            if world.resource::<crate::PaintMode>().active {
                let redo = matches!(event, SculptEvent::KeyboardRedo);
                match world.resource::<crate::PaintMode>().target {
                    pentimento_ipc::PaintTarget::Canvas => {
                        if let Some(id) = world
                            .resource::<crate::ActiveCanvasPlane>()
                            .entity
                            .and_then(|entity| world.get::<crate::CanvasPlane>(entity))
                            .map(|canvas| canvas.plane_id)
                        {
                            if let Some(mut paint) =
                                world.get_resource_mut::<crate::PaintingResource>()
                            {
                                if redo {
                                    paint.redo(id);
                                } else {
                                    paint.undo(id);
                                }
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
            continue;
        }
        let was_sculpt = world.resource::<EditModeState>().mode == EditMode::Sculpt;
        world
            .run_system_cached_with(apply_sculpt_event, event.clone())
            .expect("Sculpt event owner resources available");
        if !was_sculpt && world.resource::<EditModeState>().mode == EditMode::Sculpt {
            // A successful Enter closes an interrupted native paint gesture through
            // its existing cancellation route. Rejected Enter preserves that owner.
            dispatch_native_paint(
                world,
                &mut ownership,
                Vec::new(),
                focused,
                left_down,
                cursor,
                false,
            );
            world
                .resource_mut::<crate::ActiveCanvasPlane>()
                .camera_locked = false;
        }
        flush_native_paint(world);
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
    native.clear();
    if let Some(mut frame) = world.get_resource_mut::<NativeSculptFrame>() {
        frame.events = native;
    }
}
