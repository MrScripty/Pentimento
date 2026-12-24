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
use crate::chunking::{Aabb, ChunkId, ChunkedMesh, rebalance_touched};
use crate::deformation::{
    DabInfo, autosmooth_step, displace, drag, paint_mask, perpendicular, raise_layer, smooth_steps,
};
use crate::history::{HistoryError, HistorySnapshot, HistoryStatus, RecordOutcome, SculptHistory};
use crate::influence::{influence, reach};
use crate::normals::{Moved, refresh_normals};
use crate::region::{Neighbors, Region, Sample};
use crate::safety::{SafetyError, validate_sculpt_surface, validate_since};
use crate::tessellation::{ScreenSpaceConfig, TessellationStats, refine_region};
use crate::types::{DeformationType, SculptStrokePacket, TessellationConfig};
use glam::{BVec3, Vec3};
use rayon::prelude::*;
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
    /// Whether to keep chunks within the sizes of the mesh: oversized chunks split
    /// as soon as a dab grows them, undersized ones merge after the stroke.
    pub rebalance_after_stroke: bool,
}

impl Default for PipelineConfig {
    fn default() -> Self {
        Self {
            tessellation_enabled: true,
            tessellation_config: TessellationConfig::default(),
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

/// Step along the surface toward the neighbor mean after each Inflate dab. It
/// spreads the vertices over the growing surface, which would fold otherwise.
const INFLATE_RELAX: f32 = 0.5;
/// Part of the radius over which the direction of a stroke is averaged.
const HEADING_LENGTH: f32 = 0.5;
/// Cosine of the largest angle between a face and the surface around its corners
/// after swelling. Every edge folded by more than 120 degrees has a face beyond it;
/// the corners of a box do not.
const CRUMPLED: f32 = 0.5;
/// Most smoothing passes over crumpled places after one dab.
const UNFOLD_PASSES: usize = 8;
/// Distance from a mirror plane, in brush radii, up to which a vertex lies on it.
const ON_PLANE: f32 = 1e-4;
/// Angle of the Twist tool for a drag of one brush radius across the screen.
const TWIST_PER_RADIUS: f32 = std::f32::consts::FRAC_PI_2;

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
    /// Smooth the mask instead of painting it.
    smooth_mask: bool,
    /// The press has not produced its dab yet.
    pressed: bool,
    /// Taken by the first input, which is also the first to see the mesh.
    checkpoint: Option<Checkpoint>,
    rejected: Option<SafetyError>,
    /// Chunks modified or created during this stroke.
    touched: BTreeSet<ChunkId>,
    chunks_split: usize,
    last_dab: Option<Vec3>,
    /// Recent movement; older movement counts less.
    heading: Vec3,
    /// Length of the stroke up to the last dab.
    travelled: f32,
    /// The vertices picked up by an anchored tool.
    drag: Option<Drag>,
}

/// The area an anchored tool holds since the press.
#[derive(Debug)]
struct Drag {
    region: Region,
    on_planes: Vec<(u32, BVec3)>,
    origins: Vec<Vec3>,
    /// The press and its mirror images, with their influence on each sample.
    dabs: Vec<(DabInfo, Vec<f32>)>,
}

impl Drag {
    /// Where the held areas are now.
    fn spheres(&self) -> Vec<(Vec3, f32)> {
        let areas = self.dabs.iter();
        areas
            .filter_map(|(_, weights)| self.region.bounding_sphere(weights))
            .collect()
    }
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
            smooth_mask: modifiers.smooth
                && self.brush_engine.preset.deformation_type == DeformationType::Mask,
            pressed: false,
            checkpoint: None,
            rejected: None,
            touched: BTreeSet::new(),
            chunks_split: 0,
            last_dab: None,
            heading: Vec3::ZERO,
            travelled: 0.0,
            drag: None,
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
            if self.stroke_tool().is_anchored() {
                self.apply_drag(&dab, mesh, &mut result, &mut affected);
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
        // New triangles would have no place in the detail levels.
        if !self.config.tessellation_enabled || mesh.levels.is_some() {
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
        let mut moved = Moved::default();
        for &(id, vertex) in &refinement.edited {
            moved.add(mesh, id, [vertex]);
        }
        affected.extend(refresh_normals(mesh, moved));
        for id in &refinement.chunks {
            if let Some(chunk) = mesh.chunks.get_mut(id) {
                chunk.mark_topology_changed();
            }
        }
        affected.extend(&refinement.chunks);
        if self.config.rebalance_after_stroke {
            // Merging waits for the end of the stroke, which may still add detail.
            let rebalanced = rebalance_touched(mesh, 0, refinement.chunks);
            if let Some(state) = &mut self.active {
                state.chunks_split += rebalanced.splits;
            }
            affected.extend(rebalanced.created);
        }
    }

    /// Movement over the last part of the radius. The hand and the pixels of the
    /// screen make single steps wobble, and a square dab would turn with each.
    fn heading(&self, step: Vec3, radius: f32) -> Vec3 {
        let before = self.active.as_ref().map_or(Vec3::ZERO, |s| s.heading);
        let kept = (-step.length() / (HEADING_LENGTH * radius)).exp();
        match kept.is_finite() {
            true => before * kept + step,
            false => step,
        }
    }

    /// Describe a dab. A stroke that did not move yet has no direction.
    fn dab_info(&self, dab: &DabResult) -> DabInfo {
        let state = self.active.as_ref();
        let step = state
            .and_then(|state| state.last_dab)
            .map_or(Vec3::ZERO, |last| dab.position - last);
        DabInfo {
            position: dab.position,
            normal: dab.normal,
            radius: dab.radius,
            strength: dab.strength,
            spacing: self.brush_engine.stroke_preset().spacing,
            direction: self.heading(step, dab.radius).try_normalize(),
            step,
            travelled: state.map_or(0.0, |state| state.travelled),
            frame: [Vec3::ZERO; 2],
            invert: state.is_some_and(|state| state.invert),
        }
        .orient()
    }

    /// A dab and its mirror images across the symmetry axes.
    fn images(&self, dab: DabInfo) -> Vec<DabInfo> {
        let mirror = self.brush_engine.stroke_symmetry();
        (0..8)
            .filter(|image| (0..3).all(|axis| image >> axis & 1 == 0 || mirror[axis]))
            .map(|image| {
                let sign = |axis: usize| if image >> axis & 1 == 1 { -1.0 } else { 1.0 };
                dab.mirrored(Vec3::new(sign(0), sign(1), sign(2)))
            })
            .collect()
    }

    /// Samples on a mirror plane with the axes across which they must not move, so
    /// the middle of a symmetric model stays where it is.
    fn on_mirror_planes(&self, region: &Region, radius: f32) -> Vec<(u32, BVec3)> {
        let mirror = BVec3::from_array(self.brush_engine.stroke_symmetry());
        if !mirror.any() {
            return Vec::new();
        }
        let near = Vec3::splat(radius * ON_PLANE);
        let samples = region.samples.iter().enumerate();
        let on = samples.map(|(i, s)| (i as u32, s.position.abs().cmple(near) & mirror));
        on.filter(|(_, axes)| axes.any()).collect()
    }

    /// The vertices under the dabs, weighted by their strongest dab.
    fn gather(&self, mesh: &ChunkedMesh, dabs: &[DabInfo]) -> Region {
        let preset = self.brush_engine.stroke_preset();
        let masking = preset.deformation_type == DeformationType::Mask;
        let reach = reach(preset.deformation_type);
        let spheres: Vec<_> = dabs
            .iter()
            .map(|dab| (dab.position, dab.radius * reach))
            .collect();
        Region::gather(mesh, &spheres, |position, normal, mask| {
            let weights = dabs
                .iter()
                .map(|dab| influence(preset, dab, position, normal));
            weights.fold(0.0, f32::max) * if masking { 1.0 } else { 1.0 - mask }
        })
    }

    /// Influence of one of several dabs on every sample of their region.
    fn weigh(&self, dab: &DabInfo, samples: &[Sample]) -> Vec<f32> {
        let preset = self.brush_engine.stroke_preset();
        let samples = samples.par_iter().with_min_len(4096);
        let weigh = |s: &Sample| influence(preset, dab, s.position, s.normal) * (1.0 - s.mask);
        samples.map(weigh).collect()
    }

    /// Apply one dab of any tool that is not anchored.
    fn apply_dab(
        &mut self,
        dab: &DabResult,
        mesh: &mut ChunkedMesh,
        result: &mut DabProcessResult,
        affected: &mut BTreeSet<ChunkId>,
    ) {
        let mut info = self.dab_info(dab);
        let tool = self.stroke_tool();
        let heading = self.heading(info.step, info.radius);
        if let Some(state) = &mut self.active {
            state.last_dab = Some(dab.position);
            state.heading = heading;
            state.travelled += info.step.length();
            info.travelled = state.travelled;
        }
        let follows = matches!(tool, DeformationType::SnakeHook | DeformationType::Nudge);
        if follows {
            // Take the surface from where the brush was.
            info.position -= info.step;
        }
        // A dab without effect must not change the topology either.
        if !(info.radius > 0.0 && info.radius.is_finite() && info.strength > 0.0)
            || (follows && info.step == Vec3::ZERO)
        {
            return;
        }
        let dabs = self.images(info);
        if tool != DeformationType::Mask {
            for dab in &dabs {
                self.refine(mesh, dab.position, dab.radius, result, affected);
            }
        }
        let mut region = self.gather(mesh, &dabs);
        if region.is_empty() {
            return;
        }
        let on_planes = self.on_mirror_planes(&region, info.radius);
        if tool == DeformationType::Mask {
            self.apply_mask(&info, &mut region, mesh, result, affected);
            return;
        }
        let autosmooth = autosmooth_step(&info, self.brush_engine.stroke_preset().autosmooth);
        let by_ring = matches!(
            tool,
            DeformationType::Inflate | DeformationType::Blob | DeformationType::Smooth
        );
        let neighbors = (by_ring || autosmooth > 0.0).then(|| region.neighbors(mesh));
        let layer = tool == DeformationType::Layer;
        if layer {
            let raised = self.combine(&region, &dabs, |dab, samples| {
                Some(
                    raise_layer(dab, samples)
                        .into_iter()
                        .map(|(p, _)| p)
                        .collect(),
                )
            });
            let full = raise_layer(&info, &region.samples);
            region.place(&raised.unwrap_or_default());
            for (sample, (_, height)) in region.samples.iter_mut().zip(full) {
                sample.layer = height;
            }
        } else if let Some(targets) =
            self.combine(&region, &dabs, |dab, samples| displace(tool, dab, samples))
        {
            region.place(&targets);
        }
        if let Some(neighbors) = &neighbors {
            match tool {
                DeformationType::Smooth => {
                    let (passes, step) = smooth_steps(&info);
                    smooth(&mut region, neighbors, passes, step);
                }
                DeformationType::Inflate => {
                    relax(&mut region, neighbors, INFLATE_RELAX);
                }
                _ => {}
            }
            smooth(
                &mut region,
                neighbors,
                usize::from(autosmooth > 0.0),
                autosmooth,
            );
        }
        if let (DeformationType::Inflate | DeformationType::Blob, Some(neighbors)) =
            (tool, &neighbors)
        {
            unfold(&mut region, neighbors, mesh);
        }
        pin(&mut region, &on_planes);
        let (moved, chunks) = region.write(mesh);
        if layer {
            region.write_layers(mesh);
        }
        result.vertices_modified += moved;
        affected.extend(chunks);
    }

    /// Targets of all mirror images together.
    ///
    /// Every image sees the same surface. Where images overlap, the displacements
    /// are averaged by influence, so nothing moves twice, and a vertex on the
    /// mirror plane, which its images pull equally to both sides, stays on it.
    fn combine(
        &self,
        region: &Region,
        dabs: &[DabInfo],
        displace: impl Fn(&DabInfo, &[Sample]) -> Option<Vec<Vec3>>,
    ) -> Option<Vec<Vec3>> {
        let [first, rest @ ..] = dabs else {
            return None;
        };
        if rest.is_empty() {
            return displace(first, &region.samples);
        }
        let mut samples = region.samples.clone();
        let mut sums = vec![(Vec3::ZERO, 0.0f32); samples.len()];
        for dab in dabs {
            let weights = self.weigh(dab, &region.samples);
            for (sample, weight) in samples.iter_mut().zip(&weights) {
                sample.weight = *weight;
            }
            let targets = displace(dab, &samples)?;
            for (((sum, total), target), sample) in sums.iter_mut().zip(targets).zip(&samples) {
                *sum += (target - sample.position) * sample.weight;
                *total += sample.weight;
            }
        }
        let averages = region
            .samples
            .iter()
            .zip(sums)
            .map(|(sample, (sum, total))| {
                sample.position + if total > 0.0 { sum / total } else { Vec3::ZERO }
            });
        Some(averages.collect())
    }

    fn apply_mask(
        &self,
        dab: &DabInfo,
        region: &mut Region,
        mesh: &mut ChunkedMesh,
        result: &mut DabProcessResult,
        affected: &mut BTreeSet<ChunkId>,
    ) {
        if self.active.as_ref().is_some_and(|state| state.smooth_mask) {
            let neighbors = region.neighbors(mesh);
            let (passes, step) = smooth_steps(dab);
            for _ in 0..passes {
                let means = region.neighbor_masks(&neighbors);
                for (sample, mean) in region.samples.iter_mut().zip(means) {
                    sample.mask += (mean - sample.mask) * (step * sample.weight);
                }
            }
        } else {
            let samples = region.samples.par_iter_mut().with_min_len(4096);
            samples.for_each(|sample| sample.mask = paint_mask(dab, sample));
        }
        let (changed, chunks) = region.write_masks(mesh);
        result.vertices_modified += changed;
        affected.extend(chunks);
    }

    /// Move the area picked up at the press by the drag since the press.
    ///
    /// Every input sets positions from the originals, so the result depends only
    /// on where the cursor is, never on how many inputs led there.
    fn apply_drag(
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
        let step = dab.position - start.position;
        let mut held = match state.drag.take() {
            Some(held) => held,
            // Refining at a press which never moves would record an invisible edit.
            None if step == Vec3::ZERO => return,
            None => {
                let info = DabInfo {
                    position: start.position,
                    normal: start.normal.normalize_or(Vec3::Y),
                    ..self.dab_info(dab)
                };
                if !(info.radius > 0.0 && info.radius.is_finite() && info.strength > 0.0) {
                    return;
                }
                let dabs = self.images(info);
                for dab in &dabs {
                    self.refine(mesh, dab.position, dab.radius, result, affected);
                }
                let region = self.gather(mesh, &dabs);
                Drag {
                    on_planes: self.on_mirror_planes(&region, info.radius),
                    origins: region.samples.iter().map(|s| s.position).collect(),
                    dabs: dabs
                        .into_iter()
                        .map(|dab| (dab, self.weigh(&dab, &region.samples)))
                        .collect(),
                    region,
                }
            }
        };
        let tool = self.stroke_tool();
        let invert = self.active.as_ref().is_some_and(|state| state.invert);
        let turn = self.twist_angle(start.position, dab.position, held.dabs[0].0.radius);
        let dabs = self.images(DabInfo {
            step: if invert { -step } else { step },
            ..held.dabs[0].0
        });
        for ((held, _), dab) in held.dabs.iter_mut().zip(dabs) {
            held.step = dab.step;
        }
        let dabs = &held.dabs;
        let targets: Vec<_> = held
            .origins
            .par_iter()
            .enumerate()
            .with_min_len(4096)
            .map(|(i, &origin)| {
                let (mut sum, mut total) = (Vec3::ZERO, 0.0);
                for (image, (dab, weights)) in dabs.iter().enumerate() {
                    // A mirror image turns the other way.
                    let mirrored = self.image_is_mirrored(image) != invert;
                    let turn = if mirrored { -turn } else { turn };
                    let weight = weights[i];
                    sum += (drag(tool, dab, origin, weight, turn) - origin) * weight;
                    total += weight;
                }
                origin + if total > 0.0 { sum / total } else { Vec3::ZERO }
            })
            .collect();
        held.region.place(&targets);
        let autosmooth = autosmooth_step(
            &held.dabs[0].0,
            self.brush_engine.stroke_preset().autosmooth,
        );
        if autosmooth > 0.0 {
            let neighbors = held.region.neighbors(mesh);
            smooth(&mut held.region, &neighbors, 1, autosmooth);
        }
        pin(&mut held.region, &held.on_planes);
        let (moved, chunks) = held.region.write(mesh);
        result.vertices_modified += moved;
        affected.extend(chunks);
        if let Some(state) = &mut self.active {
            state.drag = Some(held);
        }
    }

    /// Whether one of [`Self::images`] is mirrored an odd number of times.
    fn image_is_mirrored(&self, index: usize) -> bool {
        let axes = self
            .brush_engine
            .stroke_symmetry()
            .iter()
            .filter(|on| **on)
            .count();
        debug_assert!(index < 1 << axes);
        index.count_ones() % 2 == 1
    }

    /// Turn for a drag across the screen: to the right is clockwise.
    fn twist_angle(&self, from: Vec3, to: Vec3, radius: f32) -> f32 {
        let across = |position| self.screen_config.project_to_screen(position).map(|p| p.0);
        let scale = self.screen_config.pixels_per_unit(from);
        match (across(from), across(to), scale) {
            (Some(from), Some(to), Some(scale)) if scale > 0.0 => {
                -(to - from) / (scale * radius) * TWIST_PER_RADIUS
            }
            _ => 0.0,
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
        let held = self.active.as_mut().and_then(|state| state.drag.take());
        for (center, radius) in held.as_ref().map(Drag::spheres).unwrap_or_default() {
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
        // The heights of the Layer tool belong to one stroke.
        for id in &touched {
            if let Some(chunk) = mesh.chunks.get_mut(id)
                && !chunk.mesh.layer.is_empty()
            {
                chunk.mesh.layer = Vec::new();
            }
        }
        if self.config.rebalance_after_stroke {
            let min_faces = mesh.config.min_faces;
            let rebalanced = rebalance_touched(mesh, min_faces, touched.iter().copied());
            state.chunks_split += rebalanced.splits;
            merges = rebalanced.merges;
        }
        // Dabs only grow bounds; tighten them once per stroke.
        for id in touched {
            if let Some(chunk) = mesh.chunks.get_mut(&id) {
                let bounds = Aabb::around(chunk.mesh.positions());
                if bounds != chunk.bounds {
                    chunk.bounds = bounds;
                }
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
            state.drag = None;
            state.rejected = Some(error.clone());
        }
        self.roll_back(mesh, checkpoint);
        let chunks_affected = mesh.chunks.keys().copied().collect();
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
        if self.is_stroke_active() {
            return Err(SafetyError::Topology(
                "finish or cancel the active stroke before resetting history".into(),
            ));
        }
        validate_sculpt_surface(mesh)?;
        // External edits may leave derived bounds stale.
        for chunk in mesh.chunks.values_mut() {
            let bounds = Aabb::around(chunk.mesh.positions());
            if bounds != chunk.bounds {
                chunk.bounds = bounds;
            }
        }
        mesh.recalculate_bounds();
        self.start_history(mesh_id, mesh, notice);
        Ok(())
    }

    /// Begin a session on a surface that was validated before, such as one that a
    /// pipeline released or that was just read from a file.
    pub fn start_history(&mut self, mesh_id: u32, mesh: &mut ChunkedMesh, notice: Option<String>) {
        for chunk in mesh.chunks.values_mut() {
            chunk.mark_topology_changed();
        }
        self.history.clear();
        self.history_owner = Some(mesh_id);
        self.history_notice = notice;
        self.validated = Some(mesh.clone());
        self.budget.update_current(mesh.total_vertex_count());
    }

    /// Install the result of an [`crate::Operation`] on the current surface as one
    /// undo step. The result shares every chunk that did not change.
    pub fn install(
        &mut self,
        mesh: &mut ChunkedMesh,
        result: ChunkedMesh,
    ) -> Result<(), SafetyError> {
        let refuse = |reason: &str| Err(SafetyError::Topology(reason.into()));
        if self.is_stroke_active() {
            return refuse("finish or cancel the active stroke first");
        }
        let Some(owner) = self.history_owner else {
            return refuse("no sculpt session");
        };
        let before = SculptSnapshot::capture(owner, mesh);
        if self.history.check_current::<SafetyError>(&before).is_err() {
            return refuse("history baseline changed outside the sculpt transaction");
        }
        validate_since(&result, self.validated.as_ref())?;
        let after = SculptSnapshot::capture(owner, &result);
        let collapsed = mesh.level_count() > 1 && result.level_count() == 1;
        self.history_notice = None;
        match self
            .history
            .record_accepted(before, after, |_| Ok::<_, SafetyError>(()))
        {
            Ok(RecordOutcome::NoChange) => return Ok(()),
            Ok(RecordOutcome::AcceptedWithoutUndo { .. }) => {
                self.history_notice = Some(
                    "This operation exceeds the local history limit and cannot be undone.".into(),
                );
            }
            Ok(RecordOutcome::Recorded { .. }) => {
                if collapsed {
                    let notice = "The levels of this object were removed. Undo brings them back.";
                    self.history_notice = Some(notice.into());
                }
            }
            Err(error) => return refuse(&format!("history acceptance failed: {error:?}")),
        }
        replace_mesh(mesh, &result);
        self.validated = Some(result);
        self.budget.update_current(mesh.total_vertex_count());
        Ok(())
    }

    /// The history step which only shows this detail level, as a value for `redo` of
    /// [`Self::restore_history`]. Going back and forth between levels without a change
    /// can use it, so that it does not fill the history with copies of the surface.
    pub fn step_to_level(&self, mesh: &ChunkedMesh, level: usize) -> Option<bool> {
        let shows = |state: Option<&SculptSnapshot>| {
            state.is_some_and(|state| {
                state.mesh.level_count() == mesh.level_count() && state.mesh.level() == level
            })
        };
        if level == mesh.level() {
            return None;
        }
        // One step changes the number of levels, the shown one or the surface, never
        // two of them.
        if shows(self.history.previous()) {
            return Some(false);
        }
        shows(self.history.following()).then_some(true)
    }

    /// Active transactions are blocked: callers may explicitly cancel first.
    pub fn restore_history(
        &mut self,
        mesh: &mut ChunkedMesh,
        redo: bool,
    ) -> Result<bool, HistoryError<SafetyError>> {
        if self.is_stroke_active() {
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

/// Put samples back onto the mirror planes they started on.
fn pin(region: &mut Region, on_planes: &[(u32, BVec3)]) {
    for &(sample, axes) in on_planes {
        let position = &mut region.samples[sample as usize].position;
        *position = Vec3::select(axes, Vec3::ZERO, *position);
    }
}

/// Move every sample toward its neighbors' mean, `passes` times.
fn smooth(region: &mut Region, neighbors: &Neighbors, passes: usize, step: f32) {
    for _ in 0..passes {
        let targets: Vec<_> = region
            .neighbor_means(neighbors)
            .into_iter()
            .zip(&region.samples)
            .map(|(mean, s)| s.position + (mean - s.position) * (step * s.weight))
            .collect();
        region.place(&targets);
    }
}

/// Move every sample toward its neighbors' mean along the surface only.
fn relax(region: &mut Region, neighbors: &Neighbors, step: f32) {
    let targets: Vec<_> = region
        .neighbor_means(neighbors)
        .into_iter()
        .zip(&region.samples)
        .map(|(mean, s)| {
            s.position + perpendicular(mean - s.position, s.normal) * (step * s.weight)
        })
        .collect();
    region.place(&targets);
}

/// Smooth the places where a swelling surface turns back on itself. Thin triangles
/// from refinement start such folds, and every further dab would make them deeper.
fn unfold(region: &mut Region, neighbors: &Neighbors, mesh: &ChunkedMesh) {
    let faces = region.faces(mesh);
    for _ in 0..UNFOLD_PASSES {
        let crumpled = region.crumpled(&faces, CRUMPLED);
        if !crumpled.contains(&true) {
            break;
        }
        let means = region.neighbor_means(neighbors);
        let samples = region.samples.iter_mut().zip(means).zip(crumpled);
        for ((sample, mean), _) in samples.filter(|(_, crumpled)| *crumpled) {
            sample.position += (mean - sample.position) * (1.0 - sample.mask);
        }
    }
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
        pipeline.cancel_stroke(&mut ChunkedMesh::default());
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
        let mut chunked_mesh = ChunkedMesh::default();
        // Rebalancing an empty mesh should not panic
        crate::rebalance_chunks(&mut chunked_mesh);
        assert_eq!(chunked_mesh.chunk_count(), 0);
    }
}

#[cfg(all(test, feature = "bevy"))]
mod native_history_tests {
    use super::*;
    use crate::{TessellationMode, test_mesh};
    use bevy::prelude::{Meshable, Sphere};

    fn fixture() -> (ChunkedMesh, SculptingPipeline) {
        let source = Sphere::new(1.).mesh().uv(16, 8);
        let mesh = test_mesh(&source, 2000);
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
        mesh.next_chunk_id += 1;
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
        mesh.next_chunk_id += 1;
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
        assert!(pipeline.is_stroke_active());
        assert_eq!(pipeline.history_status(), status);
        assert_eq!(pipeline.history_notice(), Some("existing notice"));
        assert!(mesh.same_authoritative_state(&before));
        pipeline.cancel_stroke(&mut mesh);
        let mut invalid = mesh.clone();
        invalid.next_chunk_id = 0;
        assert!(pipeline.reset_history(7, &mut invalid, None).is_err());
        assert_eq!(pipeline.history_status(), status);
        let mut invalid = mesh.clone();
        invalid.chunks.values_mut().next().unwrap().mesh.positions[0].x = f32::NAN;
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
            for position in &mut chunk.mesh.positions {
                *position += Vec3::X * 10.;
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
        mesh.next_chunk_id += 1;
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
        invalid.mesh.next_chunk_id = 0;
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
            assert!(chunk.mesh.positions()[40].x > -3.);
            chunk.mesh.set_position(40, position);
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
        mesh.next_chunk_id = 0;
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
        test_mesh(&source, 600)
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
            .flat_map(|c| c.mesh.positions())
            .map(|p| p.z)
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
        let mut mesh = ChunkedMesh::from_bevy_mesh(&source).unwrap();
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
                .flat_map(|chunk| chunk.mesh.positions())
                .map(|position| position.length())
                .fold(0., f32::max)
        };
        assert!(farthest(&mesh) > 1.1, "{}", farthest(&mesh));
        // A gentle bulge has no face turned toward the center of the sphere.
        let (mut inward, mut total) = (0, 0);
        for chunk in mesh.chunks.values() {
            for face in 0..chunk.face_count() as u32 {
                let [a, b, c] = chunk.mesh.corners(face);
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
                .flat_map(|c| c.mesh.positions().iter().copied())
                .max_by(|a, b| a.z.total_cmp(&b.z))
                .unwrap();
            assert!((top.z - target.z).abs() < 1e-5, "{top}");
        }
        // Returning to the press undoes the drag exactly: nothing accumulated.
        pipeline.process_input(at(Vec3::ZERO), &mut mesh);
        for (id, chunk) in &mesh.chunks {
            assert_eq!(chunk.mesh.positions(), original.chunks[id].mesh.positions());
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
        let mut mesh = ChunkedMesh::from_bevy_mesh(&source).unwrap();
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
