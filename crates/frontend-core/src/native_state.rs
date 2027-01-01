use crate::{
    files::{DisplacedObjects, FileOperation},
    live_layers::LiveLayers,
    object_surface::ObjectSurface,
};
use pentimento_ipc::{
    BevyToUi, BlendModeInfo, BrushPreview, ColorSampleSource, EditMode, FileChoice, LayerInfo,
    LookState, MeshEditTool, MeshSelectionMode, ModelToolInfo, ModelingState, PaintBrushPresetInfo,
    PaintBrushSettings, PaintFillAreaInfo, PaintTarget, PaintTargetState, PaintTipInfo,
    PaintToolInfo, PaintedHeightInfo, SculptAlphaInfo, SculptBrushSettings, SculptMeshInfo,
    SculptToolInfo, SurfaceMaskInfo, UvLayerPaintTarget,
};
use std::{
    collections::HashMap,
    sync::Arc,
    time::{Duration, Instant},
};

/// A refusal in mesh edit mode comes with a report of its own; only a later one says
/// that work went on.
const MODELING_REFUSAL: Duration = Duration::from_millis(500);

/// Every tool and choice that this build of the renderer has.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct NativeToolCatalog {
    pub sculpt_tools: Vec<SculptToolInfo>,
    pub sculpt_alphas: Vec<SculptAlphaInfo>,
    pub paint_tools: Vec<PaintToolInfo>,
    pub paint_tips: Vec<PaintTipInfo>,
    pub blend_modes: Vec<BlendModeInfo>,
    pub fill_areas: Vec<PaintFillAreaInfo>,
    pub surface_masks: Vec<SurfaceMaskInfo>,
    pub texture_sizes: Vec<u32>,
    pub model_tools: Vec<ModelToolInfo>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct NativePaintState {
    pub settings: PaintBrushSettings,
    pub presets: Vec<PaintBrushPresetInfo>,
    pub can_undo: bool,
    pub can_redo: bool,
    pub source_visible: bool,
    pub target: PaintTargetState,
}
impl NativePaintState {
    /// A stroke, projected preview or update still owns these layers.
    pub fn layers_held(&self) -> bool {
        let object = self.target.uv_layers.as_ref();
        self.target.active
            || object.is_some_and(|o| {
                o.active || self.on_object() && (o.conflicted || o.projection_preview)
            })
    }

    pub fn on_object(&self) -> bool {
        self.target.mode == PaintTarget::DirectUv
    }
    /// The active layer takes strokes on its mask.
    pub fn paints_mask(&self) -> bool {
        let layers = self.target.uv_layers.iter().flat_map(|s| &s.layers);
        self.on_object()
            && layers
                .filter(|l| l.is_active)
                .any(|l| l.paint_target == UvLayerPaintTarget::Mask)
    }
}
/// Sample strokes of the brushes, one coverage byte a pixel.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct NativeBrushPreviews {
    pub size: [u32; 2],
    pub built_in: Vec<(u32, Arc<[u8]>)>,
    pub saved: Vec<(u32, Arc<[u8]>)>,
}
impl NativeBrushPreviews {
    /// Drops samples that do not hold exactly one byte for each pixel.
    fn decode(size: [u32; 2], previews: &[BrushPreview]) -> Vec<(u32, Arc<[u8]>)> {
        let Some(bytes) = (size[0] as usize)
            .checked_mul(size[1] as usize)
            .and_then(|n| n.checked_mul(2))
        else {
            return vec![];
        };
        let digit = |byte: u8| (byte as char).to_digit(16);
        let decode = |text: &str| -> Option<Arc<[u8]>> {
            if text.len() != bytes {
                return None;
            }
            let coverage: Option<Vec<u8>> = text
                .as_bytes()
                .chunks(2)
                .map(|pair| match pair {
                    [high, low] => Some((digit(*high)? * 16 + digit(*low)?) as u8),
                    _ => None,
                })
                .collect();
            coverage.map(Into::into)
        };
        previews
            .iter()
            .filter_map(|p| Some((p.id, decode(&p.coverage)?)))
            .collect()
    }
}
#[derive(Debug, Clone, Default, PartialEq)]
pub struct NativeSculptHistory {
    pub undo_strokes: usize,
    pub redo_strokes: usize,
    pub active: bool,
    pub notice: Option<String>,
}
#[derive(Debug, Clone, Default, PartialEq)]
pub struct NativeSavedBrushState {
    pub paint: Vec<PaintBrushPresetInfo>,
    pub sculpt: Vec<PaintBrushPresetInfo>,
    pub selected_paint: Option<u32>,
    pub selected_sculpt: Option<u32>,
    pub active: bool,
    pub available: bool,
    pub notice: Option<String>,
}
#[derive(Debug, Clone, Default, PartialEq)]
pub struct NativeColorSampling {
    pub enabled: bool,
    pub source: ColorSampleSource,
    pub active: bool,
}
#[derive(Debug, Clone, PartialEq)]
pub struct NativeProjectState {
    pub generation: String,
    pub path: Option<String>,
    pub available: bool,
    pub active: bool,
    pub blocked: bool,
    pub notice: Option<String>,
}
impl Default for NativeProjectState {
    fn default() -> Self {
        Self {
            generation: "0".into(),
            path: None,
            available: false,
            active: false,
            blocked: false,
            notice: None,
        }
    }
}
#[derive(Debug, Clone, PartialEq)]
pub struct NativeProjectReceipt {
    pub sequence: u64,
    pub operation: String,
    pub success: bool,
    pub message: String,
}

