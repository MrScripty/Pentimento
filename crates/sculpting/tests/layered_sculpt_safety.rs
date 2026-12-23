#![cfg(feature = "bevy")]

use bevy::asset::RenderAssetUsages;
use bevy::mesh::{Indices, PrimitiveTopology};
use bevy::prelude::*;
use sculpting::{
    BrushInput, BrushPreset, ChunkConfig, ChunkId, ChunkedMesh, DeformationType, FalloffCurve,
    PipelineConfig, SafetyError, ScreenSpaceConfig, SculptingPipeline, SurfaceMesh,
    TessellationConfig, TessellationMode, VertexBudget, refine_region, validate_sculpt_surface,
};
use std::collections::BTreeMap;

/// Chunks of at most `max_faces`, without joining vertices.
fn chunks(source: &SurfaceMesh, max_faces: usize) -> ChunkedMesh {
    let config = ChunkConfig {
        min_faces: 1.max(max_faces / 10),
        target_faces: 1.max(max_faces / 2),
        max_faces,
    };
    source.clone().into_chunks(config).unwrap()
}

fn joined(source: &Mesh, max_faces: usize) -> ChunkedMesh {
    chunks(
        &SurfaceMesh::from_bevy_mesh(source, true).unwrap(),
        max_faces,
    )
}

fn unjoined(source: &Mesh) -> SurfaceMesh {
    SurfaceMesh::from_bevy_mesh(source, false).unwrap()
}

fn crossing_fixture() -> SurfaceMesh {
    let mut source = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    );
    source.insert_attribute(
        Mesh::ATTRIBUTE_POSITION,
        vec![
            [0., 0., 0.06],
            [0.5, 0., 0.06],
            [0., 0.5, 0.06],
            [-1., -1., 0.],
            [2., -1., 0.],
            [-1., 2., 0.],
        ],
    );
    source.insert_indices(Indices::U32(vec![0, 1, 2, 3, 4, 5]));
    unjoined(&source)
}

fn thin_crossing_fixture(stationary_first: bool, height: f32) -> SurfaceMesh {
    let mut source = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    );
    source.insert_attribute(
        Mesh::ATTRIBUTE_POSITION,
        vec![
            [0., 0., height],
            [0.05, 0., height],
            [0., 0.05, height],
            [-1., -1., 0.],
            [2., -1., 0.],
            [-1., 2., 0.],
        ],
    );
    source.insert_attribute(
        Mesh::ATTRIBUTE_UV_0,
        vec![
            [0., 0.],
            [1., 0.],
            [0., 1.],
            [0.1, 0.2],
            [0.8, 0.2],
            [0.1, 0.9],
        ],
    );
    source.insert_indices(Indices::U32(if stationary_first {
        vec![3, 4, 5, 0, 1, 2]
    } else {
        vec![0, 1, 2, 3, 4, 5]
    }));
    unjoined(&source)
}

fn ordered_crossing_chunks(
    face_order: bool,
    chunk_order: Option<bool>,
    height: f32,
) -> ChunkedMesh {
    let source = thin_crossing_fixture(face_order, height);
    let mut mesh = chunks(&source, if chunk_order.is_some() { 1 } else { 100 });
    if let Some(stationary_first) = chunk_order {
        assert_eq!(mesh.chunk_count(), 2);
        for (_, mut chunk) in std::mem::take(&mut mesh.chunks) {
            assert!(chunk.seams().is_empty());
            let moving = chunk.bounds.max.z > 0.;
            chunk.id = ChunkId(u32::from(moving == stationary_first));
            assert!(mesh.chunks.insert(chunk.id, chunk).is_none());
        }
    }
    mesh
}

fn snapshot(mesh: &ChunkedMesh) -> String {
    // Includes geometry/UVs, topology, links, bounds and counters. Dirty flags
    // intentionally differ after rollback because the GPU needs a full upload.
    let mut copy = mesh.clone();
    for chunk in copy.chunks.values_mut() {
        chunk.clear_dirty();
    }
    format!("{copy:?}")
}

fn assert_surface(mesh: &ChunkedMesh, label: &str) {
    validate_sculpt_surface(mesh).unwrap_or_else(|e| panic!("{label}: {e}"));
    // Joining everything must give a manifold surface as well.
    let whole = mesh.surface().into_chunks(ChunkConfig {
        min_faces: 1,
        target_faces: usize::MAX,
        max_faces: usize::MAX,
    });
    let whole = whole.unwrap_or_else(|e| panic!("{label}: {e}"));
    assert_eq!(whole.chunk_count(), 1, "{label}");
    assert_eq!(whole.total_face_count(), mesh.total_face_count(), "{label}");
    validate_sculpt_surface(&whole).unwrap_or_else(|e| panic!("{label}: {e}"));
}

/// The place of every vertex, by its place in an earlier state of the same mesh.
fn moves(before: &ChunkedMesh, after: &ChunkedMesh) -> BTreeMap<[u32; 3], Vec3> {
    let mut moves = BTreeMap::new();
    for (id, chunk) in &after.chunks {
        let old = before.chunks[id].mesh.positions();
        assert_eq!(old.len(), chunk.vertex_count());
        for (from, &to) in old.iter().zip(chunk.mesh.positions()) {
            let previous = moves.insert(from.to_array().map(f32::to_bits), to);
            assert!(
                previous.is_none_or(|previous| previous == to),
                "split at {from}"
            );
        }
    }
    moves
}

fn moved(before: &ChunkedMesh, after: &ChunkedMesh, from: Vec3) -> Vec3 {
    moves(before, after)[&from.to_array().map(f32::to_bits)]
}

