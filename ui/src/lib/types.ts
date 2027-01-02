/**
 * TypeScript types matching the Rust IPC protocol
 */

import type { MaskStack, MaterialCatalog, MaterialGraph } from './material-graph';

// Native host input; separate from the browser DOM KeyboardEvent.
export interface NativeKeyModifiers {
    shift: boolean;
    ctrl: boolean;
    alt: boolean;
    meta: boolean;
    alt_graph?: boolean;
}
export interface NativeKeyboardEvent {
    key: string;
    code?: string;
    text?: string | null;
    pressed: boolean;
    modifiers: NativeKeyModifiers;
}

// Edit mode
export type EditMode = 'None' | 'Paint' | 'MeshEdit' | 'Sculpt' | 'Render';

export type GizmoMode = 'None' | 'Translate' | 'Rotate' | 'Trackball' | 'Scale';
export type GizmoAxis = 'None' | 'X' | 'Y' | 'Z' | 'XY' | 'XZ' | 'YZ';
export type CoordinateSpace = 'Global' | 'Local';
export type MeshSelectionMode = 'Vertex' | 'Edge' | 'Face';
export type MeshEditTool = 'Select' | 'Move' | 'Rotate' | 'Scale' | 'Extrude' | 'Inset' | 'Bevel' | 'LoopCut' | 'Knife';

/** Materials that are still being worked out after a project was opened. Both are 0 once all are there. */
export interface MaterialProgress { done: number; total: number }

// Messages from Bevy to UI
export type BevyToUi =
    | { type:'ProjectStateChanged';data:ProjectState }
    | { type:'ProjectOperationFinished';data:{operation:'Save'|'Open'|'New'|'Import'|'ImportAtSource'|'Export';success:boolean;message:string} }
    | { type: 'Initialize'; data: { scene_info: SceneInfo; settings: AppSettings } }
    | { type: 'SceneUpdated'; data: SceneInfo }
    | { type: 'ObjectsChanged'; data: { generation: string; reset: boolean; updated: SceneObject[]; removed: string[]; selected_ids: string[] | null } }
    | { type: 'SelectionChanged'; data: { selected_ids: string[] } }
    | { type: 'MaterialUpdated'; data: { material_id: string; properties: MaterialProperties } }
    | { type: 'DiffusionProgress'; data: { task_id: string; progress: number; preview_available: boolean } }
    | { type: 'DiffusionComplete'; data: { task_id: string; texture_id: string } }
    | { type: 'RenderStats'; data: { fps: number; frame_time_ms: number; draw_calls: number; triangles: number } }
    | { type: 'MouseEnter'; data: { region_id: string } }
    | { type: 'MouseLeave'; data: { region_id: string } }
    | { type: 'Error'; data: { code: string; message: string } }
    | { type: 'ShowAddObjectMenu'; data: { show: boolean; position: [number, number] | null } }
    | { type: 'ObjectAdded'; data: { object: SceneObject } }
    | { type: 'GizmoModeChanged'; data: { mode: GizmoMode } }
    | { type: 'AmbientOcclusionChanged'; data: { settings: AmbientOcclusionSettings } }
    | { type: 'EditModeChanged'; data: { mode: EditMode } }
    | { type: 'RenderPageChanged'; data: RenderPageState }
    | { type: 'RenderQueueChanged'; data: RenderQueueState }
    | { type: 'ProjectionModeChanged'; data: { live_projection: boolean } }
    | { type: 'MeshEditModeChanged'; data: { active: boolean; selection_mode: MeshSelectionMode; tool: MeshEditTool } }
    | { type: 'MeshEditSelectionChanged'; data: { vertex_count: number; edge_count: number; face_count: number } }
    | { type: 'DepthViewState'; data: DepthViewState }
    | { type: 'DepthViewRejected'; data: { reason: string } }
    | { type: 'CloseMenus' }
    | { type: 'LayerStateChanged'; data: { layers: LayerInfo[] } }
    | { type: 'PaintColorSamplingChanged'; data: PaintColorSamplingState }
    | { type: 'PaintBrushStateChanged'; data: { settings: PaintBrushSettings; presets: PaintBrushPresetInfo[]; can_undo: boolean; can_redo: boolean; source_visible: boolean; target?: PaintTargetState } }
    | { type: 'SculptBrushStateChanged'; data: { settings: SculptBrushSettings | null } }
    | { type: 'SculptHistoryChanged'; data: SculptHistoryState }
    | { type: 'SculptMeshChanged'; data: { mesh: SculptMeshInfo | null } }
    | { type: 'ToolCatalog'; data: ToolCatalog }
    | { type: 'BrushPreviews'; data: BrushPreviews }
    | { type: 'MaterialCatalog'; data: { catalog: MaterialCatalog; materials: MaterialInfo[] } }
    | { type: 'MaterialPictures'; data: { pictures: { key: string; image: string }[] } }
    | { type: 'LiveLayerChanged'; data: { layer: LiveLayerState | null } }
    | { type: 'NodePictures'; data: { layer_id: number; mask: number | null; pictures: { node: number; image: string }[] } }
    | { type: 'SurfacePictures'; data: { owner?: string; pictures: { node: number; image: string }[] } }
    | { type: 'SavedBrushPresetsChanged'; data: SavedBrushPresetsState }
    | { type: 'ModelingStateChanged'; data: ModelingState }
    | { type: 'FileChosen'; data: FileChoice }
    | { type: 'TimelineChanged'; data: TimelineState | null }
    | { type: 'SequenceClips'; data: SequenceClips }
    | { type: 'LookStateChanged'; data: LookState }
    | { type: 'PaintedHeightChanged'; data: { object: PaintedHeightInfo | null } }
    | { type: 'DisplacedObjects'; data: { all: number; selected: number } }
    | { type: 'MaterialProgress'; data: MaterialProgress };
