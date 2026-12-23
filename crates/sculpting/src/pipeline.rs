//! Sculpting pipeline orchestration.
//!
//! A stroke is one transaction:
//! 1. The first input validates the mesh and keeps a checkpoint of it.
//! 2. Each dab refines the surface under the brush, then deforms it. Refining
//!    first gives the tool vertices to move.
//! 3. The end rebalances and validates the touched chunks and records history.
//!
//! Chunks are copied on write, so checkpoints and history cost one reference per
//! untouched chunk, and every step works only on chunks under the brush.

use crate::brush::{BrushInput, BrushPreset, DabResult, SculptBrushEngine, StrokeModifiers};
use crate::budget::VertexBudget;
use crate::chunking::merge::rebalance_touched;
use crate::chunking::{ChunkId, ChunkedMesh};
use crate::deformation::{DabInfo, autosmooth_step, displace, smooth_steps};
use crate::history::{HistoryError, HistorySnapshot, HistoryStatus, RecordOutcome, SculptHistory};
use crate::region::Region;
use crate::safety::{SafetyError, validate_sculpt_surface, validate_since};
use crate::tessellation::{ScreenSpaceConfig, TessellationStats, refine_region};
use crate::types::{ChunkConfig, DeformationType, SculptStrokePacket, TessellationConfig};
use glam::Vec3;
use std::collections::BTreeSet;

/// Result of processing one input through the pipeline.
#[derive(Debug, Default)]
pub struct DabProcessResult {
    /// The mesh is structurally invalid. The complete stroke was rolled back.
    pub rejected: Option<SafetyError>,
    /// Number of vertices moved, counting a vertex once per dab.
    pub vertices_modified: usize,
    /// Chunks that were modified, in ID order.
    pub chunks_affected: Vec<ChunkId>,
    /// Tessellation statistics (if tessellation was applied).
    pub tessellation: Option<TessellationStats>,
}

/// Result of ending a stroke.
#[derive(Debug, Default)]
pub struct StrokeEndResult {
    /// Rejected strokes never produce replay/sync packets.
    pub rejected: Option<SafetyError>,
    /// Completed stroke packets for recording/sync.
    pub packets: Vec<SculptStrokePacket>,
    /// Chunks that were split during the stroke.
    pub chunks_split: usize,
    /// Chunks that were merged during rebalancing.
    pub chunks_merged: usize,
}

/// Configuration for the sculpting pipeline.
#[derive(Debug, Clone)]
pub struct PipelineConfig {
    /// Whether to apply tessellation during sculpting.
    pub tessellation_enabled: bool,
    /// Tessellation parameters.
    pub tessellation_config: TessellationConfig,
    /// Chunk sizing parameters.
    pub chunk_config: ChunkConfig,
    /// Whether to keep chunks within `chunk_config`: oversized chunks split as soon
    /// as a dab grows them, undersized ones merge after the stroke.
    pub rebalance_after_stroke: bool,
}

impl Default for PipelineConfig {
    fn default() -> Self {
        Self {
            tessellation_enabled: true,
            tessellation_config: TessellationConfig::default(),
            chunk_config: ChunkConfig::default(),
            rebalance_after_stroke: true,
        }
    }
}

/// Opaque, complete geometry endpoint. Live camera/brush policy is not restored.
#[derive(Debug, Clone)]
pub struct SculptSnapshot {
    mesh_id: u32,
    mesh: ChunkedMesh,
}

impl HistorySnapshot for SculptSnapshot {
    fn same_state(&self, other: &Self) -> bool {
        self.mesh_id == other.mesh_id && self.mesh.same_authoritative_state(&other.mesh)
    }
    fn retained_bytes(&self) -> usize {
        std::mem::size_of::<Self>().saturating_add(self.mesh.retained_bytes())
    }
    /// Unchanged chunks are shared by both endpoints and by the live mesh.
    fn transition_bytes(before: &Self, after: &Self) -> Option<usize> {
        before
            .mesh
            .unshared_bytes(&after.mesh)
            .checked_add(after.mesh.unshared_bytes(&before.mesh))
    }
}

impl SculptSnapshot {
    fn capture(mesh_id: u32, mesh: &ChunkedMesh) -> Self {
        Self {
            mesh_id,
            mesh: mesh.clone(),
        }
    }
}

/// Rings over which Inflate averages normals.
const INFLATE_NORMAL_RINGS: usize = 2;

/// Everything needed to undo an unfinished stroke.
#[derive(Debug)]
struct Checkpoint {
    mesh: ChunkedMesh,
    budget: VertexBudget,
}

/// State tracked during an active stroke.
#[derive(Debug)]
struct ActiveStroke {
    mesh_id: u32,
    start: BrushInput,
    invert: bool,
    /// The press has not produced its dab yet.
    pressed: bool,
    /// Taken by the first input, which is also the first to see the mesh.
    checkpoint: Option<Checkpoint>,
    rejected: Option<SafetyError>,
    /// Chunks modified or created during this stroke.
    touched: BTreeSet<ChunkId>,
    chunks_split: usize,
    last_dab: Option<Vec3>,
    /// The vertices picked up by Grab with their original positions.
    grab: Option<Grab>,
}

#[derive(Debug)]
struct Grab {
    region: Region,
    origins: Vec<Vec3>,
    dab: DabInfo,
}

/// The sculpting pipeline orchestrates brush → tessellate → deform → history.
#[derive(Debug)]
pub struct SculptingPipeline {
    /// Brush engine for dab generation.
    pub brush_engine: SculptBrushEngine,
    /// Pipeline configuration.
    pub config: PipelineConfig,
    /// Current screen-space configuration (updated per frame, used in ScreenSpace mode).
    screen_config: ScreenSpaceConfig,
    /// Global vertex budget (used in BudgetCurvature mode).
    pub budget: VertexBudget,
    active: Option<ActiveStroke>,
    /// Last mesh proved valid. Chunks still shared with it need no new proof.
    validated: Option<ChunkedMesh>,
    history: SculptHistory<SculptSnapshot>,
    history_owner: Option<u32>,
    history_notice: Option<String>,
}

impl SculptingPipeline {
    /// Create a new sculpting pipeline with the given brush preset.
    pub fn new(brush_preset: BrushPreset) -> Self {
        Self::with_config(brush_preset, PipelineConfig::default())
    }

    /// Create a pipeline with custom configuration.
    pub fn with_config(brush_preset: BrushPreset, config: PipelineConfig) -> Self {
        Self {
            brush_engine: SculptBrushEngine::new(brush_preset),
            config,
            screen_config: ScreenSpaceConfig::default(),
            budget: VertexBudget::default(),
            active: None,
            validated: None,
            history: SculptHistory::default(),
            history_owner: None,
            history_notice: None,
        }
    }

    /// Update the screen-space configuration (call when camera changes).
    /// Used in `ScreenSpace` tessellation mode.
    pub fn update_screen_config(&mut self, screen_config: ScreenSpaceConfig) {
        self.screen_config = screen_config;
    }

