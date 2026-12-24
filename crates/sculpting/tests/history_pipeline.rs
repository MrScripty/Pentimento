#![cfg(feature = "bevy")]
//! Actual sculpt pipeline + history contract tests. The immutable fixture owns
//! the entire ChunkedMesh, including private counters/indexes. Its Arc identity
//! is its exact snapshot provenance; it is NOT the production capture adapter.
//! Production must use root's safety snapshot and geometry validator.
#[path = "../src/history.rs"]
#[allow(dead_code, reason = "these tests use only part of the history")]
mod history;

use bevy::mesh::VertexAttributeValues;
use bevy::prelude::*;
use history::*;
use sculpting::{
    BrushInput, BrushPreset, ChunkConfig, ChunkedMesh, PipelineConfig, SculptingPipeline,
    TessellationConfig, TessellationMode, validate_sculpt_surface,
};
use std::sync::Arc;

const FIXTURE_SNAPSHOT_BYTES: usize = 8 * 1024 * 1024;

#[derive(Clone, Debug)]
struct Frozen(Arc<ChunkedMesh>);

impl Frozen {
    fn capture(mesh: ChunkedMesh) -> Self {
        // Only these small, single-origin fixtures use the fixed upper charge.
        // Root's adapter must measure capacities of ALL owned allocations.
        assert!(mesh.chunk_count() < 32);
        assert!(mesh.total_vertex_count() < 4096);
        assert!(mesh.total_face_count() < 4096);
        Self(Arc::new(mesh))
    }
}

impl HistorySnapshot for Frozen {
    fn same_state(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
    fn retained_bytes(&self) -> usize {
        FIXTURE_SNAPSHOT_BYTES
    }
}

fn fixture() -> (Frozen, SculptingPipeline) {
    let source = Sphere::new(1.).mesh().uv(16, 8);
    let chunks = ChunkedMesh::from_bevy_mesh(&source).unwrap();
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
    (Frozen::capture(chunks), pipeline)
}

fn trial_copy(snapshot: &Frozen) -> ChunkedMesh {
    ChunkedMesh::clone(&snapshot.0)
}

fn fixture_valid(snapshot: &Frozen) -> Result<(), &'static str> {
    validate_sculpt_surface(&snapshot.0).map_err(|_| "invalid surface")
}

fn sculpt(
    pipeline: &mut SculptingPipeline,
    mesh: &mut ChunkedMesh,
    center: Vec3,
) -> sculpting::StrokeEndResult {
    // This fixture's independent Frozen history supplies its own endpoints.
    // A production pipeline now owns a separate history and rightly refuses an
    // externally replaced baseline. Give each independently supplied fixture a
    // fresh native owner, preserving the actual brush/safety/budget configuration.
    // Production same-owner undo/redo/cancel is covered in native_history_tests.
    let mut owner =
        SculptingPipeline::with_config(pipeline.brush_preset().clone(), pipeline.config.clone());
    owner.budget = pipeline.budget.clone();
    *pipeline = owner;
    let input = BrushInput {
        position: center,
        normal: center.normalize_or_zero(),
        pressure: 1.,
        timestamp_ms: 1,
    };
    pipeline.begin_stroke(0, input);
    let result = pipeline.process_input(
        BrushInput {
            timestamp_ms: 2,
            ..input
        },
        mesh,
    );
    assert!(
        result.rejected.is_none(),
        "fixture stroke rejected: {:?}",
        result.rejected
    );
    if center == Vec3::X {
        assert!(result.vertices_modified > 0);
        assert!(result.tessellation.unwrap().edges_split > 0);
    }
    let end = pipeline.end_stroke(mesh);
    assert!(
        end.rejected.is_none(),
        "fixture completion rejected: {:?}",
        end.rejected
    );
    end
}

fn exported(snapshot: &Frozen) -> Mesh {
    snapshot.0.to_bevy_mesh()
}

fn assert_same_render(actual: &Frozen, expected: &Frozen) {
    let actual = exported(actual);
    let expected = exported(expected);
    for attribute in [
        Mesh::ATTRIBUTE_POSITION,
        Mesh::ATTRIBUTE_NORMAL,
        Mesh::ATTRIBUTE_UV_0,
    ] {
        assert_eq!(actual.attribute(attribute), expected.attribute(attribute));
    }
    assert_eq!(
        actual.indices().unwrap().iter().collect::<Vec<_>>(),
        expected.indices().unwrap().iter().collect::<Vec<_>>()
    );
}