fn smoothing_fixture(max_faces: usize) -> ChunkedMesh {
    joined(&Sphere::new(1.).mesh().uv(16, 8), max_faces)
}

fn smoothing_pipeline(deformation_type: DeformationType, autosmooth: f32) -> SculptingPipeline {
    SculptingPipeline::with_config(
        BrushPreset {
            radius: 0.9,
            strength: 0.15,
            spacing: 0.,
            autosmooth,
            deformation_type,
            ..BrushPreset::default()
        },
        PipelineConfig {
            tessellation_enabled: false,
            rebalance_after_stroke: false,
            ..Default::default()
        },
    )
}

/// Everything about a mesh that must not change while vertices only move.
fn structure(mesh: &ChunkedMesh) -> Vec<impl PartialEq + use<>> {
    let chunks = mesh.chunks.values();
    chunks
        .map(|chunk| {
            (
                chunk.id,
                chunk.mesh.triangles().to_vec(),
                chunk.mesh.uvs().map(<[_]>::to_vec),
                chunk.seams().to_vec(),
            )
        })
        .collect()
}

#[test]
fn smoothing_uses_the_complete_one_ring_across_chunk_seams() {
    let mut errors = Vec::new();
    for (deformation, autosmooth) in [(DeformationType::Smooth, 0.), (DeformationType::Push, 0.35)]
    {
        let mut whole = smoothing_fixture(1000);
        let mut split = smoothing_fixture(32);
        assert_eq!(whole.chunk_count(), 1);
        assert!(split.chunk_count() > 1);
        let originals = [whole.clone(), split.clone()];
        for mesh in [&mut whole, &mut split] {
            let mut pipeline = smoothing_pipeline(deformation, autosmooth);
            let input = BrushInput {
                position: Vec3::Z,
                normal: Vec3::Z,
                pressure: 1.,
                timestamp_ms: 0,
            };
            pipeline.begin_stroke(0, input);
            let result = pipeline.process_input(
                BrushInput {
                    timestamp_ms: 1,
                    ..input
                },
                mesh,
            );
            assert!(result.rejected.is_none(), "{deformation:?}: {result:?}");
            let end = pipeline.end_stroke(mesh);
            assert!(end.rejected.is_none());
            assert!(!end.packets.is_empty());
            assert_surface(mesh, "complete smoothing ring");
        }
        let whole = moves(&originals[0], &whole);
        let split = moves(&originals[1], &split);
        assert_eq!(whole.len(), split.len());
        assert!(
            whole
                .iter()
                .any(|(from, to)| to.to_array().map(f32::to_bits) != *from),
            "{deformation:?} must deform"
        );
        let difference = whole
            .iter()
            .map(|(from, position)| position.distance(split[from]))
            .fold(0., f32::max);
        eprintln!("{deformation:?} autosmooth={autosmooth}: partition error {difference}");
        errors.push((deformation, difference));
    }
    assert!(
        errors.iter().all(|(_, error)| *error < 1e-6),
        "partition errors {errors:?}"
    );
}

#[test]
fn intersecting_smoothing_paths_preserve_topology_uvs_and_exact_history() {
    let mut meshes = [smoothing_fixture(1000), smoothing_fixture(32)];
    let originals = meshes.clone();
    assert!(
        meshes[0].chunks.values().any(|chunk| {
            let mut edges = 0..chunk.face_count() as u32 * 3;
            edges.any(|edge| chunk.mesh.is_uv_seam_edge(edge))
        }),
        "fixture must contain real face-corner UV seams"
    );
    let mut pipelines = [
        smoothing_pipeline(DeformationType::Smooth, 0.),
        smoothing_pipeline(DeformationType::Smooth, 0.),
    ];
    let mut endpoints = vec![meshes.clone()];
    for stroke in 0..12 {
        let direction = [
            Vec3::Z,
            Vec3::new(0.25, 0.12, 1.).normalize(),
            Vec3::new(-0.15, 0.25, 1.).normalize(),
            Vec3::new(0.2, -0.2, 1.).normalize(),
        ][stroke % 4];
        let (deformation_type, autosmooth) = [
            (DeformationType::Smooth, 0.),
            (DeformationType::Push, 0.25),
            (DeformationType::Grab, 0.2),
            (DeformationType::Smooth, 0.15),
        ][stroke % 4];
        for index in 0..2 {
            pipelines[index].set_brush_preset(BrushPreset {
                radius: 0.9,
                strength: 0.08,
                spacing: 0.,
                deformation_type,
                autosmooth,
                ..BrushPreset::default()
            });
            let input = BrushInput {
                position: direction,
                normal: direction,
                pressure: 1.,
                timestamp_ms: stroke as u64 * 10,
            };
            pipelines[index].begin_stroke(0, input);
            for dab in 1..4 {
                let result = pipelines[index].process_input(
                    BrushInput {
                        position: direction + Vec3::X * dab as f32 * 0.015,
                        timestamp_ms: input.timestamp_ms + dab,
                        ..input
                    },
                    &mut meshes[index],
                );
                assert!(
                    result.rejected.is_none(),
                    "stroke {stroke} dab {dab}: {result:?}"
                );
                assert_surface(&meshes[index], "intersecting smoothing dab");
                assert!(structure(&originals[index]) == structure(&meshes[index]));
            }
            let end = pipelines[index].end_stroke(&mut meshes[index]);
            assert!(end.rejected.is_none());
            assert!(!end.packets.is_empty());
            assert!(!endpoints.last().unwrap()[index].same_authoritative_state(&meshes[index]));
            assert_surface(&meshes[index], "intersecting smoothing endpoint");
        }
        assert_eq!(
            moves(&originals[0], &meshes[0]),
            moves(&originals[1], &meshes[1]),
            "stroke {stroke}"
        );
        endpoints.push(meshes.clone());
    }
    for target in (0..12).rev() {
        for index in 0..2 {
            assert!(
                pipelines[index]
                    .restore_history(&mut meshes[index], false)
                    .unwrap()
            );
            assert!(endpoints[target][index].same_authoritative_state(&meshes[index]));
            assert_surface(&meshes[index], "smoothing undo");
        }
    }
    for index in 0..2 {
        assert!(
            !pipelines[index]
                .restore_history(&mut meshes[index], false)
                .unwrap()
        );
        // An empty stroke must preserve the pending redo branch and emit no replay.
        let input = BrushInput {
            position: Vec3::splat(10.),
            normal: Vec3::Z,
            pressure: 1.,
            timestamp_ms: 200,
        };
        pipelines[index].begin_stroke(0, input);
        pipelines[index].process_input(
            BrushInput {
                timestamp_ms: 201,
                ..input
            },
            &mut meshes[index],
        );
        assert!(
            pipelines[index]
                .end_stroke(&mut meshes[index])
                .packets
                .is_empty()
        );
        assert!(endpoints[0][index].same_authoritative_state(&meshes[index]));
    }
    for endpoint in &endpoints[1..=12] {
        for index in 0..2 {
            assert!(
                pipelines[index]
                    .restore_history(&mut meshes[index], true)
                    .unwrap()
            );
            assert!(endpoint[index].same_authoritative_state(&meshes[index]));
            assert_surface(&meshes[index], "smoothing redo");
        }
    }
    for index in 0..2 {
        assert!(
            !pipelines[index]
                .restore_history(&mut meshes[index], true)
                .unwrap()
        );
    }
}