    /// Update the vertex budget from pixel coverage data.
    /// Used in `BudgetCurvature` tessellation mode.
    pub fn update_budget_from_coverage(&mut self, pixel_coverage: u32) {
        let vpp = self.config.tessellation_config.vertices_per_pixel;
        self.budget.update_max(pixel_coverage, vpp);
    }

    /// Set the brush preset.
    pub fn set_brush_preset(&mut self, preset: BrushPreset) {
        self.brush_engine.preset = preset;
    }

    /// The user's brush preset, regardless of any modifier held for the stroke.
    pub fn brush_preset(&self) -> &BrushPreset {
        &self.brush_engine.preset
    }

    /// The tool of the active stroke, or the one the next stroke would use.
    pub fn stroke_tool(&self) -> DeformationType {
        self.brush_engine.stroke_preset().deformation_type
    }

    /// Begin a new stroke. The first [`Self::process_input`] applies its press dab.
    ///
    /// Returns the stroke ID.
    pub fn begin_stroke(&mut self, mesh_id: u32, input: BrushInput) -> u64 {
        self.begin_stroke_with(mesh_id, input, StrokeModifiers::default())
    }

    /// Begin a new stroke with a temporarily reversed or replaced tool.
    pub fn begin_stroke_with(
        &mut self,
        mesh_id: u32,
        input: BrushInput,
        modifiers: StrokeModifiers,
    ) -> u64 {
        // A second begin must never discard the owning rollback checkpoint.
        if self.active.is_some() {
            return 0;
        }
        if self.history_owner != Some(mesh_id) {
            self.history.clear();
            self.history_owner = Some(mesh_id);
        }
        self.history_notice = None;
        self.active = Some(ActiveStroke {
            mesh_id,
            start: input,
            invert: modifiers.invert,
            pressed: false,
            checkpoint: None,
            rejected: None,
            touched: BTreeSet::new(),
            chunks_split: 0,
            last_dab: None,
            grab: None,
        });
        self.brush_engine
            .begin_stroke_with(mesh_id, input, modifiers)
    }

    /// Continue the stroke from a new surface point without working the gap, for a
    /// cursor that left the mesh and returned.
    pub fn lift_stroke_to(&mut self, position: Vec3) {
        self.brush_engine.lift_to(position);
    }

    /// Process a brush input and apply its dabs to the chunked mesh.
    pub fn process_input(&mut self, input: BrushInput, mesh: &mut ChunkedMesh) -> DabProcessResult {
        let Some(state) = &mut self.active else {
            return DabProcessResult::default();
        };
        if let Some(error) = &state.rejected {
            return DabProcessResult {
                rejected: Some(error.clone()),
                ..Default::default()
            };
        }
        if state.checkpoint.is_none() {
            let baseline = SculptSnapshot::capture(state.mesh_id, mesh);
            let admitted = if self
                .history
                .check_current::<SafetyError>(&baseline)
                .is_err()
            {
                Err(SafetyError::Topology(
                    "history baseline changed outside the sculpt transaction".into(),
                ))
            } else {
                validate_since(mesh, self.validated.as_ref())
            };
            if let Err(error) = admitted {
                return self.reject_stroke(mesh, error);
            }
            self.validated = Some(baseline.mesh.clone());
            state.checkpoint = Some(Checkpoint {
                mesh: baseline.mesh,
                budget: self.budget.clone(),
            });
        }

        let start = state.start;
        let press = !std::mem::replace(&mut state.pressed, true);
        let mut dabs = Vec::new();
        if press {
            dabs.extend(self.brush_engine.press(start));
        }
        dabs.extend(self.brush_engine.update_stroke(input));

        let mut result = DabProcessResult::default();
        let mut affected = BTreeSet::new();
        for dab in dabs {
            if self.stroke_tool() == DeformationType::Grab {
                self.apply_grab(&dab, mesh, &mut result, &mut affected);
            } else {
                self.apply_dab(&dab, mesh, &mut result, &mut affected);
            }
        }
        if let Some(state) = &mut self.active {
            state.touched.extend(&affected);
        }
        // Rebalancing can replace a chunk that an earlier dab of this input touched.
        result.chunks_affected = affected
            .into_iter()
            .filter(|id| mesh.chunks.contains_key(id))
            .collect();
        result
    }

    /// Refine around a point and refresh the normals of what changed.
    fn refine(
        &mut self,
        mesh: &mut ChunkedMesh,
        center: Vec3,
        radius: f32,
        result: &mut DabProcessResult,
        affected: &mut BTreeSet<ChunkId>,
    ) {
        if !self.config.tessellation_enabled {
            return;
        }
        let refinement = refine_region(
            mesh,
            center,
            radius,
            &self.config.tessellation_config,
            &self.screen_config,
            &mut self.budget,
        );
        let stats = result.tessellation.get_or_insert_default();
        stats.edges_split += refinement.stats.edges_split;
        stats.edges_collapsed += refinement.stats.edges_collapsed;
        stats.edges_flipped += refinement.stats.edges_flipped;
        if refinement.chunks.is_empty() {
            return;
        }
        // Later collapses can remove a vertex which an earlier edit created.
        let edited: Vec<_> = refinement
            .edited
            .iter()
            .filter_map(|(id, original)| {
                Some((*id, *mesh.chunks.get(id)?.original_to_local.get(original)?))
            })
            .collect();
        affected.extend(Region::around(mesh, &edited).refresh_normals(mesh));
        for id in &refinement.chunks {
            if let Some(chunk) = mesh.get_chunk_mut(*id) {
                chunk.mark_topology_changed();
            }
        }
        affected.extend(&refinement.chunks);
        if self.config.rebalance_after_stroke {
            // Merging waits for the end of the stroke, which may still add detail.
            let split_only = ChunkConfig {
                min_faces: 0,
                ..self.config.chunk_config.clone()
            };
            let rebalanced = rebalance_touched(mesh, &split_only, refinement.chunks);
            if let Some(state) = &mut self.active {
                state.chunks_split += rebalanced.splits;
            }
            affected.extend(rebalanced.created);
        }
    }

    fn dab_info(&self, dab: &DabResult) -> DabInfo {
        let state = self.active.as_ref();
        DabInfo {
            position: dab.position,
            normal: dab.normal,
            radius: dab.radius,
            strength: dab.strength,
            spacing: self.brush_engine.stroke_preset().spacing,
            direction: state
                .and_then(|state| state.last_dab)
                .and_then(|last| (dab.position - last).try_normalize()),
            invert: state.is_some_and(|state| state.invert),
        }
    }

    fn gather(&self, mesh: &ChunkedMesh, dab: &DabInfo) -> Region {
        let preset = self.brush_engine.stroke_preset();
        Region::gather(
            mesh,
            dab.position,
            dab.radius,
            preset.falloff,
            preset.hardness,
        )
    }

