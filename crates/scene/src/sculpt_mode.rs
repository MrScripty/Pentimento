//! Sculpt mode for 3D mesh sculpting with dynamic tessellation
//!
//! Provides sculpting functionality:
//! - Ctrl+Tab to enter/exit sculpt mode (requires mesh selected)
//! - Brush-based deformation (Push, Pull, Smooth, etc.)
//! - Ctrl held at the press reverses the brush, Shift smooths instead
//! - Screen-space adaptive tessellation
//! - Mesh chunking for optimized GPU updates

use bevy::ecs::message::Message;
use bevy::input::mouse::MouseButton;
use bevy::math::Affine3A;
use bevy::prelude::*;
#[cfg(test)]
use bevy::window::CursorMoved;
use bevy::window::{PrimaryWindow, WindowEvent};
use painting::half_edge::HalfEdgeMesh;
use pentimento_ipc::{
    BevyToUi, EditMode, SculptBrushSettings, SculptCommand, SculptFalloff, SculptTool,
};
use sculpting::{
    BrushInput, BrushPreset, ChunkConfig, ChunkedMesh, DeformationType, FalloffCurve,
    PipelineConfig, RenderMesh, ScreenSpaceConfig, SculptingPipeline, StrokeModifiers,
    TessellationConfig, TessellationMode, partition_mesh,
};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::OutboundUiMessages;
use crate::camera::MainCamera;
use crate::edit_mode::EditModeState;
use crate::frontend_input::{
    FrontendInputBlockState, FrontendSceneKeyboardInput, FrontendScenePointerInput,
};
use crate::paint_mode::StrokeIdGenerator;
use crate::pixel_coverage::{PixelCoverageState, estimate_pixel_coverage_cpu};
use crate::render_camera::{ActiveRenderCamera, RenderCamera};
use crate::sculpt_picking::{PointerView, StrokeTrace};
#[cfg(feature = "selection")]
use crate::selection::Selected;

/// Mode for interactive brush adjustment (Blender-style F key)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BrushAdjustMode {
    /// Not adjusting
    #[default]
    None,
    /// Adjusting brush radius (F key)
    Radius,
    /// Adjusting brush strength (Shift+F key)
    Strength,
}

/// Resource tracking sculpt mode state
#[derive(Resource)]
pub struct SculptState {
    /// Whether sculpt mode is currently active
    pub active: bool,
    /// Entity currently being sculpted
    pub target_entity: Option<Entity>,
    /// Current deformation type
    pub deformation_type: DeformationType,
    /// Brush radius in mesh-local units
    pub brush_radius: f32,
    /// Brush strength (0.0 - 1.0)
    pub brush_strength: f32,
    /// Brush hardness (0.0 - 1.0). Defines the inner zone of full strength.
    pub brush_hardness: f32,
    /// Explicit post-dab smoothing override; None preserves existing tool defaults.
    pub brush_autosmooth: Option<f32>,
    /// Falloff curve type for the brush
    pub brush_falloff: FalloffCurve,
    /// Tessellation configuration
    pub tessellation_config: TessellationConfig,
    /// Chunk sizing configuration
    pub chunk_config: ChunkConfig,
    /// Current stroke ID (if stroke in progress)
    pub current_stroke_id: Option<u64>,
    /// Last world position of the active stroke
    pub last_world_pos: Option<Vec3>,
    /// Pointer gesture behind the active stroke
    pub(crate) trace: Option<StrokeTrace>,
    /// Last frame time for timing
    pub last_time: f64,
    /// Current brush adjustment mode (F key interaction)
    pub adjust_mode: BrushAdjustMode,
    /// Starting cursor position when adjustment began
    pub adjust_start_cursor: Option<Vec2>,
    /// Starting value when adjustment began
    pub adjust_start_value: f32,
    /// A brush-adjustment confirmation owns its whole left-button press.
    pub suppress_left_until_release: bool,
}

impl Default for SculptState {
    fn default() -> Self {
        Self {
            active: false,
            target_entity: None,
            deformation_type: DeformationType::Push,
            brush_radius: 0.5,
            brush_strength: 1.0,
            brush_hardness: 0.5,
            brush_autosmooth: None,
            brush_falloff: FalloffCurve::Smooth,
            tessellation_config: TessellationConfig::default(),
            chunk_config: ChunkConfig::default(),
            current_stroke_id: None,
            last_world_pos: None,
            trace: None,
            last_time: 0.0,
            adjust_mode: BrushAdjustMode::None,
            adjust_start_cursor: None,
            adjust_start_value: 0.0,
            suppress_left_until_release: false,
        }
    }
}

/// Resource holding the active sculpting data
#[derive(Resource, Default)]
pub struct SculptingData {
    /// The chunked mesh being sculpted
    pub chunked_mesh: Option<ChunkedMesh>,
    /// The sculpting pipeline
    pub pipeline: Option<SculptingPipeline>,
    /// Chunk entities spawned for visualization
    pub chunk_entities: Vec<Entity>,
    /// Original mesh handle for restoration
    pub original_mesh_handle: Option<Handle<Mesh>>,
    /// Mesh ID for stroke tracking
    pub mesh_id: u32,
    /// Inverse transform for world-to-local conversion
    pub inverse_transform: Option<Affine3A>,
    /// Model matrix (local-to-world) for screen-space tessellation.
    /// Vertex positions in HalfEdgeMesh are in local space; this matrix
    /// is needed to correctly compute screen-space edge lengths.
    pub model_matrix: Option<Mat4>,
    /// Layout of the chunks in the target's mesh asset.
    pub(crate) render_mesh: RenderMesh,
    /// Counts published geometry changes, so derived values know when to refresh.
    pub(crate) geometry_revision: u64,
}

/// Message for sculpt mode events
#[derive(Message, Debug, Clone)]
pub enum SculptEvent {
    /// Enter sculpt mode for the specified entity
    Enter {
        entity: Entity,
    },
    /// Exit sculpt mode
    Exit,
    /// Set the deformation type
    SetDeformationType(DeformationType),
    /// Set brush radius
    SetBrushRadius(f32),
    /// Set brush strength
    SetBrushStrength(f32),
    /// Start a sculpt stroke
    StrokeStart {
        /// World-space position where stroke started
        world_pos: Vec3,
        /// Surface normal at hit point
        normal: Vec3,
        /// Unique stroke ID
        stroke_id: u64,
    },
    /// The cursor left the surface and returned here: do not work the gap between
    StrokeLand {
        /// World-space position
        world_pos: Vec3,
    },
    /// Continue a sculpt stroke
    StrokeMove {
        /// World-space position
        world_pos: Vec3,
        /// Surface normal at hit point
        normal: Vec3,
        /// Pressure value (0.0-1.0)
        pressure: f32,
    },
    /// End a sculpt stroke
    StrokeEnd,
    /// Cancel a sculpt stroke
    StrokeCancel,
    Undo,
    Redo,
    // Resolve native shortcuts against actual mode in the event consumer. An
    // Enter can fail, so the keyboard producer must not speculate about mode.
    NativeFrameBegin {
        generation: u64,
    },
    NativePointerPress {
        position: Option<Vec2>,
        stroke_id: u64,
    },
    NativePointerMove {
        position: Vec2,
    },
    NativePointerRelease,
    NativeFrameEnd {
        left_down: bool,
    },
    KeyboardCancel,
    KeyboardUndo,
    KeyboardRedo,
    KeyboardAdjustStart {
        strength: bool,
        cursor: Option<Vec2>,
    },
    KeyboardAdjustConfirm,
    KeyboardPaintToggle,
    KeyboardToggle {
        entity: Option<Entity>,
    },
}

/// Internal frame buffer is separate from public SculptEvent messages. Idle
/// hover/frame bookkeeping must not make document operations appear pending.
#[derive(Resource, Default)]
struct NativeSculptFrame {
    generation: u64,
    origin: (bool, bool, Option<Vec2>),
    events: Vec<NativeSceneEvent>,
}

#[derive(Clone)]
struct NativeSceneEvent {
    raw: Option<WindowEvent>,
    sculpt: Option<SculptEvent>,
}

#[derive(Default)]
struct NativePaintOwnership {
    generation: u64,
    canvas: Option<(Entity, u64)>,
    direct: Option<(Entity, u64)>,
    sample: Option<Entity>,
    canvas_sampled: bool,
    reset_direct_contact: bool,
}

/// Observe public lifecycle provenance without consuming another owner's queue.
#[derive(Default)]
struct NativePaintPublicCursor {
    canvas: bevy::ecs::message::MessageCursor<crate::PaintEvent>,
    #[cfg(feature = "mesh_painting")]
    direct: bevy::ecs::message::MessageCursor<crate::MeshPaintEvent>,
}

/// Plugin for sculpt mode functionality
pub struct SculptModePlugin;

impl Plugin for SculptModePlugin {
    fn build(&self, app: &mut App) {
        let dispatch = handle_sculpt_events
            .after(crate::paint_mode::handle_paint_input)
            .after(crate::painting_system::setup_canvas_textures)
            .before(crate::painting_system::process_paint_events)
            .before(crate::painting_system::extract_dirty_tiles);
        #[cfg(feature = "mesh_painting")]
        let dispatch = dispatch
            .after(crate::mesh_paint_mode::handle_mesh_paint_input)
            .after(crate::mesh_painting_system::setup_mesh_paint_textures)
            .after(crate::mesh_painting_system::sync_mesh_paint_owners)
            .before(crate::mesh_painting_system::process_mesh_paint_events)
            .before(crate::mesh_painting_system::upload_mesh_dirty_tiles);
        app.init_resource::<NativeSculptFrame>()
            .init_resource::<crate::NativeSceneHistoryOwner>()
            .init_resource::<SculptState>()
            .init_resource::<SculptingData>()
            .add_message::<SculptEvent>()
            .add_systems(
                Update,
                (
                    update_sculpt_screen_config,
                    update_sculpt_budget,
                    handle_sculpt_mode_hotkey,
                    handle_brush_adjustment,
                    handle_sculpt_input,
                    dispatch,
                    sync_sculpt_chunks_to_gpu,
                    render_sculpt_brush_gizmo,
                )
                    .chain(),
            );
    }
}

/// Update the pipeline's screen-space configuration from the camera.
///
/// This is essential for tessellation to work correctly - without valid
/// camera data, edge length calculations will be wrong.
fn update_sculpt_screen_config(
    sculpt_state: Res<SculptState>,
    mut sculpting_data: ResMut<SculptingData>,
    camera_query: Query<(&Camera, &GlobalTransform), With<MainCamera>>,
    windows: Query<&Window, With<PrimaryWindow>>,
) {
    if !sculpt_state.active {
        return;
    }

    let Ok((camera, camera_transform)) = camera_query.single() else {
        warn!("update_sculpt_screen_config: no camera found");
        return;
    };

    let Ok(window) = windows.single() else {
        warn!("update_sculpt_screen_config: no window found");
        return;
    };

    // Extract model matrix before mutable borrow of pipeline
    let model_matrix = sculpting_data.model_matrix.unwrap_or(Mat4::IDENTITY);

    if let Some(pipeline) = &mut sculpting_data.pipeline {
        // Build view-projection matrix
        let view_matrix = camera_transform.affine().inverse();
        let projection = camera.clip_from_view();
        let view_projection = projection * view_matrix;

        // Log the first update to verify values are reasonable
        static LOGGED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if !LOGGED.swap(true, std::sync::atomic::Ordering::Relaxed) {
            info!(
                "update_sculpt_screen_config: viewport={}x{}, camera_pos={:?}",
                window.width(),
                window.height(),
                camera_transform.translation()
            );
        }

        // Use the model matrix (local-to-world) so tessellation correctly
        // evaluates screen-space edge lengths from local-space vertex positions.
        let screen_config = ScreenSpaceConfig::with_model_matrix(
            view_projection,
            model_matrix,
            window.width(),
            window.height(),
        );

        pipeline.update_screen_config(screen_config);
    }
}

/// Update the pipeline's vertex budget from the render camera's pixel coverage.
///
/// When in `BudgetCurvature` tessellation mode, this system:
/// 1. Reads the render camera's transform and projection
/// 2. Projects all mesh triangles through the render camera
/// 3. Counts pixel coverage (with backface culling + frustum clipping)
/// 4. Updates the pipeline's vertex budget
///
/// The scan visits every triangle, so it runs only when the view or the published
/// surface changed, and never during a stroke.
fn update_sculpt_budget(
    sculpt_state: Res<SculptState>,
    mut sculpting_data: ResMut<SculptingData>,
    mut coverage_state: ResMut<PixelCoverageState>,
    render_camera_query: Query<(&RenderCamera, &GlobalTransform)>,
    active_render_camera: Res<ActiveRenderCamera>,
    mut measured: Local<Option<(Mat4, UVec2, u64)>>,
) {
    if !sculpt_state.active {
        *measured = None;
        return;
    }
    if sculpt_state.current_stroke_id.is_some() {
        return;
    }

    // Only run for BudgetCurvature mode
    if sculpt_state.tessellation_config.mode != TessellationMode::BudgetCurvature {
        return;
    }

    // Need an active render camera
    let Some(render_cam_entity) = active_render_camera.entity else {
        return;
    };

    let Ok((render_camera, render_cam_transform)) = render_camera_query.get(render_cam_entity)
    else {
        return;
    };

    let model_matrix = sculpting_data.model_matrix.unwrap_or(Mat4::IDENTITY);
    let view_projection = render_camera.view_projection(render_cam_transform);
    let inputs = (
        view_projection * model_matrix,
        render_camera.resolution,
        sculpting_data.geometry_revision,
    );
    if *measured == Some(inputs) {
        return;
    }
    *measured = Some(inputs);

    // Compute pixel coverage across all chunks
    let mut total_coverage: u32 = 0;

    if let Some(chunked_mesh) = &sculpting_data.chunked_mesh {
        for chunk in chunked_mesh.chunks.values() {
            // Extract positions and build index list from chunk mesh
            let positions: Vec<Vec3> = chunk.mesh.vertices().iter().map(|v| v.position).collect();
            let mut indices: Vec<u32> = Vec::new();
            for face in chunk.mesh.faces() {
                let verts = chunk.mesh.get_face_vertices(face.id);
                if verts.len() >= 3 {
                    for i in 1..(verts.len() - 1) {
                        indices.push(verts[0].0);
                        indices.push(verts[i].0);
                        indices.push(verts[i + 1].0);
                    }
                }
            }

            total_coverage += estimate_pixel_coverage_cpu(
                &positions,
                &indices,
                &model_matrix,
                &view_projection,
                render_camera.resolution,
            );
        }

        // Clamp to max possible pixels
        let max_pixels = render_camera.total_pixels();
        total_coverage = total_coverage.min(max_pixels);
    }

    // Update coverage state resource
    coverage_state.pixel_count = total_coverage;
    coverage_state.max_vertices = render_camera.max_vertices_for_mesh(total_coverage as f32);
    coverage_state.stale = false;

    // Update pipeline budget
    if let Some(pipeline) = &mut sculpting_data.pipeline {
        pipeline.update_budget_from_coverage(total_coverage);
    }
}

