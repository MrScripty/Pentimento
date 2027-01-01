use pentimento_ipc::{
    AddObjectRequest, AddPaintCanvasRequest, AmbientOcclusionSettings, AnimationEdit,
    AnimationTarget, AppSettings, BakeCoordinates, BakeRequest, BevyToUi, BlendMode, BrushPreview,
    ColorSampleSource, Comparison, DiffusionRequest, EditMode, ExtrudeAlong, FileChoice, FileUse,
    GizmoCommand, GizmoMode, Interpolation, KeyboardEvent, LayerInfo, LightGain, LightKind,
    LightMix, LightPattern, LightPatternKind, LightSettings, LightingSettings, LookCommand,
    LookState, Medium, MediumKind, MeshEditCommand, MeshEditTool, MeshSelectionMode, MixedLight,
    MixerState, ModelAction, ModelCommand, ModelOperation, ModelingCommand, ModelingState,
    Modifiers, ObjectCommand, ObjectMaterial, PaintBrushPresetInfo, PaintBrushSettings,
    PaintCommand, PaintDynamics, PaintFilter, PaintOperation, PaintTarget, PaintTargetState,
    PaintTool, PaintedHeightCommand, PaintedHeightInfo, PaintedHeightSettings, PaintedHeightView,
    PictureRequest, PrimitiveType, ProjectCommand, QueuedJob, QueuedKind, QueuedPhase,
    RenderPageCommand, RenderPageState, RenderQueueCommand, RenderQueueState, RenderTool,
    SavedCamera, SceneInfo, SceneLightInfo, SceneObject, SceneObjectCommand, SculptAlpha,
    SculptBrushSettings, SculptCommand, SculptDetail, SculptFalloff, SculptFlowCommand,
    SculptFlowSettings, SculptGuideInfo, SculptLevelChange, SculptLevels, SculptMeshInfo,
    SculptOperation, SculptPreviewCommand, SculptPreviewInfo, SculptPreviewStage, SculptRebuild,
    SculptShading, SculptTool, SelectedMaterial, SnapshotInfo, Solo, SurfaceMaskSettings,
    SurfaceState, Surroundings, TimelineAction, TimelineBone, TimelineClip, TimelineShape,
    TimelineState, TimelineTrack, TraceDevice, TracePass, TracedView, Transform3D, Turntable,
    UiToBevy, UvLayerBlendMode, UvLayerCommand, UvLayerInfo, UvLayerState, UvReceiverInfo,
    ViewSettings,
};
use serde::Serialize;

#[derive(Serialize)]
struct ContractSamples {
    bevy_to_ui: Vec<BevyToUi>,
    ui_to_bevy: Vec<UiToBevy>,
    native_keyboard: Vec<KeyboardEvent>,
}

fn material() -> ObjectMaterial {
    ObjectMaterial {
        color: [0.7, 0.7, 0.7],
        opacity: 1.0,
        metallic: 0.0,
        roughness: 0.5,
        reflectance: 0.5,
        emissive: [1.0; 3],
        emissive_strength: 0.0,
        clearcoat: 0.0,
        clearcoat_roughness: 0.5,
        double_sided: false,
        optics: Default::default(),
    }
}

fn traced_view() -> TracedView {
    TracedView {
        region: Some([0.25, 0.25, 0.5, 0.75]),
        ..Default::default()
    }
}

