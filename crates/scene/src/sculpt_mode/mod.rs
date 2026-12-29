//! Sculpt mode for 3D mesh sculpting with dynamic tessellation
//!
//! - `input`: shortcuts and pointer input
//! - `native`: ordering of native input between sculpting and painting
//! - `session`: entering, leaving, strokes and history
//! - `passage`: the same for large objects, without stopping the window
//! - `repaint`: what the paint on such an object needs when sculpting ends
//! - `display`: what the scene shows of the surface
//! - `height`: height painted on the object, on the sculpted surface
//! - `guides`: lines drawn on the object for a remesh to follow
//! - `brush`: tool settings shared with the user interface
//! - `operations`: changes of the whole object
//! - `outcome`: what a rebuild reached, in words
//! - `preview`: trying a rebuild before the object changes
//! - `shading`: looks of the surface that replace its material on screen
//! - `view`: camera dependent detail and the brush cursor

mod brush;
mod display;
mod guides;
#[cfg(feature = "mesh_painting")]
mod height;
mod input;
#[cfg(feature = "mesh_painting")]
mod layout;
mod native;
mod operations;
mod outcome;
mod passage;
pub(crate) mod preview;
#[cfg(feature = "mesh_painting")]
mod repaint;
mod session;
mod shading;
mod view;

#[cfg(test)]
mod brush_tests;
#[cfg(test)]
mod guide_tests;
#[cfg(test)]
mod preview_tests;
#[cfg(test)]
pub(crate) mod tests;

pub(crate) use brush::{
    apply_sculpt_command, preset_from_saved_settings, restore_saved_brush, same_brush,
    sculpt_snapshot,
};
pub(crate) use display::SculptChunkDisplay;
pub(crate) use guides::SculptGuides;
#[cfg(feature = "mesh_painting")]
pub(crate) use layout::{finer_height, has_finer_levels, lay_out_levels};
#[cfg(all(feature = "agent", not(target_arch = "wasm32")))]
pub(crate) use layout::{level_height, rebuild_layout};
#[cfg(feature = "mesh_painting")]
pub(crate) use operations::{at_highest_level, bake_painted_height, running};
pub(crate) use operations::{face_count, mesh_message};
#[cfg(all(test, feature = "mesh_painting"))]
pub(crate) use passage::Passage;
pub(crate) use passage::{
    cancel as stop_opening, is_changing, is_leaving, is_opening, reset as reset_passage,
};
pub(crate) use session::SculptSurface;
#[cfg(feature = "atmosphere")]
pub(crate) use shading::SculptMaterial;

use bevy::ecs::message::Message;
use bevy::math::Affine3A;
use bevy::prelude::*;
use pentimento_ipc::{SculptAlpha, SculptDetail, SculptShading};
use sculpting::{
    BrushPreset, ChunkedMesh, DeformationType, Displacement, FalloffCurve, SculptingPipeline,
    TessellationConfig,
};
use std::collections::BTreeMap;
use std::sync::Arc;

use crate::sculpt_picking::StrokeTrace;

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
    /// Distance between dabs as a share of the brush radius
    pub(crate) brush_spacing: f32,
    /// Settings of the tools that are not selected
    pub(crate) remembered: BTreeMap<u8, brush::ToolSettings>,
    /// Tools carve instead of raise. Ctrl reverses this for a stroke.
    pub(crate) subtract: bool,
    /// Object axes across which strokes are mirrored
    pub(crate) symmetry: [bool; 3],
    /// How far the brush trails behind the cursor (0.0 - 1.0)
    pub(crate) stabilizer: f32,
    /// Leave surfaces that face away from the brush alone
    pub(crate) front_faces_only: bool,
    pub(crate) pressure_size: bool,
    pub(crate) pressure_strength: bool,
    /// Relief printed by the brush
    pub(crate) alpha: SculptAlpha,
    /// How strokes change the density of the mesh
    pub(crate) detail: SculptDetail,
    /// Tessellation configuration that `detail` stands for
    pub tessellation_config: TessellationConfig,
    /// Look of the surface while sculpting
    pub(crate) shading: SculptShading,
    /// Show the edges of the triangles
    pub(crate) wireframe: bool,
    /// Show the height painted on the object
    pub(crate) painted_height: bool,
    /// Current stroke ID (if stroke in progress)
    pub current_stroke_id: Option<u64>,
    /// Last world position of the active stroke
    pub last_world_pos: Option<Vec3>,
    /// Pointer gesture behind the active stroke
    pub(crate) trace: Option<StrokeTrace>,
    /// Stroke and cursor of a press beside the object. The stroke begins where the
    /// drag reaches it.
    pub(crate) approach: Option<(u64, Vec2)>,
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
    /// How far from the pointer an active stroke removes guides, in mesh units
    pub(crate) guide_reach: f32,
}