#[test]
fn an_empty_or_zero_strength_dab_does_not_refresh_normals_into_a_history_entry() {
    for (position, strength, tool) in [
        (Vec3::splat(10.), 0.15, DeformationType::Push),
        (Vec3::Z, 0., DeformationType::Push),
        (Vec3::Z, 0., DeformationType::Smooth),
        (Vec3::Z, 0., DeformationType::Grab),
    ] {
        let mut mesh = smoothing_fixture(32);
        let original = mesh.clone();
        let mut pipeline = smoothing_pipeline(DeformationType::Push, 0.);
        let input = BrushInput {
            position: Vec3::Z,
            normal: Vec3::Z,
            pressure: 1.,
            timestamp_ms: 0,
        };
        pipeline.begin_stroke(0, input);
        pipeline.process_input(
            BrushInput {
                timestamp_ms: 1,
                ..input
            },
            &mut mesh,
        );
        assert!(!pipeline.end_stroke(&mut mesh).packets.is_empty());
        let accepted = mesh.clone();
        assert!(pipeline.restore_history(&mut mesh, false).unwrap());
        assert!(original.same_authoritative_state(&mesh));
        let status = pipeline.history_status();
        pipeline.set_brush_preset(BrushPreset {
            radius: 0.9,
            strength,
            spacing: 0.,
            autosmooth: 0.,
            deformation_type: tool,
            ..BrushPreset::push()
        });
        let input = BrushInput {
            position,
            timestamp_ms: 10,
            ..input
        };
        pipeline.begin_stroke(0, input);
        let result = pipeline.process_input(
            BrushInput {
                position: position + Vec3::X * 0.2,
                timestamp_ms: 11,
                ..input
            },
            &mut mesh,
        );
        assert!(result.rejected.is_none());
        assert_eq!(result.vertices_modified, 0);
        assert!(pipeline.end_stroke(&mut mesh).packets.is_empty());
        assert!(original.same_authoritative_state(&mesh));
        assert_eq!(status, pipeline.history_status());
        assert!(pipeline.restore_history(&mut mesh, true).unwrap());
        assert!(accepted.same_authoritative_state(&mesh));
        assert_surface(&mesh, "redo after no-op");
    }
}

#[test]
fn deformation_refreshes_normals_beyond_the_moved_vertex_query() {
    let mut mesh = chunks(&crossing_fixture(), 3000);
    let mut pipeline = SculptingPipeline::with_config(
        BrushPreset {
            radius: 0.15,
            strength: 0.3,
            spacing: 0.,
            autosmooth: 0.,
            ..BrushPreset::push()
        },
        PipelineConfig {
            tessellation_enabled: false,
            rebalance_after_stroke: false,
            ..Default::default()
        },
    );
    let before = mesh.clone();
    let input = BrushInput {
        position: Vec3::new(0., 0., 0.06),
        normal: Vec3::Z,
        pressure: 1.,
        timestamp_ms: 0,
    };
    pipeline.begin_stroke(0, input);
    let result = pipeline.process_input(
        BrushInput {
            timestamp_ms: 1,
            ..input
        },
        &mut mesh,
    );
    assert!(result.rejected.is_none());
    assert_eq!(result.vertices_modified, 1);
    let corners = [
        Vec3::new(0., 0., 0.06),
        Vec3::new(0.5, 0., 0.06),
        Vec3::new(0., 0.5, 0.06),
    ];
    let after = corners.map(|corner| moved(&before, &mesh, corner));
    assert_ne!(after[0], corners[0]);
    assert_eq!(after[1..], corners[1..]);
    let normal = (after[1] - after[0]).cross(after[2] - after[0]).normalize();
    let chunk = mesh.chunks.values().next().unwrap();
    for corner in after {
        let vertex = chunk.mesh.positions().iter().position(|p| *p == corner);
        let shown = chunk.mesh.normals()[vertex.unwrap()];
        assert!(shown.distance(normal) < 1e-6, "normal at {corner}");
    }
    assert_surface(&mesh, "normals outside query");
}

