//! Main IPC message enums for communication between Bevy and UI.

use serde::{Deserialize, Serialize};

use crate::commands::{
    AddPaintCanvasRequest, BlendModeInfo, BrushPreview, CameraCommand, ColorSampleSource, EditMode,
    FileChoice, FileUse, GizmoCommand, GizmoMode, LayerInfo, LiveLayerState, LookCommand,
    LookState, MaterialCommand, MaterialInfo, MaterialPicture, MeshEditCommand, MeshEditTool,
    MeshSelectionMode, ModelCommand, ModelToolInfo, ModelingCommand, ModelingState, NodePicture,
    ObjectCommand, PAINT_TEXTURE_SIZES, PaintBrushPresetInfo, PaintBrushSettings, PaintCommand,
    PaintFillArea, PaintFillAreaInfo, PaintTargetState, PaintTip, PaintTipInfo, PaintTool,
    PaintToolInfo, PaintedHeightCommand, PaintedHeightInfo, RenderPageCommand, RenderPageState,
    RenderQueueCommand, RenderQueueState, SculptAlpha, SculptAlphaInfo, SculptBrushSettings,
    SculptCommand, SculptMeshInfo, SculptTool, SculptToolInfo, SurfaceMaskInfo, SurfaceMaskKind,
    UvLayerBlendMode,
};
use crate::types::{
    AddObjectRequest, AmbientOcclusionSettings, AppSettings, DiffusionRequest, LayoutInfo,
    LightingSettings, MaterialProperties, NodeGraphState, SceneInfo, SceneObject,
};

/// Messages from Bevy to the Svelte UI.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", content = "data")]
pub enum BevyToUi {
    ProjectStateChanged {
        /// Decimal document generation; exact even beyond JavaScript integer precision.
        generation: String,
        path: Option<String>,
        available: bool,
        active: bool,
        blocked: bool,
        notice: Option<String>,
    },
    ProjectOperationFinished {
        operation: String,
        success: bool,
        message: String,
    },
    /// Authoritative optional depth-view capability and current state.
    DepthViewState {
        available: bool,
        enabled: bool,
        reason: Option<String>,
    },

    /// A depth-view request could not be applied; state is unchanged.
    DepthViewRejected {
        reason: String,
    },

    /// Initial state sync when UI loads
    Initialize {
        scene_info: SceneInfo,
        settings: AppSettings,
    },

    /// Scene state updates
    SceneUpdated(SceneInfo),

    /// A subscribed list starts with a full replacement, then only changes.
    /// Selection is omitted when it has not changed. IDs are opaque and
    /// scoped to the open document, including when another file reuses them.
    ObjectsChanged {
        generation: String,
        reset: bool,
        updated: Vec<SceneObject>,
        removed: Vec<String>,
        selected_ids: Option<Vec<String>>,
    },

    /// Object selection changed
    SelectionChanged {
        selected_ids: Vec<String>,
    },

    /// Material property update
    MaterialUpdated {
        material_id: String,
        properties: MaterialProperties,
    },

    /// Diffusion generation progress
    DiffusionProgress {
        task_id: String,
        progress: f32,
        preview_available: bool,
    },

    /// Diffusion generation complete
    DiffusionComplete {
        task_id: String,
        texture_id: String,
    },

    /// Render statistics
    RenderStats {
        fps: f32,
        frame_time_ms: f32,
        draw_calls: u32,
        triangles: u32,
    },

    /// Mouse entered a UI region
    MouseEnter {
        region_id: String,
    },

    /// Mouse left a UI region
    MouseLeave {
        region_id: String,
    },

    /// Error notification
    Error {
        code: String,
        message: String,
    },

    /// Show/hide add object menu (triggered by Shift+A)
    ShowAddObjectMenu {
        show: bool,
        /// Screen position for menu (if show is true)
        position: Option<[f32; 2]>,
    },

    /// Object was added to scene
    ObjectAdded {
        object: SceneObject,
    },

    /// Gizmo mode changed (for UI sync)
    GizmoModeChanged {
        mode: GizmoMode,
    },

    /// Ambient occlusion settings changed
    AmbientOcclusionChanged {
        settings: AmbientOcclusionSettings,
    },

    /// Edit mode changed (paint mode, etc.)
    EditModeChanged {
        mode: EditMode,
    },

    /// Projection mode changed
    ProjectionModeChanged {
        live_projection: bool,
    },

    /// Authoritative settings and supported paint presets.
    PaintBrushStateChanged {
        settings: PaintBrushSettings,
        presets: Vec<PaintBrushPresetInfo>,
        can_undo: bool,
        can_redo: bool,
        source_visible: bool,
        #[serde(default)]
        target: PaintTargetState,
    },
    PaintColorSamplingChanged {
        enabled: bool,
        source: ColorSampleSource,
        active: bool,
    },