/// Shared backend-derived snapshot used by native frontend implementations.
#[derive(Debug, Clone, PartialEq)]
pub struct NativeUiState {
    pub show_add_menu: bool,
    pub add_menu_position: (f32, f32),
    pub edit_mode: EditMode,
    pub mesh_edit_active: bool,
    pub mesh_selection_mode: MeshSelectionMode,
    pub mesh_edit_tool: MeshEditTool,
    pub selected_vertex_count: usize,
    pub selected_edge_count: usize,
    pub selected_face_count: usize,
    pub modeling: ModelingState,
    pub depth_view_enabled: bool,
    pub depth_view_available: bool,
    pub depth_view_reason: Option<String>,
    pub layers: Vec<LayerInfo>,
    pub paint: Option<NativePaintState>,
    pub sculpt: Option<SculptBrushSettings>,
    pub sculpt_received: bool,
    pub sculpt_history: NativeSculptHistory,
    pub sculpt_mesh: Option<SculptMeshInfo>,
    pub brush_previews: NativeBrushPreviews,
    pub catalog: Arc<NativeToolCatalog>,
    /// Layers that fill themselves, their graphs and masks.
    pub live: LiveLayers,
    /// Lights, surroundings, camera and materials; none until the renderer reports them.
    pub look: Option<LookState>,
    /// The traced view; none until the renderer reports it.
    pub render_page: Option<pentimento_ipc::RenderPageState>,
    pub render_queue: pentimento_ipc::RenderQueueState,
    pub objects: crate::NativeObjects,
    pub timeline: Option<pentimento_ipc::TimelineState>,
    /// Receipt number and clip list from the most recent frame dialog.
    pub sequence_clips: Option<(u64, Arc<pentimento_ipc::SequenceClips>)>,
    /// Materials of an opened project that are there by now, and of how many. Both are 0
    /// once all are there.
    pub materials: [usize; 2],
    /// The nodes of the selected object's own material.
    pub surface: ObjectSurface,
    /// How the current object shows its painted height; none without one that has paint.
    pub painted_height: Option<PaintedHeightInfo>,
    pub saved_brushes: NativeSavedBrushState,
    pub color_sampling: NativeColorSampling,
    pub live_projection: bool,
    pub project: NativeProjectState,
    pub project_receipt: Option<NativeProjectReceipt>,
    /// The latest receipt of each operation; another one cannot hide its end.
    pub project_receipts: HashMap<FileOperation, NativeProjectReceipt>,
    /// The latest answer of the file chooser, and how many there were.
    pub file_choice: Option<(u64, FileChoice)>,
    /// As reported when the export dialog opened.
    pub displaced: DisplacedObjects,
    /// Frames per second and milliseconds of one.
    pub render_stats: Option<[f32; 2]>,
    pub error: Option<String>,
    /// When the error is a refusal in mesh edit mode.
    modeling_error: Option<Instant>,
    notice_until: Option<Instant>,
}