    /// Apply one dab of any tool except Grab.
    fn apply_dab(
        &mut self,
        dab: &DabResult,
        mesh: &mut ChunkedMesh,
        result: &mut DabProcessResult,
        affected: &mut BTreeSet<ChunkId>,
    ) {
        let info = self.dab_info(dab);
        if let Some(state) = &mut self.active {
            state.last_dab = Some(dab.position);
        }
        // A dab without effect must not change the topology either.
        if !(info.radius > 0.0 && info.radius.is_finite() && info.strength > 0.0) {
            return;
        }
        self.refine(mesh, info.position, info.radius, result, affected);
        let mut region = self.gather(mesh, &info);
        if region.is_empty() {
            return;
        }
        let before: Vec<Vec3> = region.samples.iter().map(|s| s.position).collect();
        let tool = self.stroke_tool();
        if tool == DeformationType::Inflate {
            // Moving along each vertex's own normal amplifies any unevenness from
            // dab to dab until the surface crumples.
            let neighbors = region.neighbors(mesh);
            region.average_normals(mesh, &neighbors, INFLATE_NORMAL_RINGS);
        }
        if let Some(targets) = displace(tool, &info, &region.samples) {
            region.write(mesh, &targets);
        } else {
            let (passes, step) = smooth_steps(&info);
            smooth(&mut region, mesh, passes, step);
        }
        self.autosmooth(&mut region, mesh, &info);
        result.vertices_modified += count_moved(&region, &before);
        affected.extend(region.refresh_normals(mesh));
    }

    fn autosmooth(&self, region: &mut Region, mesh: &mut ChunkedMesh, dab: &DabInfo) {
        let step = autosmooth_step(dab, self.brush_engine.stroke_preset().autosmooth);
        smooth(region, mesh, usize::from(step > 0.0), step);
    }

    /// Move the vertices picked up at the press by the drag since the press.
    ///
    /// Every input sets positions from the originals, so the result depends only
    /// on where the cursor is, never on how many inputs led there.
    fn apply_grab(
        &mut self,
        dab: &DabResult,
        mesh: &mut ChunkedMesh,
        result: &mut DabProcessResult,
        affected: &mut BTreeSet<ChunkId>,
    ) {
        let Some(state) = &mut self.active else {
            return;
        };
        let start = state.start;
        let drag = dab.position - start.position;
        let mut grab = match state.grab.take() {
            Some(grab) => grab,
            // Refining at a press which never moves would record an invisible edit.
            None if drag == Vec3::ZERO => return,
            None => {
                let info = DabInfo {
                    position: start.position,
                    normal: start.normal,
                    ..self.dab_info(dab)
                };
                if !(info.radius > 0.0 && info.radius.is_finite() && info.strength > 0.0) {
                    return;
                }
                self.refine(mesh, info.position, info.radius, result, affected);
                let region = self.gather(mesh, &info);
                Grab {
                    origins: region.samples.iter().map(|s| s.position).collect(),
                    region,
                    dab: info,
                }
            }
        };
        let before: Vec<Vec3> = grab.region.samples.iter().map(|s| s.position).collect();
        let strength = grab.dab.strength.clamp(0.0, 1.0);
        let targets: Vec<_> = grab
            .origins
            .iter()
            .zip(&grab.region.samples)
            .map(|(origin, sample)| *origin + drag * (sample.weight * strength))
            .collect();
        grab.region.write(mesh, &targets);
        self.autosmooth(&mut grab.region, mesh, &grab.dab);
        result.vertices_modified += count_moved(&grab.region, &before);
        affected.extend(grab.region.refresh_normals(mesh));
        if let Some(state) = &mut self.active {
            state.grab = Some(grab);
        }
    }

    /// End the current stroke: rebalance and validate what it touched, then record
    /// it as one undo step.
    pub fn end_stroke(&mut self, mesh: &mut ChunkedMesh) -> StrokeEndResult {
        let mut result = StrokeEndResult::default();
        let open = self
            .active
            .as_ref()
            .is_some_and(|state| state.checkpoint.is_some() && state.rejected.is_none());
        if open {
            match self.finish_stroke(mesh) {
                Ok((splits, merges)) => {
                    result.chunks_split = splits;
                    result.chunks_merged = merges;
                }
                Err(error) => {
                    self.reject_stroke(mesh, error);
                }
            }
        } else {
            // Input without an admitted dab must not emit a replay packet.
            self.brush_engine.cancel_stroke();
        }
        result.rejected = self.active.take().and_then(|state| state.rejected);
        let packets = self.brush_engine.end_stroke().unwrap_or_default();
        if result.rejected.is_none() {
            result.packets = packets;
        }
        result
    }

    fn finish_stroke(&mut self, mesh: &mut ChunkedMesh) -> Result<(usize, usize), SafetyError> {
        // Dragging stretched the grabbed surface; give it back its detail.
        let grab = self.active.as_mut().and_then(|state| state.grab.take());
        if let Some((center, radius)) = grab.and_then(|grab| grab.region.bounding_sphere()) {
            let mut affected = BTreeSet::new();
            self.refine(
                mesh,
                center,
                radius,
                &mut DabProcessResult::default(),
                &mut affected,
            );
            if let Some(state) = &mut self.active {
                state.touched.extend(affected);
            }
        }
        let Some(state) = &mut self.active else {
            return Ok((0, 0));
        };
        let mut merges = 0;
        let touched = std::mem::take(&mut state.touched);
        if self.config.rebalance_after_stroke {
            let rebalanced =
                rebalance_touched(mesh, &self.config.chunk_config, touched.iter().copied());
            state.chunks_split += rebalanced.splits;
            merges = rebalanced.merges;
        }
        // Dabs only grow bounds; tighten them once per stroke.
        for id in touched {
            if let Some(chunk) = mesh.chunks.get_mut(&id) {
                chunk.recalculate_bounds();
            }
        }
        mesh.recalculate_bounds();
        validate_since(mesh, self.validated.as_ref())?;
        self.validated = Some(mesh.clone());

        let Some(checkpoint) = &state.checkpoint else {
            return Ok((state.chunks_split, merges));
        };
        // Both endpoints were validated: at the first input and just above.
        let recorded = self.history.record_accepted(
            SculptSnapshot::capture(state.mesh_id, &checkpoint.mesh),
            SculptSnapshot::capture(state.mesh_id, mesh),
            |_| Ok::<_, SafetyError>(()),
        );
        match recorded {
            Ok(RecordOutcome::NoChange) => self.brush_engine.cancel_stroke(),
            Ok(RecordOutcome::AcceptedWithoutUndo { .. }) => {
                self.history_notice = Some(
                    "This stroke exceeds the local history limit and cannot be undone.".into(),
                );
            }
            Ok(RecordOutcome::Recorded { .. }) => {}
            Err(error) => {
                return Err(SafetyError::Topology(format!(
                    "history acceptance failed: {error:?}"
                )));
            }
        }
        Ok((state.chunks_split, merges))
    }