// Backend-owned device-local custom presets share metadata, never parameters.
export interface SavedBrushPresetsState {
    paint: PaintBrushPresetInfo[]; sculpt: PaintBrushPresetInfo[];
    selected_paint: number | null; selected_sculpt: number | null;
    active: boolean; available: boolean; notice: string | null;
}

// Messages from UI to Bevy
export type UiToBevy =
    | { type:'ProjectCommand';data:ProjectCommand }
    | { type: 'UiDirty' }
    | { type: 'LayoutUpdate'; data: LayoutInfo }
    | { type: 'SetUiInputCapture'; data: { keyboard: boolean } }
    | { type: 'CameraCommand'; data: CameraCommand }
    | { type: 'ObjectCommand'; data: ObjectCommand }
    | { type: 'WatchObjects'; data: { enabled: boolean } }
    | { type: 'EditObjects'; data: { expected_generation: string; command: ObjectCommand } }
    | { type: 'MaterialCommand'; data: MaterialCommand }
    | { type: 'StartDiffusion'; data: DiffusionRequest }
    | { type: 'CancelDiffusion'; data: { task_id: string } }
    | { type: 'UpdateSettings'; data: AppSettings }
    | { type: 'NodeGraphUpdate'; data: NodeGraphState }
    | { type: 'UpdateLighting'; data: LightingSettings }
    | { type: 'UpdateAmbientOcclusion'; data: AmbientOcclusionSettings }
    | { type: 'AddObject'; data: AddObjectRequest }
    | { type: 'GizmoCommand'; data: GizmoCommand }
    | { type: 'AddPaintCanvas'; data: { width: number | null; height: number | null } }
    | { type: 'PaintCommand'; data: PaintCommand }
    | { type: 'SculptCommand'; data: SculptCommand }
    | { type: 'RequestBrushState' }
    | { type: 'MeshEditCommand'; data: MeshEditCommand }
    | { type: 'SetDepthView'; data: { enabled: boolean } }
    | { type: 'SetEditMode'; data: { mode: EditMode } }
    | { type: 'GetDepthViewState' }
    | { type: 'Modeling'; data: ModelingCommand }
    | { type: 'ModelCommand'; data: ModelCommand }
    | { type: 'ChooseFile'; data: { purpose: FileUse; current: string } }
    | { type: 'GetSequenceClips'; data: { object: string } }
    | { type: 'RenderSequence'; data: SequenceRequest }
    | { type: 'CancelSequence' }
    | { type: 'Timeline'; data: { object: string; action: TimelineAction } }
    | { type: 'LookCommand'; data: LookCommand }
    | { type: 'PaintedHeight'; data: PaintedHeightCommand }
    | { type: 'RenderPage'; data: RenderPageCommand }
    | { type: 'RenderQueue'; data: RenderQueueCommand };

// The traced view of the Render page
export type TraceDevice = 'Cpu' | 'Gpu';
export type RenderTool = 'Select' | 'Region' | 'Focus' | 'Aim' | 'Highlight';
export type Region = [number, number, number, number];
export interface TracedView {
    traced: boolean;
    paused: boolean;
    device: TraceDevice;
    samples: number;
    coarseness: number;
    region: Region | null;
    pass?: TracePass;
}
export interface RenderPageState {
    view: TracedView;
    tool: RenderTool;
    progress: {
        phase: 'Idle' | 'Preparing' | 'Tracing' | 'Paused' | 'Done' | 'Failed';
        samples: number;
        seconds: number;
        size: [number, number];
        device: string;
        message: string | null;
    };
    dragged: Region | null;
    devices: TraceDevice[];
    solo: Solo | null;
    snapshots: { id: number; name: string; size: [number, number]; samples: number }[];
    comparison: Comparison | null;
    mixer: MixerState | null;
}
/** A part of the picture that is shown instead of all of it. */
export type TracePass = 'Albedo' | 'Normal' | 'Depth' | 'Direct' | 'Indirect' | 'Noise';
export interface LightGain {
    enabled: boolean;
    strength: number;
    tint: [number, number, number];
    temperature?: number;
}
/** A balance of lights that is seen without tracing again. Whatever is not named stays. */
export interface LightMix {
    lights: { light: number; gain: LightGain }[];
    groups: Record<string, LightGain>;
    surroundings: number;
    glow: number;
    exposure: number;
}
export interface MixerState {
    captured: number;
    ready: boolean;
    lights: { id: number; name: string; group: string | null }[];
    mix: LightMix;
    outdated: boolean;
    moved: boolean;
}
/** Shows some lights alone, in the traced view only. */
export interface Solo { lights: number[]; surroundings: boolean }
/** A snapshot at the left of the divider, a share of the width of the window. */
export interface Comparison { snapshot: number; divider: number }
export type RenderPageCommand =
    | 'GetState'
    | 'Restart'
    | 'TakeSnapshot'
    | { SetView: TracedView }
    | { SetTool: RenderTool }
    | { SetSolo: Solo | null }
    | { RenameSnapshot: { id: number; name: string } }
    | { RemoveSnapshot: { id: number } }
    | { RestoreSnapshot: { id: number } }
    | { Compare: Comparison | null }
    | { CaptureLights: { samples: number } }
    | { SetMix: LightMix }
    | 'ApplyMix'
    | 'CloseMixer';

/** Light on the selected objects as textures for games. */
export interface BakeRequest {
    path: string;
    size: number;
    samples: number;
    padding: number;
    coordinates: 'Own' | 'Shared';
    directional: boolean;
    openness: number | null;
    replace: boolean;
}
export interface RenderQueueState {
    paused: boolean;
    jobs: {
        id: number;
        kind: 'Picture' | 'Animation' | 'LightMap';
        name: string;
        phase: 'Waiting' | 'Done' | 'Failed' | 'Cancelled'
            | { Running: { share: number; seconds: number; left: number | null } };
        message: string | null;
    }[];
}
export type RenderQueueCommand =
    | 'GetState'
    | 'Clear'
    | { AddPicture: PictureRequest }
    | { AddAnimation: SequenceRequest }
    | { AddBake: BakeRequest }
    | { Pause: boolean }
    | { Remove: { id: number } };