impl Default for NativeUiState {
    fn default() -> Self {
        Self {
            show_add_menu: false,
            add_menu_position: (0.0, 0.0),
            edit_mode: EditMode::None,
            mesh_edit_active: false,
            mesh_selection_mode: MeshSelectionMode::Vertex,
            mesh_edit_tool: MeshEditTool::Select,
            selected_vertex_count: 0,
            selected_edge_count: 0,
            selected_face_count: 0,
            modeling: ModelingState::default(),
            depth_view_enabled: false,
            depth_view_available: false,
            depth_view_reason: Some("Checking depth view availability…".into()),
            layers: Vec::new(),
            paint: None,
            sculpt: None,
            sculpt_received: false,
            sculpt_history: NativeSculptHistory::default(),
            sculpt_mesh: None,
            brush_previews: NativeBrushPreviews::default(),
            catalog: Arc::default(),
            live: LiveLayers::default(),
            materials: [0; 2],
            surface: ObjectSurface::default(),
            look: None,
            render_page: None,
            render_queue: Default::default(),
            objects: Default::default(),
            timeline: None,
            sequence_clips: None,
            painted_height: None,
            saved_brushes: NativeSavedBrushState::default(),
            color_sampling: NativeColorSampling::default(),
            live_projection: false,
            project: NativeProjectState::default(),
            project_receipt: None,
            project_receipts: HashMap::new(),
            file_choice: None,
            displaced: DisplacedObjects::default(),
            render_stats: None,
            error: None,
            modeling_error: None,
            notice_until: None,
        }
    }
}

impl NativeUiState {
    pub const NOTICE_DURATION: Duration = Duration::from_secs(5);

    /// A transient receipt never replaces the state used to complete a file dialog.
    pub fn project_notice(&self) -> Option<&str> {
        self.notice_until?;
        self.project_receipt
            .as_ref()
            .map(|receipt| receipt.message.as_str())
    }

    pub fn dismiss_notice(&mut self) {
        self.notice_until = None;
    }

    pub fn expire_notice(&mut self, now: Instant) -> bool {
        if self.notice_until.is_some_and(|until| now >= until) {
            self.dismiss_notice();
            return true;
        }
        false
    }

    /// A stroke or a long operation holds the sculpt controls.
    pub fn sculpt_locked(&self) -> bool {
        self.sculpt_history.active || self.sculpt_mesh.as_ref().is_some_and(|m| m.busy.is_some())
    }
}