    fn reject_stroke(&mut self, mesh: &mut ChunkedMesh, error: SafetyError) -> DabProcessResult {
        tracing::warn!("Sculpt stroke rejected; preserving pre-stroke geometry: {error}");
        let mut checkpoint = None;
        if let Some(state) = &mut self.active {
            checkpoint = state.checkpoint.take();
            state.grab = None;
            state.rejected = Some(error.clone());
        }
        self.roll_back(mesh, checkpoint);
        let mut chunks_affected: Vec<_> = mesh.chunks.keys().copied().collect();
        chunks_affected.sort_unstable_by_key(|id| id.0);
        DabProcessResult {
            rejected: Some(error),
            chunks_affected,
            ..Default::default()
        }
    }

    fn roll_back(&mut self, mesh: &mut ChunkedMesh, checkpoint: Option<Checkpoint>) {
        if let Some(checkpoint) = checkpoint {
            replace_mesh(mesh, &checkpoint.mesh);
            self.budget = checkpoint.budget;
        }
    }

    /// Restore the complete pre-stroke checkpoint, including topology and IDs.
    /// Cancellation emits no replay packet and never changes history stacks.
    pub fn cancel_stroke(&mut self, mesh: &mut ChunkedMesh) {
        self.brush_engine.cancel_stroke();
        let checkpoint = self.active.take().and_then(|state| state.checkpoint);
        self.roll_back(mesh, checkpoint);
    }

    pub fn history_status(&self) -> HistoryStatus {
        self.history.status()
    }
    pub fn history_notice(&self) -> Option<&str> {
        self.history_notice.as_deref()
    }

    /// Admit an explicitly supplied external edit as a fresh session baseline.
    ///
    /// Finish or cancel the active transaction first. This operation refuses
    /// active (including rejected) strokes and validates the complete mesh before
    /// releasing any history or cache state. It never changes geometry or emits
    /// replay packets. A failed reset leaves history and notices unchanged.
    pub fn reset_history(
        &mut self,
        mesh_id: u32,
        mesh: &mut ChunkedMesh,
        notice: Option<String>,
    ) -> Result<(), SafetyError> {
        if self.stroke_active() {
            return Err(SafetyError::Topology(
                "finish or cancel the active stroke before resetting history".into(),
            ));
        }
        validate_sculpt_surface(mesh)?;
        // External edits may leave derived bounds stale.
        for chunk in mesh.chunks.values_mut() {
            chunk.recalculate_bounds();
            chunk.mark_topology_changed();
        }
        mesh.recalculate_bounds();
        self.history.clear();
        self.history_owner = Some(mesh_id);
        self.history_notice = notice;
        self.validated = Some(mesh.clone());
        self.budget.update_current(mesh.total_vertex_count());
        Ok(())
    }

    pub fn stroke_active(&self) -> bool {
        self.active.is_some()
    }

    /// Active transactions are blocked: callers may explicitly cancel first.
    pub fn restore_history(
        &mut self,
        mesh: &mut ChunkedMesh,
        redo: bool,
    ) -> Result<bool, HistoryError<SafetyError>> {
        if self.stroke_active() {
            return Err(HistoryError::Validation(SafetyError::Topology(
                "finish or cancel the active stroke before history".into(),
            )));
        }
        let Some(owner) = self.history_owner else {
            return Ok(false);
        };
        let current = SculptSnapshot::capture(owner, mesh);
        let validated = &mut self.validated;
        let replace = |_: &SculptSnapshot, target: &SculptSnapshot| {
            // Validate the target afresh against the live mesh it must replace.
            validate_since(&target.mesh, validated.as_ref())?;
            replace_mesh(mesh, &target.mesh);
            *validated = Some(target.mesh.clone());
            Ok(())
        };
        let restored = if redo {
            self.history.redo_replace(&current, replace)?
        } else {
            self.history.undo_replace(&current, replace)?
        };
        if restored {
            // Preserve the current camera's budget policy while rebuilding count.
            self.budget.update_current(mesh.total_vertex_count());
            self.history_notice = None;
        }
        Ok(restored)
    }

    /// Check if a stroke is currently active.
    pub fn is_stroke_active(&self) -> bool {
        self.brush_engine.is_stroking()
    }
}

/// Move every sample toward its neighbors' mean, `passes` times.
fn smooth(region: &mut Region, mesh: &mut ChunkedMesh, passes: usize, step: f32) {
    if passes == 0 {
        return;
    }
    let neighbors = region.neighbors(mesh);
    for _ in 0..passes {
        let targets: Vec<_> = region
            .neighbor_means(mesh, &neighbors)
            .into_iter()
            .zip(&region.samples)
            .map(|(mean, s)| s.position + (mean - s.position) * (step * s.weight))
            .collect();
        region.write(mesh, &targets);
    }
}

fn count_moved(region: &Region, before: &[Vec3]) -> usize {
    region
        .samples
        .iter()
        .zip(before)
        .filter(|(sample, before)| sample.position != **before)
        .count()
}

/// Install a snapshot, requesting uploads only for chunks that differ from the
/// live ones.
fn replace_mesh(live: &mut ChunkedMesh, target: &ChunkedMesh) {
    let mut next = target.clone();
    for (id, chunk) in &mut next.chunks {
        match live.chunks.remove(id) {
            // Keep the live flags: the snapshot's date from when it was taken.
            Some(current) if current.shares_data_with(chunk) => *chunk = current,
            _ => chunk.mark_topology_changed(),
        }
    }
    *live = next;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_pipeline_config_default() {
        let config = PipelineConfig::default();
        // Tessellation now enabled by default with comprehensive safety checks
        assert!(config.tessellation_enabled);
        assert!(config.rebalance_after_stroke);
        assert_eq!(config.tessellation_config.target_pixels, 6.0);
        assert_eq!(config.chunk_config.target_faces, 1500);
        // Edge collapse is enabled with safety checks
        assert!(config.tessellation_config.collapse_enabled);
    }

    #[test]
    fn test_pipeline_creation() {
        let preset = BrushPreset::default();
        let pipeline = SculptingPipeline::new(preset);
        assert!(!pipeline.is_stroke_active());
    }

    #[test]
    fn test_dab_process_result_default() {
        let result = DabProcessResult::default();
        assert_eq!(result.vertices_modified, 0);
        assert!(result.chunks_affected.is_empty());
        assert!(result.tessellation.is_none());
    }

    #[test]
    fn test_stroke_end_result_default() {
        let result = StrokeEndResult::default();
        assert!(result.packets.is_empty());
        assert_eq!(result.chunks_split, 0);
        assert_eq!(result.chunks_merged, 0);
    }

    #[test]
    fn test_pipeline_stroke_lifecycle() {
        let preset = BrushPreset::default();
        let mut pipeline = SculptingPipeline::new(preset);

        assert!(!pipeline.is_stroke_active());

        // Begin stroke
        let input = BrushInput {
            position: Vec3::new(0.0, 0.0, 0.0),
            normal: Vec3::Y,
            pressure: 1.0,
            timestamp_ms: 0,
        };
        let stroke_id = pipeline.begin_stroke(1, input);
        assert!(stroke_id == 0);
        assert!(pipeline.is_stroke_active());

        // Cancel stroke
        pipeline.cancel_stroke(&mut ChunkedMesh::new());
        assert!(!pipeline.is_stroke_active());
    }

    #[test]
    fn test_pipeline_brush_preset_change() {
        let preset = BrushPreset::push();
        let mut pipeline = SculptingPipeline::new(preset);

        assert_eq!(pipeline.brush_preset().name, "Push");

        // Change to smooth brush
        pipeline.set_brush_preset(BrushPreset::smooth());
        assert_eq!(pipeline.brush_preset().name, "Smooth");
    }

    #[test]
    fn test_pipeline_with_custom_config() {
        let preset = BrushPreset::default();
        let config = PipelineConfig {
            tessellation_enabled: false,
            rebalance_after_stroke: false,
            ..Default::default()
        };

        let pipeline = SculptingPipeline::with_config(preset, config);
        assert!(!pipeline.config.tessellation_enabled);
        assert!(!pipeline.config.rebalance_after_stroke);
    }

    #[test]
    fn test_rebalance_chunks_empty_mesh() {
        let mut chunked_mesh = ChunkedMesh::new();
        // Rebalancing an empty mesh should not panic
        crate::rebalance_chunks(&mut chunked_mesh);
        assert_eq!(chunked_mesh.chunk_count(), 0);
    }
}