// Renderer-authoritative depth view capability and state.
export interface DepthViewState {
    available: boolean;
    enabled: boolean;
    reason: string | null;
}

export type ProjectCommand='GetState'|{New:{expected_generation:string;confirm_discard:boolean}}|{Save:{path:string}}|{SaveOver:{path:string}}|{Open:{path:string}};
export interface ProjectState {generation:string;path:string|null;available:boolean;active:boolean;blocked:boolean;notice:string|null}

// Models of other programs, and the file chooser of the desktop
export type ModelCommand =
    | { Import: { path: string } }
    | { ImportAtSource: { path: string } }
    | {
        Export: {
            path: string; selected_only: boolean; replace: boolean;
            /** Leave out the shape that painted height gives objects on screen. */
            own_geometry: boolean;
        };
    }
    | 'GetDisplaced';
export type FileUse = 'OpenProject' | 'SaveProject' | 'ImportModel' | 'ImportModelAtSource' | 'ExportModel' | 'OpenPanorama' | 'SavePicture' | 'OpenLightPicture' | 'SaveLightMap';
export interface FileChoice {
    purpose: FileUse;
    /** Null if the user closed the chooser. */
    path: string | null;
    /** The user agreed to replace the existing file. */
    replace: boolean;
    available: boolean;
}

// Lights, surroundings, camera and materials
export type Rgb = [number, number, number];
export type LightKind = 'Point' | 'Spot' | 'Directional' | 'Area';
/** `Caustics` is the net of light under water; `Picture` is the file chosen for the light. */
export type LightPatternKind = 'Caustics' | 'Picture';
export interface LightPattern {
    kind: LightPatternKind;
    /** One repetition: metres for a directional light, share of the cone for a spot light. */
    size: number;
    strength: number;
    sharpness: number;
    /** Degrees. */
    turn: number;
    /** 1 as below calm water, 0 stands still. */
    drift: number;
    repeat: boolean;
}
export interface LightSettings {
    kind: LightKind;
    enabled: boolean;
    color: Rgb;
    /** Kelvin of a glowing body whose color the light takes, beside its own. */
    temperature: number | null;
    /** Lumens, or lux for a directional light. */
    intensity: number;
    radius: number;
    /** Degrees across. */
    cone: number;
    blend: number;
    size: [number, number];
    shadows: boolean;
    /** What a spot or directional light shines through. */
    pattern?: LightPattern | null;
    /** Lights of a group are switched together. */
    group?: string | null;
}
/** What the settings of a medium started from. */
export type MediumKind = 'ClearWater' | 'MurkyWater' | 'Mist' | 'Dust';
export interface Medium {
    kind: MediumKind;
    /** What light keeps longest. */
    tint: Rgb;
    /** Metres. */
    visibility: number;
    start: number;
    scattering: number;
    /** Null for the light of the surroundings. */
    color: Rgb | null;
    glow: number;
    shafts: number;
    specks: number;
    /** Millimetres. */
    speck_size: number;
    drift: number;
}
export type SurroundingsKind = 'Sky' | 'Image' | 'ThreePoint' | 'SoftBox' | 'Rim';
export interface Surroundings {
    kind: SurroundingsKind;
    rotation: number;
    brightness: number;
    blur: number;
    background: boolean;
    background_color: Rgb;
}
export type ToneMapping = 'Aces' | 'AgX' | 'Neutral' | 'Filmic' | 'Reinhard' | 'None';
export interface BounceSettings {
    enabled: boolean;
    resolution: number;
    rays: number;
    strength: number;
    seed: number;
}

export type BounceStatus = 'Off' | 'Baking' | 'Ready' | 'Unavailable' | 'Failed';

export interface RenderProfile {
    renderer: 'Viewport' | 'PathTracer';
    width: number;
    height: number;
    transparent: boolean;
    samples: number;
    bounces: number;
    seed: number;
    denoise: boolean;
}

export interface ViewSettings {
    exposure: number;
    tone: ToneMapping;
    field_of_view: number;
    bloom: number;
    depth_of_field: boolean;
    /** Null keeps what the camera turns around in focus. */
    focus: number | null;
    aperture: number;
    /** Seconds that the shutter stays open in traced pictures, zero if absent. */
    shutter?: number;
}
export interface ObjectMaterial {
    color: Rgb;
    opacity: number;
    metallic: number;
    roughness: number;
    reflectance: number;
    emissive: Rgb;
    emissive_strength: number;
    clearcoat: number;
    clearcoat_roughness: number;
    double_sided: boolean;
    /** Brushed metal, thin films and glass. Left out if it is ordinary. */
    optics?: Optics;
}
/** Smoke in the shape of the object, in place of its surface. */
export interface Smoke {
    thickness: number;
    /** From -1, back, to 1, straight on. */
    forward: number;
    uneven: number;
    /** As a share of the longest side. */
    size: number;
    softness: number;
    detail: number;
    seed: number;
}
/** Hair, fur or grass on the surface of the object. */
export interface Hair {
    count: number;
    /** As a share of the longest side. */
    length: number;
    /** In millimetres. */
    thickness: number;
    droop: number;
    curl: number;
    clump: number;
    uneven: number;
    roughness: number;
    seed: number;
}
export interface Optics {
    smoke?: Smoke;
    hair?: Hair;
    stretch: number;
    /** In degrees. */
    stretch_angle: number;
    /** In nanometres. */
    film: number;
    film_ior: number;
    ior: number;
    dispersion: number;
}
export interface Turntable { lights: boolean; seconds: number }
export interface PictureRequest { path: string; width: number; height: number; transparent: boolean; replace: boolean }
export type SceneObjectCommand = 'Delete' | 'Duplicate' | 'EditableCopy' | 'Undo' | 'Redo';
export type BounceChange = {
    [Field in keyof BounceSettings]: Pick<BounceSettings, Field>
}[keyof BounceSettings];
export type LookCommand =
    | 'GetState'
    | { AddLight: { kind: LightKind } }
    | { SetLight: { id: number; light: LightSettings } }
    | { RenameLight: { id: number; name: string } }
    | { SelectLight: { id: number } }
    | { SetSurroundings: Surroundings }
    | { LoadSurroundings: { path: string } }
    | { ShowGround: { visible: boolean } }
    | { SetView: ViewSettings }
    | { SetRender: RenderProfile }
    | { SetBounce: BounceSettings }
    | { AdjustBounce: BounceChange }
    | { PickFocus: { active: boolean } }
    | { SetMaterial: ObjectMaterial }
    | { SetTurntable: Turntable | null }
    | { SavePicture: PictureRequest }
    | { Object: SceneObjectCommand }
    /** The nodes of the selected object's material. Null leaves its values as they are. */
    | { SetSurface: { owner?: string; graph: MaterialGraph | null; edit: number } }
    | { ShowSurface: { shown: boolean } }
    | { LoadLightPicture: { id: number; path: string } }
    | { SetMedium: Medium | null }
    | { StartMedium: MediumKind }
    | { SwitchLights: { ids: number[]; enabled: boolean } }
    | { GroupLights: { ids: number[]; group: string | null } }
    | 'SaveCamera'
    | { UseCamera: { id: number } }
    | { UpdateCamera: { id: number } }
    | { RenameCamera: { id: number; name: string } }
    | { RemoveCamera: { id: number } };