/// Skin on the whole object.
fn surface_graph() -> serde_json::Value {
    serde_json::json!({
        "nodes": [
            { "id": 1, "kind": "Material", "at": [0, 0] },
            { "id": 2, "kind": "SkinSurface", "values": { "reach": 2.5 }, "at": [-240, 0] },
        ],
        "links": [{ "from": 2, "output": "surface", "to": 1, "input": "surface" }],
    })
}
fn solo() -> Solo {
    Solo {
        lights: vec![1],
        surroundings: false,
    }
}
fn light_mix() -> LightMix {
    let mut mix = LightMix::default();
    mix.set_light(
        1,
        LightGain {
            strength: 2.0,
            temperature: Some(3200.0),
            ..Default::default()
        },
    );
    mix.set_group(
        "Warm",
        LightGain {
            enabled: false,
            ..Default::default()
        },
    );
    mix
}
const COMPARISON: Comparison = Comparison {
    snapshot: 2,
    divider: 0.5,
};
fn look_state() -> LookState {
    LookState {
        lights: vec![SceneLightInfo {
            id: 1,
            name: "Spot light".into(),
            selected: true,
            light: LightSettings {
                pattern: Some(LightPattern::new(
                    LightPatternKind::Caustics,
                    LightKind::Spot,
                )),
                group: Some("Rims".into()),
                ..LightSettings::new(LightKind::Spot)
            },
            picture: Some("leaves.png".into()),
        }],
        surroundings: Surroundings::default(),
        panorama: Some("studio.hdr".into()),
        ground: true,
        view: ViewSettings::default(),
        render: Default::default(),
        bounce: Default::default(),
        bounce_status: Default::default(),
        sky: LightingSettings::default(),
        ambient_occlusion: AmbientOcclusionSettings::default(),
        material: Some(SelectedMaterial {
            owner: Some("4294967331".into()),
            name: "Chair".into(),
            material: material(),
            surface: Some(SurfaceState {
                graph: surface_graph(),
                edit: 7,
            }),
        }),
        selected: 2,
        can_undo: true,
        can_redo: false,
        picking_focus: false,
        turntable: Some(Turntable {
            lights: false,
            seconds: 20.0,
        }),
        busy: false,
        light_patterns: true,
        medium: Some(Medium::new(MediumKind::ClearWater)),
        cameras: vec![SavedCamera {
            id: 3,
            name: "Close".into(),
            target: [0.0, 1.0, 0.0],
            yaw: 0.5,
            pitch: 0.2,
            distance: 4.0,
            field_of_view: 30.0,
            depth_of_field: true,
            focus: None,
            aperture: 2.8,
        }],
    }
}

