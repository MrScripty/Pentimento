#![cfg(feature = "bevy")]

use bevy::mesh::VertexAttributeValues;
use bevy::prelude::*;
use sculpting::{
    BrushInput, BrushPreset, ChunkConfig, ChunkedMesh, PipelineConfig, SculptingPipeline,
    SurfaceMesh, TessellationConfig, TessellationMode, validate_sculpt_surface,
};

fn sphere(max_faces: usize) -> ChunkedMesh {
    let source = Sphere::new(1.).mesh().uv(16, 8);
    let config = ChunkConfig {
        min_faces: 1,
        target_faces: max_faces / 2,
        max_faces,
    };
    let surface = SurfaceMesh::from_bevy_mesh(&source, true).unwrap();
    surface.into_chunks(config).unwrap()
}

fn corner_records(mesh: &Mesh) -> Vec<[u32; 5]> {
    let positions = mesh
        .attribute(Mesh::ATTRIBUTE_POSITION)
        .unwrap()
        .as_float3()
        .unwrap();
    let VertexAttributeValues::Float32x2(uvs) = mesh.attribute(Mesh::ATTRIBUTE_UV_0).unwrap()
    else {
        panic!()
    };
    let mut records: Vec<_> = mesh
        .indices()
        .unwrap()
        .iter()
        .map(|i| {
            [
                positions[i][0].to_bits(),
                positions[i][1].to_bits(),
                positions[i][2].to_bits(),
                uvs[i][0].to_bits(),
                uvs[i][1].to_bits(),
            ]
        })
        .collect();
    records.sort();
    records
}

#[test]
fn dividing_and_joining_preserve_uv_sphere_corners() {
    let whole = sphere(1000);
    let chunks = sphere(40);
    assert_eq!(whole.chunk_count(), 1);
    assert!(chunks.chunk_count() > 1);
    assert_eq!(chunks.total_face_count(), whole.total_face_count());
    // Joining vertices intentionally uses canonical geometric positions. Compare
    // after import, where they have already been applied.
    assert_eq!(
        corner_records(&chunks.to_bevy_mesh()),
        corner_records(&whole.to_bevy_mesh())
    );
}

#[test]
fn real_sculpt_pipeline_deforms_tessellates_and_exports_without_seam_loss() {
    let mut chunks = sphere(2000);
    let faces = chunks.total_face_count();
    let preset = BrushPreset {
        radius: 0.75,
        strength: 0.15,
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
    let input = BrushInput {
        position: Vec3::X,
        normal: Vec3::X,
        pressure: 1.,
        timestamp_ms: 1,
    };
    pipeline.begin_stroke(0, input);
    let result = pipeline.process_input(
        BrushInput {
            timestamp_ms: 2,
            ..input
        },
        &mut chunks,
    );
    assert!(result.vertices_modified > 0);
    assert!(result.tessellation.as_ref().unwrap().edges_split > 0);
    let end = pipeline.end_stroke(&mut chunks);
    assert!(!end.packets.is_empty());
    validate_sculpt_surface(&chunks).unwrap();
    assert!(chunks.total_face_count() > faces);
    // A closed surface has three edges for every two faces.
    assert_eq!(
        chunks.total_vertex_count(),
        chunks.total_face_count() / 2 + 2
    );
    let exported = chunks.to_bevy_mesh();
    let VertexAttributeValues::Float32x2(uvs) = exported.attribute(Mesh::ATTRIBUTE_UV_0).unwrap()
    else {
        panic!()
    };
    assert!(uvs.iter().any(|uv| uv[0] == 0.));
    assert!(uvs.iter().any(|uv| uv[0] == 1.));
    assert!(
        exported
            .attribute(Mesh::ATTRIBUTE_POSITION)
            .unwrap()
            .as_float3()
            .unwrap()
            .iter()
            .any(|p| p[0] > 1.)
    );
}