/** A view that the project keeps. Angles are in radians, the field of view in degrees. */
export interface SavedCamera {
    id: number;
    name: string;
    target: [number, number, number];
    yaw: number;
    pitch: number;
    distance: number;
    field_of_view: number;
    depth_of_field: boolean;
    focus?: number | null;
    aperture: number;
}
export interface SelectedMaterial {
    /** Session handle for editing the selected object across name changes. */
    owner?: string;
    name: string;
    material: ObjectMaterial;
    /** Nodes that decide about color, roughness, metal and reflections, with the last edit they include. */
    surface: { graph: MaterialGraph; edit: number } | null;
}
export interface LookState {
    /** `picture` names the file that was chosen for the pattern of the light. */
    lights: { id: number; name: string; selected: boolean; light: LightSettings; picture: string | null }[];
    surroundings: Surroundings;
    /** File name of the panorama in the project. */
    panorama: string | null;
    ground: boolean;
    view: ViewSettings;
    render: RenderProfile;
    bounce: BounceSettings;
    bounce_status: BounceStatus;
    sky: LightingSettings;
    ambient_occlusion: AmbientOcclusionSettings;
    /** Of the selected object, if there is exactly one. */
    material: SelectedMaterial | null;
    selected: number;
    can_undo: boolean;
    can_redo: boolean;
    picking_focus: boolean;
    turntable: Turntable | null;
    busy: boolean;
    /** Whether this graphics card can show patterns of lights. */
    light_patterns: boolean;
    /** Water or air between the camera and the objects. */
    medium: Medium | null;
    cameras: SavedCamera[];
}

// Scene types
export interface SceneInfo {
    objects: SceneObject[];
    cameras: CameraInfo[];
    lights: LightInfo[];
}

export interface SceneObject {
    id: string;
    name: string;
    transform: Transform3D;
    material_id: string | null;
    visible: boolean;
}

export interface Transform3D {
    position: [number, number, number];
    rotation: [number, number, number, number];
    scale: [number, number, number];
}

export interface CameraInfo {
    id: string;
    name: string;
    transform: Transform3D;
    fov: number;
    near: number;
    far: number;
}

export interface LightInfo {
    id: string;
    name: string;
    light_type: LightType;
    color: [number, number, number];
    intensity: number;
    transform: Transform3D;
}

export type LightType =
    | { Directional: null }
    | { Point: { range: number } }
    | { Spot: { range: number; inner_angle: number; outer_angle: number } };

// Material types
export interface MaterialProperties {
    base_color: [number, number, number, number];
    metallic: number;
    roughness: number;
    emissive: [number, number, number];
    texture_slots: TextureSlot[];
}

export interface TextureSlot {
    slot_name: string;
    texture_id: string | null;
}

// Layout types
export interface LayoutInfo {
    regions: LayoutRegion[];
}

export interface LayoutRegion {
    id: string;
    x: number;
    y: number;
    width: number;
    height: number;
    z_index: number;
    accepts_keyboard: boolean;
}

// Command types
export type CameraCommand =
    | { Orbit: { delta_x: number; delta_y: number } }
    | { Pan: { delta_x: number; delta_y: number } }
    | { Zoom: { delta: number } }
    | { SetPosition: { position: [number, number, number] } }
    | { SetTarget: { target: [number, number, number] } }
    | { Frame: null }
    | { Reset: null };

export type ObjectCommand =
    | { Select: { ids: string[] } }
    | { Deselect: { ids: string[] } }
    | { Delete: { ids: string[] } }
    | { Duplicate: { ids: string[] } }
    | { Transform: { id: string; transform: Transform3D } }
    | { SetVisibility: { id: string; visible: boolean } }
    | { Rename: { id: string; name: string } };

export type MaterialCommand =
    | { UpdateProperty: { material_id: string; property: string; value: unknown } }
    | { AssignTexture: { material_id: string; slot: string; texture_id: string } }
    | { Create: { name: string } }
    | { Delete: { material_id: string } };

// Diffusion types
export interface DiffusionRequest {
    task_id: string;
    prompt: string;
    negative_prompt: string | null;
    width: number;
    height: number;
    steps: number;
    guidance_scale: number;
    seed: number | null;
    target_material_slot: [string, string] | null;
}

// Settings types
export interface AppSettings {
    render_scale: number;
    vsync: boolean;
    msaa_samples: number;
    show_wireframe: boolean;
    show_grid: boolean;
    diffusion_server_url: string | null;
}

