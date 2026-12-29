//! Input for painting directly on 3D objects.
//!
//! The cursor only decides *where on the surface* the brush is. The brush itself
//! lies on the object and is applied by `mesh_painting_system`, so the viewing
//! angle never shapes a dab.
//!
//! - `PaintableMesh` marks objects with paint storage; `paint_receivers` adds it
//!   to an object the first time it is painted.
//! - Cursor paths are traced over the visible surface with the shared
//!   `SurfaceCache` hierarchy.
//! - `MeshPaintEvent` messages carry the resulting surface points.

use bevy::ecs::message::Message;
use bevy::ecs::message::MessageCursor;
use bevy::input::mouse::MouseButton;
use bevy::prelude::*;
use bevy::window::{PrimaryWindow, WindowEvent};

use painting::types::{MeshHit, MeshStorageMode};
use painting::{FaceSides, SurfaceHit, SurfaceMesh};

use crate::camera::MainCamera;
use crate::frontend_input::FrontendInputBlockState;
use crate::paint_mode::{PaintMode, StrokeIdGenerator};
use crate::painted_height::{self, Displaced, HeightPiece};
use crate::surface_cache::{SurfaceCache, describe_hit, raycast_world, visible_sides};

/// Component marking a mesh as paintable
#[derive(Component, Clone, Copy)]
pub struct PaintableMesh {
    /// Unique identifier for this mesh (used for stroke storage)
    pub mesh_id: u32,
    /// Storage mode (UV atlas or Ptex)
    pub storage_mode: MeshStorageMode,
}

/// Resource for generating unique mesh IDs
#[derive(Resource, Default)]
pub struct MeshIdGenerator {
    next_id: u32,
}

impl MeshIdGenerator {
    pub(crate) fn document_next_id(&self) -> u32 {
        self.next_id
    }
    pub(crate) fn from_document(next_id: u32) -> Self {
        Self { next_id }
    }
    /// Generate the next unique mesh ID
    pub fn next(&mut self) -> u32 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }
}

/// State for an in-progress mesh stroke
pub struct MeshStrokeState {
    /// Unique stroke identifier
    pub stroke_id: u64,
    /// Mesh ID this stroke is targeting
    pub mesh_id: u32,
    /// Timestamp when stroke started (milliseconds)
    pub start_time: u64,
    /// Last surface position, or `None` while the cursor is off the object.
    pub last_world_pos: Option<Vec3>,
    /// Last cursor position and pressure, for tracing the path between events.
    pub last_cursor: Option<(Vec2, f32)>,
    /// Last frame time for speed calculation
    pub last_time: f64,
}

/// Resource tracking mesh painting state
#[derive(Resource, Default)]
pub struct MeshPaintState {
    /// Current stroke state, if a mesh stroke is in progress
    pub current_stroke: Option<MeshStrokeState>,
    /// Entity of the mesh currently being painted
    pub active_mesh: Option<Entity>,
    /// Last cursor position of a press that has not reached an object yet
    pub(crate) approach: Option<(Vec2, f32)>,
}

/// Message for mesh painting actions
#[derive(Message, Debug, Clone)]
pub enum MeshPaintEvent {
    /// A stroke has started on a mesh
    StrokeStart {
        /// The mesh entity being painted
        mesh_entity: Entity,
        /// Mesh ID
        mesh_id: u32,
        /// Hit data including position, normal, UV, etc.
        hit: MeshHit,
        /// Unique stroke ID
        stroke_id: u64,
    },
    /// Pressure-bearing native contact; legacy mouse Start remains full pressure.
    StrokeStartWithPressure {
        mesh_entity: Entity,
        mesh_id: u32,
        hit: MeshHit,
        stroke_id: u64,
        pressure: f32,
    },
    /// Stroke continues with a new position
    StrokeMove {
        /// Hit data at the new position
        hit: MeshHit,
        /// Pressure value (0.0-1.0, defaults to 1.0 for mouse)
        pressure: f32,
        /// Speed in world units per second
        speed: f32,
    },
    /// Stroke has ended normally
    StrokeEnd,
    /// Stroke was cancelled
    StrokeCancel,
    StrokeBreak,
    History {
        mesh_entity: Entity,
        redo: bool,
    },
}

/// Plugin for mesh painting functionality
///
/// Note: This requires the `selection` feature to be enabled for mesh picking.
pub struct MeshPaintModePlugin;