#[cfg(all(test, feature = "bevy"))]
mod native_history_tests {
    use super::*;
    use crate::{PartitionConfig, TessellationMode, partition_mesh};
    use bevy::prelude::{Meshable, Sphere};
    use painting::half_edge::{HalfEdgeMesh, VertexId};

    fn fixture() -> (ChunkedMesh, SculptingPipeline) {
        let source = Sphere::new(1.).mesh().uv(16, 8);
        let imported = HalfEdgeMesh::from_bevy_mesh_welded(&source).unwrap();
        let mesh = partition_mesh(
            &imported,
            &PartitionConfig {
                target_faces: 1000,
                min_faces: 1,
                max_faces: 2000,
            },
        );
        let preset = BrushPreset {
            radius: 0.75,
            strength: 0.015,
            spacing: 0.,
            autosmooth: 0.,
            ..BrushPreset::push()
        };
        let config = PipelineConfig {
            tessellation_config: TessellationConfig {
                mode: TessellationMode::BudgetCurvature,
                max_splits_per_pass: 8,
                max_tessellation_iterations: 1,
                curvature_split_threshold: 0.01,
                ..Default::default()
            },
            rebalance_after_stroke: false,
            ..Default::default()
        };
        let mut pipeline = SculptingPipeline::with_config(preset, config);
        pipeline.update_budget_from_coverage(1000);
        (mesh, pipeline)
    }
    fn input(x: f32) -> BrushInput {
        BrushInput {
            position: Vec3::new(x, 0., 1.),
            normal: Vec3::Z,
            pressure: 1.,
            timestamp_ms: 1,
        }
    }
    fn stroke(p: &mut SculptingPipeline, mesh: &mut ChunkedMesh) {
        p.begin_stroke(7, input(0.));
        assert!(p.process_input(input(0.01), mesh).rejected.is_none());
        assert!(p.end_stroke(mesh).rejected.is_none());
    }
    #[test]
    fn native_cancel_restores_complete_checkpoint() {
        let (mut mesh, mut pipeline) = fixture();
        let before = mesh.clone();
        assert_eq!(mesh.total_face_count(), 224);
        pipeline.begin_stroke(7, input(0.));
        let result = pipeline.process_input(input(0.01), &mut mesh);
        assert!(result.rejected.is_none(), "{:?}", result.rejected);
        // Eight splits, each adding two faces to a closed surface.
        assert_eq!(result.tessellation.unwrap().edges_split, 8);
        assert_eq!(
            mesh.total_face_count(),
            240 - 2 * result.tessellation.unwrap().edges_collapsed
        );
        pipeline.cancel_stroke(&mut mesh);
        assert_eq!(mesh.total_face_count(), 224);
        assert!(mesh.same_authoritative_state(&before));
        assert_eq!(pipeline.history_status().undo_strokes, 0);
        assert!(pipeline.end_stroke(&mut mesh).packets.is_empty());
        assert!(mesh.chunks.values().all(|c| c.dirty && c.topology_changed));
    }
    #[test]
    fn native_history_roundtrip_preserves_exact_geometry_uvs_and_counters() {
        let (mut mesh, mut pipeline) = fixture();
        let before = mesh.clone();
        stroke(&mut pipeline, &mut mesh);
        let after = mesh.clone();
        assert!(!before.same_authoritative_state(&after));
        assert_eq!(pipeline.history_status().undo_strokes, 1);
        assert!(pipeline.restore_history(&mut mesh, false).unwrap());
        assert!(before.same_authoritative_state(&mesh));
        assert!(pipeline.restore_history(&mut mesh, true).unwrap());
        assert!(after.same_authoritative_state(&mesh));
        assert!(pipeline.end_stroke(&mut mesh).packets.is_empty());
    }
    #[test]
    fn native_history_refuses_active_transaction_and_external_counter_edit() {
        let (mut mesh, mut pipeline) = fixture();
        stroke(&mut pipeline, &mut mesh);
        pipeline.begin_stroke(7, input(0.));
        assert!(pipeline.restore_history(&mut mesh, false).is_err());
        pipeline.cancel_stroke(&mut mesh);
        mesh.next_original_vertex_id += 1;
        let edited = mesh.clone();
        let status = pipeline.history_status();
        assert!(pipeline.restore_history(&mut mesh, false).is_err());
        assert!(edited.same_authoritative_state(&mesh));
        assert_eq!(status, pipeline.history_status());
    }
    #[test]
    fn native_history_reset_admits_valid_external_baseline_without_replay() {
        let (mut mesh, mut pipeline) = fixture();
        stroke(&mut pipeline, &mut mesh);
        assert!(pipeline.restore_history(&mut mesh, false).unwrap());
        assert_eq!(pipeline.history_status().redo_strokes, 1);
        mesh.next_original_vertex_id += 1;
        let external = mesh.clone();
        pipeline
            .reset_history(
                7,
                &mut mesh,
                Some("External edit: local history cleared.".into()),
            )
            .unwrap();
        assert!(mesh.same_authoritative_state(&external));
        assert_eq!(pipeline.history_status().undo_strokes, 0);
        assert_eq!(pipeline.history_status().redo_strokes, 0);
        assert_eq!(pipeline.history_status().retained_snapshot_bytes, 0);
        assert_eq!(
            pipeline.history_notice(),
            Some("External edit: local history cleared.")
        );
        assert!(pipeline.end_stroke(&mut mesh).packets.is_empty());
        assert!(!pipeline.restore_history(&mut mesh, false).unwrap());
        stroke(&mut pipeline, &mut mesh);
        assert_eq!(pipeline.history_status().undo_strokes, 1);
        assert!(pipeline.restore_history(&mut mesh, false).unwrap());
        assert!(mesh.same_authoritative_state(&external));
    }
    #[test]
    fn native_history_reset_refuses_active_and_invalid_mesh_atomically() {
        let (mut mesh, mut pipeline) = fixture();
        stroke(&mut pipeline, &mut mesh);
        let status = pipeline.history_status();
        let before = mesh.clone();
        pipeline.begin_stroke(7, input(0.));
        pipeline.history_notice = Some("existing notice".into());
        assert!(pipeline.reset_history(7, &mut mesh, None).is_err());
        assert!(pipeline.stroke_active());
        assert_eq!(pipeline.history_status(), status);
        assert_eq!(pipeline.history_notice(), Some("existing notice"));
        assert!(mesh.same_authoritative_state(&before));
        pipeline.cancel_stroke(&mut mesh);
        let mut invalid = mesh.clone();
        invalid.next_original_vertex_id = 0;
        assert!(pipeline.reset_history(7, &mut invalid, None).is_err());
        assert_eq!(pipeline.history_status(), status);
        let mut invalid = mesh.clone();
        invalid
            .chunks
            .values_mut()
            .next()
            .unwrap()
            .mesh
            .vertex_mut(painting::half_edge::VertexId(0))
            .unwrap()
            .position
            .x = f32::NAN;
        assert!(pipeline.reset_history(7, &mut invalid, None).is_err());
        assert_eq!(pipeline.history_status(), status);
        assert_eq!(pipeline.history_notice(), Some("existing notice"));
        assert!(pipeline.restore_history(&mut mesh, false).unwrap());
    }
    #[test]
    fn native_history_reset_rebuilds_stale_bounds_after_external_translation() {
        let (mut mesh, mut pipeline) = fixture();
        stroke(&mut pipeline, &mut mesh);
        for chunk in mesh.chunks.values_mut() {
            for index in 0..chunk.mesh.vertices().len() {
                if let Some(vertex) = chunk
                    .mesh
                    .vertex_mut(painting::half_edge::VertexId(index as u32))
                {
                    vertex.position += Vec3::X * 10.;
                }
            }
        }
        let external = mesh.clone();
        pipeline.reset_history(7, &mut mesh, None).unwrap();
        assert!(mesh.same_authoritative_state(&external));
        let mut dab = input(10.);
        pipeline.begin_stroke(7, dab);
        dab.position.x += 0.01;
        let result = pipeline.process_input(dab, &mut mesh);
        assert!(result.rejected.is_none(), "{:?}", result.rejected);
        assert!(
            result.vertices_modified > 0,
            "translated mesh must be discoverable"
        );
        let end = pipeline.end_stroke(&mut mesh);
        assert!(end.rejected.is_none(), "{:?}", end.rejected);
        assert!(!end.packets.is_empty());
        assert_eq!(pipeline.history_status().undo_strokes, 1);
        assert!(pipeline.restore_history(&mut mesh, false).unwrap());
        assert!(mesh.same_authoritative_state(&external));
    }
    #[test]
    fn native_history_reset_does_not_admit_a_conflicting_stroke() {
        let (mut mesh, mut pipeline) = fixture();
        stroke(&mut pipeline, &mut mesh);
        mesh.next_original_vertex_id += 1;
        let external = mesh.clone();
        pipeline.begin_stroke(7, input(0.));
        assert!(
            pipeline
                .process_input(input(0.01), &mut mesh)
                .rejected
                .is_some()
        );
        assert!(pipeline.reset_history(7, &mut mesh, None).is_err());
        let end = pipeline.end_stroke(&mut mesh);
        assert!(end.rejected.is_some());
        assert!(end.packets.is_empty());
        assert!(mesh.same_authoritative_state(&external));
        assert_eq!(pipeline.history_status().undo_strokes, 1);
        pipeline.reset_history(7, &mut mesh, None).unwrap();
        stroke(&mut pipeline, &mut mesh);
        assert!(pipeline.restore_history(&mut mesh, false).unwrap());
        assert!(mesh.same_authoritative_state(&external));
    }
    #[test]
    fn native_history_revalidates_invalid_target_without_partial_swap() {
        let (mut mesh, mut pipeline) = fixture();
        let after = SculptSnapshot::capture(7, &mesh);
        let mut invalid = after.clone();
        invalid.mesh.next_original_vertex_id = 0;
        // Simulate old persisted provenance: current validation must reject it.
        pipeline
            .history
            .record_accepted(invalid, after, |_| Ok::<_, SafetyError>(()))
            .unwrap();
        pipeline.history_owner = Some(7);
        let before = mesh.clone();
        let status = pipeline.history_status();
        assert!(pipeline.restore_history(&mut mesh, false).is_err());
        assert!(before.same_authoritative_state(&mesh));
        assert_eq!(status, pipeline.history_status());
    }
    #[test]
    fn a_non_finite_snapshot_is_refused_and_self_contact_is_not() {
        for (position, valid) in [(Vec3::splat(-3.), true), (Vec3::splat(f32::NAN), false)] {
            let (mut mesh, mut pipeline) = fixture();
            let after = SculptSnapshot::capture(7, &mesh);
            let mut target = after.clone();
            // Dragging one vertex through the whole sphere makes it self-intersect.
            let chunk = target.mesh.chunks.values_mut().next().unwrap();
            let vertex = VertexId(40);
            assert!(chunk.mesh.vertex(vertex).unwrap().position.x > -3.);
            chunk.mesh.set_vertex_position(vertex, position);
            pipeline
                .history
                .record_accepted(target.clone(), after.clone(), |_| Ok::<_, SafetyError>(()))
                .unwrap();
            pipeline.history_owner = Some(7);
            let restored = pipeline.restore_history(&mut mesh, false);
            if valid {
                assert!(restored.unwrap());
                assert!(mesh.same_authoritative_state(&target.mesh));
            } else {
                assert_eq!(
                    restored,
                    Err(HistoryError::Validation(SafetyError::NonFinite))
                );
                assert!(mesh.same_authoritative_state(&after.mesh));
                assert_eq!(pipeline.history_status().undo_strokes, 1);
            }
        }
    }