// Node graph types
export interface NodeGraphState {
    nodes: NodeInfo[];
    connections: NodeConnection[];
}

export interface NodeInfo {
    id: string;
    node_type: string;
    position: [number, number];
    data: unknown;
}

export interface NodeConnection {
    from_node: string;
    from_output: string;
    to_node: string;
    to_input: string;
}

// Lighting settings
export interface LightingSettings {
    sun_direction: [number, number, number];
    sun_color: [number, number, number];
    sun_intensity: number;
    ambient_color: [number, number, number];
    ambient_intensity: number;
    time_of_day: number;
    cloudiness: number;
    use_time_of_day: boolean;
    moon_phase: number;
    azimuth_angle: number;
    pollution: number;
}

// Ambient occlusion settings
export interface AmbientOcclusionSettings {
    enabled: boolean;
    quality_level: number;
    constant_object_thickness: number;
}

// Add object request
export interface AddObjectRequest {
  primitive_type: string;
  position: [number, number, number] | null;
  name: string | null;
}

export interface LayerInfo {
    id: number;
    name: string;
    visible: boolean;
    opacity: number;
    is_active: boolean;
    blend_mode: LayerBlendMode;
    locked: boolean;
    alpha_locked: boolean;
}

export type GizmoCommand =
    | { SetMode: GizmoMode }
    | { ConstrainAxis: GizmoAxis }
    | { Cancel: null }
    | { Confirm: null };

export type PaintTarget = 'Canvas' | 'DirectUv';
export interface PaintTargetState {
    mode: PaintTarget; direct_available: boolean; target_name: string | null;
    active: boolean; notice: string | null; retained_bytes: number;
    pending_bytes: number; limit_bytes: number; evicted_strokes: number; uv_layers?: UvLayerState;
}

export type LayerBlendMode = 'Normal' | 'Multiply' | 'Screen' | 'Overlay' | 'Darken' | 'Lighten'
    | 'ColorDodge' | 'ColorBurn' | 'HardLight' | 'SoftLight' | 'Difference' | 'Exclusion' | 'Add'
    | 'Subtract' | 'Hue' | 'Saturation' | 'Color' | 'Luminosity';
export type UvLayerPaintTarget = 'Color' | 'Mask';
export interface UvLayerInfo { id:number; name:string; visible:boolean; opacity:number; locked:boolean; alpha_locked:boolean; is_active:boolean; blend_mode:LayerBlendMode; has_mask:boolean; mask_enabled:boolean; paint_target:UvLayerPaintTarget; live?:LiveLayerInfo|null }
/** Something fills the layer or its mask by itself. */
export interface LiveLayerInfo { filled:boolean; masks:number }
/** The live part of the active layer; `edit` is the last change of an interface it includes. */
export interface LiveLayerState { mesh_id:number; layer_id:number; graph:MaterialGraph|null; masks:MaskStack; edit:number; working:boolean }
/** A material to start from. */
export interface MaterialInfo { key:string; label:string; hint:string }
export type LiveLayerCommand = 'ShowMaterials'
    | {CreateMaterial:{material:string}} | {Bake:{layer_id:number}}
    | {SetGraph:{layer_id:number;graph:MaterialGraph;edit:number;run:number}}
    | {SetMasks:{layer_id:number;masks:MaskStack;edit:number;run:number}}
    | {ShowGraph:{layer_id:number|null;mask:number|null}};
export interface UvLayerState { receivers:{mesh_id:number;name:string;layered:boolean}[]; receiver:number|null; enabled:boolean; size:[number,number]; finer_levels?:boolean; layers:UvLayerInfo[]; can_undo:boolean; can_redo:boolean; active:boolean; projection_preview?:boolean; conflicted:boolean; notice:string|null }
export type UvLayerCommand = 'Enable' | 'Undo' | 'Redo'
    | {SelectReceiver:{mesh_id:number}} | {Create:{name:string}} | {Duplicate:{layer_id:number}}
    | {Delete:{layer_id:number}} | {Select:{layer_id:number}} | {Rename:{layer_id:number;name:string}}
    | {Reorder:{layer_id:number;new_index:number}} | {Visible:{layer_id:number;visible:boolean}}
    | {Opacity:{layer_id:number;opacity:number}} | {Lock:{layer_id:number;locked:boolean}}
    | {AlphaLock:{layer_id:number;locked:boolean}} | {MergeDown:{layer_id:number}}
    | {BlendMode:{layer_id:number;mode:LayerBlendMode}}
    | {AddMask:{layer_id:number}} | {RemoveMask:{layer_id:number}}
    | {MaskEnabled:{layer_id:number;enabled:boolean}} | {PaintTarget:{layer_id:number;target:UvLayerPaintTarget}}
    | {Live:{command:LiveLayerCommand}};
