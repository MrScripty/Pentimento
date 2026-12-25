use super::bake_height;
use crate::chunking::{ChunkedMesh, SurfaceMesh};
use crate::displaced::Displacement;
use crate::levels::LevelChange;
use crate::operations::{MaskOperation, Operation, OperationError};
use crate::{test_mesh, validate_sculpt_surface};
use bevy::mesh::Mesh;
use bevy::prelude::{Cuboid, Meshable, Sphere};
use glam::{Vec2, Vec3};
use painting::HeightMap;
use std::sync::Arc;

/// Hills over the texture, a tenth of a unit high.
fn hills() -> Arc<HeightMap> {
    let size = 256;
    let height = |i: usize| {
        let at = Vec2::new((i % size) as f32, (i / size) as f32) / size as f32;
        0.05 * (1.0 + (at.x * 25.0).sin() * (at.y * 19.0).cos())
    };
    let values = (0..size * size).map(height).collect();
    Arc::new(HeightMap::new((size as u32, size as u32), values))
}

/// Every vertex of a ball lies as far from the middle as its texel says.
fn check_places(ball: &SurfaceMesh, map: &HeightMap, amount: f32) {
    let mut worst = 0.0f32;
    for (corners, uvs) in ball.triangles.iter().zip(&ball.uvs) {
        for (vertex, uv) in corners.iter().zip(uvs) {
            // The poles and the seam belong to several texels.
            if uv.x < 0.02 || uv.x > 0.98 || uv.y < 0.05 || uv.y > 0.95 {
                continue;
            }
            let away = ball.positions[*vertex as usize].length() - 1.0;
            worst = worst.max((away - map.sample(*uv) * amount).abs());
        }
    }
    assert!(worst < 0.002, "{worst}");
}

#[test]
fn baked_geometry_lies_where_the_height_says() {
    let map = hills();
    for (splits, sectors) in [(0, 192), (1, 96)] {
        for amount in [1.0, -0.5] {
            let mesh = test_mesh(&Sphere::new(1.0).mesh().uv(sectors, sectors / 2), 700);
            let displacement = Displacement::new(map.clone(), amount);
            let baked = bake_height(&mesh, &displacement, splits).unwrap();
            assert_eq!(
                baked.total_face_count(),
                mesh.total_face_count() << (2 * splits)
            );
            assert_eq!(baked.uv_layout, mesh.uv_layout);
            validate_sculpt_surface(&baked).unwrap();
            check_places(&baked.surface(), &map, amount);
        }
    }
}

#[test]
fn hard_edges_and_four_sided_faces_survive() {
    let cube = test_mesh(&Mesh::from(Cuboid::new(1.0, 1.0, 1.0)), 100);
    let flat = Arc::new(HeightMap::new((4, 4), vec![0.25; 16]));
    let baked = bake_height(&cube, &Displacement::new(flat, 1.0), 2).unwrap();
    let surface = baked.surface();
    // Every side moved by the height and is still flat, up to its edges.
    assert_eq!(surface.triangles.len(), 12 * 16);
    for at in &surface.positions {
        assert!((at.abs().max_element() - 0.75).abs() < 1e-6, "{at}");
    }
    assert!((baked.bounds.max - Vec3::splat(0.75)).length() < 1e-6);
    let hard = surface.hard.iter().filter(|hard| **hard).count();
    assert!(hard >= 8 + 12 * 3, "{hard}");

    let sphere = ChunkedMesh::from_bevy_mesh(&Sphere::new(1.0).mesh().uv(32, 16)).unwrap();
    let settings = crate::FlowSettings {
        faces: 200,
        ..Default::default()
    };
    let quads = crate::flow(&sphere, &settings, &[]).unwrap();
    let still = Displacement::new(Arc::new(HeightMap::new((1, 1), vec![0.0])), 1.0);
    let finer = bake_height(&quads, &still, 1).unwrap();
    assert_eq!(finer.quad_count(), quads.quad_count() * 4);
}

#[test]
fn an_object_with_levels_gets_a_new_one_and_keeps_the_others() {
    let map = hills();
    let sphere = test_mesh(&Sphere::new(1.0).mesh().uv(48, 24), 300);
    let add = Operation::Level(LevelChange::Add);
    let mesh = add.apply(&sphere).unwrap();
    let displacement = Displacement::new(map, 1.0);
    let baked = bake_height(&mesh, &displacement, 1).unwrap();
    assert_eq!((baked.level(), baked.level_count()), (2, 3));
    validate_sculpt_surface(&baked).unwrap();
    // The same as without levels, which splits the shown surface directly.
    let plain = Operation::Level(LevelChange::DeleteLower)
        .apply(&mesh)
        .unwrap();
    assert_eq!(plain.level_count(), 1);
    let plain = bake_height(&plain, &displacement, 1).unwrap();
    let same_places = |a: &ChunkedMesh, b: &ChunkedMesh| {
        let (a, b) = (a.surface().positions, b.surface().positions);
        assert_eq!(a.len(), b.len());
        let nearest = |at: &Vec3| b.iter().map(|b| b.distance(*at)).fold(f32::MAX, f32::min);
        let worst = a.iter().step_by(37).map(nearest).fold(0.0, f32::max);
        assert!(worst < 1e-4, "{worst}");
    };
    same_places(&baked, &plain);
    // Going down and up again brings the detail back.
    let go = |mesh: &ChunkedMesh, level| {
        Operation::Level(LevelChange::Go(level))
            .apply(mesh)
            .unwrap()
    };
    let back = go(&go(&baked, 0), 2);
    same_places(&baked, &back);

    let lower = go(&mesh, 0);
    let refused = bake_height(&lower, &displacement, 1);
    assert!(matches!(refused, Err(OperationError::NotHighest)));
    assert_eq!(
        bake_height(&lower, &displacement, 0).unwrap().level_count(),
        2
    );
}

#[test]
fn a_mask_stays_where_it_was_and_does_not_hold_the_height_back() {
    let mesh = test_mesh(&Sphere::new(1.0).mesh().uv(96, 48), 700);
    let masked = Operation::Mask(MaskOperation::Fill).apply(&mesh).unwrap();
    let displacement = Displacement::new(hills(), 1.0);
    let baked = bake_height(&masked, &displacement, 1).unwrap();
    let plain = bake_height(&mesh, &displacement, 1).unwrap();
    assert_eq!(baked.surface().positions, plain.surface().positions);
    assert!(baked.surface().mask.iter().all(|mask| *mask == 1.0));
}
