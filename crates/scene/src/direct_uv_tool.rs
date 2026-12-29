//! Routes the existing paint controls to one authoring backend. No frontend brush state.
use bevy::ecs::message::Messages;
use bevy::prelude::*;
use pentimento_ipc::{BevyToUi, PaintCommand, PaintTarget, PaintTargetState};

pub(crate) struct PaintBrushValue {
    pub brush_preset: painting::BrushPreset,
    pub brush_color: [f32; 4],
    pub blend_mode: painting::BlendMode,
}
impl PaintBrushValue {
    pub fn set_brush_preset(&mut self, preset: painting::BrushPreset) {
        self.brush_preset = preset;
    }
    pub fn set_brush_color(&mut self, color: [f32; 4]) {
        self.brush_color = color;
    }
    pub fn set_blend_mode_ipc(&mut self, mode: pentimento_ipc::BlendMode) {
        self.blend_mode = match mode {
            pentimento_ipc::BlendMode::Normal => painting::BlendMode::Normal,
            pentimento_ipc::BlendMode::Erase => painting::BlendMode::Erase,
        };
    }
}
pub(crate) fn is_direct(world: &World) -> bool {
    world
        .get_resource::<crate::PaintMode>()
        .is_some_and(|p| p.target == PaintTarget::DirectUv)
}
pub(crate) fn brush(world: &World) -> Option<PaintBrushValue> {
    #[cfg(feature = "mesh_painting")]
    if is_direct(world) {
        let r = world.get_resource::<crate::MeshPaintingResource>()?;
        return Some(PaintBrushValue {
            brush_preset: r.brush_preset.clone(),
            brush_color: r.brush_color,
            blend_mode: r.blend_mode,
        });
    }
    let r = world.get_resource::<crate::PaintingResource>()?;
    Some(PaintBrushValue {
        brush_preset: r.brush_preset.clone(),
        brush_color: r.brush_color,
        blend_mode: r.blend_mode,
    })
}
/// Change the current target's brush. Canvas and 3D brushes keep their own size
/// and tip, because their units differ, but the painter works with one color.
pub(crate) fn set_brush(world: &mut World, brush: PaintBrushValue) -> Result<(), String> {
    #[cfg(feature = "mesh_painting")]
    {
        let color = brush.brush_color;
        if is_direct(world) {
            if let Some(mut canvas) = world.get_resource_mut::<crate::PaintingResource>() {
                canvas.set_brush_color(color);
            }
        } else if let Some(mut direct) = world.get_resource_mut::<crate::MeshPaintingResource>() {
            direct.set_brush_color(color);
        }
    }
    #[cfg(feature = "mesh_painting")]
    if is_direct(world) {
        let mut r = world
            .get_resource_mut::<crate::MeshPaintingResource>()
            .ok_or("3D paint brushes are unavailable")?;
        r.set_brush_preset(brush.brush_preset);
        r.set_brush_color(brush.brush_color);
        r.set_blend_mode(brush.blend_mode);
        return Ok(());
    }
    let mut r = world
        .get_resource_mut::<crate::PaintingResource>()
        .ok_or("Canvas brushes are unavailable")?;
    r.set_brush_preset(brush.brush_preset);
    r.set_brush_color(brush.brush_color);
    r.set_blend_mode(brush.blend_mode);
    Ok(())
}
pub(crate) fn error(world: &mut World, message: impl Into<String>) {
    let message = message.into();
    if let Some(mut p) = world.get_resource_mut::<crate::PaintMode>() {
        p.target_notice = Some(message.clone());
    }
    if let Some(mut out) = world.get_resource_mut::<crate::OutboundUiMessages>() {
        out.send(BevyToUi::Error {
            code: "paint_target_rejected".into(),
            message,
        });
    }
}
#[cfg(feature = "mesh_painting")]
pub(crate) fn admitted(world: &mut World, entity: Entity) -> bool {
    let Some(p) = world.get::<crate::PaintableMesh>(entity) else {
        return false;
    };
    if !matches!(p.storage_mode, painting::MeshStorageMode::UvAtlas { .. })
        || world.get::<crate::CanvasPlane>(entity).is_some()
    {
        return false;
    }
    let id = p.mesh_id;
    let Some(mesh) = world.get::<Mesh3d>(entity).map(|m| m.0.id()) else {
        return false;
    };
    world.init_resource::<crate::surface_cache::SurfaceCache>();
    let takes_paint = world.resource_scope(
        |world, mut cache: Mut<crate::surface_cache::SurfaceCache>| {
            let meshes = world.get_resource_ref::<Assets<Mesh>>();
            meshes.is_some_and(|meshes| cache.takes_paint(&meshes, mesh))
        },
    );
    if world
        .get_resource::<crate::MeshPaintingResource>()
        .is_some_and(|r| r.uv_layers(id).is_some())
    {
        return takes_paint
            && crate::uv_layer_scene::shows_its_layers(world, entity)
            && !world
                .resource::<crate::MeshPaintingResource>()
                .history_conflicted(id);
    }
    let Some(h) = world.get::<MeshMaterial3d<StandardMaterial>>(entity) else {
        return false;
    };
    takes_paint
        && world
            .get_resource::<Assets<StandardMaterial>>()
            .and_then(|m| m.get(&h.0))
            .is_some_and(|m| crate::project_uv::capture(world, entity, m).is_ok())
        && !world
            .get_resource::<crate::MeshPaintingResource>()
            .is_some_and(|r| r.history_conflicted(id))
}
/// Object to start with: the last painted one, then the selection. Entering the mode
/// forgets the last one if another object was selected since. `None` lets the
/// user simply paint on whatever they press.
#[cfg(feature = "mesh_painting")]
fn candidate(world: &mut World) -> Result<Option<Entity>, String> {
    if let Some(e) = world
        .get_resource::<crate::PaintMode>()
        .and_then(|p| p.direct_target)
        .filter(|e| crate::paint_receivers::eligible(world, *e))
        && crate::paint_receivers::prepare(world, e).is_ok()
    {
        return Ok(Some(e));
    }
    #[cfg(feature = "selection")]
    {
        let selected: Vec<_> = world
            .query_filtered::<Entity, With<crate::Selected>>()
            .iter(world)
            .collect();
        for entity in selected {
            if crate::paint_receivers::eligible(world, entity) {
                return crate::paint_receivers::prepare(world, entity).map(|()| Some(entity));
            }
        }
    }
    let mut meshes: Vec<_> = world
        .query::<(Entity, &crate::PaintableMesh)>()
        .iter(world)
        .map(|(e, p)| (p.mesh_id, e))
        .collect();
    meshes.sort_by_key(|(id, _)| *id);
    if let Some((_, entity)) = meshes.into_iter().find(|(_, e)| admitted(world, *e)) {
        return crate::paint_receivers::prepare(world, entity).map(|()| Some(entity));
    }
    if crate::paint_receivers::any_eligible(world) {
        Ok(None)
    } else {
        Err("There is no object to paint on. Add an object to the scene first.".into())
    }
}
/// Opening Paint with no canvas happens before either input processor.
/// A first press in this frame belongs to the newly selected receiver.
#[cfg(feature = "mesh_painting")]
pub(crate) fn start_on_objects(world: &mut World) {
    change_target(world, PaintTarget::DirectUv);
}