export type PaintCommand =
    | {UvLayers:{command:UvLayerCommand}}
    | { SetTarget: { target: PaintTarget } }
    | 'CancelStroke'
    | 'CancelUvProjection'
    | { SetColorSampling: { enabled: boolean } }
    | { SetColorSampleSource: { source: ColorSampleSource } }
    | { SetBrushColor: { color: [number, number, number, number] } }
    | { SetBrushSize: { size: number } }
    | { SetBrushOpacity: { opacity: number } }
    | { SetBrushHardness: { hardness: number } }
    | { SetBrushSpacing: { spacing: number } }
    | { SetBlendMode: { mode: 'Normal' | 'Erase' } }
    | { SelectTool: { tool: PaintTool } }
    | { SetDynamics: { dynamics: PaintDynamics } }
    | { SetBrushBlend: { mode: LayerBlendMode } }
    | { SetSecondaryColor: { color: Rgba } }
    | 'SwapColors'
    | { SetSymmetry: { axes: Axes } }
    | { SetStabilizer: { amount: number } }
    | { SetFill: { fill: PaintFillSettings } }
    | { SetMaterial: { material: PaintMaterial } }
    | { Operation: { operation: PaintOperation } }
    | { ExportImages: { folder: string } }
    | { SelectBrushPreset: { preset_id: number } }
    | { SaveBrushPreset: { name: string } }
    | { SelectSavedBrushPreset: { preset_id: number } }
    | 'Undo'
    | 'Redo'
    | { SetSourceVisible: { visible: boolean } }
    | { SetLiveProjection: { enabled: boolean } }
    | 'ProjectToScene'
    | { AddLayer: { name: string } }
    | { RemoveLayer: { layer_id: number } }
    | { SetActiveLayer: { layer_id: number } }
    | { SetLayerVisibility: { layer_id: number; visible: boolean } }
    | { SetLayerOpacity: { layer_id: number; opacity: number } }
    | { ReorderLayer: { layer_id: number; new_index: number } }
    | { RenameLayer: { layer_id: number; name: string } }
    | { DuplicateLayer: { layer_id: number } }
    | { MergeLayerDown: { layer_id: number } }
    | { SetLayerBlend: { layer_id: number; mode: LayerBlendMode } }
    | { SetLayerLock: { layer_id: number; locked: boolean } }
    | { SetLayerAlphaLock: { layer_id: number; locked: boolean } };

export type Rgba = [number, number, number, number];
export type Axes = [boolean, boolean, boolean];
export type PaintTool = 'Brush' | 'Eraser' | 'Smudge' | 'Blur' | 'Sharpen' | 'Clone' | 'Dodge'
    | 'Burn' | 'Fill' | 'Gradient' | 'Picker';
export type PaintTip = 'Round' | 'Square' | 'Bristle' | 'Chalk' | 'Charcoal' | 'Sponge' | 'Cloud'
    | 'Spray' | 'Splatter';
/** How the brush varies along a stroke. Fractions run from 0 to 1. */
export interface PaintDynamics {
    tip: PaintTip; flow: number; angle: number; follow_path: boolean; roundness: number;
    size_jitter: number; flow_jitter: number; angle_jitter: number; color_jitter: number;
    scatter: number; pressure_size: boolean; pressure_flow: boolean; grain: number; grain_scale: number;
}
/** `height` is in centimetres; `level` brings the surface to it instead of adding it. */
export interface PaintMaterial { color: boolean; roughness: number | null; metallic: number | null; height: number | null; level: boolean }
export type PaintHeightEdit = 'Clear' | 'FromSculpt' | { FromColor: { height: number } } | { Scale: { factor: number } } | { Smooth: { radius: number } };
export type PaintFillArea = 'Similar' | 'Everything' | 'Face' | 'Part' | 'Island';
export interface PaintFillSettings { area: PaintFillArea; tolerance: number; sample_all: boolean; radial: boolean; fade: boolean }
export interface PaintToolSettings {
    tool: PaintTool; secondary: Rgba; blend: LayerBlendMode; symmetry: Axes; stabilizer: number;
    fill: PaintFillSettings; material: PaintMaterial; clone_source: boolean;
}
export type PaintFilter = 'Invert'
    | { BrightnessContrast: { brightness: number; contrast: number } }
    | { HueSaturation: { hue: number; saturation: number; lightness: number } }
    | { Levels: { black: number; white: number; gamma: number } }
    | { Blur: { radius: number } }
    | { Sharpen: { amount: number; radius: number } }
    | { Noise: { amount: number; size: number } }
    | { Posterize: { steps: number } };
export type SurfaceMaskKind = 'Edges' | 'Cavities' | 'Top' | 'Height' | 'Noise';
export interface SurfaceMaskSettings { kind: SurfaceMaskKind; size: number; amount: number; contrast: number; breakup: number; invert: boolean }
export type PaintOperation = 'Clear' | 'FillLayer'
    | { Filter: { filter: PaintFilter } }
    | { FillSurface: { mask: SurfaceMaskSettings } }
    | { MaskSurface: { mask: SurfaceMaskSettings } }
    | { Resize: { size: number } }
    | { Height: { edit: PaintHeightEdit } };

/** One tool of a strip. `icon` is SVG path data in a 24 by 24 box. */
export interface ToolInfo<Tool extends string, Group extends string> {
    tool: Tool; label: string; hint: string; group: Group; shortcut: string | null; icon: string;
}
export type PaintToolInfo = ToolInfo<PaintTool, 'Paint' | 'Retouch' | 'Fill' | 'Sample'>;
export type SculptToolInfo = ToolInfo<SculptTool, 'Build' | 'Surface' | 'Move' | 'Mask'>;
/** What this build offers. No frontend adds a tool of its own. */
export interface ToolCatalog {
    sculpt_tools: SculptToolInfo[];
    sculpt_alphas: { alpha: SculptAlpha; label: string }[];
    paint_tools: PaintToolInfo[];
    paint_tips: { tip: PaintTip; label: string }[];
    blend_modes: { mode: LayerBlendMode; label: string }[];
    fill_areas: { area: PaintFillArea; label: string; on_canvas: boolean }[];
    surface_masks: { kind: SurfaceMaskKind; label: string }[];
    texture_sizes: number[];
    model_tools: ToolInfo<MeshEditTool, 'Select' | 'Move' | 'Build' | 'Cut'>[];
}
/** Sample strokes drawn by the engine; coverage is two hexadecimal digits a pixel. */
export interface BrushPreview { id: number; coverage: string }
export interface BrushPreviews { width: number; height: number; built_in: BrushPreview[]; saved: BrushPreview[] }

export type MeshEditCommand =
    | { SetSelectionMode: MeshSelectionMode }
    | { SetTool: MeshEditTool }
    | 'SelectAll'
    | 'DeselectAll'
    | 'InvertSelection';

