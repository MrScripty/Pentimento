//! IPC message protocol for Pentimento
//!
//! Defines all message types exchanged between the Bevy backend and Svelte UI.

mod animation;
pub use animation::*;
pub mod commands;
pub mod error;
pub mod input;
pub mod messages;
pub mod types;

// Re-export all public types at the crate root for API compatibility.
// This allows existing imports like `use pentimento_ipc::BevyToUi` to continue working.

// Main message enums
pub use messages::{BevyToUi, ProjectCommand, UiToBevy};

// Types
pub use types::{
    AddObjectRequest, AmbientOcclusionSettings, AppSettings, CameraInfo, DiffusionRequest,
    LayoutInfo, LayoutRegion, LightInfo, LightType, LightingSettings, MaterialProperties,
    NodeConnection, NodeGraphState, NodeInfo, PrimitiveType, SceneInfo, SceneObject, TextureSlot,
    Transform3D,
};

// Commands
pub use commands::{
    AddPaintCanvasRequest, BlendMode, BlendModeInfo, BrushPreview, CameraCommand,
    ColorSampleSource, CoordinateSpace, EditMode, ExtrudeAlong, GizmoAxis, GizmoCommand, GizmoMode,
    LayerInfo, LiveLayerCommand, LiveLayerInfo, LiveLayerState, MaterialCommand, MaterialInfo,
    MaterialPicture, MeshEditCommand, MeshEditTool, MeshSelectionMode, ModelAction, ModelMenu,
    ModelOperation, ModelToolGroup, ModelToolInfo, ModelingCommand, ModelingState, NodePicture,
    ObjectCommand, PAINT_HEIGHT_LIMIT, PAINT_TEXTURE_SIZES, PaintBrushPresetInfo,
    PaintBrushSettings, PaintCommand, PaintDynamics, PaintFillArea, PaintFillAreaInfo,
    PaintFillSettings, PaintFilter, PaintHeightEdit, PaintMaterial, PaintOperation, PaintTarget,
    PaintTargetState, PaintTip, PaintTipInfo, PaintTool, PaintToolGroup, PaintToolInfo,
    PaintToolSettings, SculptAlpha, SculptAlphaInfo, SculptAxis, SculptBrushSettings,
    SculptCommand, SculptDetail, SculptFalloff, SculptFilter, SculptFlowCommand,
    SculptFlowSettings, SculptGuideInfo, SculptLevelChange, SculptLevels, SculptMeshInfo,
    SculptOperation, SculptPreviewCommand, SculptPreviewInfo, SculptPreviewStage, SculptRebuild,
    SculptShading, SculptTool, SculptToolGroup, SculptToolInfo, SurfaceMaskInfo, SurfaceMaskKind,
    SurfaceMaskSettings, UvLayerBlendMode, UvLayerCommand, UvLayerInfo, UvLayerPaintTarget,
    UvLayerState, UvReceiverInfo,
};
pub use commands::{
    BakeCoordinates, BakeRequest, Comparison, LightBalance, LightGain, LightMix, MixedLight,
    MixerState, QueuedJob, QueuedKind, QueuedPhase, RenderPageCommand, RenderPageState,
    RenderQueueCommand, RenderQueueState, RenderTool, SavedCamera, SnapshotInfo, Solo, TraceDevice,
    TracePass, TracePhase, TraceProgress, TracedView,
};
pub use commands::{
    BounceChange, BounceSettings, BounceStatus, Hair, LightKind, LightPattern, LightPatternKind,
    LightSettings, LookCommand, LookState, Medium, MediumKind, ObjectMaterial, Optics,
    PictureRequest, RenderProfile, Renderer, SceneLightInfo, SceneObjectCommand, SelectedMaterial,
    Smoke, SurfaceState, Surroundings, SurroundingsKind, ToneMapping, Turntable, ViewSettings,
};
pub use commands::{FileChoice, FileUse, ModelCommand};
pub use commands::{
    PaintedHeightCommand, PaintedHeightInfo, PaintedHeightSettings, PaintedHeightView,
};

// Input types
pub use input::{KeyboardEvent, Modifiers, MouseButton, MouseEvent};

// Error types
pub use error::IpcError;