impl Plugin for MeshPaintModePlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<MeshIdGenerator>()
            .init_resource::<MeshPaintState>()
            .add_message::<MeshPaintEvent>()
            .add_systems(
                Update,
                handle_mesh_paint_input
                    .after(crate::paint_mode::handle_paint_mode_toggle)
                    .after(crate::edit_mode::choose_initial_paint_target)
                    .after(crate::mesh_painting_system::sync_mesh_paint_owners)
                    .before(crate::mesh_painting_system::process_mesh_paint_events),
            );
    }
}

#[derive(Default)]
struct DirectPointer {
    reader: MessageCursor<WindowEvent>,
    cursor: Option<Vec2>,
    window: Option<Entity>,
    generation: u64,
    touch: Option<u64>,
    pressure: f32,
    keys: ButtonInput<KeyCode>,
}
/// Consume the actual app-arbitrated WindowEvent stream, including native contact
/// identity and force. Never synthesize scene mouse buttons from touch input.
pub(crate) fn handle_mesh_paint_input(world: &mut World) {
    world
        .run_system_cached(collect_mesh_paint_input)
        .expect("DirectUV input resources available");
}

fn collect_mesh_paint_input(world: &mut World, mut previous: Local<DirectPointer>) {
    use bevy::input::touch::TouchPhase;
    let raw: Vec<_> = world
        .get_resource::<Messages<WindowEvent>>()
        .map(|m| previous.reader.read(m).cloned().collect())
        .unwrap_or_default();
    if crate::frontend_input::native_scene_managed(world)
        && !world.contains_resource::<crate::frontend_input::NativePointerSegment>()
    {
        return;
    }
    let Some((window, focused, current_cursor)) = world
        .query_filtered::<(Entity, &Window), With<PrimaryWindow>>()
        .iter(world)
        .next()
        .map(|(e, w)| (e, w.focused, w.cursor_position()))
    else {
        return;
    };
    let generation = world
        .get_resource::<crate::project::ProjectState>()
        .map_or(0, |p| p.generation);
    if previous.window != Some(window) || previous.generation != generation {
        previous.cursor = None;
        previous.touch = None;
        previous.keys.reset_all();
        previous.window = Some(window);
        previous.generation = generation;
    }
    let arbitrated = world
        .get_resource::<crate::FrontendScenePointerInput>()
        .and_then(|s| s.events(window))
        .map(|e| e.to_vec());
    let segment = world.get_resource::<crate::frontend_input::NativePointerSegment>();
    let using_arbitration = segment.is_some() || arbitrated.is_some();
    let segment_native = segment.is_some();
    let finish = segment.is_none_or(|segment| segment.finish);
    let focused = segment.map_or(focused, |segment| segment.focused);
    let current_cursor = segment.map_or(current_cursor, |segment| segment.cursor);
    let left_down = segment.map_or_else(
        || {
            world
                .resource::<ButtonInput<MouseButton>>()
                .pressed(MouseButton::Left)
        },
        |segment| segment.left_down,
    );
    let batch = segment.map_or_else(
        || arbitrated.unwrap_or_else(|| raw.clone()),
        |segment| segment.events.clone(),
    );
    if segment_native {
        if segment.is_some_and(|segment| segment.reset_direct_contact) {
            previous.touch = None;
            previous.pressure = 1.;
        }
        previous.cursor = current_cursor;
    }
    let blocks = *world.resource::<FrontendInputBlockState>();
    // Retain chronological modifiers across frames: focus loss clears Bevy's
    // final ButtonInput before Update, even for a valid shortcut before the loss.
    let mut keys = previous.keys.clone();
    for event in &raw {
        match event {
            WindowEvent::KeyboardInput(e) if e.window == window => {
                if e.state.is_pressed() {
                    previous.keys.press(e.key_code);
                } else {
                    previous.keys.release(e.key_code);
                }
            }
            WindowEvent::KeyboardFocusLost(_) => previous.keys.reset_all(),
            WindowEvent::WindowFocused(e) if e.window == window && !e.focused => {
                previous.keys.reset_all()
            }
            _ => {}
        }
    }
    let active = world
        .get_resource::<PaintMode>()
        .is_some_and(|p| p.active && p.target == pentimento_ipc::PaintTarget::DirectUv);
    if !active {
        if crate::direct_uv_tool::is_direct(world) {
            crate::direct_uv_tool::restore_canvas(world);
        }
        previous.cursor = None;
        previous.touch = None;
        close_direct(world, true);
        return;
    }
    if !using_arbitration && blocks.blocks_pointer() {
        close_direct(world, previous.touch.is_some());
        previous.cursor = None;
        return;
    }
    if previous.cursor.is_none()
        && !batch
            .iter()
            .any(|e| matches!(e, WindowEvent::CursorMoved(_)))
    {
        previous.cursor = current_cursor.filter(|p| p.is_finite());
    }
    let first_focus = batch.iter().find_map(|e| match e {
        WindowEvent::WindowFocused(e) if e.window == window => Some(e.focused),
        _ => None,
    });
    if !focused && first_focus.is_none() {
        close_direct(world, previous.touch.is_some());
        previous.cursor = None;
        return;
    }
    let mut focus_lost = first_focus.map_or(!focused, |f| f);
    for event in batch {
        match event {
            WindowEvent::CursorMoved(e) if e.window == window && previous.touch.is_none() => {
                previous.cursor = (!focus_lost && e.position.is_finite()).then_some(e.position);
                if let Some(position) = previous.cursor {
                    let position = steadied(world, position);
                    move_direct(world, position, 1.);
                }
            }
            WindowEvent::MouseButtonInput(e)
                if e.window == window
                    && e.button == MouseButton::Left
                    && previous.touch.is_none() =>
            {
                if e.state.is_pressed() && !focus_lost {
                    if let Some(position) = previous.cursor {
                        press_direct(world, position, 1., &keys);
                    }
                } else if !e.state.is_pressed() {
                    close_direct(world, false);
                }
            }
            WindowEvent::TouchInput(e) if e.window == window => {
                if e.phase == TouchPhase::Started {
                    if previous.touch.is_some()
                        || world.resource::<MeshPaintState>().current_stroke.is_some()
                        || focus_lost
                    {
                        continue;
                    }
                    previous.touch = Some(e.id);
                }
                if previous.touch != Some(e.id) {
                    continue;
                }
                if e.phase == TouchPhase::Canceled {
                    close_direct(world, true);
                    previous.touch = None;
                    previous.cursor = None;
                    continue;
                }
                let pressure = if e.phase == TouchPhase::Ended && e.force.is_none() {
                    Some(previous.pressure)
                } else {
                    crate::touch_pressure(e.force)
                };
                if !e.position.is_finite() || pressure.is_none() {
                    close_direct(world, true);
                    previous.cursor = None;
                    if e.phase == TouchPhase::Ended {
                        previous.touch = None;
                    }
                    continue;
                }
                let pressure = pressure.unwrap();
                previous.pressure = pressure;
                previous.cursor = Some(e.position);
                match e.phase {
                    TouchPhase::Started => press_direct(world, e.position, pressure, &keys),
                    TouchPhase::Moved => {
                        let position = steadied(world, e.position);
                        move_direct(world, position, pressure);
                    }
                    TouchPhase::Ended => {
                        let position = steadied(world, e.position);
                        move_direct(world, position, pressure);
                        close_direct(world, false);
                        previous.touch = None;
                        previous.cursor = None;
                    }
                    TouchPhase::Canceled => unreachable!(),
                }
            }
            WindowEvent::WindowFocused(e) if e.window == window => {
                focus_lost = !e.focused;
                if focus_lost {
                    close_direct(world, previous.touch.is_some());
                    previous.touch = None;
                    previous.cursor = None;
                    keys.reset_all();
                }
            }
            WindowEvent::KeyboardInput(e) if e.window == window => {
                if e.state.is_pressed() {
                    keys.press(e.key_code);
                } else {
                    keys.release(e.key_code);
                }
                if e.state.is_pressed()
                    && !e.repeat
                    && !focus_lost
                    && (segment_native || !blocks.blocks_keyboard())
                {
                    if e.key_code == KeyCode::Escape {
                        crate::direct_uv_tool::cancel(world);
                    }
                    if e.key_code == KeyCode::KeyZ
                        && !(world.contains_resource::<crate::NativeSceneHistoryOwner>()
                            && world
                                .get_resource::<crate::FrontendSceneKeyboardInput>()
                                .is_some_and(|input| {
                                    input.events(crate::project_generation(world)).is_some()
                                }))
                        && (keys.pressed(KeyCode::ControlLeft)
                            || keys.pressed(KeyCode::ControlRight))
                    {
                        if let Some(entity) = world.resource::<PaintMode>().direct_target {
                            world.write_message(MeshPaintEvent::History {
                                mesh_entity: entity,
                                redo: keys.pressed(KeyCode::ShiftLeft)
                                    || keys.pressed(KeyCode::ShiftRight),
                            });
                        }
                    }
                }
            }
            _ => {}
        }
    }
    if finish && previous.touch.is_none() && !left_down {
        close_direct(world, false);
    }
    if !focused {
        previous.cursor = None;
    }
}
fn close_direct(world: &mut World, cancel: bool) {
    let approach = world.resource_mut::<MeshPaintState>().approach.take();
    if let Some((position, _)) = approach.filter(|_| !cancel) {
        // The gesture reached nothing paintable. Say so if it was on something.
        if let Some((entity, _)) = nearest(world, position)
            && let Err(message) = crate::paint_receivers::prepare(world, entity)
        {
            crate::direct_uv_tool::error(world, message);
        }
    }
    if world
        .resource_mut::<MeshPaintState>()
        .current_stroke
        .take()
        .is_some()
    {
        world.write_message(if cancel {
            MeshPaintEvent::StrokeCancel
        } else {
            MeshPaintEvent::StrokeEnd
        });
    }
    world.resource_mut::<MeshPaintState>().active_mesh = None;
}
/// Where a steadied brush is while the pointer is at `position`.
fn steadied(world: &mut World, position: Vec2) -> Vec2 {
    if world.resource::<MeshPaintState>().current_stroke.is_none() {
        return position;
    }
    world.resource_mut::<PaintMode>().tools.steady(position)
}
/// Press the brush. With Shift it first draws a straight line from where the last
/// stroke on this object ended.
fn press_direct(world: &mut World, position: Vec2, pressure: f32, keys: &ButtonInput<KeyCode>) {
    let mut mode = world.resource_mut::<PaintMode>();
    mode.tools.hold_keys(keys);
    mode.tools.trail = Some(position);
    let line =
        mode.tools.keys.shift && mode.tools.action() == crate::paint_tools::PressAction::Stroke;
    let end = mode.tools.surface_end.filter(|_| line);
    if let Some((entity, end)) = end
        && nearest(world, position).is_some_and(|(hit, _)| hit == entity)
        && let Some((camera, view)) = main_camera(world)
        && let Ok(from) = camera.world_to_viewport(
            &view,
            painted_height::seen_above(world, entity, end).unwrap_or(end),
        )
        // The end may have turned out of sight since.
        && nearest(world, from).is_some_and(|(hit, at)| {
            hit == entity && at.world_pos.distance(end) < 0.02 * view.translation().distance(end)
        })
    {
        start_direct(world, from, pressure);
        if world.resource::<MeshPaintState>().current_stroke.is_some() {
            move_direct(world, position, pressure);
            return;
        }
    }
    start_direct(world, position, pressure);
}
/// Follow the cursor over the surface. Pointer events can be far apart, so the
/// path between them is traced through the camera instead of cutting a straight
/// line through the object.
fn move_direct(world: &mut World, position: Vec2, pressure: f32) {
    if let Some(from) = world.resource::<MeshPaintState>().approach {
        approach_direct(world, from, (position, pressure));
    }
    let state = world.resource::<MeshPaintState>();
    let (Some(stroke), Some(owner)) = (state.current_stroke.as_ref(), state.active_mesh) else {
        return;
    };
    let from = stroke.last_cursor.unwrap_or((position, pressure));
    let mut previous = stroke.last_world_pos;
    let targets = pick_targets(world);
    let Some((camera, view)) = main_camera(world) else {
        return;
    };
    let radius = world
        .get_resource::<crate::MeshPaintingResource>()
        .map_or(0.1, |r| {
            r.brush_preset.size_for_pressure(pressure) * painting::SURFACE_BRUSH_UNIT * 0.5
        })
        .max(1.0e-4);
    let sample = |t: f32| {
        let cursor = from.0.lerp(position, t);
        let ray = camera.viewport_to_world(&view, cursor).ok()?;
        pick(&targets, &ray)
            .filter(|(target, _)| target.entity == owner)
            .map(|(target, hit)| (target, hit, ray.get_point(hit.t)))
    };
    // Coarse steps first; only gaps that matter on the surface are refined.
    let distance = from.0.distance(position);
    let steps = (distance / 6.0).ceil().clamp(1.0, 512.0) as u32;
    let finest = 0.5 / distance.max(0.5);
    let mut events = Vec::new();
    let mut at = 0.0f32;
    for step in 1..=steps {
        let goal = step as f32 / steps as f32;
        // Pending samples between `at` and `goal`, nearest last.
        let mut pending = vec![goal];
        while let Some(&t) = pending.last() {
            let hit = sample(t);
            let gap = match (&hit, previous) {
                (Some((_, _, p)), Some(q)) => p.distance(q),
                _ => 0.0,
            };
            let lost_edge = hit.is_some() != previous.is_some();
            if (gap > radius * 0.5 || lost_edge) && t - at > finest && pending.len() < 24 {
                pending.push((at + t) * 0.5);
                continue;
            }
            pending.pop();
            at = t;
            let Some((target, hit, point)) = hit else {
                if previous.take().is_some() {
                    events.push(MeshPaintEvent::StrokeBreak);
                }
                continue;
            };
            // Neighbouring pixels this far apart are different parts of the
            // object, one in front of the other.
            if gap > radius * 2.0 {
                events.push(MeshPaintEvent::StrokeBreak);
            }
            previous = Some(point);
            events.push(MeshPaintEvent::StrokeMove {
                hit: target.describe(world, &hit),
                pressure: from.1 + (pressure - from.1) * t,
                speed: 0.,
            });
        }
    }
    if let Some(stroke) = world
        .resource_mut::<MeshPaintState>()
        .current_stroke
        .as_mut()
    {
        stroke.last_cursor = Some((position, pressure));
        stroke.last_world_pos = previous;
    }
    for event in events {
        world.write_message(event);
    }
}
/// A press beside an object starts painting where the drag first crosses onto
/// one, so a stroke can sweep over the whole outline.
fn approach_direct(world: &mut World, from: (Vec2, f32), to: (Vec2, f32)) {
    let steps = (from.0.distance(to.0) / 2.0).ceil().clamp(1.0, 1024.0) as u32;
    let entry = main_camera(world).and_then(|(camera, view)| {
        let targets = pick_targets(world);
        (1..=steps).map(|i| i as f32 / steps as f32).find(|t| {
            camera
                .viewport_to_world(&view, from.0.lerp(to.0, *t))
                .ok()
                .and_then(|ray| pick(&targets, &ray))
                .is_some_and(|(hit, _)| crate::paint_receivers::eligible(world, hit.entity))
        })
    });
    world.resource_mut::<MeshPaintState>().approach = entry.is_none().then_some(to);
    if let Some(t) = entry {
        start_direct(world, from.0.lerp(to.0, t), from.1 + (to.1 - from.1) * t);
    }
}
fn start_direct(world: &mut World, position: Vec2, pressure: f32) {
    if world.resource::<MeshPaintState>().current_stroke.is_some() {
        return;
    }
    let target = nearest(world, position).map(|(entity, _)| entity);
    if !target.is_some_and(|entity| crate::paint_receivers::eligible(world, entity)) {
        // The drag may still reach an object, see `approach_direct`.
        world.resource_mut::<MeshPaintState>().approach = Some((position, pressure));
        return;
    }
    let Some(entity) = target else {
        return;
    };
    // Objects become paintable when first touched. That can replace the mesh
    // with an unwrapped copy, so the hit is taken afterwards.
    if let Err(message) = crate::paint_receivers::prepare(world, entity) {
        crate::direct_uv_tool::error(world, message);
        return;
    }
    let Some((_, hit)) = nearest(world, position).filter(|(hit, _)| *hit == entity) else {
        return;
    };
    let Some(p) = world.get::<PaintableMesh>(entity).copied() else {
        return;
    };
    if !crate::direct_uv_tool::admitted(world, entity) {
        crate::direct_uv_tool::error(
            world,
            "This DirectUV receiver is not ready or its paint ownership changed. Reopen or choose another supported receiver.",
        );
        return;
    }
    if let Some(layers) = world
        .resource::<crate::MeshPaintingResource>()
        .uv_layers(p.mesh_id)
    {
        if let Err(message) = layers.paintable() {
            crate::direct_uv_tool::error(world, message);
            return;
        }
    }
    let stroke_id = world.resource_mut::<StrokeIdGenerator>().next();
    let time = world.resource::<Time>().elapsed_secs_f64();
    let seen = painted_height::seen(world, entity, &hit);
    world.resource_mut::<MeshPaintState>().active_mesh = Some(entity);
    world.resource_mut::<MeshPaintState>().current_stroke = Some(MeshStrokeState {
        stroke_id,
        mesh_id: p.mesh_id,
        start_time: (time * 1000.) as u64,
        last_world_pos: Some(seen),
        last_cursor: Some((position, pressure)),
        last_time: time,
    });
    let mut mode = world.resource_mut::<PaintMode>();
    mode.direct_target = Some(entity);
    mode.target_notice = None;
    world.write_message(MeshPaintEvent::StrokeStartWithPressure {
        mesh_entity: entity,
        mesh_id: p.mesh_id,
        hit,
        stroke_id,
        pressure,
    });
}
/// A visible object as seen by the picker.
pub(crate) struct PickTarget {
    pub entity: Entity,
    pub transform: GlobalTransform,
    mesh: AssetId<Mesh>,
    surface: std::sync::Arc<SurfaceMesh>,
    /// The surface that is seen, if painted height moves it.
    shown: Option<std::sync::Arc<painting::ShownSurface>>,
    sides: FaceSides,
}
impl PickTarget {
    pub(crate) fn describe(&self, world: &World, hit: &SurfaceHit) -> MeshHit {
        // The asset was read to build this target within the same call.
        let meshes = world.resource::<Assets<Mesh>>();
        let mesh = meshes.get(self.mesh).expect("picked mesh asset");
        describe_hit(mesh, &self.surface, &self.transform, &hit.point)
    }
}