// Modeling in mesh edit mode. Lengths are in units of the scene, angles in degrees.
export type ExtrudeAlong = 'Together' | 'Normals' | 'Each';
export type ModelOperation =
    | { Move: { offset: [number, number, number]; soft: number } }
    | { Rotate: { axis: [number, number, number]; angle: number; soft: number } }
    | { Scale: { factors: [number, number, number]; local: boolean; soft: number } }
    | { Extrude: { distance: number; along: ExtrudeAlong } }
    | { ExtrudeEdges: { offset: [number, number, number] } }
    | { Inset: { width: number; depth: number; each: boolean } }
    | { Bevel: { width: number; segments: number } }
    | { LoopCut: { cuts: number; slide: number } }
    | { Subdivide: { cuts: number } }
    | { MergeByDistance: { distance: number } }
    | { Bridge: { segments: number; twist: number } };
export type ModelAction =
    | 'MergeAtCenter' | 'MergeAtFirst' | 'MergeAtLast' | 'Collapse'
    | 'DeleteVertices' | 'DeleteEdges' | 'DeleteFaces'
    | 'DissolveVertices' | 'DissolveEdges' | 'DissolveFaces'
    | 'Connect' | 'Fill' | 'FlipNormals' | 'FaceOutside'
    | 'ShadeSmooth' | 'ShadeFlat' | 'MarkHard' | 'ClearHard';
export type ModelMenu = 'Delete' | 'Merge';
export type ModelingCommand =
    | { Run: ModelOperation }
    | { Adjust: ModelOperation }
    | { Act: ModelAction }
    | 'SelectMore' | 'SelectLess' | 'SelectLinked' | 'SelectLoop'
    | 'Undo' | 'Redo' | 'Apply' | 'Cancel'
    | { SetSeeThrough: boolean }
    | { SetSoftRadius: number }
    | { SetMenu: ModelMenu | null };
export interface ModelingState {
    /** Vertices, edges and faces of the object. */
    totals: [number, number, number];
    can_undo: boolean;
    can_redo: boolean;
    see_through: boolean;
    soft_radius: number;
    /** What the running tool does and which keys it takes. */
    running: string | null;
    /** The last operation while its numbers can still be changed. */
    last: ModelOperation | null;
    menu: ModelMenu | null;
}


export interface PaintBrushSettings {
    preset_id: number;
    customized: boolean;
    color: [number, number, number, number];
    size: number;
    opacity: number;
    hardness: number;
    spacing: number;
    blend_mode: 'Normal' | 'Erase';
    dynamics: PaintDynamics;
    tools: PaintToolSettings;
}
export interface PaintBrushPresetInfo { id: number; name: string }
export type SculptTool = 'Push' | 'Pull' | 'Grab' | 'Smooth' | 'Flatten' | 'Inflate' | 'Pinch' | 'Crease'
    | 'DrawSharp' | 'Clay' | 'ClayStrips' | 'Layer' | 'Blob' | 'Fill' | 'Scrape' | 'ElasticGrab'
    | 'SnakeHook' | 'Thumb' | 'Nudge' | 'Twist' | 'Mask';
export type SculptAlpha = 'None' | 'Noise' | 'Pores' | 'Scales' | 'Cracks' | 'Fabric' | 'Bark';
export type SculptDetail = 'Fixed' | { Screen: { pixels: number } } | { Constant: { size: number } };
export type SculptShading = 'Object' | 'Clay' | 'Wax' | 'Metal' | 'Normals';
export type SculptAxis = 'X' | 'Y' | 'Z';
export type SculptFilter = 'Smooth' | 'Sharpen' | 'Inflate' | 'Relax' | 'Noise';
export type SculptOperation = 'ClearMask' | 'FillMask' | 'InvertMask' | 'BlurMask' | 'SharpenMask'
    | 'GrowMask' | 'ShrinkMask' | 'Subdivide'
    | { Remesh: { faces: number } } | { Decimate: { ratio: number; quads: boolean; deviation: number | null } }
    | { Symmetrize: { axis: SculptAxis; positive: boolean } }
    | { Filter: { filter: SculptFilter; amount: number } };
/** The shown detail level, counted from 1, and the faces that one more level would have. */
export interface SculptLevels { current: number; total: number; next_faces: number; max_faces: number }
export type SculptLevelChange = { Show: { level: number } } | 'Add' | 'DeleteHigher' | 'DeleteLower';
export interface SculptMeshInfo { name: string | null; faces: number; vertices: number; masked: boolean; busy: string | null; quads: number; guides: SculptGuideInfo; levels: SculptLevels; outcome: string | null; preview: SculptPreviewInfo | null }
export interface SculptGuideInfo { count: number; drawing: boolean }
/** `deviation`, the largest distance as a share of the longest side of the object, decides instead of `faces` if given. */
export interface SculptFlowSettings { faces: number; deviation: number | null; curvature: number; adapt: number; largest: number; sharp_edges: boolean; finer_at_edges: boolean; finer_in_mask: boolean; reach: number }
export type SculptFlowCommand = 'RemoveLast' | 'ClearGuides' | { SetDrawing: { enabled: boolean } } | { Remesh: { settings: SculptFlowSettings } };
/** A rebuild that can be tried before the object changes. */
export type SculptRebuild = { Flow: { settings: SculptFlowSettings } } | { Reduce: { ratio: number; quads: boolean; deviation: number | null } };
export type SculptPreviewCommand = { Show: { rebuild: SculptRebuild } } | 'Apply' | 'Cancel';
export type SculptPreviewStage = 'Preparing' | 'Refining' | 'Ready' | 'Applying';
/** `again`: it replaces the last rebuild and starts from the object before that. */
export interface SculptPreviewInfo { reduces: boolean; stage: SculptPreviewStage; text: string | null; again: boolean }
export type SculptFalloff = 'Linear' | 'Smooth' | 'Sharp' | 'Constant' | 'Sphere';
export interface SculptBrushSettings {
    tool: SculptTool;
    radius: number;
    strength: number;
    hardness: number;
    autosmooth: number;
    falloff: SculptFalloff;
    spacing: number;
    subtract: boolean;
    symmetry: Axes;
    stabilizer: number;
    front_faces_only: boolean;
    pressure_size: boolean;
    pressure_strength: boolean;
    alpha: SculptAlpha;
    detail: SculptDetail;
    shading: SculptShading;
    wireframe: boolean;
    painted_height: boolean;
}
export interface SculptHistoryState { undo_strokes: number; redo_strokes: number; active: boolean; notice: string | null }
export type SculptCommand =
    | { SaveBrushPreset: { name: string } }
    | { SelectSavedBrushPreset: { preset_id: number } }
    | 'Undo'
    | 'Redo'
    | { SetTool: { tool: SculptTool } }
    | { SetRadius: { radius: number } }
    | { SetStrength: { strength: number } }
    | { SetHardness: { hardness: number } }
    | { SetAutoSmooth: { amount: number } }
    | { SetFalloff: { falloff: SculptFalloff } }
    | { SetSpacing: { spacing: number } }
    | { SetSubtract: { subtract: boolean } }
    | { SetSymmetry: { axes: Axes } }
    | { SetStabilizer: { amount: number } }
    | { SetFrontFacesOnly: { enabled: boolean } }
    | { SetPressure: { size: boolean; strength: boolean } }
    | { SetAlpha: { alpha: SculptAlpha } }
    | { SetDetail: { detail: SculptDetail } }
    | { SetShading: { shading: SculptShading } }
    | { SetWireframe: { visible: boolean } }
    | { SetPaintedHeight: { visible: boolean } }
    | 'ResetTool'
    | { Operation: { operation: SculptOperation } }
    | { Flow: { command: SculptFlowCommand } }
    | { Level: { change: SculptLevelChange } }
    | { Preview: { command: SculptPreviewCommand } };