impl Default for SculptState {
    fn default() -> Self {
        let preset = BrushPreset::of(DeformationType::Push);
        Self {
            active: false,
            target_entity: None,
            deformation_type: DeformationType::Push,
            brush_radius: 0.2,
            brush_strength: preset.strength,
            brush_hardness: preset.hardness,
            brush_autosmooth: None,
            brush_falloff: preset.falloff,
            brush_spacing: preset.spacing,
            remembered: BTreeMap::new(),
            subtract: false,
            symmetry: [false; 3],
            stabilizer: 0.0,
            front_faces_only: false,
            pressure_size: false,
            pressure_strength: true,
            alpha: SculptAlpha::None,
            detail: SculptDetail::default(),
            tessellation_config: TessellationConfig::default(),
            shading: SculptShading::Object,
            wireframe: false,
            painted_height: true,
            current_stroke_id: None,
            last_world_pos: None,
            trace: None,
            approach: None,
            last_time: 0.0,
            adjust_mode: BrushAdjustMode::None,
            adjust_start_cursor: None,
            adjust_start_value: 0.0,
            suppress_left_until_release: false,
            guide_reach: 0.0,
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
    /// Mesh asset of the target. It is written when leaving sculpt mode.
    pub original_mesh_handle: Option<Handle<Mesh>>,
    /// Mesh ID for stroke tracking
    pub mesh_id: u32,
    /// Inverse transform for world-to-local conversion
    pub inverse_transform: Option<Affine3A>,
    /// Model matrix (local-to-world) for screen-space tessellation.
    /// Vertex positions are in local space; this matrix is needed to correctly
    /// compute screen-space edge lengths.
    pub model_matrix: Option<Mat4>,
    /// Entities that show the chunks.
    pub(crate) display: display::ChunkDisplay,
    /// Operation on the whole object that runs in the background.
    pub(crate) running: Option<operations::Running>,
    /// What the last rebuild reached, and the state of the object it is true for.
    pub(crate) outcome: Option<(String, outcome::State)>,
    /// What the user reads while a large object is written and the session ends.
    pub(crate) busy: Option<String>,
    /// Meshes of the chunks before they are shown for the first time.
    pub(crate) first: Option<passage::First>,
    /// Texture layouts of this session's surfaces.
    #[cfg(feature = "mesh_painting")]
    pub(crate) layouts: layout::Layouts,
    /// What is known of the height painted on the target.
    #[cfg(feature = "mesh_painting")]
    pub(crate) height: height::SculptHeight,
    /// Painted height that moves the shown surface, but not the sculpted one.
    pub(crate) displacement: Option<Arc<Displacement>>,
    /// Painted height as light and shade.
    pub(crate) relief: shading::ShownRelief,
    /// A rebuild that is being tried, and a number no other had.
    pub(crate) preview: Option<preview::Preview>,
    pub(crate) preview_revision: u64,
    /// The object before the last rebuild.
    pub(crate) before: Option<preview::Before>,
    /// Lines drawn on the object.
    pub(crate) guides: guides::GuideSession,
    /// The surface the target's mesh asset shows, if it is known.
    pub(crate) published: Option<ChunkedMesh>,
    /// Counts published geometry changes, so derived values know when to refresh.
    pub(crate) geometry_revision: u64,
}

impl SculptingData {
    /// The long work in progress, during which nothing else may change the surface.
    pub(crate) fn busy(&self) -> Option<&str> {
        let running = self.running.as_ref().map(|running| running.title);
        self.busy.as_deref().or(running)
    }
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
    /// Start a sculpt stroke
    StrokeStart {
        /// World-space position where stroke started
        world_pos: Vec3,
        /// Surface normal at hit point
        normal: Vec3,
        /// Pressure value (0.0-1.0)
        pressure: f32,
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
        pressure: f32,
        stroke_id: u64,
    },
    NativePointerMove {
        position: Vec2,
        pressure: f32,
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

/// Plugin for sculpt mode functionality
pub struct SculptModePlugin;

impl Plugin for SculptModePlugin {
    fn build(&self, app: &mut App) {
        let dispatch = native::handle_sculpt_events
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
        app.init_resource::<native::NativeSculptFrame>()
            .init_resource::<passage::Passage>()
            .init_resource::<crate::NativeSceneHistoryOwner>()
            .init_resource::<SculptState>()
            .init_resource::<SculptingData>()
            .add_message::<SculptEvent>()
            .add_systems(
                PreUpdate,
                session::drop_outdated_surfaces
                    .run_if(resource_exists::<Messages<AssetEvent<Mesh>>>),
            )
            .add_plugins(shading::plugin)
            .add_systems(
                Update,
                (
                    view::update_sculpt_screen_config,
                    view::update_sculpt_budget,
                    operations::finish,
                    brush::handle_sculpt_shortcuts,
                    input::handle_sculpt_mode_hotkey,
                    input::handle_brush_adjustment,
                    input::handle_sculpt_input,
                    dispatch,
                    #[cfg(feature = "mesh_painting")]
                    layout::follow,
                    #[cfg(feature = "mesh_painting")]
                    height::prepare.before(crate::mesh_painting_system::upload_mesh_dirty_tiles),
                    display::show_sculpted_surface,
                    guides::show_guides,
                    preview::follow,
                    operations::report_mesh,
                    view::render_sculpt_brush_gizmo,
                )
                    .chain(),
            );
    }
}

/// Sculpt mode without its shaders and pointer input, for tests of other modes.
#[cfg(all(test, feature = "mesh_painting"))]
pub(crate) fn headless(app: &mut App) {
    app.init_resource::<native::NativeSculptFrame>()
        .init_resource::<passage::Passage>()
        .init_resource::<crate::NativeSceneHistoryOwner>()
        .init_resource::<SculptState>()
        .init_resource::<SculptingData>()
        .add_message::<SculptEvent>()
        .add_systems(
            Update,
            (
                operations::finish,
                native::handle_sculpt_events,
                layout::follow,
                height::prepare.before(crate::mesh_painting_system::upload_mesh_dirty_tiles),
                display::show_sculpted_surface,
                guides::show_guides,
            )
                .chain(),
        );
}