pub(crate) fn main_camera(world: &mut World) -> Option<(Camera, GlobalTransform)> {
    world
        .query_filtered::<(&Camera, &GlobalTransform), With<MainCamera>>()
        .iter(world)
        .next()
        .map(|(c, t)| (c.clone(), *t))
}

/// Every visible mesh occludes, even one that cannot receive paint.
pub(crate) fn pick_targets(world: &mut World) -> Vec<PickTarget> {
    let candidates: Vec<_> = world
        .query_filtered::<(
            Entity,
            &Mesh3d,
            &GlobalTransform,
            Option<&Visibility>,
            Option<&InheritedVisibility>,
            Option<&MeshMaterial3d<StandardMaterial>>,
            Option<&Displaced>,
        ), Without<HeightPiece>>()
        .iter(world)
        .filter(|(_, _, _, v, inherited, ..)| {
            v.is_none_or(|v| *v != Visibility::Hidden) && inherited.is_none_or(|v| v.get())
        })
        .map(|(e, m, t, _, _, material, displaced)| {
            let shown = displaced.and_then(|d| Some(d.surface()?.0.clone()));
            (e, m.0.id(), *t, material.map(|m| m.0.id()), shown)
        })
        .collect();
    world.init_resource::<SurfaceCache>();
    world.resource_scope(|world, mut cache: Mut<SurfaceCache>| {
        let meshes = world.resource_ref::<Assets<Mesh>>();
        let materials = world.resource::<Assets<StandardMaterial>>();
        candidates
            .into_iter()
            .filter_map(|(entity, mesh, transform, material, shown)| {
                let cull = material
                    .and_then(|id| materials.get(id))
                    .and_then(|m| m.cull_mode);
                Some(PickTarget {
                    entity,
                    mesh,
                    surface: cache.surface(&meshes, mesh)?,
                    shown,
                    sides: visible_sides(cull, &transform),
                    transform,
                })
            })
            .collect()
    })
}

/// The nearest visible surface along a ray. On a displaced object that is what is
/// seen, and the hit is the point of its real surface below it, where paint goes.
pub(crate) fn pick<'a>(
    targets: &'a [PickTarget],
    ray: &Ray3d,
) -> Option<(&'a PickTarget, SurfaceHit)> {
    targets
        .iter()
        .filter_map(|t| {
            let hit = match &t.shown {
                Some(shown) => {
                    let hit =
                        painted_height::raycast(shown, &t.surface, &t.transform, ray, t.sides)?;
                    SurfaceHit {
                        t: hit.t,
                        point: hit.point,
                    }
                }
                None => raycast_world(&t.surface, &t.transform, ray, t.sides)?,
            };
            Some((t, hit))
        })
        .min_by(|a, b| a.1.t.total_cmp(&b.1.t))
}

/// The visible surface under a cursor position.
pub(crate) fn nearest(world: &mut World, cursor: Vec2) -> Option<(Entity, MeshHit)> {
    let (camera, view) = main_camera(world)?;
    let ray = camera.viewport_to_world(&view, cursor).ok()?;
    let targets = pick_targets(world);
    let (target, hit) = pick(&targets, &ray)?;
    Some((target.entity, target.describe(world, &hit)))
}