// Height painted on the object being sculpted or painted, or on the only selected one.
export type PaintedHeightView = 'Hidden' | 'Relief' | 'Displaced';
export interface PaintedHeightSettings { view: PaintedHeightView; amount: number; finer: boolean }
export type PaintedHeightCommand =
    | 'GetState'
    | { Set: PaintedHeightSettings }
    | { Bake: { splits: number; keep_height: boolean } };
export interface PaintedHeightInfo {
    object: string; settings: PaintedHeightSettings; painted: boolean;
    /** Triangles after splitting every one in four no, one, two or more times. */
    faces: number[];
    /** The place in `faces` that resolves the details of the texture. */
    detailed: number;
    shown_faces: number | null; busy: string | null;
}

export type ColorSampleSource = 'VisibleLayers' | 'ActiveLayer';
export interface PaintColorSamplingState { enabled: boolean; source: ColorSampleSource; active: boolean }


type Triple = [number, number, number];
export type AnimationTarget = { property: 'translation' | 'scale' | 'rotation'; bone: number } | { property: 'weights' };
export type AnimationCurve = 'step' | 'linear' | 'cubic_spline' | null;
export interface WeightBrush {
    source: number; destination: number; center: Triple;
    amount: number; radius: number; hardness: number;
}
export type WeightRegion =
    | { kind: 'sphere'; center: Triple; radius: number; hardness?: number }
    | { kind: 'vertices'; indices: number[] };
export type AnimationEdit =
    | { op: 'joint'; name: string; parent: number | null; position: Triple; radius: number }
    | { op: 'transfer_weights'; source: number; destination: number; amount: number; region: WeightRegion }
    | { op: 'shape'; name: string; center: Triple; radius: number; offset: Triple }
    | { op: 'key'; clip: string; seconds: number; target: AnimationTarget; values: number[]; interpolation: AnimationCurve }
    | { op: 'set_interpolation'; clip: string; target: AnimationTarget; interpolation: NonNullable<AnimationCurve> }
    | { op: 'set_tangents'; clip: string; seconds: number; target: AnimationTarget; incoming: number[]; outgoing: number[] }
    | { op: 'smooth_curve'; clip: string; target: AnimationTarget }
    | { op: 'delete_key'; clip: string; seconds: number; target: AnimationTarget | null }
    | { op: 'move_key' | 'copy_key'; clip: string; seconds: number; to_seconds: number; target?: AnimationTarget | null }
    | { op: 'retime_clip'; clip: string; duration: number }
    | { op: 'copy_clip'; clip: string; name: string }
    | { op: 'rename_clip'; clip: string; name: string }
    | { op: 'remove_clip'; clip: string }
    | { op: 'freeze' };
export interface SequenceClips {
    generation: string;
    object: string;
    others: Array<{
        id: string;
        name: string;
        current: string | null;
        clips: Array<{ name: string; end: number }>;
    }>;
}
export interface SequenceRequest {
    /** What the camera does. It stays if absent. */
    camera?: { Turn: { degrees: number } } | { To: { camera: number } };
    additional?: Array<{ id: string; clip: string }>;
    expected_generation: string;
    object: string;
    clip: string;
    range: { start_seconds: number; fps: number; frames: number };
    path: string;
    profile: RenderProfile;
}
export type TimelineAction =
    | { op: 'preview_weights'; brush: WeightBrush | null }
    | { op: 'seek'; clip: string; seconds: number }
    | { op: 'rest' | 'pause' }
    | { op: 'play'; clip: string }
    | { op: 'edit'; edit: AnimationEdit };
export interface TimelineState {
    weight_preview?: { brush: WeightBrush; vertices: number; affected: number;
        mean_transfer: number; max_transfer: number };
    object: string; unavailable: string | null;
    bones: { name: string; parent: number | null; translation: Triple; rotation: [number, number, number, number]; scale: Triple }[];
    shapes: { name: string; weight: number }[];
    clips: { name: string; keys: number[];
        tracks?: { target: AnimationTarget; interpolation: NonNullable<AnimationCurve>; keys: number[];
            tangents?: { incoming: number[]; outgoing: number[] } }[] }[];
    clip: string | null; seconds: number; playing: boolean; center: Triple; extent: Triple;
}