fn change_target(world: &mut World, target: PaintTarget) {
    if crate::brush_presets::active(world) {
        error(
            world,
            "Finish or cancel the current stroke before changing painting mode.",
        );
        return;
    }
    if !world
        .get_resource::<crate::PaintMode>()
        .is_some_and(|p| p.active)
    {
        error(world, "Enter paint mode before choosing a painting target.");
        return;
    }
    let color = brush(world).map(|b| b.brush_color);
    if target == PaintTarget::DirectUv {
        if world
            .get_resource::<Messages<crate::ProjectionEvent>>()
            .is_some_and(|events| !events.is_empty())
        {
            error(
                world,
                "Wait for the pending Canvas projection command before changing painting mode.",
            );
            return;
        }
        #[cfg(feature = "mesh_painting")]
        {
            let entity = match candidate(world) {
                Ok(entity) => entity,
                Err(message) => {
                    error(world, message);
                    return;
                }
            };
            let canvas = world
                .get_resource::<crate::ActiveCanvasPlane>()
                .and_then(|a| a.entity);
            let visibility = canvas.and_then(|e| world.get::<Visibility>(e).copied());
            let locked = world
                .get_resource::<crate::ActiveCanvasPlane>()
                .map(|a| a.camera_locked);
            if let Some(e) = canvas {
                if let Some(mut v) = world.get_mut::<Visibility>(e) {
                    *v = Visibility::Hidden;
                }
            }
            if let Some(mut a) = world.get_resource_mut::<crate::ActiveCanvasPlane>() {
                a.camera_locked = false;
            }
            if let Some(mut projection) = world.get_resource_mut::<crate::ProjectionMode>() {
                projection.live_projection = false;
            }
            let mut p = world.resource_mut::<crate::PaintMode>();
            if p.target != target {
                p.direct_source_entity = canvas;
                p.direct_source_visibility = visibility;
                p.direct_camera_locked = locked;
            }
            p.target = target;
            p.direct_target = entity;
            p.sample_color = false;
            p.target_notice = None;
            carry_color(world, color);
            crate::brush_presets::clear_paint_selection(world);
            return;
        }
        #[cfg(not(feature = "mesh_painting"))]
        {
            error(world, "3D painting is unavailable in this renderer build.");
            return;
        }
    }
    let from_surface = is_direct(world);
    restore_canvas(world);
    if from_surface {
        show_locked_canvas(world);
    }
    carry_color(world, color);
    crate::brush_presets::clear_paint_selection(world);
    open_canvas(world);
}
/// A color sampled from the canvas is not set through `set_brush`.
fn carry_color(world: &mut World, color: Option<[f32; 4]>) {
    let (Some(color), Some(mut brush)) = (color, brush(world)) else {
        return;
    };
    if brush.brush_color != color {
        brush.brush_color = color;
        // Refused only while a stroke is active, which was excluded above.
        let _ = set_brush(world, brush);
    }
}
/// The view may have turned while painting in 3D. A canvas that holds the camera
/// is painted from its own view.
fn show_locked_canvas(world: &mut World) {
    let plane = world
        .get_resource::<crate::ActiveCanvasPlane>()
        .filter(|a| a.camera_locked)
        .and_then(|a| a.entity)
        .and_then(|e| world.get::<crate::CanvasPlane>(e).cloned());
    if let Some(plane) = plane {
        for mut orbit in world.query::<&mut crate::OrbitCamera>().iter_mut(world) {
            plane.show_in(&mut orbit);
        }
    }
}
/// The canvas route needs a canvas: use the one in the scene or lay out a new one.
fn open_canvas(world: &mut World) {
    if world
        .get_resource::<crate::ActiveCanvasPlane>()
        .is_none_or(|a| a.entity.is_some())
    {
        return;
    }
    let locked = world.resource::<crate::ActiveCanvasPlane>().camera_locked;
    let existing = world
        .query::<(Entity, &crate::CanvasPlane)>()
        .iter(world)
        .max_by_key(|(_, plane)| plane.plane_id)
        .map(|(entity, _)| entity);
    if let Some(mut events) = world.get_resource_mut::<Messages<crate::CanvasPlaneEvent>>() {
        match existing {
            Some(entity) => {
                events.write(crate::CanvasPlaneEvent::Select(entity));
                // Hold the camera at its view, as for a new one.
                if !locked {
                    events.write(crate::CanvasPlaneEvent::ToggleCameraLock);
                }
            }
            None => {
                events.write(crate::CanvasPlaneEvent::CreateInFrontOfCamera {
                    width: 1024,
                    height: 1024,
                });
            }
        }
    }
}
/// Return saved view properties to their original owner, including ordinary mode exit.
pub(crate) fn restore_canvas(world: &mut World) {
    let (entity, visibility, locked) = {
        let mut p = world.resource_mut::<crate::PaintMode>();
        p.target = PaintTarget::Canvas;
        p.sample_color = false;
        p.target_notice = None;
        (
            p.direct_source_entity.take(),
            p.direct_source_visibility.take(),
            p.direct_camera_locked.take(),
        )
    };
    if let Some(e) = entity {
        if let (Some(v), Some(mut current)) = (visibility, world.get_mut::<Visibility>(e)) {
            *current = v;
        }
    }
    if let Some(mut a) = world.get_resource_mut::<crate::ActiveCanvasPlane>() {
        if a.entity == entity {
            if let Some(locked) = locked {
                a.camera_locked = locked;
            }
        }
    }
}
pub(crate) fn cancel(world: &mut World) {
    if is_direct(world) {
        #[cfg(feature = "mesh_painting")]
        {
            if let Some(mut p) = world.get_resource_mut::<crate::MeshPaintState>() {
                p.current_stroke = None;
                p.active_mesh = None;
            }
            if let Some(mut events) = world.get_resource_mut::<Messages<crate::MeshPaintEvent>>() {
                events.write(crate::MeshPaintEvent::StrokeCancel);
            }
        }
    } else {
        if let Some(mut p) = world.get_resource_mut::<crate::PaintMode>() {
            p.current_stroke = None;
            p.sample_color = false;
        }
        if let Some(mut events) = world.get_resource_mut::<Messages<crate::PaintEvent>>() {
            events.write(crate::PaintEvent::StrokeCancel);
        }
    }
}
/// Returns true for commands handled or refused at this backend boundary.
pub(crate) fn command(world: &mut World, command: &PaintCommand) -> bool {
    #[cfg(feature = "mesh_painting")]
    if crate::uv_layer_scene::command(world, command) {
        return true;
    }
    if crate::paint_tools::command(world, command) {
        return true;
    }
    match command {
        PaintCommand::SetTarget { target } => {
            // An explicit switch must never redirect an admitted gesture.
            if world
                .get_resource::<crate::FrontendScenePointerInput>()
                .is_some_and(|s| s.has_scene_press())
            {
                error(
                    world,
                    "Finish or cancel the current stroke before changing painting mode.",
                );
            } else {
                change_target(world, *target);
            }
            return true;
        }
        PaintCommand::CancelStroke => {
            cancel(world);
            return true;
        }
        _ => {}
    }
    if !is_direct(world) {
        return false;
    }
    if crate::brush_presets::active(world) {
        error(
            world,
            "Finish or cancel the current stroke before changing its brush or history.",
        );
        return true;
    }
    match command {
        PaintCommand::Undo | PaintCommand::Redo => {
            #[cfg(feature = "mesh_painting")]
            {
                let entity = world
                    .get_resource::<crate::PaintMode>()
                    .and_then(|p| p.direct_target);
                let restored = entity.is_some_and(|e| {
                    if matches!(command, PaintCommand::Undo) {
                        crate::undo_mesh_paint(world, e)
                    } else {
                        crate::redo_mesh_paint(world, e)
                    }
                });
                if restored {
                    world.resource_mut::<crate::PaintMode>().target_notice = None;
                } else {
                    error(world, "There is nothing to undo or redo on this object.");
                }
            }
            true
        }
        PaintCommand::SetColorSampling { .. }
        | PaintCommand::SetColorSampleSource { .. }
        | PaintCommand::SetSourceVisible { .. }
        | PaintCommand::SetLiveProjection { .. }
        | PaintCommand::ProjectToScene
        | PaintCommand::AddLayer { .. }
        | PaintCommand::RemoveLayer { .. }
        | PaintCommand::SetActiveLayer { .. }
        | PaintCommand::SetLayerVisibility { .. }
        | PaintCommand::SetLayerOpacity { .. }
        | PaintCommand::ReorderLayer { .. }
        | PaintCommand::RenameLayer { .. }
        | PaintCommand::DuplicateLayer { .. }
        | PaintCommand::MergeLayerDown { .. }
        | PaintCommand::SetLayerBlend { .. }
        | PaintCommand::SetLayerLock { .. }
        | PaintCommand::SetLayerAlphaLock { .. } => {
            error(
                world,
                "This control belongs to Canvas painting. Switch to Canvas to use its layers and color sampler.",
            );
            true
        }
        _ => false,
    }
}
pub(crate) fn status(world: &mut World) -> PaintTargetState {
    let mut state = PaintTargetState::default();
    if let Some(p) = world.get_resource::<crate::PaintMode>() {
        state.mode = p.target;
        state.notice = p.target_notice.clone();
    }
    state.active = crate::brush_presets::active(world);
    #[cfg(feature = "mesh_painting")]
    {
        state.uv_layers = Some(crate::uv_layer_scene::state(world));
        state.active |= state
            .uv_layers
            .as_ref()
            .is_some_and(|s| s.active && !s.projection_preview);
        state.direct_available = crate::paint_receivers::any_eligible(world);
        let entity = world
            .get_resource::<crate::PaintMode>()
            .and_then(|p| p.direct_target);
        state.target_name = entity
            .and_then(|e| world.get::<Name>(e))
            .map(|n| n.as_str().into());
        if let Some(r) = world.get_resource::<crate::MeshPaintingResource>() {
            state.retained_bytes = r.history_bytes();
            state.pending_bytes = r.pending_history_bytes()
                + world
                    .get_resource::<crate::projection_painting::PendingUvApplies>()
                    .map_or(0, |p| p.bytes())
                + world
                    .get_resource::<crate::projection_painting::LiveUvPreview>()
                    .map_or(0, |p| {
                        p.unshared_bytes(
                            world.get_resource::<crate::projection_painting::PendingUvApplies>(),
                        )
                    });
            state.limit_bytes = r.history_limit_bytes();
            state.evicted_strokes = r.evicted_history_strokes();
            if entity.is_some_and(|e| crate::uv_layer_scene::conflicted(world, e)) {
                state.notice=Some("This object's paint was changed outside the painting tools. Reopen the project to edit it.".into());
            }
        }
    }
    state
}