    #[test]
    fn native_grab_moves_once_and_stationary_frames_do_not_amplify_drag() {
        let (mut mesh, mut pipeline) = fixture();
        pipeline.config.tessellation_enabled = false;
        pipeline.set_brush_preset(BrushPreset {
            radius: 0.75,
            strength: 0.4,
            ..BrushPreset::grab()
        });
        let before = mesh.clone();
        pipeline.begin_stroke(7, input(0.));
        assert!(
            pipeline
                .process_input(input(0.02), &mut mesh)
                .rejected
                .is_none()
        );
        let moved = mesh.clone();
        assert!(!before.same_authoritative_state(&moved));
        for _ in 0..20 {
            assert!(
                pipeline
                    .process_input(input(0.02), &mut mesh)
                    .rejected
                    .is_none()
            );
        }
        assert!(
            moved.same_authoritative_state(&mesh),
            "holding Grab still must not reapply cumulative displacement"
        );
        assert!(pipeline.end_stroke(&mut mesh).rejected.is_none());
    }
    #[test]
    fn native_accepted_branch_clears_redo_after_real_undo() {
        let (mut mesh, mut pipeline) = fixture();
        let baseline = mesh.clone();
        stroke(&mut pipeline, &mut mesh);
        pipeline.restore_history(&mut mesh, false).unwrap();
        assert_eq!(pipeline.history_status().redo_strokes, 1);
        pipeline.brush_engine.preset.strength = 0.01;
        stroke(&mut pipeline, &mut mesh);
        assert_eq!(pipeline.history_status().undo_strokes, 1);
        assert_eq!(pipeline.history_status().redo_strokes, 0);
        assert!(!pipeline.restore_history(&mut mesh, true).unwrap());
        pipeline.restore_history(&mut mesh, false).unwrap();
        assert!(mesh.same_authoritative_state(&baseline));
    }