/// Apply a backend-originated message to the shared native frontend snapshot.
pub fn apply_native_ui_message(state: &mut NativeUiState, message: &BevyToUi) {
    if state.live.receive(message) || state.surface.receive(message) {
        return;
    }
    match message {
        BevyToUi::ObjectsChanged {
            generation,
            reset,
            updated,
            removed,
            selected_ids,
        } => {
            state.objects.update(
                generation,
                *reset,
                updated,
                removed,
                selected_ids.as_deref(),
            );
        }
        BevyToUi::DepthViewState {
            available,
            enabled,
            reason,
        } => {
            state.depth_view_available = *available;
            state.depth_view_enabled = *available && *enabled;
            state.depth_view_reason = reason.clone();
        }
        BevyToUi::DepthViewRejected { reason } => {
            state.depth_view_reason = Some(reason.clone());
        }

        BevyToUi::ShowAddObjectMenu { show, position } => {
            state.show_add_menu = *show;
            if let Some([x, y]) = position {
                state.add_menu_position = (*x, *y);
            }
        }
        BevyToUi::EditModeChanged { mode } => {
            if state.edit_mode != *mode {
                state.error = None;
            }
            state.edit_mode = *mode;
        }
        BevyToUi::MeshEditModeChanged {
            active,
            selection_mode,
            tool,
        } => {
            state.mesh_edit_active = *active;
            state.mesh_selection_mode = *selection_mode;
            state.mesh_edit_tool = *tool;
            if !active {
                state.modeling = ModelingState::default();
            }
        }
        BevyToUi::MeshEditSelectionChanged {
            vertex_count,
            edge_count,
            face_count,
        } => {
            state.selected_vertex_count = *vertex_count;
            state.selected_edge_count = *edge_count;
            state.selected_face_count = *face_count;
        }
        BevyToUi::RenderQueueChanged(queue) => state.render_queue.clone_from(queue),
        BevyToUi::RenderPageChanged(page) => state.render_page = Some(page.as_ref().clone()),
        BevyToUi::ModelingStateChanged(modeling) => {
            state.modeling = modeling.clone();
            let over = |since: Instant| since.elapsed() > MODELING_REFUSAL;
            if state.modeling_error.is_some_and(over) {
                state.modeling_error = None;
                state.error = None;
            }
        }
        BevyToUi::CloseMenus => {
            state.show_add_menu = false;
        }
        BevyToUi::LayerStateChanged { layers } => {
            state.layers = layers.clone();
        }
        BevyToUi::PaintBrushStateChanged {
            settings,
            presets,
            can_undo,
            can_redo,
            source_visible,
            target,
        } => {
            // A painting refusal is also this notice; both end together.
            let previous = state.paint.as_ref().and_then(|p| p.target.notice.as_ref());
            if previous.is_some()
                && previous == state.error.as_ref()
                && target.notice != state.error
            {
                state.error = None;
            }
            state.paint = Some(NativePaintState {
                settings: settings.clone(),
                presets: presets.clone(),
                can_undo: *can_undo,
                can_redo: *can_redo,
                source_visible: *source_visible,
                target: target.clone(),
            });
        }
        BevyToUi::SculptBrushStateChanged { settings } => {
            state.sculpt = settings.clone();
            state.sculpt_received = true;
        }
        BevyToUi::SculptMeshChanged { mesh } => state.sculpt_mesh = mesh.clone(),
        BevyToUi::BrushPreviews {
            width,
            height,
            built_in,
            saved,
        } => {
            let size = [*width, *height];
            state.brush_previews = NativeBrushPreviews {
                size,
                built_in: NativeBrushPreviews::decode(size, built_in),
                saved: NativeBrushPreviews::decode(size, saved),
            };
        }
        BevyToUi::ToolCatalog {
            sculpt_tools,
            sculpt_alphas,
            paint_tools,
            paint_tips,
            blend_modes,
            fill_areas,
            surface_masks,
            texture_sizes,
            model_tools,
        } => {
            state.catalog = Arc::new(NativeToolCatalog {
                sculpt_tools: sculpt_tools.clone(),
                sculpt_alphas: sculpt_alphas.clone(),
                paint_tools: paint_tools.clone(),
                paint_tips: paint_tips.clone(),
                blend_modes: blend_modes.clone(),
                fill_areas: fill_areas.clone(),
                surface_masks: surface_masks.clone(),
                texture_sizes: texture_sizes.clone(),
                model_tools: model_tools.clone(),
            });
        }
        BevyToUi::DisplacedObjects { all, selected } => {
            state.displaced = DisplacedObjects {
                all: *all,
                selected: *selected,
            };
        }
        BevyToUi::PaintedHeightChanged { object } => state.painted_height = object.clone(),
        BevyToUi::TimelineChanged(state_now) => state.timeline = state_now.as_deref().cloned(),
        BevyToUi::SequenceClips(catalog) => {
            if catalog.generation == state.project.generation {
                let before = state.sequence_clips.as_ref().map_or(0, |(n, _)| *n);
                state.sequence_clips = Some((before.wrapping_add(1), Arc::new(catalog.clone())));
            }
        }
        BevyToUi::LookStateChanged(look) => state.look = Some((**look).clone()),
        BevyToUi::FileChosen(choice) => {
            let before = state.file_choice.as_ref().map_or(0, |(count, _)| *count);
            state.file_choice = Some((before + 1, choice.clone()));
        }
        BevyToUi::RenderStats {
            fps, frame_time_ms, ..
        } => state.render_stats = Some([*fps, *frame_time_ms]),
        BevyToUi::SculptHistoryChanged {
            undo_strokes,
            redo_strokes,
            active,
            notice,
        } => {
            state.sculpt_history = NativeSculptHistory {
                undo_strokes: *undo_strokes,
                redo_strokes: *redo_strokes,
                active: *active,
                notice: notice.clone(),
            };
        }
        BevyToUi::SavedBrushPresetsChanged {
            paint,
            sculpt,
            selected_paint,
            selected_sculpt,
            active,
            available,
            notice,
        } => {
            state.saved_brushes = NativeSavedBrushState {
                paint: paint.clone(),
                sculpt: sculpt.clone(),
                selected_paint: *selected_paint,
                selected_sculpt: *selected_sculpt,
                active: *active,
                available: *available,
                notice: notice.clone(),
            };
        }
        BevyToUi::PaintColorSamplingChanged {
            enabled,
            source,
            active,
        } => {
            state.color_sampling = NativeColorSampling {
                enabled: *enabled,
                source: *source,
                active: *active,
            };
        }
        BevyToUi::ProjectionModeChanged { live_projection } => {
            state.live_projection = *live_projection
        }
        BevyToUi::ProjectStateChanged {
            generation,
            path,
            available,
            active,
            blocked,
            notice,
        } => {
            if state.project.generation != *generation {
                state.sequence_clips = None;
            }
            state.project = NativeProjectState {
                generation: generation.clone(),
                path: path.clone(),
                available: *available,
                active: *active,
                blocked: *blocked,
                notice: notice.clone(),
            };
        }
        BevyToUi::MaterialProgress { done, total } => state.materials = [*done, *total],
        BevyToUi::ProjectOperationFinished {
            operation,
            success,
            message,
        } => {
            let sequence = state
                .project_receipt
                .as_ref()
                .map_or(1, |r| r.sequence.saturating_add(1));
            let receipt = NativeProjectReceipt {
                sequence,
                operation: operation.clone(),
                success: *success,
                message: message.clone(),
            };
            if let Some(operation) = FileOperation::named(operation) {
                state.project_receipts.insert(operation, receipt.clone());
            }
            state.notice_until = (*success && !message.is_empty())
                .then(|| Instant::now() + NativeUiState::NOTICE_DURATION);
            state.project_receipt = Some(receipt);
            if *success {
                state.error = None;
            }
        }
        BevyToUi::Error { message, code } => {
            state.error = Some(message.clone());
            state.modeling_error = (code == "mesh_edit").then(Instant::now);
        }
        _ => {}
    }
}