#[test]
fn every_chunk_with_changed_shared_normals_is_dirty_for_render_sync() {
    let mut changes_outside_position_edits = 0;
    for (position, radius) in [
        (Vec3::Z, 0.3),
        (Vec3::Z, 0.9),
        (Vec3::X, 0.3),
        (Vec3::ONE.normalize(), 0.3),
        (Vec3::ONE.normalize(), 0.5),
    ] {
        let mut mesh = smoothing_fixture(32);
        for chunk in mesh.chunks.values_mut() {
            chunk.clear_dirty();
        }
        let before = mesh.clone();
        let mut pipeline = smoothing_pipeline(DeformationType::Push, 0.);
        pipeline.set_brush_preset(BrushPreset {
            radius,
            ..pipeline.brush_preset().clone()
        });
        let input = BrushInput {
            position,
            normal: position,
            pressure: 1.,
            timestamp_ms: 0,
        };
        pipeline.begin_stroke(0, input);
        let result = pipeline.process_input(
            BrushInput {
                timestamp_ms: 1,
                ..input
            },
            &mut mesh,
        );
        assert!(result.rejected.is_none());
        for (id, chunk) in &mesh.chunks {
            let old = &before.chunks[id];
            let positions_changed = chunk.mesh.positions() != old.mesh.positions();
            let normals_changed = chunk.mesh.normals() != old.mesh.normals();
            if positions_changed || normals_changed {
                assert!(chunk.dirty, "changed chunk {id:?} missed render sync");
            }
            changes_outside_position_edits += usize::from(normals_changed && !positions_changed);
        }
        assert_surface(&mesh, "shared normal sync");
    }
    assert!(
        changes_outside_position_edits > 0,
        "fixture must exercise normal-only chunk changes"
    );
}

#[test]
fn layered_brushes_at_uv_seams_poles_and_chunk_boundaries_stay_embedded() {
    let mut chunks = smoothing_fixture(80);
    assert!(chunks.chunk_count() > 1);
    let mut pipeline = SculptingPipeline::with_config(
        BrushPreset::default(),
        PipelineConfig {
            tessellation_config: TessellationConfig {
                mode: TessellationMode::BudgetCurvature,
                max_splits_per_pass: 3,
                max_tessellation_iterations: 1,
                curvature_split_threshold: 0.01,
                ..Default::default()
            },
            ..Default::default()
        },
    );
    pipeline.update_budget_from_coverage(900);
    let mut accepted = 0;
    let mut split = 0;
    for stroke in 0..32 {
        let direction = [
            Vec3::X,
            Vec3::new(0.98, 0.12, 0.08).normalize(),
            Vec3::Y,
            Vec3::new(0.12, 0.98, 0.08).normalize(),
        ][stroke % 4];
        let deformation_type = [
            DeformationType::Push,
            DeformationType::Pull,
            DeformationType::Smooth,
            DeformationType::Flatten,
            DeformationType::Inflate,
            DeformationType::Pinch,
            DeformationType::Crease,
            DeformationType::Grab,
        ][stroke % 8];
        pipeline.set_brush_preset(BrushPreset {
            radius: 0.8,
            strength: if stroke % 7 == 0 { 1. } else { 0.15 },
            spacing: 0.,
            autosmooth: 0.1,
            deformation_type,
            ..BrushPreset::default()
        });
        let before = snapshot(&chunks);
        let input = BrushInput {
            position: direction,
            normal: direction * if stroke % 2 == 0 { 1. } else { -1. },
            pressure: 1.,
            timestamp_ms: stroke as u64 * 20,
        };
        pipeline.begin_stroke(0, input);
        for dab in 1..4 {
            let result = pipeline.process_input(
                BrushInput {
                    position: direction + Vec3::Z * dab as f32 * 0.015,
                    timestamp_ms: input.timestamp_ms + dab,
                    ..input
                },
                &mut chunks,
            );
            split += result.tessellation.map_or(0, |t| t.edges_split);
            assert_surface(&chunks, &format!("stroke {stroke} dab {dab}"));
        }
        let end = pipeline.end_stroke(&mut chunks);
        assert_surface(&chunks, &format!("stroke {stroke} end"));
        if end.rejected.is_some() {
            assert_eq!(snapshot(&chunks), before);
        } else {
            accepted += 1;
        }
    }
    eprintln!("UV/seam sequence: {accepted}/32 accepted, {split} admitted splits");
    assert!(
        accepted >= 4,
        "even this deliberately aggressive sequence must admit useful strokes"
    );
    assert!(split > 0, "sequence must exercise adaptive topology");
}