/// Handle Ctrl+Tab to toggle sculpt mode
///
/// Ctrl+Tab enters sculpt mode when a mesh is selected.
/// If already in sculpt mode, Ctrl+Tab exits.
#[cfg(feature = "selection")]
fn handle_sculpt_mode_hotkey(
    key_input: Res<ButtonInput<KeyCode>>,
    edit_mode: Res<EditModeState>,
    selected_meshes: Query<Entity, (With<Selected>, With<Mesh3d>)>,
    input_blocks: Res<FrontendInputBlockState>,
    mut events: MessageWriter<SculptEvent>,
    native_keys: Option<Res<FrontendSceneKeyboardInput>>,
    project: Option<Res<crate::project::ProjectState>>,
) {
    let generation = project.as_ref().map_or(0, |p| p.generation());
    if native_keys
        .as_ref()
        .and_then(|native| native.events(generation))
        .is_some()
    {
        return;
    }
    if input_blocks.blocks_keyboard() {
        return;
    }

    // Check for Ctrl modifier
    let ctrl = key_input.pressed(KeyCode::ControlLeft) || key_input.pressed(KeyCode::ControlRight);
    let tab = key_input.just_pressed(KeyCode::Tab);
    if edit_mode.mode == EditMode::Sculpt {
        if key_input.just_pressed(KeyCode::Escape) {
            events.write(SculptEvent::StrokeCancel);
        }
        if ctrl && key_input.just_pressed(KeyCode::KeyZ) {
            let shift =
                key_input.pressed(KeyCode::ShiftLeft) || key_input.pressed(KeyCode::ShiftRight);
            events.write(if shift {
                SculptEvent::Redo
            } else {
                SculptEvent::Undo
            });
            return;
        }
        if ctrl && key_input.just_pressed(KeyCode::KeyY) {
            events.write(SculptEvent::Redo);
            return;
        }
    }

    if !ctrl || !tab {
        return;
    }

    // If already in sculpt mode, exit
    if edit_mode.mode == EditMode::Sculpt {
        events.write(SculptEvent::Exit);
        return;
    }

    // If we have a mesh selected, enter sculpt mode
    if let Ok(entity) = selected_meshes.single() {
        events.write(SculptEvent::Enter { entity });
    }
}

/// Stub for non-selection builds
#[cfg(not(feature = "selection"))]
fn handle_sculpt_mode_hotkey() {}

/// Handle Blender-style brush adjustment (F for radius, Shift+F for strength)
///
/// - Press F: Begin radius adjustment, drag mouse horizontally to resize
/// - Press Shift+F: Begin strength adjustment, drag mouse horizontally to change
/// - Click or press Enter: Confirm adjustment
/// - Press Escape: Cancel adjustment and restore original value
fn handle_brush_adjustment(
    key_input: Res<ButtonInput<KeyCode>>,
    mouse_button: Res<ButtonInput<MouseButton>>,
    windows: Query<&Window, With<PrimaryWindow>>,
    mut sculpt_state: ResMut<SculptState>,
    mut sculpting_data: ResMut<SculptingData>,
    input_blocks: Res<FrontendInputBlockState>,
    native_keys: Option<Res<FrontendSceneKeyboardInput>>,
    project: Option<Res<crate::project::ProjectState>>,
) {
    let generation = project.as_ref().map_or(0, |p| p.generation());
    let native = native_keys
        .as_ref()
        .and_then(|input| input.events(generation))
        .is_some();
    if native {
        return;
    }
    if (!native && input_blocks.blocks_keyboard()) || input_blocks.blocks_pointer() {
        return;
    }

    // Only active in sculpt mode
    if !sculpt_state.active {
        return;
    }

    let Ok(window) = windows.single() else {
        return;
    };

    let cursor_pos = window.cursor_position();
    let shift = key_input.pressed(KeyCode::ShiftLeft) || key_input.pressed(KeyCode::ShiftRight);

    // Check for starting adjustment mode
    if !native
        && key_input.just_pressed(KeyCode::KeyF)
        && sculpt_state.adjust_mode == BrushAdjustMode::None
    {
        if shift {
            // Shift+F: Strength adjustment
            sculpt_state.adjust_mode = BrushAdjustMode::Strength;
            sculpt_state.adjust_start_cursor = cursor_pos;
            sculpt_state.adjust_start_value = sculpt_state.brush_strength;
            info!(
                "Brush strength adjustment: drag horizontally (current: {:.2})",
                sculpt_state.brush_strength
            );
        } else {
            // F: Radius adjustment
            sculpt_state.adjust_mode = BrushAdjustMode::Radius;
            sculpt_state.adjust_start_cursor = cursor_pos;
            sculpt_state.adjust_start_value = sculpt_state.brush_radius;
            info!(
                "Brush radius adjustment: drag horizontally (current: {:.2})",
                sculpt_state.brush_radius
            );
        }
        return;
    }

    // Handle active adjustment
    if sculpt_state.adjust_mode != BrushAdjustMode::None {
        // Cancel with Escape
        if !native && key_input.just_pressed(KeyCode::Escape) {
            match sculpt_state.adjust_mode {
                BrushAdjustMode::Radius => {
                    sculpt_state.brush_radius = sculpt_state.adjust_start_value;
                    // Update pipeline
                    if let Some(pipeline) = &mut sculpting_data.pipeline {
                        let mut preset = pipeline.brush_preset().clone();
                        preset.radius = sculpt_state.brush_radius;
                        pipeline.set_brush_preset(preset);
                    }
                    info!(
                        "Radius adjustment cancelled, restored to {:.2}",
                        sculpt_state.brush_radius
                    );
                }
                BrushAdjustMode::Strength => {
                    sculpt_state.brush_strength = sculpt_state.adjust_start_value;
                    // Update pipeline
                    if let Some(pipeline) = &mut sculpting_data.pipeline {
                        let mut preset = pipeline.brush_preset().clone();
                        preset.strength = sculpt_state.brush_strength;
                        pipeline.set_brush_preset(preset);
                    }
                    info!(
                        "Strength adjustment cancelled, restored to {:.2}",
                        sculpt_state.brush_strength
                    );
                }
                BrushAdjustMode::None => {}
            }
            sculpt_state.adjust_mode = BrushAdjustMode::None;
            sculpt_state.adjust_start_cursor = None;
            return;
        }

        // Confirm with Enter or Left Click
        if (!native && key_input.just_pressed(KeyCode::Enter))
            || mouse_button.just_pressed(MouseButton::Left)
        {
            // The next chained system sees this same ButtonInput. Keep the
            // confirmation press consumed until release, even after this mode ends.
            sculpt_state.suppress_left_until_release = mouse_button.just_pressed(MouseButton::Left);
            match sculpt_state.adjust_mode {
                BrushAdjustMode::Radius => {
                    info!("Brush radius set to {:.2}", sculpt_state.brush_radius);
                }
                BrushAdjustMode::Strength => {
                    info!("Brush strength set to {:.2}", sculpt_state.brush_strength);
                }
                BrushAdjustMode::None => {}
            }
            sculpt_state.adjust_mode = BrushAdjustMode::None;
            sculpt_state.adjust_start_cursor = None;
            return;
        }

        // Update value based on mouse movement
        if let (Some(start_pos), Some(current_pos)) = (sculpt_state.adjust_start_cursor, cursor_pos)
        {
            let delta_x = current_pos.x - start_pos.x;
            // Scale: 200 pixels = double/halve for radius, 200 pixels = ±0.5 for strength
            let sensitivity = 200.0;

            match sculpt_state.adjust_mode {
                BrushAdjustMode::Radius => {
                    // Exponential scaling for radius (more intuitive)
                    let factor = (delta_x / sensitivity).exp2();
                    let new_radius = (sculpt_state.adjust_start_value * factor)
                        .max(0.01)
                        .min(10.0);
                    sculpt_state.brush_radius = new_radius;

                    // Update pipeline
                    if let Some(pipeline) = &mut sculpting_data.pipeline {
                        let mut preset = pipeline.brush_preset().clone();
                        preset.radius = new_radius;
                        pipeline.set_brush_preset(preset);
                    }
                }
                BrushAdjustMode::Strength => {
                    // Linear scaling for strength
                    let delta = delta_x / sensitivity;
                    let new_strength = (sculpt_state.adjust_start_value + delta).clamp(0.0, 1.0);
                    sculpt_state.brush_strength = new_strength;

                    // Update pipeline
                    if let Some(pipeline) = &mut sculpting_data.pipeline {
                        let mut preset = pipeline.brush_preset().clone();
                        preset.strength = new_strength;
                        pipeline.set_brush_preset(preset);
                    }
                }
                BrushAdjustMode::None => {}
            }
        }
    }
}

fn native_sculpt_shortcut(
    key: &pentimento_ipc::KeyboardEvent,
    cursor: Option<Vec2>,
    selected: Option<Entity>,
) -> Option<SculptEvent> {
    if !key.pressed {
        return None;
    }
    match key.code.as_str() {
        "Escape" => Some(SculptEvent::KeyboardCancel),
        "Enter" => Some(SculptEvent::KeyboardAdjustConfirm),
        _ if key.modifiers.alt_graph => None,
        "KeyF" => Some(SculptEvent::KeyboardAdjustStart {
            strength: key.modifiers.shift,
            cursor,
        }),
        "KeyZ" if key.modifiers.ctrl => Some(if key.modifiers.shift {
            SculptEvent::KeyboardRedo
        } else {
            SculptEvent::KeyboardUndo
        }),
        "KeyY" if key.modifiers.ctrl => Some(SculptEvent::KeyboardRedo),
        "Tab" if key.modifiers.ctrl => Some(SculptEvent::KeyboardToggle { entity: selected }),
        "Tab" if key.modifiers.shift => Some(SculptEvent::KeyboardPaintToggle),
        _ => None,
    }
}

/// Handle ordered pointer samples without dropping press/release-frame motion.
fn handle_sculpt_input(
    mouse_button: Res<ButtonInput<MouseButton>>,
    windows: Query<(Entity, &Window), With<PrimaryWindow>>,
    mut window_events: MessageReader<WindowEvent>,
    mut last_cursor: Local<(Option<Vec2>, u64)>,
    project: Option<Res<crate::project::ProjectState>>,
    camera_query: Query<(&Camera, &GlobalTransform), With<MainCamera>>,
    transforms: Query<&GlobalTransform>,
    sculpting_data: Res<SculptingData>,
    mut sculpt_state: ResMut<SculptState>,
    mut stroke_id_gen: ResMut<StrokeIdGenerator>,
    mut sculpt_events: MessageWriter<SculptEvent>,
    input_blocks: Res<FrontendInputBlockState>,
    native_keys: Option<Res<FrontendSceneKeyboardInput>>,
    admitted_pointer: Option<Res<FrontendScenePointerInput>>,
    selected_meshes: Query<Entity, (With<Selected>, With<Mesh3d>)>,
    (mut native_frame, keys): (
        Option<ResMut<NativeSculptFrame>>,
        Option<Res<ButtonInput<KeyCode>>>,
    ),
) {
    let generation = project.as_ref().map_or(0, |p| p.generation);
    if let Some(frame) = native_frame.as_mut() {
        frame.events.clear();
        frame.generation = generation;
    }
    if last_cursor.1 != generation {
        *last_cursor = (None, generation);
    }
    let Ok((window_entity, window)) = windows.single() else {
        window_events.clear();
        return;
    };
    // Read our own ordered stream. Other frontend/scene readers retain theirs.
    // Track hover even during blocked or inactive frames, but never replay it.
    let batch: Vec<_> = window_events.read().cloned().collect();
    if let Some(keys) = native_keys
        .as_ref()
        .and_then(|input| input.events(generation))
    {
        let Some(mut frame) = native_frame else {
            return;
        };
        frame.origin = native_keys.as_ref().unwrap().pointer_origin();
        frame.events.push(NativeSceneEvent {
            raw: None,
            sculpt: Some(SculptEvent::NativeFrameBegin { generation }),
        });
        let mut keys = keys.iter();
        let admitted = admitted_pointer
            .as_ref()
            .and_then(|input| input.events(window_entity))
            .unwrap_or(&[]);
        for event in admitted {
            let sculpt = match event {
                WindowEvent::KeyboardInput(event) if !event.repeat => {
                    keys.next().and_then(|(key, cursor)| {
                        native_sculpt_shortcut(key, *cursor, selected_meshes.single().ok())
                    })
                }
                WindowEvent::CursorMoved(event) => {
                    last_cursor.0 = Some(event.position);
                    Some(SculptEvent::NativePointerMove {
                        position: event.position,
                    })
                }
                WindowEvent::MouseButtonInput(event) if event.button == MouseButton::Left => {
                    Some(if event.state.is_pressed() {
                        SculptEvent::NativePointerPress {
                            position: last_cursor.0.or(frame.origin.2),
                            stroke_id: stroke_id_gen.next(),
                        }
                    } else {
                        SculptEvent::NativePointerRelease
                    })
                }
                WindowEvent::WindowFocused(event) if !event.focused => {
                    last_cursor.0 = None;
                    Some(SculptEvent::NativePointerRelease)
                }
                _ => None,
            };
            frame.events.push(NativeSceneEvent {
                raw: Some(event.clone()),
                sculpt,
            });
        }
        frame.events.push(NativeSceneEvent {
            raw: None,
            sculpt: Some(SculptEvent::NativeFrameEnd {
                left_down: mouse_button.pressed(MouseButton::Left),
            }),
        });
        return;
    }
    let prior_cursor = last_cursor.0;
    let mut cursor = prior_cursor;
    let mut has_cursor_event = false;
    for event in &batch {
        if let WindowEvent::CursorMoved(event) = event {
            if event.window == window_entity {
                last_cursor.0 = Some(event.position);
                has_cursor_event = true;
            }
        }
    }
    // If no movement occurred this frame, Window's position is a valid fallback
    // for a press. With later moves, its final position cannot identify origin.
    if cursor.is_none() && !has_cursor_event {
        cursor = window.cursor_position();
    }

    if sculpt_state.suppress_left_until_release {
        if sculpt_state.current_stroke_id.is_some() {
            sculpt_events.write(SculptEvent::StrokeEnd);
        }
        if !mouse_button.pressed(MouseButton::Left) {
            sculpt_state.suppress_left_until_release = false;
        }
        return;
    }
    if input_blocks.blocks_pointer() || !window.focused {
        if sculpt_state.current_stroke_id.is_some() {
            sculpt_events.write(SculptEvent::StrokeEnd);
        }
        return;
    }
    if !sculpt_state.active || sculpt_state.adjust_mode != BrushAdjustMode::None {
        return;
    }
    let Some(target_entity) = sculpt_state.target_entity else {
        return;
    };
    let Ok((camera, camera_transform)) = camera_query.single() else {
        return;
    };
    let Ok(transform) = transforms.get(target_entity) else {
        return;
    };
    let Some(mesh) = &sculpting_data.chunked_mesh else {
        return;
    };
    let view = PointerView {
        camera,
        camera_transform,
        transform,
    };

    // Event handling follows after this system, so a stroke started in this
    // batch is tracked locally until its queued Start/Move/End events execute.
    let mut open_stroke = sculpt_state.current_stroke_id;
    let mut focus_lost = false;
    for event in batch {
        match event {
            WindowEvent::CursorMoved(event) if event.window == window_entity => {
                cursor = Some(event.position);
                let radius = sculpt_state.brush_radius;
                let trace = sculpt_state.trace.as_mut();
                if let Some(trace) = trace.filter(|t| Some(t.stroke_id) == open_stroke) {
                    for cursor in trace.path(event.position, &view, radius) {
                        let Some(sample) = trace.sample(cursor, &view, mesh) else {
                            continue;
                        };
                        if sample.landed {
                            sculpt_events.write(SculptEvent::StrokeLand {
                                world_pos: sample.world_pos,
                            });
                        }
                        sculpt_events.write(SculptEvent::StrokeMove {
                            world_pos: sample.world_pos,
                            normal: sample.normal,
                            pressure: 1.,
                        });
                    }
                }
            }
            WindowEvent::MouseButtonInput(event)
                if event.window == window_entity && event.button == MouseButton::Left =>
            {
                if event.state == bevy::input::ButtonState::Pressed {
                    if open_stroke.is_none()
                        && !focus_lost
                        && let Some(cursor) = cursor
                        && let Some((world_pos, normal)) = view.hit(cursor, mesh)
                    {
                        let stroke_id = stroke_id_gen.next();
                        let grab = sculpt_state.deformation_type == DeformationType::Grab
                            && !stroke_modifiers(keys.as_deref()).smooth;
                        sculpt_state.trace =
                            Some(StrokeTrace::new(stroke_id, cursor, world_pos, grab));
                        sculpt_events.write(SculptEvent::StrokeStart {
                            world_pos,
                            normal,
                            stroke_id,
                        });
                        open_stroke = Some(stroke_id);
                    }
                } else if open_stroke.take().is_some() {
                    sculpt_events.write(SculptEvent::StrokeEnd);
                }
            }
            WindowEvent::WindowFocused(event) if event.window == window_entity => {
                focus_lost = !event.focused;
                if focus_lost {
                    if open_stroke.take().is_some() {
                        sculpt_events.write(SculptEvent::StrokeEnd);
                    }
                    cursor = None;
                    last_cursor.0 = None;
                }
            }
            _ => {}
        }
    }
    // A stationary cursor adds nothing: its dab is already on the surface.
    if open_stroke.is_some() && !mouse_button.pressed(MouseButton::Left) {
        // Account for a host reset (e.g. focus loss) without a release message.
        sculpt_events.write(SculptEvent::StrokeEnd);
    }
}