    /// None means sculpting is unavailable in this build.
    SculptBrushStateChanged {
        settings: Option<SculptBrushSettings>,
    },
    /// Size and state of the sculpted object; None outside sculpt mode.
    SculptMeshChanged {
        mesh: Option<SculptMeshInfo>,
    },
    /// Tools this build offers. Sent on request, before the brush states.
    ToolCatalog {
        sculpt_tools: Vec<SculptToolInfo>,
        sculpt_alphas: Vec<SculptAlphaInfo>,
        paint_tools: Vec<PaintToolInfo>,
        paint_tips: Vec<PaintTipInfo>,
        blend_modes: Vec<BlendModeInfo>,
        fill_areas: Vec<PaintFillAreaInfo>,
        surface_masks: Vec<SurfaceMaskInfo>,
        texture_sizes: Vec<u32>,
        model_tools: Vec<ModelToolInfo>,
    },
    /// Sample strokes of the paint brushes, drawn by the engine. Sent on request
    /// and when a brush is saved.
    BrushPreviews {
        width: u32,
        height: u32,
        built_in: Vec<BrushPreview>,
        saved: Vec<BrushPreview>,
    },
    /// Device-local named presets; paint and sculpt IDs are separate namespaces.
    SavedBrushPresetsChanged {
        paint: Vec<PaintBrushPresetInfo>,
        sculpt: Vec<PaintBrushPresetInfo>,
        selected_paint: Option<u32>,
        selected_sculpt: Option<u32>,
        active: bool,
        available: bool,
        notice: Option<String>,
    },

    /// Authoritative local sculpt history availability, including transaction lock.
    SculptHistoryChanged {
        undo_strokes: usize,
        redo_strokes: usize,
        active: bool,
        notice: Option<String>,
    },

    /// Mesh edit mode state changed
    MeshEditModeChanged {
        /// Whether mesh edit mode is active
        active: bool,
        /// Current selection mode (vertex/edge/face)
        selection_mode: MeshSelectionMode,
        /// Current active tool
        tool: MeshEditTool,
    },

    /// Sub-object selection changed in mesh edit mode
    MeshEditSelectionChanged {
        /// Number of selected vertices
        vertex_count: usize,
        /// Number of selected edges
        edge_count: usize,
        /// Number of selected faces
        face_count: usize,
    },

    /// Close all open menus (triggered when clicking outside UI)
    CloseMenus,

    /// Layer state changed (full layer stack info for UI sync)
    LayerStateChanged {
        layers: Vec<LayerInfo>,
    },

    /// Complete state of modeling in mesh edit mode
    ModelingStateChanged(ModelingState),

    /// The file chooser that `ChooseFile` opened was closed.
    FileChosen(FileChoice),

    /// Lights and look of the scene, once the UI has asked for them.
    LookStateChanged(Box<LookState>),
    /// The traced view of the Render page. Sent once asked for, and when it changes.
    RenderPageChanged(Box<RenderPageState>),
    /// Pictures, animations and light maps in the making. Sent once asked for, and when
    /// it changes.
    RenderQueueChanged(RenderQueueState),
    TimelineChanged(Option<Box<crate::TimelineState>>),
    SequenceClips(crate::SequenceClips),

    /// Everything a live layer can be made of, and the materials to start from.
    /// Sent when an interface asks for its state or for the materials.
    MaterialCatalog {
        catalog: serde_json::Value,
        materials: Vec<MaterialInfo>,
    },
    /// Pictures of the materials to start from, once they are drawn.
    MaterialPictures {
        pictures: Vec<MaterialPicture>,
    },
    /// The live part of the active layer of the painted object, if it has one.
    LiveLayerChanged {
        layer: Option<LiveLayerState>,
    },
    /// New pictures for nodes of the graph an editor shows; other nodes keep theirs.
    NodePictures {
        layer_id: u32,
        mask: Option<u32>,
        pictures: Vec<NodePicture>,
    },

    /// The height painted on the current object. None without a single painted one.
    PaintedHeightChanged {
        object: Option<PaintedHeightInfo>,
    },
    /// How many of the objects that an export writes are displayed in another shape than
    /// their own, because their painted height displaces them: of all, and of the
    /// selected ones. Answers `ModelCommand::GetDisplaced`.
    DisplacedObjects {
        all: usize,
        selected: usize,
    },
    /// New pictures for nodes that make the material of the selected object, after
    /// `LookCommand::ShowSurface`; other nodes keep theirs.
    SurfacePictures {
        /// Opaque handle from SelectedMaterial. Old senders may omit it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        owner: Option<String>,
        pictures: Vec<NodePicture>,
    },
    /// How many of the materials that an object cannot show yet are there by now, as after
    /// opening a project, which stores only how they are made. Both are 0 once all are there.
    MaterialProgress {
        done: usize,
        total: usize,
    },
}