#[test]
fn repeated_adaptive_refinement_and_coarsening_strokes_stay_closed() {
    let mut source = Sphere::new(1.).mesh().ico(2).unwrap();
    source.remove_attribute(Mesh::ATTRIBUTE_UV_0);
    let mut chunks = joined(&source, 20_000);
    let mut pipeline = SculptingPipeline::with_config(
        BrushPreset {
            radius: 2.1,
            strength: 0.06,
            spacing: 0.,
            autosmooth: 0.02,
            ..BrushPreset::push()
        },
        PipelineConfig {
            tessellation_config: TessellationConfig {
                mode: TessellationMode::BudgetCurvature,
                max_splits_per_pass: 4,
                max_tessellation_iterations: 1,
                curvature_split_threshold: 0.01,
                curvature_collapse_threshold: 0.,
                ..Default::default()
            },
            rebalance_after_stroke: false,
            ..Default::default()
        },
    );
    let mut splits = 0;
    let mut collapses = 0;
    let mut accepted = 0;
    for stroke in 0..16 {
        pipeline.update_budget_from_coverage(if stroke % 4 < 2 { 500 } else { 100 });
        let input = BrushInput {
            position: Vec3::ZERO,
            normal: if stroke % 2 == 0 { Vec3::Y } else { -Vec3::Y },
            pressure: 1.,
            timestamp_ms: stroke * 10,
        };
        let before = snapshot(&chunks);
        pipeline.begin_stroke(0, input);
        let result = pipeline.process_input(
            BrushInput {
                timestamp_ms: input.timestamp_ms + 1,
                ..input
            },
            &mut chunks,
        );
        assert_surface(&chunks, &format!("adaptive stroke {stroke}"));
        let end = pipeline.end_stroke(&mut chunks);
        assert_surface(&chunks, &format!("adaptive stroke {stroke} end"));
        if end.rejected.is_some() {
            assert_eq!(snapshot(&chunks), before);
        } else {
            accepted += 1;
            if let Some(t) = result.tessellation {
                splits += t.edges_split;
                collapses += t.edges_collapsed;
            }
        }
        // A closed surface has three edges for every two faces.
        let faces = chunks.total_face_count();
        assert_eq!(chunks.total_vertex_count(), faces / 2 + 2);
    }
    eprintln!("adaptive sequence: {accepted}/16 accepted, splits={splits}, collapses={collapses}");
    assert!(accepted >= 8);
    assert!(
        splits > 0 && collapses > 0,
        "must exercise both split and collapse, not only rejection"
    );
}

#[test]
fn ordinary_opposing_strokes_across_chunk_boundaries_are_not_blocked() {
    let mut chunks = smoothing_fixture(40);
    let mut pipeline = SculptingPipeline::with_config(
        BrushPreset {
            radius: 0.6,
            strength: 0.05,
            spacing: 0.,
            autosmooth: 0.,
            ..BrushPreset::push()
        },
        PipelineConfig {
            tessellation_enabled: false,
            rebalance_after_stroke: false,
            ..Default::default()
        },
    );
    for stroke in 0..48 {
        let direction = if stroke % 4 < 2 { Vec3::X } else { Vec3::Y };
        let input = BrushInput {
            position: direction,
            normal: direction * if stroke % 2 == 0 { 1. } else { -1. },
            pressure: 1.,
            timestamp_ms: stroke * 10,
        };
        pipeline.begin_stroke(0, input);
        let result = pipeline.process_input(
            BrushInput {
                timestamp_ms: input.timestamp_ms + 1,
                ..input
            },
            &mut chunks,
        );
        assert!(
            result.rejected.is_none(),
            "stroke {stroke}: {:?}",
            result.rejected
        );
        assert!(result.vertices_modified > 0);
        assert_surface(&chunks, &format!("ordinary stroke {stroke}"));
        let end = pipeline.end_stroke(&mut chunks);
        assert!(end.rejected.is_none() && !end.packets.is_empty());
        assert_surface(&chunks, &format!("ordinary stroke {stroke} end"));
    }
}

#[test]
fn high_valence_open_boundary_survives_neighboring_layered_strokes() {
    let mut source = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    );
    let mut positions = vec![[0., 0., 0.]];
    for i in 0..128 {
        let angle = i as f32 * std::f32::consts::TAU / 128.;
        positions.push([angle.cos(), angle.sin(), 0.]);
    }
    let mut indices = Vec::new();
    for i in 0..128 {
        indices.extend([0, i + 1, (i + 1) % 128 + 1]);
    }
    source.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
    source.insert_indices(Indices::U32(indices));
    let mut chunks = chunks(&unjoined(&source), 40);
    let mut pipeline = SculptingPipeline::with_config(
        BrushPreset::push(),
        PipelineConfig {
            tessellation_config: TessellationConfig {
                max_splits_per_pass: 2,
                max_tessellation_iterations: 1,
                ..Default::default()
            },
            rebalance_after_stroke: false,
            ..Default::default()
        },
    );
    let mut accepted = 0;
    let mut splits = 0;
    for stroke in 0..24 {
        pipeline.set_brush_preset(BrushPreset {
            radius: 0.8,
            strength: if stroke % 5 == 0 { 1. } else { 0.2 },
            spacing: 0.,
            autosmooth: 0.,
            deformation_type: if stroke % 3 == 0 {
                DeformationType::Smooth
            } else {
                DeformationType::Push
            },
            ..BrushPreset::push()
        });
        let before = snapshot(&chunks);
        let input = BrushInput {
            position: Vec3::new(if stroke % 4 < 2 { 0. } else { 0.35 }, 0., 0.),
            normal: Vec3::Z * if stroke % 2 == 0 { 1. } else { -1. },
            pressure: 1.,
            timestamp_ms: stroke * 10,
        };
        pipeline.begin_stroke(0, input);
        for dab in 1..3 {
            let result = pipeline.process_input(
                BrushInput {
                    timestamp_ms: input.timestamp_ms + dab,
                    ..input
                },
                &mut chunks,
            );
            splits += result.tessellation.map_or(0, |t| t.edges_split);
            if let Some(error) = &result.rejected {
                eprintln!("high-valence stroke {stroke} dab {dab}: {error}");
            }
            assert_surface(&chunks, &format!("boundary stroke {stroke} dab {dab}"));
        }
        let end = pipeline.end_stroke(&mut chunks);
        assert_surface(&chunks, &format!("boundary stroke {stroke} end"));
        if end.rejected.is_some() {
            assert_eq!(snapshot(&chunks), before);
        } else {
            accepted += 1;
        }
    }
    eprintln!("high-valence open sequence: {accepted}/24 accepted, {splits} admitted splits");
    assert!(accepted >= 4);
    assert!(splits > 0);
}

