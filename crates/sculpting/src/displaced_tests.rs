use crate::chunking::ChunkedMesh;
use crate::{
    BrushInput, BrushPreset, ChunkId, Displacement, Operation, PipelineConfig, SculptingPipeline,
    TessellationConfig, TessellationMode, test_mesh,
};
use bevy::mesh::{Mesh, VertexAttributeValues};
use bevy::prelude::{Cuboid, Meshable, Sphere};
use glam::Vec3;
use painting::HeightMap;
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

/// Waves over the texture, up to a tenth of a unit.
fn waves() -> Arc<HeightMap> {
    let size = 128;
    let height = |i: usize| {
        let (x, y) = ((i % size) as f32, (i / size) as f32);
        0.05 * ((x * 0.35).sin() + (y * 0.23).cos())
    };
    let values = (0..size * size).map(height).collect();
    Arc::new(HeightMap::new((size as u32, size as u32), values))
}

fn positions(mesh: &Mesh) -> &[[f32; 3]] {
    match mesh.attribute(Mesh::ATTRIBUTE_POSITION) {
        Some(VertexAttributeValues::Float32x3(values)) => values,
        _ => panic!("missing positions"),
    }
}

/// Corners of all triangles with their place, in canonical order.
fn triangles<'a>(meshes: impl IntoIterator<Item = &'a Mesh>) -> Vec<[[u32; 3]; 3]> {
    let mut all: Vec<_> = meshes
        .into_iter()
        .flat_map(|mesh| {
            let at = positions(mesh);
            let indices: Vec<_> = mesh.indices().unwrap().iter().collect();
            let corners = indices.as_chunks::<3>().0.to_vec();
            corners.into_iter().map(|corners| {
                let mut triangle = corners.map(|i| at[i].map(f32::to_bits));
                let first = (0..3).min_by_key(|&c| triangle[c]).unwrap();
                triangle.rotate_left(first);
                triangle
            })
        })
        .collect();
    all.sort_unstable();
    all
}

/// All chunks as if nothing had been shown before.
fn afresh(mesh: &ChunkedMesh, displacement: &Displacement) -> Vec<[[u32; 3]; 3]> {
    let mut mesh = mesh.clone();
    mesh.chunks.values_mut().for_each(|c| c.mark_moved());
    let meshes = mesh.take_changed_meshes_moved(Some(displacement));
    triangles(meshes.iter().map(|(_, mesh)| mesh))
}

/// Every edge has a counterpart in the other direction, unless the surface is open.
fn open_edges(triangles: &[[[u32; 3]; 3]]) -> usize {
    let mut edges: HashMap<_, i32> = HashMap::new();
    for t in triangles {
        for i in 0..3 {
            let (a, b) = (t[i], t[(i + 1) % 3]);
            let (key, way) = if a < b { ((a, b), 1) } else { ((b, a), -1) };
            *edges.entry(key).or_default() += way;
        }
    }
    edges.values().filter(|count| **count != 0).count()
}

#[test]
fn chunks_seams_and_hard_edges_stay_closed_when_height_moves_them() {
    let map = waves();
    let sphere = Sphere::new(1.0).mesh().uv(48, 24);
    let cube = Mesh::from(Cuboid::new(1.0, 1.0, 1.0));
    for (source, faces) in [(&sphere, 300), (&sphere, 90), (&cube, 3000), (&cube, 3)] {
        for amount in [1.0, -0.7] {
            let mesh = test_mesh(source, faces);
            assert_eq!(
                open_edges(&afresh(&mesh, &Displacement::new(map.clone(), 0.0))),
                0
            );
            let moved = afresh(&mesh, &Displacement::new(map.clone(), amount));
            assert_eq!(open_edges(&moved), 0, "{faces} {amount}");
        }
    }
}

#[test]
fn smooth_vertices_move_along_their_normal_by_the_height_at_their_texel() {
    let map = waves();
    let mesh = test_mesh(&Sphere::new(1.0).mesh().uv(48, 24), 300);
    let displacement = Displacement::new(map.clone(), 0.5);
    let mut tested = 0;
    for chunk in mesh.chunks.values() {
        let places = displacement.places(&mesh, chunk);
        for face in 0..chunk.face_count() as u32 {
            for corner in 0..3 {
                let vertex = chunk.mesh.triangles()[face as usize][corner as usize];
                let uv = chunk.mesh.uv(face * 3 + corner).unwrap();
                // The poles and the seam of a ball have several texels.
                if uv.x < 0.01 || uv.x > 0.99 || uv.y < 0.03 || uv.y > 0.97 {
                    continue;
                }
                let base = chunk.mesh.positions()[vertex as usize];
                let normal = chunk.mesh.normals()[vertex as usize];
                let wanted = base + normal * (map.sample(uv) * 0.5);
                assert!(places[vertex as usize].distance(wanted) < 1e-6);
                tested += 1;
            }
        }
    }
    assert!(tested > 5000);
}

