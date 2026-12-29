//! Regression fixtures for native sculpt picking.
use super::*;
use bevy::asset::RenderAssetUsages;
use bevy::camera::{ComputedCameraValues, RenderTargetInfo};
use bevy::mesh::{Indices, PrimitiveTopology};

fn surface(positions: Vec<[f32; 3]>, normals: Vec<[f32; 3]>, indices: Vec<u32>) -> ChunkedMesh {
    let mut mesh = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    );
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
    mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, normals);
    mesh.insert_indices(Indices::U32(indices));
    ChunkedMesh::from_bevy_mesh(&mesh).unwrap()
}

fn sphere() -> ChunkedMesh {
    ChunkedMesh::from_bevy_mesh(&Sphere::new(1.).mesh().uv(48, 24)).unwrap()
}

/// A 1000 x 1000 viewport looking down -Z from z = 4.
fn camera() -> (Camera, GlobalTransform) {
    let camera = Camera {
        computed: ComputedCameraValues {
            clip_from_view: bevy::math::proj::perspective_infinite_reverse(
                std::f32::consts::FRAC_PI_4,
                1.,
                0.1,
            ),
            target_info: Some(RenderTargetInfo {
                physical_size: UVec2::splat(1000),
                scale_factor: 1.,
            }),
            ..default()
        },
        ..default()
    };
    let transform = Transform::from_xyz(0., 0., 4.).looking_at(Vec3::ZERO, Vec3::Y);
    (camera, GlobalTransform::from(transform))
}

#[test]
fn nearest_of_two_close_shells_supplies_its_own_normal() {
    let mut normals = vec![Vec3::X.to_array(); 3];
    normals.extend([Vec3::Z.to_array(); 3]);
    let mesh = surface(
        vec![
            [0., 0., 0.],
            [1., 0., 0.],
            [0., 1., 0.],
            [0., 0., 0.0005],
            [1., 0., 0.0005],
            [0., 1., 0.0005],
        ],
        normals,
        vec![0, 1, 2, 3, 4, 5],
    );
    let ray = Ray3d::new(Vec3::new(0.25, 0.25, 1.), Dir3::NEG_Z);
    let hit = pick(&ray, &mesh, None, &GlobalTransform::IDENTITY).unwrap();
    let (point, normal) = (hit.position, hit.normal);
    assert!((point.z - 0.0005).abs() < 1e-7);
    assert_eq!(normal, Vec3::Z);
}

#[test]
fn normals_use_the_inverse_transpose_and_singular_transforms_miss() {
    let normal = Vec3::ONE.normalize();
    let mesh = surface(
        vec![[0., 0., 0.], [1., -1., 0.], [1., 0., -1.]],
        vec![normal.to_array(); 3],
        vec![0, 1, 2],
    );
    let transform = GlobalTransform::from(Transform::from_scale(Vec3::new(2., 1., 0.5)));
    let point = transform.transform_point(Vec3::new(0.5, -0.25, -0.25));
    let expected = Vec3::new(0.5, 1., 2.).normalize();
    let ray = Ray3d::new(point + expected * 3., Dir3::new(-expected).unwrap());
    let hit = pick(&ray, &mesh, None, &transform).unwrap();
    let (hit, actual) = (hit.position, hit.normal);
    assert!(hit.distance(point) < 1e-5);
    assert!(actual.distance(expected) < 1e-6);
    let singular = GlobalTransform::from(Transform::from_scale(Vec3::ZERO));
    assert!(pick(&ray, &mesh, None, &singular).is_none());
}

#[test]
fn a_fast_move_is_sampled_along_the_surface() {
    let (camera, camera_transform) = camera();
    let mesh = sphere();
    let view = PointerView {
        camera: &camera,
        camera_transform: &camera_transform,
        transform: &GlobalTransform::IDENTITY,
        displacement: None,
    };
    let (from, to) = (Vec2::new(250., 500.), Vec2::new(750., 500.));
    let start = view.hit(from, &mesh).unwrap();
    let mut trace = StrokeTrace::new(1, from, start, false, 0.0);
    let path: Vec<_> = trace.path(to, &view, 0.2).collect();
    assert!((8..=32).contains(&path.len()), "{}", path.len());
    assert_eq!(*path.last().unwrap(), to);
    for cursor in path {
        let sample = trace.sample(cursor, &view, &mesh).unwrap();
        assert!((sample.world_pos.length() - 1.).abs() < 0.01);
        assert!(!sample.landed);
    }
    // A tiny move needs no more than its own sample.
    assert_eq!(trace.path(to + Vec2::X, &view, 0.2).count(), 1);
}