fn raw_fixture(positions: Vec<[f32; 3]>, indices: Vec<u32>) -> SurfaceMesh {
    let mut m = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    );
    m.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
    m.insert_indices(Indices::U32(indices));
    unjoined(&m)
}

fn cache_probe_mesh() -> ChunkedMesh {
    let mut m = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    );
    m.insert_attribute(
        Mesh::ATTRIBUTE_POSITION,
        vec![
            [0., 0., 0.06],
            [0.5, 0., 0.06],
            [0., 0.5, 0.06],
            [-1., -1., 0.],
            [2., -1., 0.],
            [-1., 2., 0.],
        ],
    );
    m.insert_indices(Indices::U32(vec![0, 1, 2, 3, 4, 5]));
    chunks(&unjoined(&m), 1)
}
fn cache_probe_pipeline() -> SculptingPipeline {
    SculptingPipeline::with_config(
        BrushPreset {
            radius: 0.15,
            strength: 0.1,
            spacing: 0.,
            autosmooth: 0.,
            ..BrushPreset::push()
        },
        PipelineConfig {
            tessellation_enabled: false,
            rebalance_after_stroke: false,
            ..Default::default()
        },
    )
}
fn cache_probe_input(t: u64) -> BrushInput {
    BrushInput {
        position: Vec3::new(0., 0., 0.06),
        normal: Vec3::Z,
        pressure: 1.,
        timestamp_ms: t,
    }
}
#[test]
fn duplicate_chunk_identity_must_not_poison_cross_stroke_cache() {
    let mut m = cache_probe_mesh();
    let mut p = cache_probe_pipeline();
    p.begin_stroke(0, cache_probe_input(0));
    assert!(
        p.process_input(cache_probe_input(1), &mut m)
            .rejected
            .is_none()
    );
    p.end_stroke(&mut m);
    let mut keys: Vec<_> = m.chunks.keys().copied().collect();
    keys.sort_by_key(|c| c.0);
    let duplicate = m.chunks[&keys[0]].clone();
    m.chunks.insert(keys[1], duplicate);
    assert!(validate_sculpt_surface(&m).is_err());
    let far = BrushInput {
        position: Vec3::splat(100.),
        ..cache_probe_input(10)
    };
    p.begin_stroke(0, far);
    let result = p.process_input(
        BrushInput {
            timestamp_ms: 11,
            ..far
        },
        &mut m,
    );
    eprintln!(
        "duplicate chunk rejected={:?} surface={:?}",
        result.rejected,
        validate_sculpt_surface(&m)
    );
    assert!(result.rejected.is_some());
}
#[test]
fn deleting_opposite_fan_faces_must_recheck_complete_surviving_links() {
    let mut m = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    );
    m.insert_attribute(
        Mesh::ATTRIBUTE_POSITION,
        vec![
            [0., 0., 0.],
            [1., 0., 0.],
            [0., 1., 0.],
            [-1., 0., 0.],
            [0., -1., 0.],
        ],
    );
    m.insert_indices(Indices::U32(vec![0, 1, 2, 0, 2, 3, 0, 3, 4, 0, 4, 1]));
    let mut chunks = chunks(&unjoined(&m), 1);
    let mut p = cache_probe_pipeline();
    let far = BrushInput {
        position: Vec3::splat(100.),
        ..cache_probe_input(0)
    };
    p.begin_stroke(0, far);
    assert!(
        p.process_input(
            BrushInput {
                timestamp_ms: 1,
                ..far
            },
            &mut chunks
        )
        .rejected
        .is_none()
    );
    p.end_stroke(&mut chunks);
    let remove: Vec<_> = chunks
        .chunks
        .iter()
        .filter(|(_, c)| {
            // The second and fourth quadrant.
            let center = c.bounds.center();
            center.x * center.y < 0.
        })
        .map(|(id, _)| *id)
        .collect();
    assert_eq!(remove.len(), 2);
    for id in remove {
        chunks.chunks.remove(&id);
    }
    assert!(matches!(
        validate_sculpt_surface(&chunks),
        Err(SafetyError::Topology(_))
    ));
    p.begin_stroke(0, far);
    let r = p.process_input(
        BrushInput {
            timestamp_ms: 11,
            ..far
        },
        &mut chunks,
    );
    eprintln!("partial surviving fan result: {:?}", r.rejected);
    assert!(matches!(r.rejected, Some(SafetyError::Topology(_))));
}