/// Modifier keys held now, as sampled by the press that begins a stroke.
fn stroke_modifiers(keys: Option<&ButtonInput<KeyCode>>) -> StrokeModifiers {
    let held = |pair| keys.is_some_and(|keys| keys.any_pressed(pair));
    let smooth = held([KeyCode::ShiftLeft, KeyCode::ShiftRight]);
    StrokeModifiers {
        invert: !smooth && held([KeyCode::ControlLeft, KeyCode::ControlRight]),
        smooth,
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

/// Run one sample of the active stroke through the pipeline. A rejected stroke is
/// rolled back, reported and closed.
fn apply_stroke_input(
    input: BrushInput,
    state: &mut SculptState,
    data: &mut SculptingData,
    outbound: &mut OutboundUiMessages,
) {
    let (Some(pipeline), Some(mesh)) = (&mut data.pipeline, &mut data.chunked_mesh) else {
        return;
    };
    let started = std::time::Instant::now();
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

/// Handle sculpt mode events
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

fn handle_sculpt_events(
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

fn apply_sculpt_event(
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
        Option<&crate::project::ProjectSculptGeometry>,
    )>,
    mut meshes: ResMut<Assets<Mesh>>,
    material_query: Query<&MeshMaterial3d<StandardMaterial>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut commands: Commands,
    time: Res<Time>,
    native_params: (
        Query<(&Camera, &GlobalTransform), With<MainCamera>>,
        Local<(u64, Option<u64>)>,
        Option<Res<ButtonInput<KeyCode>>>,
    ),
) {
    let (native_camera, mut native_stroke, keys) = native_params;
    for event in std::iter::once(&event) {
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
                stroke_id,
            } => {
                if !sculpt_state.active {
                    continue;
                }
                if sculpt_state.adjust_mode != BrushAdjustMode::None {
                    sculpt_state.adjust_mode = BrushAdjustMode::None;
                    sculpt_state.adjust_start_cursor = None;
                    sculpt_state.suppress_left_until_release = true;
                    continue;
                }
                if sculpt_state.suppress_left_until_release
                    || sculpt_state.current_stroke_id.is_some()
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
                let Some((_, transform, _)) = sculpt_state
                    .target_entity
                    .and_then(|e| mesh_query.get(e).ok())
                else {
                    continue;
                };
                let view = PointerView {
                    camera,
                    camera_transform,
                    transform,
                };
                let Some((world_pos, normal)) = view.hit(*cursor, mesh) else {
                    continue;
                };
                native_stroke.1 = Some(*stroke_id);
                let grab = sculpt_state.deformation_type == DeformationType::Grab
                    && !stroke_modifiers(keys.as_deref()).smooth;
                sculpt_state.trace = Some(StrokeTrace::new(*stroke_id, *cursor, world_pos, grab));
                resolved = SculptEvent::StrokeStart {
                    world_pos,
                    normal,
                    stroke_id: *stroke_id,
                };
                &resolved
            }
            SculptEvent::NativePointerMove { position } => {
                if !sculpt_state.active || sculpt_state.suppress_left_until_release {
                    continue;
                }
                if sculpt_state.adjust_mode != BrushAdjustMode::None {
                    if let Some(start) = sculpt_state.adjust_start_cursor {
                        let delta_x = position.x - start.x;
                        if sculpt_state.adjust_mode == BrushAdjustMode::Radius {
                            sculpt_state.brush_radius = (sculpt_state.adjust_start_value
                                * (delta_x / 200.).exp2())
                            .max(0.01)
                            .min(10.);
                            if let Some(pipeline) = &mut sculpting_data.pipeline {
                                let mut preset = pipeline.brush_preset().clone();
                                preset.radius = sculpt_state.brush_radius;
                                pipeline.set_brush_preset(preset);
                            }
                        } else {
                            sculpt_state.brush_strength =
                                (sculpt_state.adjust_start_value + delta_x / 200.).clamp(0., 1.);
                            if let Some(pipeline) = &mut sculpting_data.pipeline {
                                let mut preset = pipeline.brush_preset().clone();
                                preset.strength = sculpt_state.brush_strength;
                                pipeline.set_brush_preset(preset);
                            }
                        }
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
                let (Ok((camera, camera_transform)), Some((_, transform, _))) = (
                    native_camera.single(),
                    sculpt_state
                        .target_entity
                        .and_then(|e| mesh_query.get(e).ok()),
                ) else {
                    continue;
                };
                let view = PointerView {
                    camera,
                    camera_transform,
                    transform,
                };
                // Every sample sees the surface as the previous one left it.
                for cursor in trace.path(*position, &view, sculpt_state.brush_radius) {
                    let Some(mesh) = &sculpting_data.chunked_mesh else {
                        break;
                    };
                    let Some(sample) = trace.sample(cursor, &view, mesh) else {
                        continue;
                    };
                    let input = local_input(&sculpting_data, sample.world_pos, sample.normal, 1.);
                    if sample.landed
                        && let Some(pipeline) = &mut sculpting_data.pipeline
                    {
                        pipeline.lift_stroke_to(input.position);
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
                    sculpt_state.adjust_mode = if *strength {
                        BrushAdjustMode::Strength
                    } else {
                        BrushAdjustMode::Radius
                    };
                    sculpt_state.adjust_start_cursor = *cursor;
                    sculpt_state.adjust_start_value = if *strength {
                        sculpt_state.brush_strength
                    } else {
                        sculpt_state.brush_radius
                    };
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
                if sculpt_state.active && sculpt_state.adjust_mode != BrushAdjustMode::None {
                    sculpt_state.adjust_mode = BrushAdjustMode::None;
                    sculpt_state.adjust_start_cursor = None;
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
                        match sculpt_state.adjust_mode {
                            BrushAdjustMode::Radius => {
                                sculpt_state.brush_radius = sculpt_state.adjust_start_value;
                                if let Some(pipeline) = &mut sculpting_data.pipeline {
                                    let mut preset = pipeline.brush_preset().clone();
                                    preset.radius = sculpt_state.brush_radius;
                                    pipeline.set_brush_preset(preset);
                                }
                            }
                            BrushAdjustMode::Strength => {
                                sculpt_state.brush_strength = sculpt_state.adjust_start_value;
                                if let Some(pipeline) = &mut sculpting_data.pipeline {
                                    let mut preset = pipeline.brush_preset().clone();
                                    preset.strength = sculpt_state.brush_strength;
                                    pipeline.set_brush_preset(preset);
                                }
                            }
                            BrushAdjustMode::None => {}
                        }
                        sculpt_state.adjust_mode = BrushAdjustMode::None;
                        sculpt_state.adjust_start_cursor = None;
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
                // Validate and prepare the entire target before changing either
                // brush owner. A rejected import must not abandon paint or claim
                // that an unusable mesh is actively being sculpted.
                let prepared = (|| -> Result<_, String> {
                    if sculpt_state.active {
                        return Err(
                            "Exit the current sculpt session before entering another.".into()
                        );
                    }
                    let (mesh_handle, global_transform, saved_geometry) =
                        mesh_query.get(*entity).map_err(|_| {
                            "The sculpt target has no available mesh transform.".to_string()
                        })?;
                    let mesh = meshes
                        .get(&mesh_handle.0)
                        .ok_or_else(|| "The sculpt target mesh is not loaded.".to_string())?;
                    let affine = global_transform.affine();
                    if !affine.is_finite() || affine.matrix3.determinant().abs() < 1e-10 {
                        return Err("The sculpt target has a non-invertible transform.".into());
                    }
                    if let Some(saved) = saved_geometry.filter(|s| s.rendered.matches(mesh)) {
                        return Ok((mesh_handle.0.clone(), *global_transform, saved.mesh.clone()));
                    }
                    let he_mesh = HalfEdgeMesh::from_bevy_mesh_welded(mesh)
                        .or_else(|error| {
                            warn!("Sculpt seam weld rejected; preserving indexed connectivity: {error}");
                            HalfEdgeMesh::from_bevy_mesh(mesh)
                        })
                        .map_err(|error| format!("Cannot sculpt this mesh: {error}"))?;
                    let partition_config =
                        sculpting::PartitionConfig::from(&sculpt_state.chunk_config);
                    Ok((
                        mesh_handle.0.clone(),
                        *global_transform,
                        partition_mesh(&he_mesh, &partition_config),
                    ))
                })();
                // Validating here keeps the first press free of that cost.
                let prepared = prepared.and_then(|(handle, transform, mut mesh)| {
                    let pipeline_config = PipelineConfig {
                        tessellation_enabled: true,
                        tessellation_config: sculpt_state.tessellation_config.clone(),
                        chunk_config: sculpt_state.chunk_config.clone(),
                        rebalance_after_stroke: true,
                    };
                    let mut pipeline = SculptingPipeline::with_config(
                        configured_sculpt_preset(&sculpt_state),
                        pipeline_config,
                    );
                    pipeline
                        .reset_history(entity.index().index(), &mut mesh, None)
                        .map_err(|error| format!("Cannot sculpt this mesh: {error}"))?;
                    Ok((handle, transform, mesh, pipeline))
                });
                let (mesh_handle, global_transform, chunked_mesh, pipeline) = match prepared {
                    Ok(prepared) => prepared,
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

                // Preserve the selected tool and customization when re-entering.
                sculpting_data.inverse_transform = Some(global_transform.affine().inverse());
                sculpting_data.model_matrix = Some(global_transform.to_matrix());
                sculpting_data.chunked_mesh = Some(chunked_mesh);
                sculpting_data.pipeline = Some(pipeline);
                sculpting_data.original_mesh_handle = Some(mesh_handle);
                sculpting_data.mesh_id = entity.index().index();
                sculpting_data.render_mesh = RenderMesh::default();

                if let Ok(material_handle) = material_query.get(*entity) {
                    if let Some(mut material) = materials.get_mut(&material_handle.0) {
                        material.double_sided = true;
                        material.cull_mode = None;
                    }
                }
                info!("Entered sculpt mode for entity {:?}", entity);
                outbound.send(BevyToUi::EditModeChanged {
                    mode: EditMode::Sculpt,
                });
            }
            SculptEvent::Exit => {
                info!("Exited sculpt mode");

                {
                    let SculptingData {
                        pipeline,
                        chunked_mesh,
                        ..
                    } = &mut *sculpting_data;
                    if let (Some(pipeline), Some(mesh)) = (pipeline, chunked_mesh) {
                        if pipeline.is_stroke_active() {
                            let result = pipeline.end_stroke(mesh);
                            if let Some(id) = sculpt_state.current_stroke_id {
                                let outcome = if result.rejected.is_some() {
                                    "rejected"
                                } else if result.packets.is_empty() {
                                    "no_change"
                                } else {
                                    "accepted"
                                };
                                info!(
                                    "Sculpt stroke completed: id={}, outcome={}, faces={}",
                                    id,
                                    outcome,
                                    mesh.total_face_count()
                                );
                            }
                            if let Some(error) = result.rejected {
                                outbound.send(BevyToUi::Error {
                                    code: "sculpt_stroke_rejected".into(),
                                    message: format!("Sculpt stroke was rolled back: {error}"),
                                });
                            }
                        }
                    }
                }
                // Merge chunks back and update original mesh
                if let Some(chunked_mesh) = sculpting_data.chunked_mesh.take() {
                    let merged = sculpting::merge_chunks(&chunked_mesh);
                    info!(
                        "Merged {} chunks back into single mesh with {} faces",
                        chunked_mesh.chunk_count(),
                        merged.mesh.face_count()
                    );
                    // Commit the final dirty stroke even when Exit and StrokeEnd arrive together.
                    if let Some(handle) = sculpting_data.original_mesh_handle.as_ref() {
                        if let Some((new_mesh, _)) = half_edge_to_bevy_mesh(&merged.mesh) {
                            let saved_rendered =
                                crate::project_assets::MeshDocument::capture(&new_mesh).ok();
                            if let Some(mut original) = meshes.get_mut(handle) {
                                *original = new_mesh;
                                if let (Some(entity), Some(rendered)) =
                                    (sculpt_state.target_entity, saved_rendered)
                                {
                                    commands.entity(entity).insert(
                                        crate::project::ProjectSculptGeometry {
                                            mesh: chunked_mesh.clone(),
                                            rendered,
                                        },
                                    );
                                }
                            }
                        }
                    }
                }

                // Cleanup
                sculpting_data.pipeline = None;
                sculpting_data.original_mesh_handle = None;
                sculpting_data.inverse_transform = None;
                sculpting_data.model_matrix = None;
                sculpting_data.render_mesh = RenderMesh::default();

                // Remove chunk entities
                for entity in sculpting_data.chunk_entities.drain(..) {
                    commands.entity(entity).despawn();
                }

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
            SculptEvent::SetDeformationType(deformation_type) => {
                sculpt_state.deformation_type = *deformation_type;

                // Update pipeline preset
                if let Some(pipeline) = &mut sculpting_data.pipeline {
                    let mut preset = pipeline.brush_preset().clone();
                    preset.deformation_type = *deformation_type;
                    pipeline.set_brush_preset(preset);
                }

                info!("Set deformation type to {:?}", deformation_type);
            }
            SculptEvent::SetBrushRadius(radius) => {
                sculpt_state.brush_radius = radius.max(0.01);

                // Update pipeline preset
                if let Some(pipeline) = &mut sculpting_data.pipeline {
                    let mut preset = pipeline.brush_preset().clone();
                    preset.radius = sculpt_state.brush_radius;
                    pipeline.set_brush_preset(preset);
                }

                info!("Set brush radius to {}", sculpt_state.brush_radius);
            }
            SculptEvent::SetBrushStrength(strength) => {
                sculpt_state.brush_strength = strength.clamp(0.0, 1.0);

                // Update pipeline preset
                if let Some(pipeline) = &mut sculpting_data.pipeline {
                    let mut preset = pipeline.brush_preset().clone();
                    preset.strength = sculpt_state.brush_strength;
                    pipeline.set_brush_preset(preset);
                }

                info!("Set brush strength to {}", sculpt_state.brush_strength);
            }
            SculptEvent::StrokeStart {
                world_pos,
                normal,
                stroke_id,
            } => {
                sculpt_state.current_stroke_id = Some(*stroke_id);
                sculpt_state.last_world_pos = Some(*world_pos);
                sculpt_state.last_time = time.elapsed_secs_f64();

                info!(
                    "Sculpt stroke started: id={}, pos={:?}, normal={:?}",
                    stroke_id, world_pos, normal
                );

                let input = local_input(&sculpting_data, *world_pos, *normal, 1.);
                let mesh_id = sculpting_data.mesh_id;
                if let Some(pipeline) = &mut sculpting_data.pipeline {
                    pipeline.begin_stroke_with(mesh_id, input, stroke_modifiers(keys.as_deref()));
                }
                // The press itself is a dab: a click must leave a mark.
                apply_stroke_input(input, &mut sculpt_state, &mut sculpting_data, &mut outbound);
            }
            SculptEvent::StrokeLand { world_pos } => {
                let input = local_input(&sculpting_data, *world_pos, Vec3::Y, 1.);
                if let Some(pipeline) = &mut sculpting_data.pipeline {
                    pipeline.lift_stroke_to(input.position);
                }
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
                if let Some(stroke_id) = sculpt_state.current_stroke_id.take() {
                    info!("Sculpt stroke ended: id={}", stroke_id);

                    // Destructure to enable split borrowing
                    let SculptingData {
                        ref mut pipeline,
                        ref mut chunked_mesh,
                        ..
                    } = *sculpting_data;

                    // End stroke in pipeline (triggers rebalancing)
                    if let (Some(pipeline), Some(chunked_mesh)) =
                        (pipeline.as_mut(), chunked_mesh.as_mut())
                    {
                        let finish_started = std::time::Instant::now();
                        let result = pipeline.end_stroke(chunked_mesh);
                        let outcome = if result.rejected.is_some() {
                            "rejected"
                        } else if result.packets.is_empty() {
                            "no_change"
                        } else {
                            "accepted"
                        };
                        info!(
                            "Sculpt stroke completed: id={}, outcome={}, faces={}, elapsed_us={}",
                            stroke_id,
                            outcome,
                            chunked_mesh.total_face_count(),
                            finish_started.elapsed().as_micros()
                        );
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
                }

                sculpt_state.last_world_pos = None;
            }
            SculptEvent::StrokeCancel => {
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
                if !sculpt_state.active {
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

/// Publish chunk changes to the target's mesh asset.
///
/// Changing the asset uploads it again, so an idle surface must not touch it.
fn sync_sculpt_chunks_to_gpu(
    sculpt_state: Res<SculptState>,
    mut sculpting_data: ResMut<SculptingData>,
    mut meshes: ResMut<Assets<Mesh>>,
) {
    if !sculpt_state.active {
        return;
    }
    let data = &mut *sculpting_data;
    let (Some(handle), Some(chunks)) = (&data.original_mesh_handle, &mut data.chunked_mesh) else {
        return;
    };
    if !data.render_mesh.is_empty() && !chunks.chunks.values().any(|chunk| chunk.dirty) {
        return;
    }
    let Some(mut mesh) = meshes.get_mut(handle) else {
        return;
    };
    let result = data.render_mesh.sync(chunks, &mut mesh);
    data.geometry_revision += 1;
    debug!("Published sculpt geometry: {result:?}");
}

/// Convert a HalfEdgeMesh to a Bevy Mesh
fn half_edge_to_bevy_mesh(
    he_mesh: &HalfEdgeMesh,
) -> Option<(Mesh, Vec<painting::half_edge::VertexId>)> {
    if let Err(error) = he_mesh.validate() {
        warn!("Cannot export invalid sculpt geometry: {error}");
        return None;
    }
    Some(he_mesh.to_bevy_mesh_with_vertex_map())
}

/// Render the sculpt brush gizmo: a wire circle at the brush radius aligned to the
/// surface normal, plus a falloff profile curve showing hardness and falloff shape.
fn render_sculpt_brush_gizmo(
    sculpt_state: Res<SculptState>,
    mut gizmos: Gizmos,
    camera_query: Query<(&Camera, &GlobalTransform), With<MainCamera>>,
    windows: Query<&Window, With<PrimaryWindow>>,
    transforms: Query<&GlobalTransform>,
    sculpting_data: Res<SculptingData>,
) {
    if !sculpt_state.active {
        return;
    }
    let (Some(target), Some(mesh)) = (sculpt_state.target_entity, &sculpting_data.chunked_mesh)
    else {
        return;
    };
    let (Ok((camera, camera_transform)), Ok(window), Ok(transform)) = (
        camera_query.single(),
        windows.single(),
        transforms.get(target),
    ) else {
        return;
    };
    // While F resizes the brush, the pointer is a slider and the circle stays put.
    let cursor = match sculpt_state.adjust_mode {
        BrushAdjustMode::None => window.cursor_position(),
        _ => sculpt_state.adjust_start_cursor,
    };
    let Some(cursor) = cursor else {
        return;
    };
    let view = PointerView {
        camera,
        camera_transform,
        transform,
    };
    let Some((world_pos, world_normal)) = view.hit(cursor, mesh) else {
        return;
    };

    // The brush is a sphere in mesh space: draw it there, so a scaled object shows
    // the area that is really affected.
    let affine = transform.affine();
    let inverse = affine.inverse();
    let Some(normal) = (affine.matrix3.transpose() * world_normal).try_normalize() else {
        return;
    };
    let radius = sculpt_state.brush_radius;
    // Small offset along normal to prevent z-fighting with the mesh surface
    let center = inverse.transform_point3(world_pos) + normal * (radius * 0.005);
    let world = |local: Vec3| transform.transform_point(center + local);

    // --- Falloff profile curve ---
    // Orient the profile so its "up" direction faces the camera for readability.
    let to_camera = inverse.transform_point3(camera_transform.translation()) - center;
    let up = (to_camera - normal * to_camera.dot(normal))
        .try_normalize()
        .unwrap_or_else(|| normal.any_orthonormal_vector());
    let across = normal.cross(up);

    let segments = 48;
    let circle_color = Color::srgba(0.3, 0.7, 1.0, 0.8);
    gizmos.linestrip(
        (0..=segments).map(|i| {
            let angle = i as f32 / segments as f32 * std::f32::consts::TAU;
            world((across * angle.cos() + up * angle.sin()) * radius)
        }),
        circle_color,
    );

    let max_height = radius * 0.4;
    let profile_color = Color::srgba(0.3, 0.7, 1.0, 0.4);
    gizmos.linestrip(
        (0..=segments).map(|i| {
            let x = i as f32 / segments as f32 * 2.0 - 1.0;
            let weight = sculpt_state
                .brush_falloff
                .evaluate_with_hardness(x.abs(), sculpt_state.brush_hardness);
            world(across * (x * radius) + up * (weight * max_height))
        }),
        profile_color,
    );
}

#[cfg(test)]
pub(crate) mod sculpt_geometry_sync_tests {
    use super::*;
    use bevy::mesh::PrimitiveTopology;
    use painting::half_edge::VertexId;

    #[test]
    fn adjustment_confirmation_consumes_pointer_until_release() {
        use bevy::ecs::system::RunSystemOnce;

        let mut world = World::new();
        world.init_resource::<ButtonInput<KeyCode>>();
        world.init_resource::<ButtonInput<MouseButton>>();
        world.init_resource::<SculptState>();
        world.init_resource::<SculptingData>();
        world.init_resource::<FrontendInputBlockState>();
        world.init_resource::<StrokeIdGenerator>();
        world.init_resource::<Time>();
        world.init_resource::<Messages<CursorMoved>>();
        world.init_resource::<Messages<WindowEvent>>();
        world.init_resource::<Messages<SculptEvent>>();
        world.spawn((Window::default(), PrimaryWindow));
        {
            let mut state = world.resource_mut::<SculptState>();
            state.active = true;
            state.adjust_mode = BrushAdjustMode::Radius;
            state.brush_radius = 1.25;
            // A stroke interrupted by F must not resume on the confirming press.
            state.current_stroke_id = Some(7);
        }
        world
            .resource_mut::<ButtonInput<MouseButton>>()
            .press(MouseButton::Left);
        world.run_system_once(handle_brush_adjustment).unwrap();
        assert_eq!(
            world.resource::<SculptState>().adjust_mode,
            BrushAdjustMode::None
        );
        assert!(world.resource::<SculptState>().suppress_left_until_release);
        assert_eq!(world.resource::<SculptState>().brush_radius, 1.25);
        world.run_system_once(handle_sculpt_input).unwrap();
        let events: Vec<_> = world
            .resource_mut::<Messages<SculptEvent>>()
            .drain()
            .collect();
        assert!(matches!(events.as_slice(), [SculptEvent::StrokeEnd]));
        world.resource_mut::<SculptState>().current_stroke_id = None;
        world.resource_mut::<ButtonInput<MouseButton>>().clear();
        // Still held after leaving the adjustment: no new or continued stroke.
        world.run_system_once(handle_sculpt_input).unwrap();
        assert!(world.resource::<SculptState>().suppress_left_until_release);
        assert!(world.resource::<Messages<SculptEvent>>().is_empty());
        // Release is consumed even if it occurs over UI; the following press is free.
        world
            .resource_mut::<FrontendInputBlockState>()
            .block_pointer = true;
        world
            .resource_mut::<ButtonInput<MouseButton>>()
            .release(MouseButton::Left);
        world.run_system_once(handle_sculpt_input).unwrap();
        assert!(!world.resource::<SculptState>().suppress_left_until_release);
        assert!(world.resource::<Messages<SculptEvent>>().is_empty());
    }

    pub(crate) fn sculpt_event_app() -> App {
        let mut app = App::new();
        app.init_resource::<Assets<Mesh>>()
            .init_resource::<Assets<StandardMaterial>>()
            .init_resource::<EditModeState>()
            .init_resource::<SculptState>()
            .init_resource::<SculptingData>()
            .init_resource::<crate::PaintMode>()
            .init_resource::<crate::ActiveCanvasPlane>()
            .init_resource::<OutboundUiMessages>()
            .init_resource::<Time>()
            .add_message::<SculptEvent>()
            .add_message::<crate::PaintEvent>()
            .add_systems(Update, handle_sculpt_events);
        app
    }
    pub(crate) fn project_sculpt_app() -> App {
        let mut app = sculpt_event_app();
        app.add_systems(
            Update,
            sync_sculpt_chunks_to_gpu.after(handle_sculpt_events),
        );
        app
    }

    fn entered_history_app() -> App {
        let mut app = sculpt_event_app();
        let handle = app
            .world_mut()
            .resource_mut::<Assets<Mesh>>()
            .add(Sphere::new(1.).mesh().uv(16, 8));
        let entity = app
            .world_mut()
            .spawn((Mesh3d(handle), GlobalTransform::IDENTITY))
            .id();
        app.world_mut().write_message(SculptEvent::Enter { entity });
        app.update();
        apply_sculpt_command(
            app.world_mut(),
            &SculptCommand::SetTool {
                tool: SculptTool::Grab,
            },
        );
        apply_sculpt_command(app.world_mut(), &SculptCommand::SetRadius { radius: 0.75 });
        apply_sculpt_command(
            app.world_mut(),
            &SculptCommand::SetStrength { strength: 0.4 },
        );
        let mut data = app.world_mut().resource_mut::<SculptingData>();
        let pipeline = data.pipeline.as_mut().unwrap();
        pipeline.config.tessellation_enabled = false;
        pipeline.config.rebalance_after_stroke = false;
        drop(data);
        app
    }

    fn move_history_stroke(app: &mut App) {
        app.world_mut().write_message(SculptEvent::StrokeStart {
            world_pos: Vec3::Z,
            normal: Vec3::Z,
            stroke_id: 8,
        });
        app.update();
        app.world_mut().write_message(SculptEvent::StrokeMove {
            world_pos: Vec3::new(0.02, 0., 1.),
            normal: Vec3::Z,
            pressure: 1.,
        });
        app.update();
    }

    #[test]
    fn autosmooth_changes_committed_geometry_and_history_restores_exact_snapshots() {
        fn stamped_stroke(app: &mut App) {
            app.world_mut().write_message(SculptEvent::StrokeStart {
                world_pos: Vec3::Z,
                normal: Vec3::Z,
                stroke_id: 9,
            });
            app.update();
            app.world_mut().write_message(SculptEvent::StrokeMove {
                world_pos: Vec3::new(0.2, 0., 1.),
                normal: Vec3::Z,
                pressure: 1.,
            });
            app.update();
        }
        let mut app = entered_history_app();
        apply_sculpt_command(
            app.world_mut(),
            &SculptCommand::SetTool {
                tool: SculptTool::Push,
            },
        );
        apply_sculpt_command(
            app.world_mut(),
            &SculptCommand::SetStrength { strength: 0.15 },
        );
        apply_sculpt_command(
            app.world_mut(),
            &SculptCommand::SetAutoSmooth { amount: 0.0 },
        );
        let before = app
            .world()
            .resource::<SculptingData>()
            .chunked_mesh
            .clone()
            .unwrap();
        stamped_stroke(&mut app);
        app.world_mut().write_message(SculptEvent::StrokeEnd);
        app.update();
        let unsmoothed = app
            .world()
            .resource::<SculptingData>()
            .chunked_mesh
            .clone()
            .unwrap();
        assert!(!before.same_authoritative_state(&unsmoothed));
        assert_eq!(
            app.world()
                .resource::<SculptingData>()
                .pipeline
                .as_ref()
                .unwrap()
                .history_status()
                .undo_strokes,
            1
        );
        apply_sculpt_command(app.world_mut(), &SculptCommand::Undo);
        app.update();
        assert!(
            before.same_authoritative_state(
                app.world()
                    .resource::<SculptingData>()
                    .chunked_mesh
                    .as_ref()
                    .unwrap()
            )
        );
        apply_sculpt_command(
            app.world_mut(),
            &SculptCommand::SetAutoSmooth { amount: 1.0 },
        );
        assert_eq!(
            app.world()
                .resource::<SculptingData>()
                .pipeline
                .as_ref()
                .unwrap()
                .history_status()
                .redo_strokes,
            1,
            "A brush setting does not discard redo"
        );
        stamped_stroke(&mut app);
        let active = app
            .world()
            .resource::<SculptingData>()
            .chunked_mesh
            .clone()
            .unwrap();
        apply_sculpt_command(
            app.world_mut(),
            &SculptCommand::SetAutoSmooth { amount: 0.0 },
        );
        assert_eq!(
            sculpt_snapshot(app.world().resource::<SculptState>()).autosmooth,
            1.0
        );
        assert!(
            active.same_authoritative_state(
                app.world()
                    .resource::<SculptingData>()
                    .chunked_mesh
                    .as_ref()
                    .unwrap()
            )
        );
        assert!(app.world().resource::<OutboundUiMessages>().messages.iter().any(|message| matches!(message, BevyToUi::Error { code, .. } if code == "sculpt_autosmooth_unavailable")));
        app.world_mut().write_message(SculptEvent::StrokeEnd);
        app.update();
        let smoothed = app
            .world()
            .resource::<SculptingData>()
            .chunked_mesh
            .clone()
            .unwrap();
        assert!(
            !unsmoothed.same_authoritative_state(&smoothed),
            "The engine must actually apply the customized smoothing amount"
        );
        assert_eq!(
            unsmoothed.next_original_vertex_id,
            smoothed.next_original_vertex_id
        );
        let mut changed_positions = 0;
        for (id, chunk) in &unsmoothed.chunks {
            let smooth_chunk = &smoothed.chunks[id];
            assert_eq!(chunk.local_to_original, smooth_chunk.local_to_original);
            assert_eq!(chunk.original_to_local, smooth_chunk.original_to_local);
            assert_eq!(chunk.boundary_vertices, smooth_chunk.boundary_vertices);
            assert_eq!(
                chunk.mesh.half_edges(),
                smooth_chunk.mesh.half_edges(),
                "Connectivity and face-corner UVs must remain intact"
            );
            assert_eq!(
                chunk.mesh.vertices().len(),
                smooth_chunk.mesh.vertices().len()
            );
            for (plain, smooth) in chunk
                .mesh
                .vertices()
                .iter()
                .zip(smooth_chunk.mesh.vertices())
            {
                assert_eq!(plain.id, smooth.id);
                assert_eq!(plain.uv, smooth.uv);
                assert_eq!(plain.source_index, smooth.source_index);
                changed_positions += usize::from(plain.position != smooth.position);
            }
        }
        assert!(
            changed_positions > 0,
            "Smoothing must change vertex positions, not only derived normals"
        );
        assert_eq!(
            app.world()
                .resource::<SculptingData>()
                .pipeline
                .as_ref()
                .unwrap()
                .history_status()
                .redo_strokes,
            0
        );
        apply_sculpt_command(app.world_mut(), &SculptCommand::Undo);
        app.update();
        assert!(
            before.same_authoritative_state(
                app.world()
                    .resource::<SculptingData>()
                    .chunked_mesh
                    .as_ref()
                    .unwrap()
            )
        );
        apply_sculpt_command(app.world_mut(), &SculptCommand::Redo);
        app.update();
        assert!(
            smoothed.same_authoritative_state(
                app.world()
                    .resource::<SculptingData>()
                    .chunked_mesh
                    .as_ref()
                    .unwrap()
            )
        );
        stamped_stroke(&mut app);
        app.world_mut().write_message(SculptEvent::StrokeCancel);
        app.update();
        assert!(
            smoothed.same_authoritative_state(
                app.world()
                    .resource::<SculptingData>()
                    .chunked_mesh
                    .as_ref()
                    .unwrap()
            )
        );
        assert_eq!(
            app.world()
                .resource::<SculptingData>()
                .pipeline
                .as_ref()
                .unwrap()
                .history_status()
                .undo_strokes,
            1
        );
    }

    #[test]
    fn autosmooth_customization_survives_real_sculpt_exit_and_reentry() {
        let mut app = entered_history_app();
        let entity = app.world().resource::<SculptState>().target_entity.unwrap();
        apply_sculpt_command(
            app.world_mut(),
            &SculptCommand::SetTool {
                tool: SculptTool::Push,
            },
        );
        apply_sculpt_command(
            app.world_mut(),
            &SculptCommand::SetAutoSmooth { amount: 0.27 },
        );
        app.world_mut().write_message(SculptEvent::Exit);
        app.update();
        assert!(!app.world().resource::<SculptState>().active);
        app.world_mut().write_message(SculptEvent::Enter { entity });
        app.update();
        assert!(app.world().resource::<SculptState>().active);
        assert_eq!(
            sculpt_snapshot(app.world().resource::<SculptState>()).autosmooth,
            0.27
        );
        assert_eq!(
            app.world()
                .resource::<SculptingData>()
                .pipeline
                .as_ref()
                .unwrap()
                .brush_preset()
                .autosmooth,
            0.27
        );
    }

    #[test]
    fn scene_history_commands_roundtrip() {
        let mut app = entered_history_app();
        let before = app
            .world()
            .resource::<SculptingData>()
            .chunked_mesh
            .clone()
            .unwrap();
        move_history_stroke(&mut app);
        app.world_mut().write_message(SculptEvent::StrokeEnd);
        app.update();
        let after = app
            .world()
            .resource::<SculptingData>()
            .chunked_mesh
            .clone()
            .unwrap();
        assert!(!before.same_authoritative_state(&after));
        apply_sculpt_command(app.world_mut(), &SculptCommand::Undo);
        app.update();
        let data = app.world().resource::<SculptingData>();
        assert!(before.same_authoritative_state(data.chunked_mesh.as_ref().unwrap()));
        assert_eq!(
            data.pipeline
                .as_ref()
                .unwrap()
                .history_status()
                .redo_strokes,
            1
        );
        apply_sculpt_command(app.world_mut(), &SculptCommand::Redo);
        app.update();
        assert!(
            after.same_authoritative_state(
                app.world()
                    .resource::<SculptingData>()
                    .chunked_mesh
                    .as_ref()
                    .unwrap()
            )
        );
    }

    #[test]
    fn scene_cancel_rolls_back_and_active_history_is_blocked() {
        let mut app = entered_history_app();
        let before = app
            .world()
            .resource::<SculptingData>()
            .chunked_mesh
            .clone()
            .unwrap();
        move_history_stroke(&mut app);
        apply_sculpt_command(app.world_mut(), &SculptCommand::Undo);
        app.update();
        assert!(app.world().resource::<OutboundUiMessages>().messages.iter().any(|message| matches!(message, BevyToUi::Error { code, .. } if code == "sculpt_history_rejected")));
        app.world_mut().write_message(SculptEvent::StrokeCancel);
        app.update();
        let data = app.world().resource::<SculptingData>();
        assert!(before.same_authoritative_state(data.chunked_mesh.as_ref().unwrap()));
        assert_eq!(
            data.pipeline
                .as_ref()
                .unwrap()
                .history_status()
                .undo_strokes,
            0
        );
        assert!(
            app.world()
                .resource::<SculptState>()
                .suppress_left_until_release
        );
    }

    fn batched_input_app() -> (App, Entity) {
        use bevy::camera::{ComputedCameraValues, RenderTargetInfo};
        let mut app = entered_history_app();
        app.init_resource::<ButtonInput<MouseButton>>()
            .init_resource::<StrokeIdGenerator>()
            .init_resource::<FrontendInputBlockState>()
            .add_message::<CursorMoved>()
            .add_message::<bevy::window::WindowEvent>()
            .add_systems(Update, handle_sculpt_input.before(handle_sculpt_events));
        let window = app
            .world_mut()
            .spawn((Window::default(), PrimaryWindow))
            .id();
        app.world_mut().spawn((
            Camera {
                computed: ComputedCameraValues {
                    clip_from_view: Mat4::perspective_infinite_reverse_rh(
                        std::f32::consts::FRAC_PI_4,
                        1.,
                        0.1,
                    ),
                    target_info: Some(RenderTargetInfo {
                        physical_size: UVec2::splat(1000),
                        scale_factor: 1.,
                    }),
                    ..default()
                },
                ..default()
            },
            GlobalTransform::from(Transform::from_xyz(0., 0., 4.).looking_at(Vec3::ZERO, Vec3::Y)),
            MainCamera,
        ));
        app.world_mut()
            .resource_mut::<Messages<SculptEvent>>()
            .clear();
        (app, window)
    }

    fn pointer_move(window: Entity, x: f32, y: f32) -> bevy::window::WindowEvent {
        bevy::window::WindowEvent::CursorMoved(CursorMoved {
            window,
            position: Vec2::new(x, y),
            delta: None,
        })
    }

    fn pointer_button(window: Entity, pressed: bool) -> bevy::window::WindowEvent {
        bevy::window::WindowEvent::MouseButtonInput(bevy::input::mouse::MouseButtonInput {
            window,
            button: MouseButton::Left,
            state: if pressed {
                bevy::input::ButtonState::Pressed
            } else {
                bevy::input::ButtonState::Released
            },
        })
    }

    fn run_pointer_batch(
        app: &mut App,
        events: Vec<bevy::window::WindowEvent>,
    ) -> Vec<SculptEvent> {
        app.world_mut()
            .resource_mut::<Messages<SculptEvent>>()
            .clear();
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .clear();
        for event in events {
            match &event {
                bevy::window::WindowEvent::CursorMoved(movement) => {
                    app.world_mut()
                        .get_mut::<Window>(movement.window)
                        .unwrap()
                        .set_cursor_position(Some(movement.position));
                    app.world_mut().write_message(movement.clone());
                }
                bevy::window::WindowEvent::MouseButtonInput(button) => {
                    let mut input = app.world_mut().resource_mut::<ButtonInput<MouseButton>>();
                    if button.state == bevy::input::ButtonState::Pressed {
                        input.press(button.button);
                    } else {
                        input.release(button.button);
                    }
                }
                bevy::window::WindowEvent::WindowFocused(focus) => {
                    app.world_mut()
                        .get_mut::<Window>(focus.window)
                        .unwrap()
                        .focused = focus.focused;
                }
                _ => {}
            }
            app.world_mut().write_message(event);
        }
        app.update();
        app.world_mut()
            .resource_mut::<Messages<SculptEvent>>()
            .drain()
            .collect()
    }

    #[test]
    fn observed_press_moves_then_moves_release_batches_sculpt_real_geometry() {
        let (mut app, window) = batched_input_app();
        let baseline = app
            .world()
            .resource::<SculptingData>()
            .chunked_mesh
            .clone()
            .unwrap();
        let mut first = vec![
            pointer_move(window, 500., 500.),
            pointer_button(window, true),
        ];
        first.extend((1..=8).map(|step| pointer_move(window, 500. + step as f32, 500.)));
        let emitted = run_pointer_batch(&mut app, first);
        assert!(
            matches!(emitted.first(), Some(SculptEvent::StrokeStart { world_pos, .. }) if world_pos.x.abs() < 1e-5),
            "stroke must start at the press origin, not the final frame cursor"
        );
        assert_eq!(
            emitted
                .iter()
                .filter(|event| matches!(event, SculptEvent::StrokeMove { .. }))
                .count(),
            8,
            "press-frame motion was lost"
        );
        let intermediate = app
            .world()
            .resource::<SculptingData>()
            .chunked_mesh
            .clone()
            .unwrap();
        assert!(!baseline.same_authoritative_state(&intermediate));
        let mut second: Vec<_> = (9..=16)
            .map(|step| pointer_move(window, 500. + step as f32, 500.))
            .collect();
        second.push(pointer_button(window, false));
        second.push(pointer_move(window, 20., 970.));
        let emitted = run_pointer_batch(&mut app, second);
        assert_eq!(
            emitted
                .iter()
                .filter(|event| matches!(event, SculptEvent::StrokeMove { .. }))
                .count(),
            8,
            "release-frame motion was lost"
        );
        assert!(matches!(emitted.last(), Some(SculptEvent::StrokeEnd)));
        let data = app.world().resource::<SculptingData>();
        assert!(!intermediate.same_authoritative_state(data.chunked_mesh.as_ref().unwrap()));
        assert_eq!(
            data.pipeline
                .as_ref()
                .unwrap()
                .history_status()
                .undo_strokes,
            1
        );
        assert!(!data.pipeline.as_ref().unwrap().is_stroke_active());
    }

    #[test]
    fn native_dense_sphere_batch_publishes_moved_asset_and_history() {
        use bevy::camera::{ComputedCameraValues, RenderTargetInfo};
        let mut app = sculpt_event_app();
        app.init_resource::<ButtonInput<MouseButton>>()
            .init_resource::<StrokeIdGenerator>()
            .init_resource::<FrontendInputBlockState>()
            .add_message::<CursorMoved>()
            .add_message::<WindowEvent>()
            .add_systems(
                Update,
                update_sculpt_screen_config.before(handle_sculpt_input),
            )
            .add_systems(Update, handle_sculpt_input.before(handle_sculpt_events))
            .add_systems(
                Update,
                sync_sculpt_chunks_to_gpu.after(handle_sculpt_events),
            )
            .add_systems(PostUpdate, crate::brush_ui::sync_brush_ui_state);
        let window = app
            .world_mut()
            .spawn((
                Window {
                    resolution: (1920, 1080).into(),
                    ..default()
                },
                PrimaryWindow,
            ))
            .id();
        app.world_mut().spawn((
            Camera {
                computed: ComputedCameraValues {
                    clip_from_view: Mat4::perspective_infinite_reverse_rh(
                        std::f32::consts::FRAC_PI_4,
                        1920. / 1080.,
                        0.1,
                    ),
                    target_info: Some(RenderTargetInfo {
                        physical_size: UVec2::new(1920, 1080),
                        scale_factor: 1.,
                    }),
                    ..default()
                },
                ..default()
            },
            GlobalTransform::from(
                Transform::from_xyz(5.0015483, 4.996461, 5.0015483).looking_at(Vec3::ZERO, Vec3::Y),
            ),
            MainCamera,
        ));
        let handle = app
            .world_mut()
            .resource_mut::<Assets<Mesh>>()
            .add(Sphere::new(0.5).mesh().uv(32, 18));
        let target = app
            .world_mut()
            .spawn((
                Mesh3d(handle.clone()),
                GlobalTransform::from_translation(Vec3::new(2., 0.5, 0.)),
            ))
            .id();
        app.world_mut()
            .write_message(SculptEvent::Enter { entity: target });
        app.update();
        apply_sculpt_command(
            app.world_mut(),
            &SculptCommand::SetTool {
                tool: SculptTool::Grab,
            },
        );
        apply_sculpt_command(app.world_mut(), &SculptCommand::SetRadius { radius: 0.8 });
        let before = app
            .world()
            .resource::<SculptingData>()
            .chunked_mesh
            .clone()
            .unwrap();
        let before_asset = app
            .world()
            .resource::<Assets<Mesh>>()
            .get(&handle)
            .unwrap()
            .clone();
        app.world_mut()
            .resource_mut::<OutboundUiMessages>()
            .messages
            .clear();
        let mut batch = vec![
            pointer_move(window, 1215., 614.),
            pointer_button(window, true),
        ];
        batch.extend((1..=16).map(|step| {
            pointer_move(
                window,
                (1215. + 24. * step as f32 / 16.).round(),
                (614. - 12. * step as f32 / 16.).round(),
            )
        }));
        run_pointer_batch(&mut app, batch);
        // Release arrives as the next batch, exactly as in native run 37751926323.
        run_pointer_batch(&mut app, vec![pointer_button(window, false)]);
        let data = app.world().resource::<SculptingData>();
        let chunks = data.chunked_mesh.as_ref().unwrap();
        // Refinement can move a vertex to another chunk; its global ID stays.
        let original_positions = |mesh: &ChunkedMesh| {
            mesh.chunks
                .values()
                .flat_map(|chunk| {
                    chunk.original_to_local.iter().map(|(&global, &local)| {
                        (global, chunk.mesh.vertex(local).unwrap().position)
                    })
                })
                .collect::<std::collections::HashMap<_, _>>()
        };
        let after = original_positions(chunks);
        let positions_moved = original_positions(&before)
            .iter()
            .any(|(id, old)| after.get(id).is_some_and(|new| new.distance(*old) > 1e-5));
        assert!(
            positions_moved,
            "accepted processing must actually move original positions"
        );
        assert_eq!(
            data.pipeline
                .as_ref()
                .unwrap()
                .history_status()
                .undo_strokes,
            1
        );
        assert!(
            chunks.dirty_chunks().is_empty(),
            "asset sync must consume dirty chunks only after export"
        );
        let expected = half_edge_to_bevy_mesh(&sculpting::merge_chunks(chunks).mesh)
            .unwrap()
            .0;
        let assets = app.world().resource::<Assets<Mesh>>();
        let published = assets.get(&handle).unwrap();
        assert_ne!(
            published.attribute(Mesh::ATTRIBUTE_POSITION),
            before_asset.attribute(Mesh::ATTRIBUTE_POSITION)
        );
        assert_same_surface(published, &expected);
        let published = published.clone();
        assert!(
            app.world()
                .resource::<OutboundUiMessages>()
                .messages
                .iter()
                .any(|message| matches!(
                    message,
                    BevyToUi::SculptHistoryChanged {
                        undo_strokes: 1,
                        redo_strokes: 0,
                        active: false,
                        ..
                    }
                )),
            "history publication must reflect the completed transaction"
        );
        for (redo, expected_asset) in [(false, before_asset), (true, published)] {
            app.world_mut()
                .resource_mut::<OutboundUiMessages>()
                .messages
                .clear();
            apply_sculpt_command(
                app.world_mut(),
                if redo {
                    &SculptCommand::Redo
                } else {
                    &SculptCommand::Undo
                },
            );
            app.update();
            let meshes = app.world().resource::<Assets<Mesh>>();
            let restored_asset = meshes.get(&handle).unwrap();
            for attribute in [
                Mesh::ATTRIBUTE_POSITION,
                Mesh::ATTRIBUTE_NORMAL,
                Mesh::ATTRIBUTE_UV_0,
            ] {
                assert_eq!(
                    restored_asset.attribute(attribute),
                    expected_asset.attribute(attribute),
                    "exact exported attribute after redo={redo}"
                );
            }
            assert_eq!(
                restored_asset.indices().unwrap().iter().collect::<Vec<_>>(),
                expected_asset.indices().unwrap().iter().collect::<Vec<_>>()
            );
            assert!(app.world().resource::<OutboundUiMessages>().messages.iter().any(|message| matches!(message, BevyToUi::SculptHistoryChanged { undo_strokes, redo_strokes, active: false, .. } if *undo_strokes == usize::from(redo) && *redo_strokes == usize::from(!redo))));
        }
    }

    #[test]
    fn release_batch_processes_motion_before_end_and_ignores_later_hover() {
        let (mut app, window) = batched_input_app();
        run_pointer_batch(
            &mut app,
            vec![
                pointer_move(window, 500., 500.),
                pointer_button(window, true),
            ],
        );
        let baseline = app
            .world()
            .resource::<SculptingData>()
            .chunked_mesh
            .clone()
            .unwrap();
        let emitted = run_pointer_batch(
            &mut app,
            vec![
                pointer_move(window, 508., 500.),
                pointer_button(window, false),
                pointer_move(window, 550., 500.),
            ],
        );
        assert!(matches!(
            emitted.as_slice(),
            [SculptEvent::StrokeMove { .. }, SculptEvent::StrokeEnd]
        ));
        assert!(
            !baseline.same_authoritative_state(
                app.world()
                    .resource::<SculptingData>()
                    .chunked_mesh
                    .as_ref()
                    .unwrap()
            )
        );
    }

    #[test]
    fn same_frame_press_motion_release_is_one_complete_sculpt_stroke() {
        let (mut app, window) = batched_input_app();
        let emitted = run_pointer_batch(
            &mut app,
            vec![
                pointer_move(window, 500., 500.),
                pointer_button(window, true),
                pointer_move(window, 508., 500.),
                pointer_button(window, false),
            ],
        );
        assert!(matches!(
            emitted.as_slice(),
            [
                SculptEvent::StrokeStart { .. },
                SculptEvent::StrokeMove { .. },
                SculptEvent::StrokeEnd
            ]
        ));
        let data = app.world().resource::<SculptingData>();
        assert_eq!(
            data.pipeline
                .as_ref()
                .unwrap()
                .history_status()
                .undo_strokes,
            1
        );
        assert!(!data.pipeline.as_ref().unwrap().is_stroke_active());
    }

    #[test]
    fn blocked_batch_and_off_target_press_cannot_claim_sculpt_ownership() {
        let (mut app, window) = batched_input_app();
        let baseline = app
            .world()
            .resource::<SculptingData>()
            .chunked_mesh
            .clone()
            .unwrap();
        app.world_mut()
            .resource_mut::<FrontendInputBlockState>()
            .block_pointer = true;
        assert!(
            run_pointer_batch(
                &mut app,
                vec![
                    pointer_move(window, 500., 500.),
                    pointer_button(window, true),
                    pointer_move(window, 508., 500.),
                    pointer_button(window, false)
                ]
            )
            .is_empty()
        );
        app.world_mut()
            .resource_mut::<FrontendInputBlockState>()
            .block_pointer = false;
        assert!(run_pointer_batch(&mut app, vec![pointer_move(window, 510., 500.)]).is_empty());
        assert!(
            run_pointer_batch(
                &mut app,
                vec![
                    pointer_move(window, 20., 970.),
                    pointer_button(window, true),
                    pointer_move(window, 500., 500.),
                    pointer_button(window, false)
                ]
            )
            .is_empty()
        );
        assert!(
            baseline.same_authoritative_state(
                app.world()
                    .resource::<SculptingData>()
                    .chunked_mesh
                    .as_ref()
                    .unwrap()
            )
        );
    }

    #[test]
    fn focus_loss_ends_owned_stroke_and_regain_does_not_synthesize_a_press() {
        let (mut app, window) = batched_input_app();
        run_pointer_batch(
            &mut app,
            vec![
                pointer_move(window, 500., 500.),
                pointer_button(window, true),
                pointer_move(window, 508., 500.),
            ],
        );
        let moved = app
            .world()
            .resource::<SculptingData>()
            .chunked_mesh
            .clone()
            .unwrap();
        let lost = bevy::window::WindowEvent::WindowFocused(bevy::window::WindowFocused {
            window,
            focused: false,
        });
        let emitted = run_pointer_batch(&mut app, vec![lost, pointer_move(window, 516., 500.)]);
        assert!(matches!(emitted.as_slice(), [SculptEvent::StrokeEnd]));
        assert!(run_pointer_batch(&mut app, vec![pointer_move(window, 520., 500.)]).is_empty());
        let gained = bevy::window::WindowEvent::WindowFocused(bevy::window::WindowFocused {
            window,
            focused: true,
        });
        assert!(
            run_pointer_batch(&mut app, vec![gained, pointer_move(window, 524., 500.)]).is_empty()
        );
        assert!(
            moved.same_authoritative_state(
                app.world()
                    .resource::<SculptingData>()
                    .chunked_mesh
                    .as_ref()
                    .unwrap()
            )
        );
        let emitted = run_pointer_batch(
            &mut app,
            vec![
                pointer_button(window, false),
                pointer_move(window, 500., 500.),
                pointer_button(window, true),
                pointer_move(window, 504., 500.),
                pointer_button(window, false),
            ],
        );
        assert!(matches!(
            emitted.as_slice(),
            [
                SculptEvent::StrokeStart { .. },
                SculptEvent::StrokeMove { .. },
                SculptEvent::StrokeEnd
            ]
        ));
        assert_eq!(
            app.world()
                .resource::<SculptingData>()
                .pipeline
                .as_ref()
                .unwrap()
                .history_status()
                .undo_strokes,
            2
        );
    }

    fn assert_final_rejection_is_reported(event: SculptEvent, exiting: bool) {
        let mut app = entered_history_app();
        let baseline = app
            .world()
            .resource::<SculptingData>()
            .chunked_mesh
            .clone()
            .unwrap();
        let handle = app
            .world()
            .resource::<SculptingData>()
            .original_mesh_handle
            .clone()
            .unwrap();
        move_history_stroke(&mut app);
        app.world_mut()
            .resource_mut::<SculptingData>()
            .chunked_mesh
            .as_mut()
            .unwrap()
            .next_original_vertex_id = 0;
        app.world_mut()
            .resource_mut::<OutboundUiMessages>()
            .messages
            .clear();
        app.world_mut().write_message(event);
        app.update();
        let messages = &app.world().resource::<OutboundUiMessages>().messages;
        let errors: Vec<_> = messages.iter().filter(|message| matches!(message, BevyToUi::Error { code, .. } if code == "sculpt_stroke_rejected")).collect();
        assert_eq!(
            errors.len(),
            1,
            "final rejection must emit exactly one user-visible error"
        );
        let BevyToUi::Error { message, .. } = errors[0] else {
            unreachable!()
        };
        assert!(message.contains("rolled back"));
        if exiting {
            assert!(!app.world().resource::<SculptState>().active);
            let expected = half_edge_to_bevy_mesh(&sculpting::merge_chunks(&baseline).mesh)
                .unwrap()
                .0;
            let assets = app.world().resource::<Assets<Mesh>>();
            let restored = assets.get(&handle).unwrap();
            assert_eq!(
                restored.attribute(Mesh::ATTRIBUTE_POSITION),
                expected.attribute(Mesh::ATTRIBUTE_POSITION)
            );
            assert_eq!(
                restored.attribute(Mesh::ATTRIBUTE_UV_0),
                expected.attribute(Mesh::ATTRIBUTE_UV_0)
            );
            assert_eq!(
                restored.indices().unwrap().iter().collect::<Vec<_>>(),
                expected.indices().unwrap().iter().collect::<Vec<_>>()
            );
        } else {
            let data = app.world().resource::<SculptingData>();
            assert!(baseline.same_authoritative_state(data.chunked_mesh.as_ref().unwrap()));
            assert_eq!(
                data.pipeline
                    .as_ref()
                    .unwrap()
                    .history_status()
                    .undo_strokes,
                0
            );
        }
    }

    #[test]
    fn stroke_end_final_rejection_reports_rollback() {
        assert_final_rejection_is_reported(SculptEvent::StrokeEnd, false);
    }

    #[test]
    fn exit_final_rejection_reports_rollback() {
        assert_final_rejection_is_reported(SculptEvent::Exit, true);
    }

    #[test]
    fn rejected_sculpt_entry_keeps_existing_mode_and_reports_error() {
        let mut app = sculpt_event_app();
        let missing_entity = app.world_mut().spawn_empty().id();
        let missing_asset = app
            .world_mut()
            .spawn((Mesh3d(Handle::default()), GlobalTransform::IDENTITY))
            .id();
        let invalid = Mesh::new(
            PrimitiveTopology::TriangleList,
            bevy::asset::RenderAssetUsages::default(),
        );
        let invalid_handle = app.world_mut().resource_mut::<Assets<Mesh>>().add(invalid);
        let invalid_entity = app
            .world_mut()
            .spawn((Mesh3d(invalid_handle), GlobalTransform::IDENTITY))
            .id();
        let valid_handle = app
            .world_mut()
            .resource_mut::<Assets<Mesh>>()
            .add(Sphere::new(1.).mesh().uv(12, 6));
        let singular_entity = app
            .world_mut()
            .spawn((
                Mesh3d(valid_handle),
                GlobalTransform::from(Transform::from_scale(Vec3::ZERO)),
            ))
            .id();
        {
            let mut paint = app.world_mut().resource_mut::<crate::PaintMode>();
            paint.active = true;
            paint.current_stroke = Some(crate::StrokeState {
                stroke_id: 17,
                space_id: 3,
                start_time: 0,
                last_world_pos: Some(Vec3::ZERO),
                last_time: 0.0,
            });
        }
        app.world_mut()
            .resource_mut::<crate::ActiveCanvasPlane>()
            .camera_locked = true;
        for entity in [
            missing_entity,
            missing_asset,
            invalid_entity,
            singular_entity,
        ] {
            app.world_mut()
                .resource_mut::<OutboundUiMessages>()
                .messages
                .clear();
            app.world_mut().write_message(SculptEvent::Enter { entity });
            app.update();
            assert!(!app.world().resource::<SculptState>().active);
            assert_eq!(app.world().resource::<EditModeState>().mode, EditMode::None);
            let paint = app.world().resource::<crate::PaintMode>();
            assert!(paint.active);
            assert_eq!(paint.current_stroke.as_ref().unwrap().stroke_id, 17);
            assert!(
                app.world()
                    .resource::<crate::ActiveCanvasPlane>()
                    .camera_locked
            );
            assert!(app.world().resource::<SculptingData>().pipeline.is_none());
            let outbound = &app.world().resource::<OutboundUiMessages>().messages;
            assert!(
                matches!(outbound.as_slice(), [BevyToUi::Error { code, .. }] if code == "sculpt_target_unavailable")
            );
        }
    }

    #[test]
    fn exit_commits_dirty_geometry_and_reentry_preserves_brush_and_uv_corners() {
        let mut app = sculpt_event_app();
        let source = Sphere::new(1.).mesh().uv(12, 6);
        let handle = app.world_mut().resource_mut::<Assets<Mesh>>().add(source);
        let entity = app
            .world_mut()
            .spawn((Mesh3d(handle.clone()), GlobalTransform::IDENTITY))
            .id();
        {
            let mut state = app.world_mut().resource_mut::<SculptState>();
            state.deformation_type = DeformationType::Grab;
            state.brush_radius = 1.25;
            state.brush_strength = 0.4;
            state.brush_hardness = 0.7;
            state.brush_falloff = FalloffCurve::Sharp;
        }
        let settings = sculpt_snapshot(app.world().resource::<SculptState>());
        app.world_mut().write_message(SculptEvent::Enter { entity });
        app.update();
        assert!(app.world().resource::<SculptState>().active);

        // Change chunk geometry without running GPU sync. Exit must commit this
        // final dirty update, and must use the UV-corner-preserving mesh export.
        let expected = {
            let mut data = app.world_mut().resource_mut::<SculptingData>();
            let chunks = data.chunked_mesh.as_mut().unwrap();
            for chunk in chunks.chunks.values_mut() {
                let ids: Vec<_> = chunk.mesh.vertices().iter().map(|v| v.id).collect();
                for id in ids {
                    chunk.mesh.vertex_mut(id).unwrap().position.y += 0.2;
                }
                chunk.mark_dirty();
            }
            half_edge_to_bevy_mesh(&sculpting::merge_chunks(chunks).mesh)
                .unwrap()
                .0
        };
        app.world_mut().write_message(SculptEvent::Exit);
        app.update();
        {
            let assets = app.world().resource::<Assets<Mesh>>();
            let committed = assets.get(&handle).unwrap();
            for attribute in [
                Mesh::ATTRIBUTE_POSITION,
                Mesh::ATTRIBUTE_NORMAL,
                Mesh::ATTRIBUTE_UV_0,
            ] {
                assert_eq!(
                    committed.attribute(attribute),
                    expected.attribute(attribute)
                );
            }
            assert_eq!(
                committed.indices().unwrap().iter().collect::<Vec<_>>(),
                expected.indices().unwrap().iter().collect::<Vec<_>>()
            );
        }
        assert!(!app.world().resource::<SculptState>().active);
        assert!(
            app.world()
                .resource::<SculptingData>()
                .chunked_mesh
                .is_none()
        );
        app.world_mut().write_message(SculptEvent::Enter { entity });
        app.update();
        assert_eq!(
            format!(
                "{:?}",
                sculpt_snapshot(app.world().resource::<SculptState>())
            ),
            format!("{settings:?}")
        );
        let data = app.world().resource::<SculptingData>();
        let merged = sculpting::merge_chunks(data.chunked_mesh.as_ref().unwrap());
        merged.mesh.validate().unwrap();
        assert_eq!(
            merged.mesh.face_count(),
            expected.indices().unwrap().len() / 3
        );
        assert!(
            merged
                .mesh
                .half_edges()
                .iter()
                .all(|edge| edge.twin.is_some())
        );
        assert_eq!(data.pipeline.as_ref().unwrap().brush_preset().radius, 1.25);
    }

    /// Corner positions and UVs of every triangle must agree; the order in which
    /// vertices and triangles are stored is free.
    fn assert_same_surface(actual: &Mesh, expected: &Mesh) {
        let [actual, expected] =
            [actual, expected].map(|m| crate::project_assets::MeshDocument::capture(m).unwrap());
        assert!(actual.same_sculpt_surface(&expected));
    }

    #[test]
    fn gpu_sync_keeps_uv_corners_and_patches_every_render_copy() {
        let mut app = App::new();
        app.init_resource::<Assets<Mesh>>();
        let source = Sphere::new(1.).mesh().uv(12, 6);
        let imported = HalfEdgeMesh::from_bevy_mesh_welded(&source).unwrap();
        let chunks = partition_mesh(&imported, &sculpting::PartitionConfig::default());
        let handle = app.world_mut().resource_mut::<Assets<Mesh>>().add(source);
        let entity = app.world_mut().spawn(Mesh3d(handle.clone())).id();
        app.insert_resource(SculptState {
            active: true,
            target_entity: Some(entity),
            ..Default::default()
        });
        app.insert_resource(SculptingData {
            chunked_mesh: Some(chunks),
            original_mesh_handle: Some(handle.clone()),
            ..Default::default()
        });
        app.add_systems(Update, sync_sculpt_chunks_to_gpu);
        app.update();
        // Vertex 0 is on the UV seam: several render copies show it.
        for step in 0..2 {
            let mut data = app.world_mut().resource_mut::<SculptingData>();
            for chunk in data.chunked_mesh.as_mut().unwrap().chunks.values_mut() {
                if let Some(&local) = chunk.original_to_local.get(&VertexId(0)) {
                    chunk
                        .mesh
                        .set_vertex_position(local, Vec3::new(2., 3., step as f32));
                    chunk.mark_vertices_dirty([local]);
                }
            }
            app.update();
            let data = app.world().resource::<SculptingData>();
            let chunks = data.chunked_mesh.as_ref().unwrap();
            assert!(chunks.dirty_chunks().is_empty());
            let expected = half_edge_to_bevy_mesh(&sculpting::merge_chunks(chunks).mesh)
                .unwrap()
                .0;
            assert_same_surface(
                app.world().resource::<Assets<Mesh>>().get(&handle).unwrap(),
                &expected,
            );
        }
        let revision = app.world().resource::<SculptingData>().geometry_revision;
        app.update();
        assert_eq!(
            app.world().resource::<SculptingData>().geometry_revision,
            revision
        );
    }

    fn click(app: &mut App, window: Entity) {
        run_pointer_batch(
            app,
            vec![
                pointer_move(window, 500., 500.),
                pointer_button(window, true),
                pointer_button(window, false),
            ],
        );
    }

    fn front_height(app: &App) -> f32 {
        let data = app.world().resource::<SculptingData>();
        data.chunked_mesh
            .as_ref()
            .unwrap()
            .raycast(Vec3::Z * 5., Vec3::NEG_Z)
            .unwrap()
            .position
            .z
    }

    #[test]
    fn a_click_leaves_a_mark_and_modifiers_change_only_that_stroke() {
        let (mut app, window) = batched_input_app();
        app.init_resource::<ButtonInput<KeyCode>>();
        apply_sculpt_command(
            app.world_mut(),
            &SculptCommand::SetTool {
                tool: SculptTool::Push,
            },
        );
        apply_sculpt_command(
            app.world_mut(),
            &SculptCommand::SetAutoSmooth { amount: 0.0 },
        );
        let flat = front_height(&app);
        click(&mut app, window);
        let raised = front_height(&app);
        assert!(raised > flat);

        let press = |app: &mut App, key| {
            let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
            keys.release_all();
            keys.press(key);
        };
        press(&mut app, KeyCode::ControlLeft);
        click(&mut app, window);
        let carved = front_height(&app);
        assert!(carved < raised);
        press(&mut app, KeyCode::ShiftLeft);
        click(&mut app, window);
        assert_ne!(front_height(&app), carved);

        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .release_all();
        let before = front_height(&app);
        click(&mut app, window);
        assert!(front_height(&app) > before);
        let data = app.world().resource::<SculptingData>();
        let pipeline = data.pipeline.as_ref().unwrap();
        assert_eq!(pipeline.history_status().undo_strokes, 4);
        assert_eq!(
            pipeline.brush_preset().deformation_type,
            DeformationType::Push
        );
    }

    /// Artists may leave a surface crossing itself, so every later owner of the
    /// object has to accept it: undo, exit, save, open, re-entry and mesh edit.
    #[test]
    fn a_self_intersecting_sculpt_survives_undo_exit_save_open_and_mesh_edit() {
        let mut app = project_sculpt_app();
        app.init_resource::<Assets<Image>>()
            .init_resource::<crate::PaintingResource>()
            .init_resource::<crate::project::ProjectState>()
            .init_resource::<crate::ProjectionTargets>();
        let handle = app
            .world_mut()
            .resource_mut::<Assets<Mesh>>()
            .add(Sphere::new(1.).mesh().uv(32, 16));
        let material = app
            .world_mut()
            .resource_mut::<Assets<StandardMaterial>>()
            .add(StandardMaterial::default());
        let entity = app
            .world_mut()
            .spawn((
                Mesh3d(handle),
                MeshMaterial3d(material),
                Transform::default(),
                GlobalTransform::IDENTITY,
                Name::new("Crossed"),
            ))
            .id();
        app.world_mut().write_message(SculptEvent::Enter { entity });
        app.update();

        // Drag the front of the sphere out through its back.
        let drag = |app: &mut App, from: Vec3, to: Vec3| {
            let mut data = app.world_mut().resource_mut::<SculptingData>();
            let SculptingData {
                pipeline,
                chunked_mesh,
                ..
            } = &mut *data;
            let (pipeline, mesh) = (pipeline.as_mut().unwrap(), chunked_mesh.as_mut().unwrap());
            pipeline.set_brush_preset(BrushPreset {
                radius: 0.5,
                strength: 1.,
                ..BrushPreset::grab()
            });
            let input = |position| BrushInput {
                position,
                normal: Vec3::Z,
                pressure: 1.,
                timestamp_ms: 0,
            };
            let before = mesh.clone();
            pipeline.begin_stroke(0, input(from));
            assert!(pipeline.process_input(input(to), mesh).rejected.is_none());
            let end = pipeline.end_stroke(mesh);
            assert!(end.rejected.is_none() && !end.packets.is_empty());
            let after = mesh.clone();
            assert!(pipeline.restore_history(mesh, false).unwrap());
            assert!(mesh.same_authoritative_state(&before));
            assert!(pipeline.restore_history(mesh, true).unwrap());
            assert!(mesh.same_authoritative_state(&after));
            after
        };
        let crossed = drag(&mut app, Vec3::Z, Vec3::NEG_Z * 1.5);
        let behind = crossed.raycast(Vec3::NEG_Z * 5., Vec3::Z).unwrap();
        assert!(behind.position.z < -1.2, "{}", behind.position);

        app.world_mut().write_message(SculptEvent::Exit);
        app.update();
        assert!(!app.world().resource::<SculptState>().active);
        app.update();
        app.world_mut()
            .resource_mut::<Messages<SculptEvent>>()
            .clear();

        let path = std::env::temp_dir().join(format!(
            "pentimento-crossed-sculpt-{}.pentimento.json",
            std::process::id()
        ));
        let name = path.to_string_lossy().into_owned();
        for command in [
            pentimento_ipc::ProjectCommand::Save { path: name.clone() },
            pentimento_ipc::ProjectCommand::Open { path: name },
        ] {
            app.world_mut()
                .resource_mut::<OutboundUiMessages>()
                .messages
                .clear();
            crate::project::dispatch(app.world_mut(), &command);
            let messages = &app.world().resource::<OutboundUiMessages>().messages;
            assert!(
                messages.iter().any(|message| matches!(
                    message,
                    BevyToUi::ProjectOperationFinished { success: true, .. }
                )),
                "{messages:?}"
            );
        }
        std::fs::remove_file(&path).unwrap();

        let (entity, handle) = app
            .world_mut()
            .query::<(Entity, &Name, &Mesh3d)>()
            .iter(app.world())
            .find(|(_, name, _)| name.as_str() == "Crossed")
            .map(|(entity, _, mesh)| (entity, mesh.0.clone()))
            .unwrap();
        // Mesh edit builds its own connectivity from the published asset.
        let asset = app.world().resource::<Assets<Mesh>>().get(&handle).unwrap();
        let editable = HalfEdgeMesh::from_bevy_mesh(asset).unwrap();
        assert_eq!(editable.face_count(), crossed.total_face_count());

        app.world_mut().write_message(SculptEvent::Enter { entity });
        app.update();
        let reopened = app.world().resource::<SculptingData>();
        assert!(
            reopened
                .chunked_mesh
                .as_ref()
                .unwrap()
                .same_authoritative_state(&crossed)
        );
        drag(&mut app, Vec3::X, Vec3::X * 1.2);
    }

    #[test]
    fn grab_keeps_dragging_after_the_cursor_leaves_the_mesh() {
        let (mut app, window) = batched_input_app();
        apply_sculpt_command(
            app.world_mut(),
            &SculptCommand::SetStrength { strength: 1. },
        );
        run_pointer_batch(
            &mut app,
            vec![
                pointer_move(window, 800., 500.),
                pointer_button(window, true),
                pointer_move(window, 990., 500.),
                pointer_button(window, false),
            ],
        );
        let farthest = app
            .world()
            .resource::<SculptingData>()
            .chunked_mesh
            .as_ref()
            .unwrap()
            .chunks
            .values()
            .flat_map(|chunk| chunk.mesh.vertices())
            .map(|vertex| vertex.position.x)
            .fold(0., f32::max);
        assert!(farthest > 1.2, "{farthest}");
    }
}

/// Keep UI and keyboard paths backed by the same brush state.
pub(crate) fn sculpt_snapshot(state: &SculptState) -> SculptBrushSettings {
    SculptBrushSettings {
        tool: match state.deformation_type {
            DeformationType::Push => SculptTool::Push,
            DeformationType::Pull => SculptTool::Pull,
            DeformationType::Grab => SculptTool::Grab,
            DeformationType::Smooth => SculptTool::Smooth,
            DeformationType::Flatten => SculptTool::Flatten,
            DeformationType::Inflate => SculptTool::Inflate,
            DeformationType::Pinch => SculptTool::Pinch,
            DeformationType::Crease => SculptTool::Crease,
        },
        radius: state.brush_radius,
        strength: state.brush_strength,
        hardness: state.brush_hardness,
        autosmooth: configured_sculpt_preset(state).autosmooth,
        falloff: match state.brush_falloff {
            FalloffCurve::Linear => SculptFalloff::Linear,
            FalloffCurve::Smooth => SculptFalloff::Smooth,
            FalloffCurve::Sharp => SculptFalloff::Sharp,
            FalloffCurve::Constant => SculptFalloff::Constant,
            FalloffCurve::Sphere => SculptFalloff::Sphere,
        },
        spacing: configured_sculpt_preset(state).spacing,
        subtract: false,
        symmetry: [false; 3],
        stabilizer: 0.0,
        front_faces_only: false,
        pressure_size: false,
        pressure_strength: true,
        alpha: Default::default(),
        detail: Default::default(),
        shading: Default::default(),
        wireframe: false,
    }
}

/// Engine tool of a shelf tool; None while the engine lacks it.
fn engine_tool(tool: SculptTool) -> Option<DeformationType> {
    Some(match tool {
        SculptTool::Push => DeformationType::Push,
        SculptTool::Pull => DeformationType::Pull,
        SculptTool::Grab => DeformationType::Grab,
        SculptTool::Smooth => DeformationType::Smooth,
        SculptTool::Flatten => DeformationType::Flatten,
        SculptTool::Inflate => DeformationType::Inflate,
        SculptTool::Pinch => DeformationType::Pinch,
        SculptTool::Crease => DeformationType::Crease,
        _ => return None,
    })
}

fn sculpt_preset(tool: DeformationType) -> BrushPreset {
    match tool {
        DeformationType::Push => BrushPreset::push(),
        DeformationType::Pull => BrushPreset::pull(),
        DeformationType::Grab => BrushPreset::grab(),
        DeformationType::Smooth => BrushPreset::smooth(),
        DeformationType::Flatten => BrushPreset::flatten(),
        DeformationType::Inflate => BrushPreset::inflate(),
        DeformationType::Pinch => BrushPreset::pinch(),
        DeformationType::Crease => BrushPreset::crease(),
    }
}

fn configured_sculpt_preset(state: &SculptState) -> BrushPreset {
    let mut preset = sculpt_preset(state.deformation_type);
    preset.radius = state.brush_radius;
    preset.strength = state.brush_strength;
    preset.hardness = state.brush_hardness;
    preset.falloff = state.brush_falloff;
    // Grab's continuous deformation bypasses stamped-dab smoothing.
    if state.deformation_type != DeformationType::Grab {
        if let Some(amount) = state.brush_autosmooth {
            preset.autosmooth = amount;
        }
    }
    preset
}

pub(crate) fn preset_from_saved_settings(
    settings: &SculptBrushSettings,
    autosmooth_override: Option<f32>,
) -> Result<BrushPreset, String> {
    let mut candidate = SculptState::default();
    candidate.deformation_type =
        engine_tool(settings.tool).ok_or("This sculpt tool is unavailable.")?;
    candidate.brush_radius = settings.radius;
    candidate.brush_strength = settings.strength;
    candidate.brush_hardness = settings.hardness;
    candidate.brush_autosmooth = autosmooth_override;
    candidate.brush_falloff = match settings.falloff {
        SculptFalloff::Linear => FalloffCurve::Linear,
        SculptFalloff::Smooth => FalloffCurve::Smooth,
        SculptFalloff::Sharp => FalloffCurve::Sharp,
        SculptFalloff::Constant => FalloffCurve::Constant,
        SculptFalloff::Sphere => FalloffCurve::Sphere,
    };
    if sculpt_snapshot(&candidate).autosmooth != settings.autosmooth {
        return Err("The saved sculpt brush disagrees with its effective tool settings.".into());
    }
    Ok(configured_sculpt_preset(&candidate))
}

pub(crate) fn restore_saved_brush(
    world: &mut World,
    settings: &SculptBrushSettings,
    autosmooth_override: Option<f32>,
) -> Result<(), String> {
    if crate::brush_presets::active(world) {
        return Err("Finish or cancel the active stroke before restoring a sculpt brush.".into());
    }
    let preset = preset_from_saved_settings(settings, autosmooth_override)?;
    let mut state = world
        .get_resource_mut::<SculptState>()
        .ok_or("Sculpt brushes are unavailable.")?;
    state.deformation_type = preset.deformation_type;
    state.brush_radius = preset.radius;
    state.brush_strength = preset.strength;
    state.brush_hardness = preset.hardness;
    state.brush_autosmooth = autosmooth_override;
    state.brush_falloff = preset.falloff;
    if let Some(mut data) = world.get_resource_mut::<SculptingData>() {
        if let Some(pipeline) = data.pipeline.as_mut() {
            pipeline.set_brush_preset(preset);
        }
    }
    Ok(())
}

pub(crate) fn apply_sculpt_command(world: &mut World, command: &SculptCommand) {
    if matches!(command, SculptCommand::SetAutoSmooth { .. }) {
        let active_stroke = world
            .get_resource::<SculptState>()
            .is_some_and(|state| state.current_stroke_id.is_some())
            || world
                .get_resource::<SculptingData>()
                .and_then(|data| data.pipeline.as_ref())
                .is_some_and(|pipeline| pipeline.is_stroke_active());
        let grab = world
            .get_resource::<SculptState>()
            .is_some_and(|state| state.deformation_type == DeformationType::Grab);
        if active_stroke || grab {
            if let Some(mut outbound) = world.get_resource_mut::<OutboundUiMessages>() {
                outbound.send(BevyToUi::Error {
                    code: "sculpt_autosmooth_unavailable".into(),
                    message: if active_stroke {
                        "Finish or cancel the active sculpt stroke before changing auto smoothing."
                    } else {
                        "Auto smoothing applies to stamped sculpt brushes; Grab stays continuous."
                    }
                    .into(),
                });
            }
            return;
        }
    }
    if matches!(command, SculptCommand::Undo | SculptCommand::Redo) {
        if world
            .get_resource::<SculptState>()
            .is_some_and(|state| state.active)
        {
            if let Some(mut events) =
                world.get_resource_mut::<bevy::ecs::message::Messages<SculptEvent>>()
            {
                events.write(if matches!(command, SculptCommand::Undo) {
                    SculptEvent::Undo
                } else {
                    SculptEvent::Redo
                });
            }
        }
        return;
    }
    let Some(mut state) = world.get_resource_mut::<SculptState>() else {
        return;
    };
    match command {
        SculptCommand::SetTool { tool } => {
            state.deformation_type = match engine_tool(*tool) {
                Some(tool) => tool,
                None => return,
            }
        }
        SculptCommand::SetRadius { radius } if radius.is_finite() => {
            state.brush_radius = radius.clamp(0.01, 10.0)
        }
        SculptCommand::SetStrength { strength } if strength.is_finite() => {
            state.brush_strength = strength.clamp(0.0, 1.0)
        }
        SculptCommand::SetHardness { hardness } if hardness.is_finite() => {
            state.brush_hardness = hardness.clamp(0.0, 1.0)
        }
        SculptCommand::SetAutoSmooth { amount } if amount.is_finite() => {
            state.brush_autosmooth = Some(amount.clamp(0.0, 1.0));
        }
        SculptCommand::SetFalloff { falloff } => {
            state.brush_falloff = match falloff {
                SculptFalloff::Linear => FalloffCurve::Linear,
                SculptFalloff::Smooth => FalloffCurve::Smooth,
                SculptFalloff::Sharp => FalloffCurve::Sharp,
                SculptFalloff::Constant => FalloffCurve::Constant,
                SculptFalloff::Sphere => FalloffCurve::Sphere,
            }
        }
        _ => return,
    }
    // Tool-specific engine behavior (e.g. continuous Grab) is preserved, while the
    // user's radius/strength/hardness/falloff survive tool and mode switches.
    let preset = configured_sculpt_preset(&state);
    if let Some(mut data) = world.get_resource_mut::<SculptingData>() {
        if let Some(pipeline) = data.pipeline.as_mut() {
            pipeline.set_brush_preset(preset);
        }
    }
    if matches!(command, SculptCommand::SetRadius { .. })
        && std::env::var_os("PENTIMENTO_NATIVE_DIAGNOSTICS").is_some()
    {
        let radius = world.resource::<SculptState>().brush_radius;
        let pipeline_radius = world
            .get_resource::<SculptingData>()
            .and_then(|data| data.pipeline.as_ref())
            .map(|pipeline| pipeline.brush_preset().radius);
        info!(
            "Sculpt radius accepted: value={} pipeline={:?}",
            radius, pipeline_radius
        );
    }
}

#[cfg(test)]
mod brush_control_tests {
    use super::*;

    #[test]
    fn autosmooth_preserves_defaults_bounds_and_customization_without_changing_grab() {
        let mut world = World::new();
        world.init_resource::<SculptState>();
        world.init_resource::<OutboundUiMessages>();
        world.insert_resource(SculptingData {
            pipeline: Some(SculptingPipeline::new(BrushPreset::push())),
            ..default()
        });
        assert_eq!(
            sculpt_snapshot(world.resource::<SculptState>()).autosmooth,
            0.5
        );
        apply_sculpt_command(
            &mut world,
            &SculptCommand::SetTool {
                tool: SculptTool::Smooth,
            },
        );
        assert_eq!(
            sculpt_snapshot(world.resource::<SculptState>()).autosmooth,
            0.0
        );
        apply_sculpt_command(&mut world, &SculptCommand::SetAutoSmooth { amount: 0.2 });
        for tool in [SculptTool::Push, SculptTool::Crease, SculptTool::Smooth] {
            apply_sculpt_command(&mut world, &SculptCommand::SetTool { tool });
            assert_eq!(
                sculpt_snapshot(world.resource::<SculptState>()).autosmooth,
                0.2
            );
            assert_eq!(
                world
                    .resource::<SculptingData>()
                    .pipeline
                    .as_ref()
                    .unwrap()
                    .brush_preset()
                    .autosmooth,
                0.2
            );
        }
        apply_sculpt_command(
            &mut world,
            &SculptCommand::SetTool {
                tool: SculptTool::Grab,
            },
        );
        apply_sculpt_command(&mut world, &SculptCommand::SetAutoSmooth { amount: 0.9 });
        assert_eq!(world.resource::<SculptState>().brush_autosmooth, Some(0.2));
        assert_eq!(
            sculpt_snapshot(world.resource::<SculptState>()).autosmooth,
            0.0
        );
        assert_eq!(
            world
                .resource::<SculptingData>()
                .pipeline
                .as_ref()
                .unwrap()
                .brush_preset()
                .spacing,
            0.0
        );
        apply_sculpt_command(
            &mut world,
            &SculptCommand::SetTool {
                tool: SculptTool::Push,
            },
        );
        assert_eq!(
            sculpt_snapshot(world.resource::<SculptState>()).autosmooth,
            0.2
        );
        for (input, expected) in [
            (-2.0, 0.0),
            (2.0, 1.0),
            (f32::NAN, 1.0),
            (f32::INFINITY, 1.0),
        ] {
            apply_sculpt_command(&mut world, &SculptCommand::SetAutoSmooth { amount: input });
            assert_eq!(
                sculpt_snapshot(world.resource::<SculptState>()).autosmooth,
                expected
            );
        }
        world.resource_mut::<SculptState>().current_stroke_id = Some(13);
        apply_sculpt_command(&mut world, &SculptCommand::SetAutoSmooth { amount: 0.1 });
        assert_eq!(world.resource::<SculptState>().current_stroke_id, Some(13));
        assert_eq!(world.resource::<SculptState>().brush_autosmooth, Some(1.0));
    }

    #[test]
    fn sculpt_controls_update_the_active_pipeline_and_preserve_user_settings() {
        let mut world = World::new();
        world.init_resource::<SculptState>();
        world.insert_resource(SculptingData {
            pipeline: Some(SculptingPipeline::new(BrushPreset::push())),
            ..default()
        });
        for command in [
            SculptCommand::SetRadius { radius: 1.2 },
            SculptCommand::SetStrength { strength: 0.25 },
            SculptCommand::SetHardness { hardness: 0.2 },
            SculptCommand::SetFalloff {
                falloff: SculptFalloff::Sharp,
            },
            SculptCommand::SetTool {
                tool: SculptTool::Grab,
            },
        ] {
            apply_sculpt_command(&mut world, &command);
        }
        let data = world.resource::<SculptingData>();
        let preset = data.pipeline.as_ref().unwrap().brush_preset();
        assert_eq!(preset.deformation_type, DeformationType::Grab);
        assert_eq!(preset.radius, 1.2);
        assert_eq!(preset.strength, 0.25);
        assert_eq!(preset.hardness, 0.2);
        assert_eq!(preset.falloff, FalloffCurve::Sharp);
        assert_eq!(
            preset.spacing, 0.0,
            "Grab must keep its continuous engine preset"
        );
        assert_eq!(preset.autosmooth, 0.0);
        assert_eq!(
            sculpt_snapshot(world.resource::<SculptState>()).tool,
            SculptTool::Grab
        );
    }

    #[test]
    fn sculpt_strength_and_falloff_change_real_vertex_displacement() {
        fn displacement(strength: f32, falloff: SculptFalloff, hardness: f32) -> f32 {
            let mut world = World::new();
            world.init_resource::<SculptState>();
            world.insert_resource(SculptingData {
                pipeline: Some(SculptingPipeline::with_config(
                    BrushPreset::push(),
                    PipelineConfig {
                        tessellation_enabled: false,
                        ..default()
                    },
                )),
                ..default()
            });
            for command in [
                SculptCommand::SetRadius { radius: 1.0 },
                SculptCommand::SetStrength { strength },
                SculptCommand::SetHardness { hardness },
                SculptCommand::SetFalloff { falloff },
                SculptCommand::SetAutoSmooth { amount: 0.0 },
            ] {
                apply_sculpt_command(&mut world, &command);
            }
            let plane: Mesh = Plane3d::new(Vec3::Y, Vec2::splat(2.))
                .mesh()
                .subdivisions(15)
                .into();
            let mut mesh = partition_mesh(
                &HalfEdgeMesh::from_bevy_mesh_welded(&plane).unwrap(),
                &sculpting::PartitionConfig::default(),
            );
            let mut data = world.resource_mut::<SculptingData>();
            let pipeline = data.pipeline.as_mut().unwrap();
            let press = BrushInput {
                position: Vec3::ZERO,
                normal: Vec3::Y,
                pressure: 1.,
                timestamp_ms: 0,
            };
            pipeline.begin_stroke(1, press);
            pipeline.process_input(press, &mut mesh);
            mesh.raycast(Vec3::new(0.75, 5., 0.), Vec3::NEG_Y)
                .unwrap()
                .position
                .y
        }
        assert!(
            displacement(1.0, SculptFalloff::Linear, 0.0)
                > displacement(0.2, SculptFalloff::Linear, 0.0)
        );
        assert!(
            displacement(1.0, SculptFalloff::Linear, 0.0)
                > displacement(1.0, SculptFalloff::Sharp, 0.0)
        );
        assert!(
            displacement(1.0, SculptFalloff::Sharp, 0.9)
                > displacement(1.0, SculptFalloff::Sharp, 0.0)
        );
    }
}