#[test]
fn a_steadied_brush_trails_the_cursor_and_ignores_tremble() {
    let (camera, camera_transform) = camera();
    let mesh = sphere();
    let view = PointerView {
        camera: &camera,
        camera_transform: &camera_transform,
        transform: &GlobalTransform::IDENTITY,
        displacement: None,
    };
    let from = Vec2::new(400., 500.);
    let start = view.hit(from, &mesh).unwrap();
    let mut trace = StrokeTrace::new(1, from, start, false, 0.5);
    assert_eq!(trace.path(from + Vec2::Y * 20., &view, 0.2).count(), 0);
    let mut last = from;
    // A shaky line to the right becomes a straight one.
    for step in 1..=40 {
        let shake = if step % 2 == 0 { 6. } else { -6. };
        let cursor = from + Vec2::new(step as f32 * 5., shake);
        for at in trace.path(cursor, &view, 0.2) {
            trace.sample(at, &view, &mesh);
            last = at;
        }
    }
    assert!((last.x - (600. - 40.)).abs() < 3., "{last}");
    assert!((last.y - 500.).abs() < 2., "{last}");
}

#[test]
fn leaving_the_surface_lifts_the_brush_but_not_a_grab() {
    let (camera, camera_transform) = camera();
    let mesh = sphere();
    let view = PointerView {
        camera: &camera,
        camera_transform: &camera_transform,
        transform: &GlobalTransform::IDENTITY,
        displacement: None,
    };
    let center = Vec2::splat(500.);
    let hit = view.hit(center, &mesh).unwrap();
    let mut brush = StrokeTrace::new(1, center, hit, false, 0.0);
    assert!(brush.sample(Vec2::splat(2.), &view, &mesh).is_none());
    assert!(brush.sample(center, &view, &mesh).unwrap().landed);
    assert!(!brush.sample(center, &view, &mesh).unwrap().landed);

    let mut grab = StrokeTrace::new(2, center, hit, true, 0.0);
    let off = grab.sample(Vec2::new(990., 500.), &view, &mesh).unwrap();
    // Off the sphere, still at the depth of the grabbed point.
    assert!(off.world_pos.x > 1.1);
    assert!((off.world_pos.z - hit.position.z).abs() < 1e-4);
    assert!(!off.landed);
}

#[test]
#[ignore = "manual CPU benchmark; run with --release --ignored --nocapture"]
fn benchmark_sculpt_picking() {
    use std::hint::black_box;
    let mesh = ChunkedMesh::from_bevy_mesh(&Sphere::new(1.).mesh().uv(256, 128)).unwrap();
    let (camera, camera_transform) = camera();
    let view = PointerView {
        camera: &camera,
        camera_transform: &camera_transform,
        transform: &GlobalTransform::IDENTITY,
        displacement: None,
    };
    let cursors: Vec<_> = (0..128)
        .map(|step| {
            Vec2::new(
                (300 + step * 71 % 400) as f32,
                (300 + step * 53 % 400) as f32,
            )
        })
        .collect();
    let mut trials: Vec<_> = (0..7)
        .map(|_| {
            let start = std::time::Instant::now();
            for cursor in &cursors {
                black_box(view.hit(black_box(*cursor), &mesh)).unwrap();
            }
            start.elapsed().as_secs_f64() * 1000.
        })
        .collect();
    trials.sort_by(f64::total_cmp);
    println!(
        "sculpt_picking,triangles={},rays={},median_ms={:.6},min_ms={:.6},max_ms={:.6}",
        mesh.total_face_count(),
        cursors.len(),
        trials[3],
        trials[0],
        trials[6]
    );
}