#[test]
fn flip_only_tessellation_marks_topology_dirty() {
    let mesh = raw_fixture(
        vec![
            [-0.1, 0., 0.],
            [0.1, 0., 0.],
            [0., -1., 0.],
            [0., -0.3, 0.1],
            [0., -0.3, -0.1],
        ],
        vec![0, 1, 3, 1, 2, 3, 2, 0, 3, 1, 0, 4, 2, 1, 4, 0, 2, 4],
    );
    let mut chunks = chunks(&mesh, 3000);
    validate_sculpt_surface(&chunks).unwrap();
    let before = chunks.clone();
    let refinement = refine_region(
        &mut chunks,
        Vec3::ZERO,
        0.1,
        &TessellationConfig {
            mode: TessellationMode::BudgetCurvature,
            curvature_split_threshold: 1000.,
            curvature_collapse_threshold: 100.,
            max_splits_per_pass: 0,
            max_tessellation_iterations: 1,
            min_faces: 4,
            ..Default::default()
        },
        &ScreenSpaceConfig::default(),
        &mut VertexBudget::from_pixel_coverage(100, 1.),
    );
    assert_eq!(refinement.stats.edges_split, 0);
    assert_eq!(refinement.stats.edges_collapsed, 0);
    assert!(refinement.stats.edges_flipped > 0);
    assert!(!before.same_authoritative_state(&chunks));
    assert!(
        refinement.chunks.iter().eq(chunks.chunks.keys()),
        "a flip alone must request a new index buffer"
    );
    validate_sculpt_surface(&chunks).unwrap();
}

/// One stroke of `dabs` identical inputs.
fn hold(
    pipeline: &mut SculptingPipeline,
    mesh: &mut ChunkedMesh,
    input: BrushInput,
    dabs: usize,
) -> sculpting::StrokeEndResult {
    pipeline.begin_stroke(0, input);
    for _ in 0..dabs {
        let result = pipeline.process_input(input, mesh);
        assert!(result.rejected.is_none(), "{result:?}");
        assert!(result.vertices_modified > 0);
    }
    pipeline.end_stroke(mesh)
}

#[test]
fn a_stroke_may_push_one_sheet_through_another() {
    for faces in [false, true] {
        for chunks in [None, Some(false), Some(true)] {
            let mut mesh = ordered_crossing_chunks(faces, chunks, 0.06);
            let original = mesh.clone();
            let mut pipeline = smoothing_pipeline(DeformationType::Push, 0.);
            pipeline.set_brush_preset(BrushPreset {
                radius: 0.15,
                strength: 1.,
                spacing: 0.,
                autosmooth: 0.,
                falloff: FalloffCurve::Constant,
                ..BrushPreset::push()
            });
            let input = BrushInput {
                position: Vec3::new(0., 0., 0.06),
                normal: -Vec3::Z,
                pressure: 1.,
                timestamp_ms: 0,
            };
            let end = hold(&mut pipeline, &mut mesh, input, 5);
            assert!(end.rejected.is_none() && !end.packets.is_empty());
            assert!(
                moved(&original, &mesh, Vec3::Z * 0.06).z < 0.,
                "the moving sheet must reach the other side"
            );
            assert_surface(&mesh, "crossed sheets");
            let crossed = mesh.clone();
            assert!(pipeline.restore_history(&mut mesh, false).unwrap());
            assert!(original.same_authoritative_state(&mesh));
            assert!(pipeline.restore_history(&mut mesh, true).unwrap());
            assert!(crossed.same_authoritative_state(&mesh));
            // Sculpting continues on the self-intersecting surface.
            let input = BrushInput {
                position: moved(&original, &mesh, Vec3::Z * 0.06),
                ..input
            };
            let end = hold(&mut pipeline, &mut mesh, input, 1);
            assert!(end.rejected.is_none() && !end.packets.is_empty());
        }
    }
}

#[test]
fn collapsing_and_inverting_faces_does_not_stop_a_stroke() {
    // Smoothing an isolated triangle converges to one point.
    let mut mesh = chunks(&crossing_fixture(), 3000);
    let original = mesh.clone();
    let mut pipeline = smoothing_pipeline(DeformationType::Smooth, 0.3);
    pipeline.set_brush_preset(BrushPreset {
        radius: 0.8,
        strength: 1.,
        spacing: 0.,
        autosmooth: 0.3,
        falloff: FalloffCurve::Constant,
        deformation_type: DeformationType::Smooth,
        ..BrushPreset::default()
    });
    let input = BrushInput {
        position: Vec3::new(0., 0., 0.06),
        normal: Vec3::Z,
        pressure: 1.,
        timestamp_ms: 0,
    };
    pipeline.begin_stroke(0, input);
    for _ in 0..40 {
        assert!(pipeline.process_input(input, &mut mesh).rejected.is_none());
    }
    assert!(pipeline.end_stroke(&mut mesh).rejected.is_none());
    let [a, b] = [Vec3::new(0.5, 0., 0.06), Vec3::new(0., 0.5, 0.06)]
        .map(|corner| moved(&original, &mesh, corner));
    assert!(a.distance(b) < 0.05);
    assert_surface(&mesh, "collapsed triangle");

    // Dragging one corner across the opposite edge turns the face over.
    let source = raw_fixture(
        vec![[0.01, 0., 0.], [0., 1., 0.], [0., -1., 0.]],
        vec![0, 1, 2],
    );
    let mut mesh = chunks(&source, 3000);
    let original = mesh.clone();
    let mut pipeline = smoothing_pipeline(DeformationType::Grab, 0.);
    pipeline.set_brush_preset(BrushPreset {
        radius: 0.2,
        strength: 1.,
        falloff: FalloffCurve::Constant,
        ..BrushPreset::grab()
    });
    let input = BrushInput {
        position: Vec3::new(0.01, 0., 0.),
        ..input
    };
    pipeline.begin_stroke(0, input);
    let result = pipeline.process_input(
        BrushInput {
            position: Vec3::new(-0.2, 0., 0.),
            ..input
        },
        &mut mesh,
    );
    assert_eq!(result.vertices_modified, 1);
    let end = pipeline.end_stroke(&mut mesh);
    assert!(end.rejected.is_none() && !end.packets.is_empty());
    assert!((moved(&original, &mesh, Vec3::X * 0.01).x + 0.2).abs() < 1e-6);
    assert_surface(&mesh, "inverted face");
}