#[test]
fn strokes_update_the_moved_surface_as_if_it_was_made_anew() {
    let displacement = Displacement::new(waves(), 1.0);
    for source in [
        Sphere::new(1.0).mesh().uv(48, 24).into(),
        Mesh::from(Cuboid::new(1.2, 1.2, 1.2)),
    ] {
        let mut mesh = test_mesh(&source, 200);
        while mesh.total_face_count() < 700 {
            mesh = Operation::Subdivide.apply(&mesh).unwrap();
        }
        let mut live: BTreeMap<ChunkId, Mesh> = BTreeMap::new();
        let mut follow = |mesh: &mut ChunkedMesh| {
            live.extend(mesh.take_changed_meshes_moved(Some(&displacement)));
            live.retain(|id, _| mesh.chunks.contains_key(id));
            let live = triangles(live.values());
            assert!(live == afresh(mesh, &displacement), "a chunk was forgotten");
            assert_eq!(open_edges(&live), 0);
        };
        follow(&mut mesh);
        let config = PipelineConfig {
            tessellation_enabled: false,
            tessellation_config: TessellationConfig {
                mode: TessellationMode::BudgetCurvature,
                curvature_split_threshold: 0.01,
                ..Default::default()
            },
            ..Default::default()
        };
        let brush = BrushPreset {
            radius: 0.3,
            ..BrushPreset::push()
        };
        let mut pipeline = SculptingPipeline::with_config(brush, config);
        let mut touched = 0;
        for step in 0..12u64 {
            pipeline.config.tessellation_enabled = step % 3 == 2;
            let angle = step as f32 * 0.4;
            let way = Vec3::new(angle.cos(), 0.3 * angle.sin(), angle.sin()).normalize();
            // The pointer meets the moved surface; the dab goes to the place below.
            let hit = mesh.raycast_moved(way * 4.0, -way, &displacement).unwrap();
            let input = BrushInput {
                position: hit.position,
                normal: hit.normal,
                pressure: 1.0,
                timestamp_ms: step,
            };
            pipeline.begin_stroke(1, input);
            touched += pipeline.process_input(input, &mut mesh).vertices_modified;
            follow(&mut mesh);
            match step % 5 {
                4 => pipeline.cancel_stroke(&mut mesh),
                _ => assert!(pipeline.end_stroke(&mut mesh).rejected.is_none()),
            }
            follow(&mut mesh);
            if step % 7 == 6 {
                pipeline.restore_history(&mut mesh, false).unwrap();
                follow(&mut mesh);
            }
        }
        assert!(touched > 100, "{touched}");
    }
}

#[test]
fn rays_meet_what_is_shown_and_know_the_place_below() {
    let displacement = Displacement::new(waves(), 1.0);
    for faces in [90, 3000] {
        let mesh = test_mesh(&Sphere::new(1.0).mesh().uv(96, 48), faces);
        let all: Vec<[Vec3; 3]> = afresh(&mesh, &displacement)
            .iter()
            .map(|t| t.map(|p| Vec3::from_array(p.map(f32::from_bits))))
            .collect();
        for i in 0..200 {
            let turn = i as f32 * 2.4;
            let up = 1.0 - 2.0 * (i as f32 + 0.5) / 200.0;
            let flat = (1.0 - up * up).sqrt();
            let way = Vec3::new(turn.cos() * flat, up, turn.sin() * flat);
            let side = way.any_orthonormal_vector();
            let origin = way * 3.0 + side * 0.4;
            let hit = mesh.raycast_moved(origin, -way, &displacement).unwrap();
            assert!(hit.seen.distance(origin - way * hit.distance) < 1e-5);
            // No triangle of the whole surface is nearer.
            let nearest = all.iter().filter_map(|&[a, b, c]| {
                let normal = (b - a).cross(c - a);
                let t = (a - origin).dot(normal) / (-way).dot(normal);
                let p = origin - way * t;
                let inside = [(a, b), (b, c), (c, a)]
                    .iter()
                    .all(|(a, b)| (b - a).cross(p - a).dot(normal) >= 0.0);
                (inside && t > 0.0).then_some(t)
            });
            let nearest = nearest.fold(f32::INFINITY, f32::min);
            assert!(
                (nearest - hit.distance).abs() < 1e-4,
                "{nearest} {}",
                hit.distance
            );
            assert!(hit.position.distance(hit.seen) < 0.13);
            assert!(mesh.seen(&hit, &displacement).distance(hit.seen) < 1e-6);
        }
    }
}