#[cfg(test)]
mod depth_tests {
    use super::*;

    #[test]
    fn depth_is_unavailable_until_authoritative_state_and_rejects_stale_enabled() {
        let mut state = NativeUiState::default();
        assert!(!state.depth_view_available);
        apply_native_ui_message(
            &mut state,
            &BevyToUi::DepthViewState {
                available: true,
                enabled: true,
                reason: None,
            },
        );
        assert!(state.depth_view_enabled);
        apply_native_ui_message(
            &mut state,
            &BevyToUi::DepthViewState {
                available: false,
                enabled: true,
                reason: Some("GL unsupported".into()),
            },
        );
        assert!(!state.depth_view_enabled);
        assert!(!state.depth_view_available);
        assert_eq!(state.depth_view_reason.as_deref(), Some("GL unsupported"));
    }
}

#[cfg(test)]
mod error_tests {
    use super::*;
    use pentimento_ipc::{BlendMode, PaintBrushSettings, PaintTargetState};

    fn paint_state(notice: Option<&str>) -> BevyToUi {
        BevyToUi::PaintBrushStateChanged {
            settings: PaintBrushSettings {
                preset_id: 0,
                customized: false,
                color: [0.0, 0.0, 0.0, 1.0],
                size: 10.0,
                opacity: 1.0,
                hardness: 1.0,
                spacing: 0.25,
                blend_mode: BlendMode::Normal,
                ..Default::default()
            },
            presets: Vec::new(),
            can_undo: false,
            can_redo: false,
            source_visible: true,
            target: PaintTargetState {
                notice: notice.map(Into::into),
                ..Default::default()
            },
        }
    }
    fn refuse(state: &mut NativeUiState, message: &str) {
        apply_native_ui_message(
            state,
            &BevyToUi::Error {
                code: "refused".into(),
                message: message.into(),
            },
        );
    }