#[test]
fn structural_damage_rolls_back_the_whole_stroke_and_keeps_redo() {
    // One copy of a seam vertex far from the brush, which would bring the copies
    // of any seam vertex that it moves back together.
    fn damage_with(mesh: &mut ChunkedMesh, edit: fn(Vec3) -> Vec3) {
        let (id, local, position) = mesh
            .chunks
            .iter()
            .flat_map(|(&id, chunk)| {
                let seams = chunk.seams().iter();
                seams.map(move |seam| {
                    let vertex = seam.vertex;
                    (id, vertex, chunk.mesh.positions()[vertex as usize])
                })
            })
            .find(|(.., position)| position.z < -0.5)
            .unwrap();
        let chunk = mesh.chunks.get_mut(&id).unwrap();
        chunk.mesh.set_position(local, edit(position));
    }
    type Damage = fn(&mut ChunkedMesh);
    let not_finite: Damage = |mesh| damage_with(mesh, |_| Vec3::splat(f32::NAN));
    let torn_seam: Damage = |mesh| damage_with(mesh, |position| position + Vec3::splat(0.1));
    for damage in [not_finite, torn_seam] {
        let mut mesh = smoothing_fixture(32);
        let original = mesh.clone();
        let mut pipeline = smoothing_pipeline(DeformationType::Push, 0.);
        let input = BrushInput {
            position: Vec3::Z,
            normal: Vec3::Z,
            pressure: 1.,
            timestamp_ms: 0,
        };
        assert!(hold(&mut pipeline, &mut mesh, input, 1).rejected.is_none());
        let first = mesh.clone();
        assert!(hold(&mut pipeline, &mut mesh, input, 1).rejected.is_none());
        let second = mesh.clone();
        assert!(pipeline.restore_history(&mut mesh, false).unwrap());
        let status = pipeline.history_status();

        // With and without more input between the damage and the release.
        for more_input in [false, true] {
            pipeline.begin_stroke(0, input);
            assert!(pipeline.process_input(input, &mut mesh).rejected.is_none());
            damage(&mut mesh);
            assert!(validate_sculpt_surface(&mesh).is_err());
            if more_input {
                pipeline.process_input(input, &mut mesh);
            }
            let end = pipeline.end_stroke(&mut mesh);
            assert!(end.rejected.is_some() && end.packets.is_empty());
            assert!(first.same_authoritative_state(&mesh));
            assert_eq!(status, pipeline.history_status());
        }
        // Both pending branches still lead to exactly the recorded states.
        assert!(pipeline.restore_history(&mut mesh, false).unwrap());
        assert!(original.same_authoritative_state(&mesh));
        for expected in [&first, &second] {
            assert!(pipeline.restore_history(&mut mesh, true).unwrap());
            assert!(expected.same_authoritative_state(&mesh));
        }

        // Damage between strokes is refused and left for its owner to repair.
        damage(&mut mesh);
        let damaged = snapshot(&mesh);
        pipeline.begin_stroke(0, input);
        let result = pipeline.process_input(input, &mut mesh);
        assert!(result.rejected.is_some());
        assert_eq!(snapshot(&mesh), damaged);
        assert!(pipeline.end_stroke(&mut mesh).packets.is_empty());
    }
}

#[test]
fn overlapping_and_flat_faces_survive_save_open_and_undo() {
    let mut source = crossing_fixture();
    // One sheet lies in the other, and two of its corners coincide exactly.
    for (id, position) in [(0, Vec3::ZERO), (1, Vec3::X * 0.5), (2, Vec3::X * 0.5)] {
        source.positions[id] = position;
    }
    let saved = chunks(&source, 3000);
    let mut mesh = ChunkedMesh::from_data(saved.data()).unwrap();
    assert!(saved.same_authoritative_state(&mesh));
    let mut pipeline = SculptingPipeline::new(BrushPreset::push());
    pipeline.reset_history(0, &mut mesh, None).unwrap();
    let input = BrushInput {
        position: Vec3::ZERO,
        normal: Vec3::Z,
        pressure: 1.,
        timestamp_ms: 0,
    };
    assert!(hold(&mut pipeline, &mut mesh, input, 1).rejected.is_none());
    let sculpted = ChunkedMesh::from_data(mesh.data()).unwrap();
    assert!(sculpted.same_authoritative_state(&mesh));
    assert!(pipeline.restore_history(&mut mesh, false).unwrap());
    assert!(saved.same_authoritative_state(&mesh));
}

#[test]
fn an_already_overlapping_surface_can_be_sculpted() {
    let mut source = crossing_fixture();
    for id in 0..3 {
        source.positions[id].z = 0.;
    }
    let mut mesh = chunks(&source, 3000);
    let mut pipeline = SculptingPipeline::new(BrushPreset::push());
    let input = BrushInput {
        position: Vec3::ZERO,
        normal: Vec3::Z,
        pressure: 1.,
        timestamp_ms: 0,
    };
    let end = hold(&mut pipeline, &mut mesh, input, 1);
    assert!(end.rejected.is_none() && !end.packets.is_empty());
    assert_surface(&mesh, "sculpted overlap");
}