#[test]
fn real_strokes_restore_complete_topology_uvs_and_positions() {
    let (baseline, mut pipeline) = fixture();
    let mut history = SculptHistory::default();
    let mut live = baseline.clone();
    let mut accepted = vec![baseline.clone()];
    for _ in 0..2 {
        let mut trial = trial_copy(&live);
        let end = sculpt(&mut pipeline, &mut trial, Vec3::X);
        assert!(!end.packets.is_empty());
        let after = Frozen::capture(trial);
        fixture_valid(&after).unwrap();
        history
            .record_accepted(live.clone(), after.clone(), fixture_valid)
            .unwrap();
        live = after;
        accepted.push(live.clone());
    }
    assert!(live.0.total_face_count() > baseline.0.total_face_count());
    let VertexAttributeValues::Float32x2(uvs) = exported(&live)
        .attribute(Mesh::ATTRIBUTE_UV_0)
        .unwrap()
        .clone()
    else {
        panic!()
    };
    assert!(uvs.iter().any(|uv| uv[0] == 0.));
    assert!(uvs.iter().any(|uv| uv[0] == 1.));
    for expected in accepted[..2].iter().rev() {
        let current = live.clone();
        assert!(
            history
                .undo_replace(&current, |expected, target| {
                    if !live.same_state(expected) {
                        return Err("native external-edit conflict");
                    }
                    fixture_valid(target)?;
                    live = target.clone();
                    Ok(())
                })
                .unwrap()
        );
        assert!(live.same_state(expected));
        assert_same_render(&live, expected);
    }
    for expected in &accepted[1..] {
        let current = live.clone();
        assert!(
            history
                .redo_replace(&current, |expected, target| {
                    if !live.same_state(expected) {
                        return Err("native external-edit conflict");
                    }
                    fixture_valid(target)?;
                    live = target.clone();
                    Ok(())
                })
                .unwrap()
        );
        assert!(live.same_state(expected));
        assert_same_render(&live, expected);
    }
}

#[test]
fn off_target_stroke_and_rejected_trial_preserve_real_redo() {
    let (baseline, mut pipeline) = fixture();
    let mut history = SculptHistory::default();
    let mut trial = trial_copy(&baseline);
    sculpt(&mut pipeline, &mut trial, Vec3::X);
    let accepted = Frozen::capture(trial);
    history
        .record_accepted(baseline.clone(), accepted.clone(), fixture_valid)
        .unwrap();
    let mut live = accepted.clone();
    history.undo(&mut live, fixture_valid).unwrap();
    let status = history.status();

    let mut miss = trial_copy(&live);
    let _baseline_packets = sculpt(&mut pipeline, &mut miss, Vec3::splat(50.));
    let miss = Frozen::capture(miss);
    assert_same_render(&miss, &live);
    // The acceptance adapter detects the no-op, keeps its baseline provenance,
    // and withholds the raw pipeline packets; history never produces packets.
    assert_eq!(
        history
            .record_accepted(live.clone(), live.clone(), fixture_valid)
            .unwrap(),
        RecordOutcome::NoChange
    );
    assert_eq!(history.status(), status);
    // Packet suppression belongs to the final native guard. This b188 fixture
    // does not assert its old packet behavior as the desired integration policy.

    let mut rejected = trial_copy(&live);
    sculpt(&mut pipeline, &mut rejected, Vec3::X);
    let rejected = Frozen::capture(rejected);
    let result = history.record_accepted(live.clone(), rejected.clone(), |s| {
        if s.same_state(&rejected) {
            Err("safety owner rejected trial")
        } else {
            fixture_valid(s)
        }
    });
    assert_eq!(
        result,
        Err(HistoryError::Validation("safety owner rejected trial"))
    );
    assert!(live.same_state(&baseline));
    assert_eq!(history.status(), status);
    history.redo(&mut live, fixture_valid).unwrap();
    assert_same_render(&live, &accepted);
}

#[test]
fn invalid_restore_target_is_rejected_without_geometry_or_cursor_changes() {
    let (baseline, mut pipeline) = fixture();
    let mut trial = trial_copy(&baseline);
    sculpt(&mut pipeline, &mut trial, Vec3::X);
    let accepted = Frozen::capture(trial);
    let mut history = SculptHistory::default();
    history
        .record_accepted(baseline.clone(), accepted.clone(), fixture_valid)
        .unwrap();
    let mut live = accepted.clone();
    let status = history.status();
    assert_eq!(
        history.undo(&mut live, |_| Err("new safety policy rejects baseline")),
        Err(HistoryError::Validation(
            "new safety policy rejects baseline"
        ))
    );
    assert!(live.same_state(&accepted));
    assert_same_render(&live, &accepted);
    assert_eq!(history.status(), status);
    history.undo(&mut live, fixture_valid).unwrap();
    let status = history.status();
    assert_eq!(
        history.redo(&mut live, |_| Err("new safety policy rejects redo")),
        Err(HistoryError::Validation("new safety policy rejects redo"))
    );
    assert!(live.same_state(&baseline));
    assert_eq!(history.status(), status);
}