    #[test]
    fn native_over_budget_history_reports_unavailability_without_losing_geometry() {
        let (mut mesh, mut pipeline) = fixture();
        let baseline = mesh.clone();
        pipeline.history = SculptHistory::new(crate::history::HistoryLimits {
            max_strokes: 0,
            max_snapshot_bytes: 0,
        });
        stroke(&mut pipeline, &mut mesh);
        assert!(!mesh.same_authoritative_state(&baseline));
        assert_eq!(pipeline.history_status().undo_strokes, 0);
        assert!(
            pipeline
                .history_notice()
                .unwrap()
                .contains("cannot be undone")
        );
    }

    #[test]
    fn an_earlier_validation_does_not_admit_changed_counters() {
        let (mut mesh, mut pipeline) = fixture();
        pipeline.config.tessellation_enabled = false;
        let before = mesh.clone();
        pipeline.begin_stroke(7, input(0.));
        assert!(
            pipeline
                .process_input(input(0.), &mut mesh)
                .rejected
                .is_none()
        );
        mesh.next_original_vertex_id = 0;
        let end = pipeline.end_stroke(&mut mesh);
        assert!(end.rejected.is_some());
        assert!(end.packets.is_empty());
        assert!(mesh.same_authoritative_state(&before));
        assert_eq!(pipeline.history_status().undo_strokes, 0);
    }

    #[test]
    fn native_noop_keeps_redo_branch() {
        let (mut mesh, mut pipeline) = fixture();
        stroke(&mut pipeline, &mut mesh);
        pipeline.restore_history(&mut mesh, false).unwrap();
        let status = pipeline.history_status();
        pipeline.begin_stroke(7, input(0.));
        assert!(pipeline.end_stroke(&mut mesh).packets.is_empty());
        assert_eq!(status, pipeline.history_status());
    }

    /// A finely divided flat sheet in the XY plane, facing +Z, in many chunks.
    fn sheet(scale: f32) -> ChunkedMesh {
        use bevy::prelude::{Mesh, Plane3d, Vec2};
        let source: Mesh = Plane3d::new(Vec3::Z, Vec2::splat(scale))
            .mesh()
            .subdivisions(60)
            .into();
        partition_mesh(
            &HalfEdgeMesh::from_bevy_mesh_welded(&source).unwrap(),
            &PartitionConfig {
                target_faces: 300,
                min_faces: 100,
                max_faces: 600,
            },
        )
    }
    fn plain(preset: BrushPreset) -> SculptingPipeline {
        SculptingPipeline::with_config(
            preset,
            PipelineConfig {
                tessellation_enabled: false,
                ..Default::default()
            },
        )
    }
    fn at(position: Vec3) -> BrushInput {
        BrushInput {
            position,
            normal: Vec3::Z,
            pressure: 1.,
            timestamp_ms: 0,
        }
    }
    fn height(mesh: &ChunkedMesh) -> f32 {
        mesh.chunks
            .values()
            .flat_map(|c| c.mesh.vertices())
            .map(|v| v.position.z)
            .fold(0., |a, b| if b.abs() > f32::abs(a) { b } else { a })
    }

    #[test]
    fn a_click_applies_exactly_one_dab_and_is_undoable() {
        let mut mesh = sheet(1.);
        let mut pipeline = plain(BrushPreset::push());
        pipeline.begin_stroke(1, at(Vec3::ZERO));
        assert!(
            pipeline
                .process_input(at(Vec3::ZERO), &mut mesh)
                .vertices_modified
                > 0
        );
        let once = height(&mesh);
        assert!(once > 0.);
        // Holding still does not build up.
        assert_eq!(
            pipeline
                .process_input(at(Vec3::ZERO), &mut mesh)
                .vertices_modified,
            0
        );
        let end = pipeline.end_stroke(&mut mesh);
        assert_eq!(end.packets.iter().map(|p| p.dabs.len()).sum::<usize>(), 1);
        assert!(pipeline.restore_history(&mut mesh, false).unwrap());
        assert_eq!(height(&mesh), 0.);
    }

    #[test]
    fn stroke_height_scales_with_the_brush_and_ignores_spacing_and_input_rate() {
        let stroke = |scale: f32, spacing: f32, inputs: usize| {
            let mut mesh = sheet(scale);
            let mut pipeline = plain(BrushPreset {
                radius: 0.3 * scale,
                strength: 1.,
                spacing,
                ..BrushPreset::push()
            });
            let point = |t: f32| at(Vec3::X * scale * (t - 0.5));
            pipeline.begin_stroke(1, point(0.));
            for i in 0..=inputs {
                pipeline.process_input(point(i as f32 / inputs as f32), &mut mesh);
            }
            assert!(pipeline.end_stroke(&mut mesh).rejected.is_none());
            height(&mesh) / scale
        };
        let reference = stroke(1., 0.25, 10);
        // Full strength is strong but stays well below the brush size.
        assert!((0.05..0.3).contains(&reference), "{reference}");
        for (scale, spacing, inputs) in [
            (1., 0.05, 10),
            (1., 0.25, 200),
            (0.001, 0.25, 10),
            (1000., 0.25, 10),
        ] {
            let other = stroke(scale, spacing, inputs);
            assert!(
                (other / reference - 1.).abs() < 0.12,
                "scale {scale} spacing {spacing} inputs {inputs}: {other} vs {reference}"
            );
        }
    }