fn main() {
    let object = SceneObject {
        id: "object-1".into(),
        name: "Paint Canvas".into(),
        transform: Transform3D::default(),
        material_id: Some("material-1".into()),
        visible: true,
    };
    let samples = ContractSamples {
        native_keyboard: vec![
            KeyboardEvent {
                key: "3".into(),
                code: "Digit3".into(),
                text: Some("#".into()),
                pressed: true,
                modifiers: Modifiers {
                    shift: true,
                    ..Modifiers::default()
                },
            },
            KeyboardEvent {
                key: "Enter".into(),
                code: "Enter".into(),
                text: None,
                pressed: true,
                modifiers: Modifiers::default(),
            },
        ],
        bevy_to_ui: vec![
            BevyToUi::DepthViewState {
                available: false,
                enabled: false,
                reason: Some("OpenGL/WebGL depth view is unavailable".into()),
            },
            BevyToUi::DepthViewState {
                available: true,
                enabled: true,
                reason: None,
            },
            BevyToUi::DepthViewRejected {
                reason: "OpenGL/WebGL depth view is unavailable".into(),
            },
            BevyToUi::ProjectStateChanged {
                generation: "9007199254740993".into(),
                path: Some("/tmp/example.pentimento.json".into()),
                available: true,
                active: false,
                blocked: false,
                notice: Some("Saved".into()),
            },
            BevyToUi::ProjectOperationFinished {
                operation: "Save".into(),
                success: true,
                message: "Saved".into(),
            },
            BevyToUi::FileChosen(FileChoice {
                purpose: FileUse::SaveProject,
                path: Some("/tmp/example.pentimento".into()),
                replace: true,
                available: true,
            }),
            BevyToUi::Initialize {
                scene_info: SceneInfo {
                    objects: vec![object.clone()],
                    ..SceneInfo::default()
                },
                settings: AppSettings::default(),
            },
            BevyToUi::ObjectsChanged {
                generation: "9007199254740993".into(),
                reset: true,
                updated: vec![object],
                removed: vec![],
                selected_ids: Some(vec!["object-1".into()]),
            },
            BevyToUi::ObjectsChanged {
                generation: "9007199254740993".into(),
                reset: false,
                updated: vec![],
                removed: vec!["object-2".into()],
                selected_ids: None,
            },
            BevyToUi::ShowAddObjectMenu {
                show: true,
                position: Some([128.0, 256.0]),
            },
            BevyToUi::AmbientOcclusionChanged {
                settings: AmbientOcclusionSettings::default(),
            },
            BevyToUi::EditModeChanged {
                mode: EditMode::Paint,
            },
            BevyToUi::RenderQueueChanged(RenderQueueState {
                paused: false,
                jobs: vec![
                    QueuedJob {
                        id: 3,
                        kind: QueuedKind::Picture,
                        name: "chair.png".into(),
                        phase: QueuedPhase::Running {
                            share: 0.5,
                            seconds: 8.0,
                            left: Some(8.0),
                        },
                        message: None,
                    },
                    QueuedJob {
                        id: 4,
                        kind: QueuedKind::LightMap,
                        name: "light.exr".into(),
                        phase: QueuedPhase::Failed,
                        message: Some("There is no room".into()),
                    },
                ],
            }),
            BevyToUi::RenderPageChanged(Box::new(RenderPageState {
                view: traced_view(),
                devices: vec![TraceDevice::Cpu, TraceDevice::Gpu],
                solo: Some(solo()),
                snapshots: vec![SnapshotInfo {
                    id: 2,
                    name: "Snapshot 2".into(),
                    size: [1280, 720],
                    samples: 64,
                }],
                comparison: Some(COMPARISON),
                mixer: Some(MixerState {
                    captured: 1.0,
                    ready: true,
                    lights: vec![MixedLight {
                        id: 1,
                        name: "Key".into(),
                        group: Some("Warm".into()),
                    }],
                    mix: light_mix(),
                    ..Default::default()
                }),
                ..Default::default()
            })),
            BevyToUi::MeshEditModeChanged {
                active: true,
                selection_mode: MeshSelectionMode::Face,
                tool: MeshEditTool::Inset,
            },
            BevyToUi::ModelingStateChanged(ModelingState {
                totals: [8, 12, 6],
                can_undo: true,
                soft_radius: 0.5,
                last: Some(ModelOperation::Inset {
                    width: 0.1,
                    depth: 0.0,
                    each: false,
                }),
                ..ModelingState::default()
            }),
            BevyToUi::LayerStateChanged {
                layers: vec![
                    LayerInfo {
                        id: 1,
                        name: "Base".into(),
                        visible: true,
                        opacity: 1.0,
                        is_active: true,
                        ..LayerInfo::default()
                    },
                    LayerInfo {
                        id: 2,
                        name: "Highlights".into(),
                        visible: true,
                        opacity: 0.45,
                        is_active: false,
                        blend_mode: UvLayerBlendMode::Screen,
                        locked: true,
                        alpha_locked: true,
                    },
                ],
            },
            BevyToUi::PaintColorSamplingChanged {
                enabled: true,
                source: ColorSampleSource::VisibleLayers,
                active: false,
            },
            BevyToUi::PaintBrushStateChanged {
                settings: PaintBrushSettings {
                    preset_id: 0,
                    customized: true,
                    color: [0.0, 0.0, 0.0, 1.0],
                    size: 50.0,
                    opacity: 1.0,
                    hardness: 0.8,
                    spacing: 0.25,
                    blend_mode: BlendMode::Normal,
                    ..PaintBrushSettings::default()
                },
                presets: vec![PaintBrushPresetInfo {
                    id: 0,
                    name: "Hard Round".into(),
                }],
                can_undo: true,
                can_redo: false,
                source_visible: true,
                target: PaintTargetState {
                    mode: PaintTarget::DirectUv,
                    direct_available: true,
                    target_name: Some("Sphere".into()),
                    active: false,
                    notice: None,
                    retained_bytes: 4096,
                    pending_bytes: 0,
                    limit_bytes: 1 << 30,
                    evicted_strokes: 0,
                    uv_layers: Some(UvLayerState {
                        receivers: vec![UvReceiverInfo {
                            mesh_id: 12,
                            name: "Sphere".into(),
                            layered: true,
                        }],
                        receiver: Some(12),
                        enabled: true,
                        size: [1024, 1024],
                        finer_levels: true,
                        layers: vec![UvLayerInfo {
                            id: 3,
                            name: "Detail".into(),
                            blend_mode: UvLayerBlendMode::Overlay,
                            has_mask: true,
                            mask_enabled: true,
                            paint_target: pentimento_ipc::UvLayerPaintTarget::Mask,
                            visible: true,
                            opacity: 0.5,
                            locked: false,
                            alpha_locked: false,
                            is_active: true,
                            live: Some(pentimento_ipc::LiveLayerInfo {
                                filled: true,
                                masks: 1,
                            }),
                        }],
                        can_undo: true,
                        can_redo: false,
                        active: false,
                        projection_preview: false,
                        conflicted: false,
                        notice: None,
                    }),
                },
            },
            BevyToUi::SculptBrushStateChanged {
                settings: Some(SculptBrushSettings {
                    tool: SculptTool::Push,
                    radius: 0.5,
                    strength: 1.0,
                    hardness: 0.5,
                    autosmooth: 0.5,
                    falloff: SculptFalloff::Smooth,
                    spacing: 0.1,
                    subtract: false,
                    symmetry: [true, false, false],
                    stabilizer: 0.0,
                    front_faces_only: false,
                    pressure_size: false,
                    pressure_strength: true,
                    alpha: SculptAlpha::None,
                    detail: SculptDetail::default(),
                    shading: SculptShading::Object,
                    wireframe: false,
                    painted_height: true,
                }),
            },
            BevyToUi::SculptBrushStateChanged { settings: None },
            BevyToUi::PaintedHeightChanged {
                object: Some(PaintedHeightInfo {
                    object: "Bust".into(),
                    settings: PaintedHeightSettings {
                        view: PaintedHeightView::Displaced,
                        amount: 0.5,
                        finer: true,
                    },
                    painted: true,
                    faces: vec![20_000, 80_000, 320_000],
                    detailed: 1,
                    shown_faces: Some(80_000),
                    busy: Some("Baking the painted height".into()),
                }),
            },
            BevyToUi::PaintedHeightChanged { object: None },
            BevyToUi::DisplacedObjects {
                all: 3,
                selected: 1,
            },
            BevyToUi::SculptMeshChanged {
                mesh: Some(SculptMeshInfo {
                    name: Some("Bust".into()),
                    faces: 5_000_000,
                    vertices: 2_500_002,
                    masked: true,
                    busy: Some("Remeshing".into()),
                    quads: 0,
                    guides: SculptGuideInfo {
                        count: 2,
                        drawing: true,
                    },
                    levels: SculptLevels {
                        current: 2,
                        total: 3,
                        next_faces: 80_000_000,
                        max_faces: 24_000_000,
                    },
                    outcome: Some("5,120 quads".into()),
                    preview: Some(SculptPreviewInfo {
                        reduces: false,
                        stage: SculptPreviewStage::Refining,
                        text: None,
                        again: true,
                    }),
                }),
            },
            BevyToUi::tool_catalog(true),
            BevyToUi::MaterialCatalog {
                catalog: serde_json::json!({ "nodes": [], "masks": [] }),
                materials: vec![pentimento_ipc::MaterialInfo {
                    key: "wood".into(),
                    label: "Wood".into(),
                    hint: "Yearly rings".into(),
                }],
            },
            BevyToUi::MaterialPictures {
                pictures: vec![pentimento_ipc::MaterialPicture {
                    key: "wood".into(),
                    image: "data:image/png;base64,AA==".into(),
                }],
            },
            BevyToUi::MaterialProgress { done: 3, total: 29 },
            BevyToUi::LiveLayerChanged {
                layer: Some(pentimento_ipc::LiveLayerState {
                    mesh_id: 12,
                    layer_id: 3,
                    graph: None,
                    masks: serde_json::json!([{ "id": 1, "kind": "Edges" }]),
                    edit: 4,
                    working: true,
                }),
            },
            BevyToUi::NodePictures {
                layer_id: 3,
                mask: None,
                pictures: vec![pentimento_ipc::NodePicture {
                    node: 1,
                    image: "data:image/png;base64,AA==".into(),
                }],
            },
            BevyToUi::SurfacePictures {
                owner: Some("4294967331".into()),
                pictures: vec![pentimento_ipc::NodePicture {
                    node: 2,
                    image: "data:image/png;base64,AA==".into(),
                }],
            },
            BevyToUi::BrushPreviews {
                width: 2,
                height: 1,
                built_in: vec![BrushPreview {
                    id: 0,
                    coverage: "00ff".into(),
                }],
                saved: vec![],
            },
            BevyToUi::SavedBrushPresetsChanged {
                paint: vec![PaintBrushPresetInfo {
                    id: 1,
                    name: "Ink detail".into(),
                }],
                sculpt: vec![PaintBrushPresetInfo {
                    id: 1,
                    name: "Gentle push".into(),
                }],
                selected_paint: Some(1),
                selected_sculpt: None,
                active: false,
                available: true,
                notice: None,
            },
            BevyToUi::SculptHistoryChanged {
                undo_strokes: 1,
                redo_strokes: 2,
                active: false,
                notice: None,
            },
            BevyToUi::ProjectionModeChanged {
                live_projection: true,
            },
            BevyToUi::LookStateChanged(Box::new(look_state())),
            BevyToUi::SequenceClips(pentimento_ipc::SequenceClips {
                generation: "9007199254740993".into(),
                object: "box".into(),
                others: vec![pentimento_ipc::AnimatedObject {
                    id: "lamp".into(),
                    name: "Lamp".into(),
                    current: Some("Turn".into()),
                    clips: vec![pentimento_ipc::ClipSummary {
                        name: "Turn".into(),
                        end: 1.5,
                    }],
                }],
            }),
            BevyToUi::TimelineChanged(None),
            BevyToUi::TimelineChanged(Some(Box::new(TimelineState {
                weight_preview: None,
                object: "box".into(),
                unavailable: None,
                center: [0.; 3],
                extent: [1.; 3],
                bones: vec![TimelineBone {
                    name: "Root".into(),
                    parent: None,
                    translation: [0., 0.5, 0.],
                    rotation: [0., 0., 0., 1.],
                    scale: [1.; 3],
                }],
                shapes: vec![TimelineShape {
                    name: "Stretch".into(),
                    weight: 0.5,
                }],
                clips: vec![TimelineClip {
                    name: "Lift".into(),
                    keys: vec![0., 1.],
                    tracks: vec![TimelineTrack {
                        target: AnimationTarget::Translation(0),
                        interpolation: Interpolation::Linear,
                        keys: vec![0., 1.],
                        tangents: None,
                    }],
                }],
                clip: Some("Lift".into()),
                seconds: 0.5,
                playing: false,
            }))),
            BevyToUi::CloseMenus,
        ],
        ui_to_bevy: vec![
            UiToBevy::PaintCommand(PaintCommand::UvLayers {
                command: UvLayerCommand::SelectReceiver { mesh_id: 12 },
            }),
            UiToBevy::PaintCommand(PaintCommand::UvLayers {
                command: UvLayerCommand::Enable,
            }),
            UiToBevy::PaintCommand(PaintCommand::UvLayers {
                command: UvLayerCommand::BlendMode {
                    layer_id: 3,
                    mode: UvLayerBlendMode::Multiply,
                },
            }),
            UiToBevy::PaintCommand(PaintCommand::UvLayers {
                command: UvLayerCommand::AddMask { layer_id: 3 },
            }),
            UiToBevy::PaintCommand(PaintCommand::UvLayers {
                command: UvLayerCommand::RemoveMask { layer_id: 3 },
            }),
            UiToBevy::PaintCommand(PaintCommand::UvLayers {
                command: UvLayerCommand::MaskEnabled {
                    layer_id: 3,
                    enabled: false,
                },
            }),
            UiToBevy::PaintCommand(PaintCommand::UvLayers {
                command: UvLayerCommand::PaintTarget {
                    layer_id: 3,
                    target: pentimento_ipc::UvLayerPaintTarget::Mask,
                },
            }),
            UiToBevy::PaintCommand(PaintCommand::UvLayers {
                command: UvLayerCommand::Create {
                    name: "Detail".into(),
                },
            }),
            UiToBevy::PaintCommand(PaintCommand::UvLayers {
                command: UvLayerCommand::Select { layer_id: 3 },
            }),
            UiToBevy::PaintCommand(PaintCommand::UvLayers {
                command: UvLayerCommand::Reorder {
                    layer_id: 3,
                    new_index: 0,
                },
            }),
            UiToBevy::PaintCommand(PaintCommand::UvLayers {
                command: UvLayerCommand::Undo,
            }),
            UiToBevy::PaintCommand(PaintCommand::UvLayers {
                command: UvLayerCommand::Redo,
            }),
            UiToBevy::ProjectCommand(pentimento_ipc::ProjectCommand::GetState),
            UiToBevy::ProjectCommand(pentimento_ipc::ProjectCommand::New {
                expected_generation: "9007199254740993".into(),
                confirm_discard: true,
            }),
            UiToBevy::ProjectCommand(pentimento_ipc::ProjectCommand::Save {
                path: "/tmp/example.pentimento.json".into(),
            }),
            UiToBevy::ProjectCommand(pentimento_ipc::ProjectCommand::Open {
                path: "/tmp/example.pentimento.json".into(),
            }),
            UiToBevy::SculptCommand(SculptCommand::Undo),
            UiToBevy::SculptCommand(SculptCommand::Redo),
            UiToBevy::PaintCommand(PaintCommand::SaveBrushPreset {
                name: "Ink detail".into(),
            }),
            UiToBevy::PaintCommand(PaintCommand::SelectSavedBrushPreset { preset_id: 1 }),
            UiToBevy::SculptCommand(SculptCommand::SaveBrushPreset {
                name: "Gentle push".into(),
            }),
            UiToBevy::SculptCommand(SculptCommand::SelectSavedBrushPreset { preset_id: 1 }),
            UiToBevy::GetDepthViewState,
            UiToBevy::AddObject(AddObjectRequest {
                primitive_type: PrimitiveType::Cube,
                position: Some([0.0, 1.0, 0.0]),
                name: Some("Blockout".into()),
            }),
            UiToBevy::UpdateLighting(LightingSettings::default()),
            UiToBevy::SetDepthView { enabled: true },
            UiToBevy::SetEditMode {
                mode: EditMode::Sculpt,
            },
            UiToBevy::AddPaintCanvas(AddPaintCanvasRequest {
                width: Some(1024),
                height: Some(1024),
            }),
            UiToBevy::PaintCommand(PaintCommand::AddLayer {
                name: "Details".into(),
            }),
            UiToBevy::PaintCommand(PaintCommand::SetLayerOpacity {
                layer_id: 2,
                opacity: 0.45,
            }),
            UiToBevy::PaintCommand(PaintCommand::SetBrushSpacing { spacing: 0.2 }),
            UiToBevy::PaintCommand(PaintCommand::SetColorSampling { enabled: true }),
            UiToBevy::PaintCommand(PaintCommand::SetColorSampleSource {
                source: ColorSampleSource::ActiveLayer,
            }),
            UiToBevy::PaintCommand(PaintCommand::SetTarget {
                target: PaintTarget::DirectUv,
            }),
            UiToBevy::PaintCommand(PaintCommand::SetTarget {
                target: PaintTarget::Canvas,
            }),
            UiToBevy::PaintCommand(PaintCommand::CancelStroke),
            UiToBevy::PaintCommand(PaintCommand::CancelUvProjection),
            UiToBevy::PaintCommand(PaintCommand::Undo),
            UiToBevy::PaintCommand(PaintCommand::Redo),
            UiToBevy::PaintCommand(PaintCommand::SetSourceVisible { visible: false }),
            UiToBevy::PaintCommand(PaintCommand::ProjectToScene),
            UiToBevy::SculptCommand(SculptCommand::SetTool {
                tool: SculptTool::Grab,
            }),
            UiToBevy::SculptCommand(SculptCommand::SetRadius { radius: 0.8 }),
            UiToBevy::SculptCommand(SculptCommand::SetStrength { strength: 0.25 }),
            UiToBevy::SculptCommand(SculptCommand::SetHardness { hardness: 0.3 }),
            UiToBevy::SculptCommand(SculptCommand::SetAutoSmooth { amount: 0.2 }),
            UiToBevy::SculptCommand(SculptCommand::SetFalloff {
                falloff: SculptFalloff::Sharp,
            }),
            UiToBevy::PaintCommand(PaintCommand::SelectTool {
                tool: PaintTool::Smudge,
            }),
            UiToBevy::PaintCommand(PaintCommand::SetDynamics {
                dynamics: PaintDynamics::default(),
            }),
            UiToBevy::PaintCommand(PaintCommand::SwapColors),
            UiToBevy::PaintCommand(PaintCommand::Operation {
                operation: PaintOperation::Filter {
                    filter: PaintFilter::Invert,
                },
            }),
            UiToBevy::PaintCommand(PaintCommand::Operation {
                operation: PaintOperation::MaskSurface {
                    mask: SurfaceMaskSettings::default(),
                },
            }),
            UiToBevy::SculptCommand(SculptCommand::SetDetail {
                detail: SculptDetail::Fixed,
            }),
            UiToBevy::SculptCommand(SculptCommand::Operation {
                operation: SculptOperation::Remesh { faces: 200_000 },
            }),
            UiToBevy::SculptCommand(SculptCommand::Operation {
                operation: SculptOperation::Decimate {
                    ratio: 0.5,
                    quads: true,
                    deviation: Some(0.001),
                },
            }),
            UiToBevy::SculptCommand(SculptCommand::Preview {
                command: SculptPreviewCommand::Show {
                    rebuild: SculptRebuild::Reduce {
                        ratio: 0.5,
                        quads: true,
                        deviation: None,
                    },
                },
            }),
            UiToBevy::SculptCommand(SculptCommand::Preview {
                command: SculptPreviewCommand::Apply,
            }),
            UiToBevy::SculptCommand(SculptCommand::Level {
                change: SculptLevelChange::Show { level: 1 },
            }),
            UiToBevy::SculptCommand(SculptCommand::ResetTool),
            UiToBevy::SculptCommand(SculptCommand::Flow {
                command: SculptFlowCommand::SetDrawing { enabled: true },
            }),
            UiToBevy::SculptCommand(SculptCommand::Flow {
                command: SculptFlowCommand::Remesh {
                    settings: SculptFlowSettings::default(),
                },
            }),
            UiToBevy::RequestBrushState,
            UiToBevy::SetUiInputCapture { keyboard: true },
            UiToBevy::GizmoCommand(GizmoCommand::SetMode(GizmoMode::Translate)),
            UiToBevy::MeshEditCommand(MeshEditCommand::SetTool(MeshEditTool::Inset)),
            UiToBevy::Modeling(ModelingCommand::Adjust(ModelOperation::Extrude {
                distance: 0.5,
                along: ExtrudeAlong::Together,
            })),
            UiToBevy::Modeling(ModelingCommand::Act(ModelAction::Fill)),
            UiToBevy::Modeling(ModelingCommand::Undo),
            UiToBevy::ModelCommand(ModelCommand::Import {
                path: "/tmp/chair.glb".into(),
            }),
            UiToBevy::ModelCommand(ModelCommand::ImportAtSource {
                path: "/tmp/leg.glb".into(),
            }),
            UiToBevy::ModelCommand(ModelCommand::Export {
                path: "/tmp/scene.obj".into(),
                selected_only: true,
                replace: false,
                own_geometry: true,
            }),
            UiToBevy::ModelCommand(ModelCommand::GetDisplaced),
            UiToBevy::ChooseFile {
                purpose: FileUse::ImportModel,
                current: String::new(),
            },
            UiToBevy::PaintedHeight(PaintedHeightCommand::GetState),
            UiToBevy::PaintedHeight(PaintedHeightCommand::Set(PaintedHeightSettings::default())),
            UiToBevy::PaintedHeight(PaintedHeightCommand::Bake {
                splits: 1,
                keep_height: false,
            }),
            UiToBevy::WatchObjects { enabled: true },
            UiToBevy::EditObjects {
                expected_generation: "9007199254740993".into(),
                command: ObjectCommand::Rename {
                    id: "object-1".into(),
                    name: "Panel".into(),
                },
            },
            UiToBevy::Timeline {
                object: "box".into(),
                action: TimelineAction::Edit {
                    edit: AnimationEdit::Key {
                        clip: "Lift".into(),
                        seconds: 1.,
                        target: AnimationTarget::Translation(0),
                        values: vec![0., 1., 0.],
                        interpolation: None,
                    },
                },
            },
            UiToBevy::Timeline {
                object: "box".into(),
                action: TimelineAction::Play {
                    clip: "Lift".into(),
                },
            },
            UiToBevy::GetSequenceClips {
                object: "box".into(),
            },
            UiToBevy::RenderSequence(pentimento_ipc::SequenceRequest {
                camera: Some(pentimento_ipc::CameraMove::Turn { degrees: 360.0 }),
                additional: vec![pentimento_ipc::ClipPlayback {
                    id: "lamp".into(),
                    clip: "Turn".into(),
                }],
                object: "box".into(),
                clip: "Lift".into(),
                expected_generation: "9007199254740993".into(),
                path: "/tmp/lift.exr".into(),
                range: pentimento_ipc::FrameRange {
                    start_seconds: 0.5,
                    fps: 23.976,
                    frames: 48,
                },
                profile: pentimento_ipc::RenderProfile {
                    renderer: pentimento_ipc::Renderer::PathTracer,
                    ..Default::default()
                },
            }),
            UiToBevy::CancelSequence,
            UiToBevy::RenderQueue(RenderQueueCommand::GetState),
            UiToBevy::RenderQueue(RenderQueueCommand::AddBake(BakeRequest {
                path: "/tmp/light.exr".into(),
                size: 1024,
                samples: 128,
                padding: 4,
                coordinates: BakeCoordinates::Shared,
                directional: true,
                openness: Some(1.0),
                replace: false,
            })),
            UiToBevy::RenderQueue(RenderQueueCommand::Pause(true)),
            UiToBevy::RenderQueue(RenderQueueCommand::Remove { id: 3 }),
            UiToBevy::RenderQueue(RenderQueueCommand::Clear),
            UiToBevy::RenderPage(RenderPageCommand::GetState),
            UiToBevy::RenderPage(RenderPageCommand::SetView(traced_view())),
            UiToBevy::RenderPage(RenderPageCommand::SetView(TracedView {
                pass: Some(TracePass::Indirect),
                ..traced_view()
            })),
            UiToBevy::RenderPage(RenderPageCommand::SetTool(RenderTool::Region)),
            UiToBevy::RenderPage(RenderPageCommand::Restart),
            UiToBevy::RenderPage(RenderPageCommand::SetSolo(Some(solo()))),
            UiToBevy::RenderPage(RenderPageCommand::TakeSnapshot),
            UiToBevy::RenderPage(RenderPageCommand::RenameSnapshot {
                id: 2,
                name: "Warm".into(),
            }),
            UiToBevy::RenderPage(RenderPageCommand::RemoveSnapshot { id: 2 }),
            UiToBevy::RenderPage(RenderPageCommand::RestoreSnapshot { id: 2 }),
            UiToBevy::RenderPage(RenderPageCommand::Compare(Some(COMPARISON))),
            UiToBevy::RenderPage(RenderPageCommand::CaptureLights { samples: 64 }),
            UiToBevy::RenderPage(RenderPageCommand::SetMix(light_mix())),
            UiToBevy::RenderPage(RenderPageCommand::ApplyMix),
            UiToBevy::RenderPage(RenderPageCommand::CloseMixer),
            UiToBevy::LookCommand(LookCommand::SwitchLights {
                ids: vec![1, 2],
                enabled: false,
            }),
            UiToBevy::LookCommand(LookCommand::GroupLights {
                ids: vec![1, 2],
                group: Some("Rims".into()),
            }),
            UiToBevy::LookCommand(LookCommand::SaveCamera),
            UiToBevy::LookCommand(LookCommand::UseCamera { id: 3 }),
            UiToBevy::LookCommand(LookCommand::UpdateCamera { id: 3 }),
            UiToBevy::LookCommand(LookCommand::RenameCamera {
                id: 3,
                name: "Close".into(),
            }),
            UiToBevy::LookCommand(LookCommand::RemoveCamera { id: 3 }),
            UiToBevy::LookCommand(LookCommand::GetState),
            UiToBevy::LookCommand(LookCommand::AddLight {
                kind: LightKind::Area,
            }),
            UiToBevy::LookCommand(LookCommand::SetLight {
                id: 1,
                light: LightSettings::new(LightKind::Spot),
            }),
            UiToBevy::LookCommand(LookCommand::SetSurroundings(Surroundings::default())),
            UiToBevy::LookCommand(LookCommand::SetView(ViewSettings::default())),
            UiToBevy::LookCommand(LookCommand::SetRender(Default::default())),
            UiToBevy::LookCommand(LookCommand::SetBounce(Default::default())),
            UiToBevy::LookCommand(LookCommand::AdjustBounce(
                pentimento_ipc::BounceChange::Rays(96),
            )),
            UiToBevy::LookCommand(LookCommand::SetMaterial(material())),
            UiToBevy::LookCommand(LookCommand::SetSurface {
                owner: Some("4294967331".into()),
                graph: Some(surface_graph()),
                edit: 8,
            }),
            UiToBevy::LookCommand(LookCommand::SetSurface {
                owner: Some("4294967331".into()),
                graph: None,
                edit: 9,
            }),
            UiToBevy::LookCommand(LookCommand::ShowSurface { shown: true }),
            UiToBevy::LookCommand(LookCommand::SetTurntable(None)),
            UiToBevy::LookCommand(LookCommand::SavePicture(PictureRequest {
                path: "/tmp/chair.png".into(),
                width: 1920,
                height: 1080,
                transparent: true,
                replace: false,
            })),
            UiToBevy::LookCommand(LookCommand::Object(SceneObjectCommand::Duplicate)),
            UiToBevy::LookCommand(LookCommand::LoadLightPicture {
                id: 1,
                path: "/tmp/leaves.png".into(),
            }),
            UiToBevy::LookCommand(LookCommand::SetMedium(Some(Medium::new(MediumKind::Mist)))),
            UiToBevy::LookCommand(LookCommand::StartMedium(MediumKind::Dust)),
            UiToBevy::ProjectCommand(ProjectCommand::SaveOver {
                path: "/tmp/example.pentimento".into(),
            }),
            UiToBevy::StartDiffusion(DiffusionRequest {
                task_id: "task-1".into(),
                prompt: "weathered brass".into(),
                negative_prompt: Some("blurry".into()),
                width: 512,
                height: 512,
                steps: 24,
                guidance_scale: 7.0,
                seed: Some(7),
                target_material_slot: Some(("material-1".into(), "base_color".into())),
            }),
        ],
    };

    serde_json::to_writer_pretty(std::io::stdout(), &samples).expect("serialize contract samples");
    println!();
}