impl BevyToUi {
    /// The catalog of a build with, or without, the sculpting engine.
    pub fn tool_catalog(sculpting: bool) -> Self {
        let sculpt = |on: bool| if on { usize::MAX } else { 0 };
        Self::ToolCatalog {
            sculpt_tools: SculptTool::SHELF
                .iter()
                .take(sculpt(sculpting))
                .map(|t| t.info())
                .collect(),
            sculpt_alphas: SculptAlpha::ALL
                .iter()
                .take(sculpt(sculpting))
                .map(|a| SculptAlphaInfo {
                    alpha: *a,
                    label: a.label().into(),
                })
                .collect(),
            paint_tools: PaintTool::STRIP.iter().map(|t| t.info()).collect(),
            paint_tips: PaintTip::ALL.iter().map(|t| t.info()).collect(),
            blend_modes: UvLayerBlendMode::ALL
                .iter()
                .map(|m| BlendModeInfo {
                    mode: *m,
                    label: m.label().into(),
                })
                .collect(),
            fill_areas: PaintFillArea::ALL
                .iter()
                .map(|a| PaintFillAreaInfo {
                    area: *a,
                    label: a.label().into(),
                    on_canvas: a.on_canvas(),
                })
                .collect(),
            surface_masks: SurfaceMaskKind::ALL
                .iter()
                .map(|k| SurfaceMaskInfo {
                    kind: *k,
                    label: k.label().into(),
                })
                .collect(),
            texture_sizes: PAINT_TEXTURE_SIZES.to_vec(),
            model_tools: MeshEditTool::SHELF.iter().map(|t| t.info()).collect(),
        }
    }
}

/// Messages from Svelte UI to Bevy.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", content = "data")]
pub enum UiToBevy {
    ProjectCommand(ProjectCommand),
    /// UI has rendered and needs capture
    UiDirty,

    /// UI layout changed (for input routing)
    LayoutUpdate(LayoutInfo),

    /// Browser text/widget focus owns keyboard shortcuts.
    SetUiInputCapture {
        keyboard: bool,
    },

    /// Camera control commands
    CameraCommand(CameraCommand),

    /// Object manipulation
    ObjectCommand(ObjectCommand),

    /// Subscribe while displaying the searchable scene list.
    WatchObjects {
        enabled: bool,
    },
    /// Edit a selection from ObjectsChanged only while its project is current.
    EditObjects {
        expected_generation: String,
        command: ObjectCommand,
    },

    /// Material editing
    MaterialCommand(MaterialCommand),

    /// Start diffusion generation
    StartDiffusion(DiffusionRequest),

    /// Cancel diffusion generation
    CancelDiffusion {
        task_id: String,
    },

    /// Settings changed
    UpdateSettings(AppSettings),

    /// Lighting settings changed
    UpdateLighting(LightingSettings),

    /// Node graph connection changed
    NodeGraphUpdate(NodeGraphState),

    /// Add a new object to the scene
    AddObject(AddObjectRequest),

    /// Ambient occlusion settings changed
    UpdateAmbientOcclusion(AmbientOcclusionSettings),

    /// Gizmo command (from keyboard hotkeys)
    GizmoCommand(GizmoCommand),

    /// Add a paint canvas and enter paint mode
    AddPaintCanvas(AddPaintCanvasRequest),

    /// Paint-specific commands (brush settings, undo, etc.)
    PaintCommand(PaintCommand),

    /// Leave the current editing mode and enter another. The backend answers with
    /// `EditModeChanged`, or with an error that explains what is missing.
    SetEditMode {
        mode: EditMode,
    },

    /// Synchronize controls after UI mount/reload or mode change.
    RequestBrushState,

    /// Sculpt brush configuration.
    SculptCommand(SculptCommand),

    /// Mesh edit mode commands
    MeshEditCommand(MeshEditCommand),

    /// Query depth capability after mounting or reconnecting a UI.
    GetDepthViewState,

    /// Toggle depth view mode
    SetDepthView {
        enabled: bool,
    },

    /// Operations and options of mesh edit mode
    Modeling(ModelingCommand),

    /// Import and export of models.
    ModelCommand(ModelCommand),

    /// Open the file chooser of the desktop, answered with `FileChosen`.
    ChooseFile {
        purpose: FileUse,
        /// The path typed so far, where the chooser starts.
        current: String,
    },

    /// Lights, surroundings, camera, materials, and undo in object mode.
    LookCommand(LookCommand),
    RenderPage(RenderPageCommand),
    RenderQueue(RenderQueueCommand),
    Timeline {
        object: String,
        action: crate::TimelineAction,
    },
    GetSequenceClips {
        object: String,
    },
    RenderSequence(crate::SequenceRequest),
    CancelSequence,

    /// How the height painted on an object is shown, and baking it into geometry.
    PaintedHeight(PaintedHeightCommand),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ProjectCommand {
    GetState,
    New {
        expected_generation: String,
        confirm_discard: bool,
    },
    Save {
        path: String,
    },
    Open {
        path: String,
    },
    /// Save to an existing file that the user agreed to replace.
    SaveOver {
        path: String,
    },
}