    #[test]
    fn a_strong_inflate_stroke_stays_smooth() {
        let source = Sphere::new(1.).mesh().uv(48, 24);
        let mut mesh = partition_mesh(
            &HalfEdgeMesh::from_bevy_mesh_welded(&source).unwrap(),
            &PartitionConfig::default(),
        );
        let mut pipeline = SculptingPipeline::new(BrushPreset {
            radius: 0.5,
            strength: 0.5,
            ..BrushPreset::inflate()
        });
        pipeline.update_screen_config(ScreenSpaceConfig::new(
            glam::Mat4::from_scale(Vec3::new(1.2, 1.2, 0.)),
            1000.,
            1000.,
        ));
        for step in 0..=20 {
            let angle = step as f32 * 0.04;
            let outward = Vec3::new(angle.sin(), 0., angle.cos());
            let hit = mesh.raycast(outward * 4., -outward).unwrap();
            let input = BrushInput {
                normal: hit.normal,
                ..at(hit.position)
            };
            if step == 0 {
                pipeline.begin_stroke(1, input);
            }
            pipeline.process_input(input, &mut mesh);
        }
        assert!(pipeline.end_stroke(&mut mesh).rejected.is_none());
        let farthest = |mesh: &ChunkedMesh| {
            mesh.chunks
                .values()
                .flat_map(|chunk| chunk.mesh.vertices())
                .map(|vertex| vertex.position.length())
                .fold(0., f32::max)
        };
        assert!(farthest(&mesh) > 1.1, "{}", farthest(&mesh));
        // A gentle bulge has no face turned toward the center of the sphere.
        let (mut inward, mut total) = (0, 0);
        for chunk in mesh.chunks.values() {
            for face in chunk.mesh.faces() {
                let corners = chunk.mesh.get_face_vertices(face.id);
                let [a, b, c] = [0, 1, 2].map(|i| chunk.mesh.vertex(corners[i]).unwrap().position);
                inward += usize::from((b - a).cross(c - a).dot(a + b + c) < 0.);
                total += 1;
            }
        }
        assert!(inward * 5000 < total, "{inward} of {total}");
    }

    #[test]
    fn modifiers_apply_to_one_stroke_and_keep_the_preset() {
        let mut mesh = sheet(1.);
        let mut pipeline = plain(BrushPreset::push());
        let mut stroke = |modifiers: StrokeModifiers, mesh: &mut ChunkedMesh| {
            pipeline.begin_stroke_with(1, at(Vec3::ZERO), modifiers);
            let tool = pipeline.stroke_tool();
            pipeline.process_input(at(Vec3::ZERO), mesh);
            let end = pipeline.end_stroke(mesh);
            assert_eq!(pipeline.stroke_tool(), DeformationType::Push);
            assert_eq!(
                pipeline.brush_preset().deformation_type,
                DeformationType::Push
            );
            assert_eq!(end.packets[0].header.deformation_type, tool);
            (tool, end.packets[0].header.flags)
        };
        let invert = StrokeModifiers {
            invert: true,
            smooth: false,
        };
        assert_eq!(
            stroke(invert, &mut mesh),
            (DeformationType::Push, crate::STROKE_FLAG_INVERTED)
        );
        let carved = height(&mesh);
        assert!(carved < 0.);
        let smooth = StrokeModifiers {
            invert: false,
            smooth: true,
        };
        assert_eq!(stroke(smooth, &mut mesh), (DeformationType::Smooth, 0));
        assert!(height(&mesh) > carved && height(&mesh) < 0.);
        stroke(StrokeModifiers::default(), &mut mesh);
        assert!(height(&mesh) > carved);
    }

    #[test]
    fn grab_follows_the_cursor_off_the_surface_and_back() {
        let mut mesh = sheet(1.);
        let original = mesh.clone();
        // Spacing must not make the surface lag behind the cursor.
        let mut pipeline = plain(BrushPreset {
            spacing: 0.25,
            ..BrushPreset::grab()
        });
        pipeline.begin_stroke(1, at(Vec3::ZERO));
        for target in [Vec3::new(0.1, 0., 0.3), Vec3::new(0., 0.2, 0.9)] {
            pipeline.process_input(at(target), &mut mesh);
            let top = mesh
                .chunks
                .values()
                .flat_map(|c| c.mesh.vertices())
                .map(|v| v.position)
                .max_by(|a, b| a.z.total_cmp(&b.z))
                .unwrap();
            assert!((top.z - target.z).abs() < 1e-5, "{top}");
        }
        // Returning to the press undoes the drag exactly: nothing accumulated.
        pipeline.process_input(at(Vec3::ZERO), &mut mesh);
        for (id, chunk) in &mesh.chunks {
            for (a, b) in chunk
                .mesh
                .vertices()
                .iter()
                .zip(original.chunks[id].mesh.vertices())
            {
                assert_eq!(a.position, b.position);
            }
        }
        pipeline.end_stroke(&mut mesh);
    }

    #[test]
    fn a_dab_copies_and_records_only_the_chunks_under_the_brush() {
        let mut mesh = sheet(1.);
        let before = mesh.clone();
        let mut pipeline = plain(BrushPreset {
            radius: 0.05,
            ..BrushPreset::push()
        });
        pipeline.config.rebalance_after_stroke = false;
        pipeline.begin_stroke(1, at(Vec3::new(0.31, 0.27, 0.)));
        let result = pipeline.process_input(at(Vec3::new(0.31, 0.27, 0.)), &mut mesh);
        assert!(result.vertices_modified > 0);
        assert!(pipeline.end_stroke(&mut mesh).rejected.is_none());
        let copied = mesh
            .chunks
            .iter()
            .filter(|(id, chunk)| !chunk.shares_data_with(&before.chunks[id]))
            .count();
        assert!(copied >= 1 && copied * 3 < mesh.chunk_count(), "{copied}");
        assert!(
            pipeline.history_status().retained_snapshot_bytes < mesh.retained_bytes(),
            "history must not retain two whole meshes"
        );
    }

    #[test]
    fn a_coarse_model_gains_detail_under_the_first_dab() {
        use bevy::prelude::{Cuboid, Mesh};
        let source: Mesh = Cuboid::new(1., 1., 1.).into();
        let mut mesh = partition_mesh(
            &HalfEdgeMesh::from_bevy_mesh_welded(&source).unwrap(),
            &PartitionConfig::default(),
        );
        let mut pipeline = SculptingPipeline::new(BrushPreset {
            radius: 0.2,
            ..BrushPreset::push()
        });
        let press = at(Vec3::new(0.1, 0.05, 0.5));
        pipeline.begin_stroke(1, press);
        let result = pipeline.process_input(press, &mut mesh);
        assert!(result.tessellation.unwrap().edges_split > 500);
        assert!(result.vertices_modified > 200);
        assert!(height(&mesh) > 0.505);
        let end = pipeline.end_stroke(&mut mesh);
        assert!(end.rejected.is_none());
        assert!(
            mesh.chunks
                .values()
                .all(|c| c.face_count() <= mesh.config.max_faces)
        );
        assert!(pipeline.restore_history(&mut mesh, false).unwrap());
        assert_eq!(mesh.total_face_count(), 12);
    }
}