#[test]
fn continued_stroke_after_undo_clears_redo() {
    let (baseline, mut pipeline) = fixture();
    let mut trial = trial_copy(&baseline);
    sculpt(&mut pipeline, &mut trial, Vec3::X);
    let accepted = Frozen::capture(trial);
    let mut history = SculptHistory::default();
    history
        .record_accepted(baseline.clone(), accepted.clone(), fixture_valid)
        .unwrap();
    let mut live = accepted;
    history.undo(&mut live, fixture_valid).unwrap();
    let mut branch = trial_copy(&live);
    sculpt(&mut pipeline, &mut branch, Vec3::NEG_X);
    let branch = Frozen::capture(branch);
    history
        .record_accepted(live.clone(), branch.clone(), fixture_valid)
        .unwrap();
    live = branch.clone();
    assert_eq!(history.status().redo_strokes, 0);
    assert!(!history.redo(&mut live, fixture_valid).unwrap());
    history.undo(&mut live, fixture_valid).unwrap();
    assert!(live.same_state(&baseline));
    history.redo(&mut live, fixture_valid).unwrap();
    assert_same_render(&live, &branch);
}

#[test]
fn external_geometry_edit_is_not_overwritten_by_history() {
    let (baseline, mut pipeline) = fixture();
    let mut trial = trial_copy(&baseline);
    sculpt(&mut pipeline, &mut trial, Vec3::X);
    let accepted = Frozen::capture(trial);
    let mut history = SculptHistory::default();
    history
        .record_accepted(baseline, accepted.clone(), fixture_valid)
        .unwrap();
    let mut external = trial_copy(&accepted);
    let chunk = external.chunks.values_mut().next().unwrap();
    let position = chunk.mesh.positions()[0] + Vec3::splat(0.1);
    chunk.mesh.set_position(0, position);
    let mut live = Frozen::capture(external);
    let external = live.clone();
    let status = history.status();
    assert_eq!(
        history.undo(&mut live, fixture_valid),
        Err(HistoryError::Conflict)
    );
    assert!(live.same_state(&external));
    assert_same_render(&live, &external);
    assert_eq!(history.status(), status);
    // Also no allocations are performed by clear; it releases snapshot owners.
    history.clear();
    assert_eq!(history.status().retained_snapshot_bytes, 0);
}

#[test]
fn post_stroke_rebalance_restores_chunks_and_their_links() {
    let (baseline, mut pipeline) = fixture();
    assert_eq!(baseline.0.chunk_count(), 1);
    pipeline.config.rebalance_after_stroke = true;
    let mut trial = trial_copy(&baseline);
    trial.config = ChunkConfig {
        min_faces: 1,
        target_faces: 32,
        max_faces: 48,
    };
    let end = sculpt(&mut pipeline, &mut trial, Vec3::X);
    assert!(end.chunks_split > 0);
    let accepted = Frozen::capture(trial);
    assert!(accepted.0.chunk_count() > 1);
    fixture_valid(&accepted).unwrap();
    let mut history = SculptHistory::default();
    history
        .record_accepted(baseline.clone(), accepted.clone(), fixture_valid)
        .unwrap();
    let mut live = accepted.clone();
    history.undo(&mut live, fixture_valid).unwrap();
    assert_same_render(&live, &baseline);
    assert_eq!(live.0.chunk_count(), 1);
    history.redo(&mut live, fixture_valid).unwrap();
    assert_same_render(&live, &accepted);
    assert!(live.0.same_authoritative_state(&accepted.0));
}

#[test]
fn malformed_actual_pipeline_endpoint_is_never_admitted() {
    let (baseline, mut pipeline) = fixture();
    let mut trial = trial_copy(&baseline);
    sculpt(&mut pipeline, &mut trial, Vec3::X);
    let chunk = trial.chunks.values_mut().next().unwrap();
    chunk.mesh.set_position(0, Vec3::NAN);
    let invalid = Frozen::capture(trial);
    let mut history = SculptHistory::default();
    assert_eq!(
        history.record_accepted(baseline.clone(), invalid, fixture_valid),
        Err(HistoryError::Validation("invalid surface"))
    );
    assert_eq!(history.status().undo_strokes, 0);
    assert_eq!(history.status().retained_snapshot_bytes, 0);
    let mut live = baseline.clone();
    assert!(!history.undo(&mut live, fixture_valid).unwrap());
    assert_same_render(&live, &baseline);
}