    #[test]
    fn a_painting_refusal_ends_with_its_notice() {
        let mut state = NativeUiState::default();
        refuse(&mut state, "cannot paint this");
        apply_native_ui_message(&mut state, &paint_state(Some("cannot paint this")));
        assert_eq!(state.error.as_deref(), Some("cannot paint this"));
        apply_native_ui_message(&mut state, &paint_state(None));
        assert_eq!(state.error, None);
        // Errors from elsewhere are not the painting notice's to clear.
        refuse(&mut state, "could not save");
        apply_native_ui_message(&mut state, &paint_state(None));
        assert_eq!(state.error.as_deref(), Some("could not save"));
    }

    #[test]
    fn a_modeling_refusal_outlives_its_own_report_but_not_the_next_step() {
        let mut state = NativeUiState::default();
        apply_native_ui_message(
            &mut state,
            &BevyToUi::Error {
                code: "mesh_edit".into(),
                message: "nothing to bridge".into(),
            },
        );
        let report = BevyToUi::ModelingStateChanged(ModelingState::default());
        apply_native_ui_message(&mut state, &report);
        assert!(state.error.is_some(), "the report that comes with it");
        state.modeling_error = Instant::now().checked_sub(MODELING_REFUSAL * 2);
        apply_native_ui_message(&mut state, &report);
        assert_eq!(state.error, None);
    }

    #[test]
    fn each_file_operation_keeps_its_own_end() {
        let mut state = NativeUiState::default();
        refuse(&mut state, "could not save");
        for (operation, success) in [("Import", false), ("Render", true), ("Bake", true)] {
            apply_native_ui_message(
                &mut state,
                &BevyToUi::ProjectOperationFinished {
                    operation: operation.into(),
                    success,
                    message: "done".into(),
                },
            );
        }
        assert_eq!(state.error, None, "something worked since");
        assert_eq!(state.project_receipts.len(), 2);
        assert_eq!(state.project_receipts[&FileOperation::Import].sequence, 1);
        assert_eq!(state.project_receipt.unwrap().sequence, 3);
    }

    #[test]
    fn an_error_ends_when_another_mode_is_entered() {
        let mut state = NativeUiState::default();
        refuse(&mut state, "select a mesh first");
        let mode = |mode| BevyToUi::EditModeChanged { mode };
        apply_native_ui_message(&mut state, &mode(EditMode::None));
        assert!(state.error.is_some(), "still in the same mode");
        apply_native_ui_message(&mut state, &mode(EditMode::Sculpt));
        assert_eq!(state.error, None);
    }
}

#[cfg(test)]
mod preview_tests {
    use super::*;

    #[test]
    fn sample_strokes_are_decoded_and_malformed_ones_dropped() {
        let preview = |id, coverage: &str| BrushPreview {
            id,
            coverage: coverage.into(),
        };
        let mut state = NativeUiState::default();
        apply_native_ui_message(
            &mut state,
            &BevyToUi::BrushPreviews {
                width: 2,
                height: 1,
                built_in: vec![preview(4, "00ff"), preview(5, "00"), preview(6, "00f")],
                saved: vec![preview(4, "zz00"), preview(7, "8001")],
            },
        );
        let previews = &state.brush_previews;
        assert_eq!(previews.built_in, [(4, [0, 255].into())]);
        assert_eq!(previews.saved, [(7, [128, 1].into())]);
    }
}
