use super::*;
use crate::{BrushPreset, SculptingPipeline};
use bevy::prelude::{Cuboid, Mesh, Meshable, Plane3d, Sphere, Torus};

fn import(mesh: impl Into<Mesh>) -> ChunkedMesh {
    ChunkedMesh::from_bevy_mesh(&mesh.into()).unwrap()
}

fn sphere(rings: u32) -> ChunkedMesh {
    import(Sphere::new(1.0).mesh().uv(rings * 2, rings))
}

fn apply(mesh: &ChunkedMesh, operation: Operation) -> ChunkedMesh {
    let result = operation.apply(mesh).unwrap();
    validate_sculpt_surface(&result).unwrap();
    result
}

fn volume(mesh: &ChunkedMesh) -> f32 {
    let surface = mesh.surface();
    let tetrahedra = surface.triangles.iter().map(|corners| {
        let [a, b, c] = corners.map(|v| surface.positions[v as usize]);
        a.dot(b.cross(c)) / 6.0
    });
    tetrahedra.sum()
}

fn open_edges(mesh: &ChunkedMesh) -> usize {
    let mesh = mesh.surface().connected().unwrap();
    mesh.twins
        .as_flattened()
        .iter()
        .filter(|twin| **twin == NONE)
        .count()
}

fn set_mask(mesh: &mut ChunkedMesh, mask: impl Fn(Vec3) -> f32) {
    let mut surface = mesh.surface();
    surface.mask = surface.positions.iter().map(|p| mask(*p)).collect();
    *mesh = surface.into_chunks(mesh.config.clone()).unwrap();
}

#[test]
fn subdividing_quadruples_faces_and_rounds() {
    let mut mesh = import(Cuboid::new(2.0, 2.0, 2.0));
    for step in 1..=4 {
        mesh = apply(&mesh, Operation::Subdivide);
        assert_eq!(mesh.total_face_count(), 12 * 4usize.pow(step));
        assert_eq!(mesh.total_vertex_count(), 6 * 4usize.pow(step) + 2);
    }
    // A subdivided cube is a round body between its center and its corners.
    let radii: Vec<f32> = mesh
        .surface()
        .positions
        .iter()
        .map(|p| p.length())
        .collect();
    let low = radii.iter().copied().fold(f32::MAX, f32::min);
    let high = radii.iter().copied().fold(0.0, f32::max);
    assert!(low > 0.5 && high < 1.3 && high / low < 1.5, "{low} {high}");
    assert_eq!(open_edges(&mesh), 0);

    // Texture coordinates stay with the surface, masked parts keep their shape.
    let mut masked = import(Cuboid::new(2.0, 2.0, 2.0));
    let uvs = |mesh: &ChunkedMesh| {
        let surface = mesh.surface();
        let area = |uv: &[glam::Vec2; 3]| (uv[1] - uv[0]).perp_dot(uv[2] - uv[0]).abs();
        surface.uvs.iter().map(area).sum::<f32>()
    };
    let before = uvs(&masked);
    set_mask(&mut masked, |_| 1.0);
    let fine = apply(&masked, Operation::Subdivide);
    assert!((uvs(&fine) - before).abs() < 1e-4);
    assert!((volume(&fine) - 8.0).abs() < 1e-4);
    assert!(fine.is_masked());
}

#[test]
fn an_open_sheet_keeps_its_border_when_subdivided() {
    let mesh = import(Plane3d::default().mesh().size(2.0, 2.0).subdivisions(3));
    let fine = apply(&mesh, Operation::Subdivide);
    assert_eq!(open_edges(&fine), open_edges(&mesh) * 2);
    assert!(fine.surface().positions.iter().all(|p| p.y.abs() < 1e-6));
}

#[test]
fn a_remesh_is_closed_even_and_joins_overlapping_parts() {
    // Two overlapping balls and one that lies completely inside.
    let mut mesh = Sphere::new(1.0).mesh().uv(64, 32);
    for (at, size) in [(Vec3::X * 1.2, 0.8), (Vec3::ZERO, 0.4)] {
        let other = Sphere::new(size).mesh().uv(48, 24).translated_by(at);
        mesh.merge(&other).unwrap();
    }
    let mesh = import(mesh);
    for faces in [3_000, 40_000] {
        let result = apply(&mesh, Operation::Remesh { faces });
        let count = result.total_face_count();
        assert!(
            count.abs_diff(faces) < faces / 10,
            "{faces} requested, {count} made"
        );
        assert_eq!(open_edges(&result), 0);
        // Volume of the union: two balls less the lens they share.
        let (r, s, d) = (1.0f32, 0.8f32, 1.2f32);
        let lens = std::f32::consts::PI
            * (r + s - d).powi(2)
            * (d * d + 2.0 * d * s - 3.0 * s * s + 2.0 * d * r + 6.0 * r * s - 3.0 * r * r)
            / (12.0 * d);
        let union = 4.0 / 3.0 * std::f32::consts::PI * (1.0 + s.powi(3)) - lens;
        let made = volume(&result);
        assert!((made - union).abs() < 0.04 * union, "{made} {union}");
        let surface = result.surface();
        let mut lengths: Vec<f32> = surface
            .triangles
            .iter()
            .flat_map(|t| {
                let [a, b, c] = t.map(|v| surface.positions[v as usize]);
                [a.distance(b), b.distance(c), c.distance(a)]
            })
            .collect();
        lengths.sort_by(f32::total_cmp);
        let at = |share: usize| lengths[lengths.len() * share / 100];
        assert!(at(98) / at(5) < 4.0, "{} {}", at(5), at(98));
        // Every vertex lies on one of the balls.
        for p in &surface.positions {
            let away = (p.length() - 1.0).abs();
            let away = away.min((p.distance(Vec3::X * 1.2) - 0.8).abs());
            assert!(away < at(98), "{p} is {away} away");
        }
    }
}

#[test]
fn a_remesh_of_a_smooth_surface_is_smooth() {
    let result = apply(&sphere(200), Operation::Remesh { faces: 60_000 });
    let surface = result.surface();
    // How far the shading of a sphere is off, in degrees.
    let mut off: Vec<f32> = surface
        .positions
        .iter()
        .zip(&surface.normals)
        .map(|(p, n)| p.angle_between(*n).to_degrees())
        .collect();
    off.sort_by(f32::total_cmp);
    let at = |share: usize| off[off.len() * share / 1000];
    // Without pulling points back onto the surface these are 2.1 and 3.8.
    assert!(at(950) < 1.0 && at(999) < 2.5, "{} {}", at(950), at(999));
}

#[test]
fn remeshing_closes_openings_and_survives_any_shape() {
    let mut open = Sphere::new(1.0).mesh().uv(32, 16);
    let Some(bevy::mesh::Indices::U32(indices)) = open.indices_mut() else {
        panic!()
    };
    indices.truncate(indices.len() * 3 / 4);
    let result = apply(&import(open), Operation::Remesh { faces: 5_000 });
    assert_eq!(open_edges(&result), 0);
    for mesh in [
        import(Torus::new(0.3, 1.0)),
        import(Cuboid::new(1.0, 1.0, 1.0)),
        // Flat and long.
        import(Cuboid::new(0.2, 1.0, 5.0)),
    ] {
        let result = apply(&mesh, Operation::Remesh { faces: 20_000 });
        assert_eq!(open_edges(&result), 0);
        let change = volume(&result) / volume(&mesh);
        assert!((0.8..1.2).contains(&change), "{change}");
    }
    // Nothing remains of a sheet that is thinner than the grid.
    let sheet = import(Cuboid::new(1e-4, 1.0, 5.0));
    let remesh = Operation::Remesh { faces: 1_000 };
    assert_eq!(remesh.apply(&sheet).unwrap_err(), OperationError::Empty);
    // Noise strong enough to push the surface through itself everywhere.
    let mut wild = sphere(40).surface();
    for (i, p) in wild.positions.iter_mut().enumerate() {
        let turn = (i as f32 * 12.9898).sin() * 43758.547;
        *p *= 1.0 + 0.5 * turn.fract();
    }
    let wild = wild.into_chunks(ChunkConfig::default()).unwrap();
    let result = apply(&wild, Operation::Remesh { faces: 30_000 });
    assert_eq!(open_edges(&result), 0);
}

#[test]
fn a_remesh_keeps_the_mask_and_refuses_too_much() {
    let mut mesh = sphere(32);
    set_mask(&mut mesh, |p| if p.y > 0.0 { 1.0 } else { 0.0 });
    let surface = apply(&mesh, Operation::Remesh { faces: 10_000 }).surface();
    for (p, mask) in surface.positions.iter().zip(&surface.mask) {
        if p.y.abs() > 0.15 {
            assert_eq!(*mask > 0.5, p.y > 0.0, "{p} {mask}");
        }
    }
    let faces = MOST_FACES + 1;
    assert_eq!(
        Operation::Remesh { faces }.apply(&mesh).unwrap_err(),
        OperationError::TooLarge
    );
}

#[test]
fn decimation_reaches_its_share_and_keeps_the_shape() {
    // Several chunks, so both rounds run.
    let mesh = sphere(180);
    assert!(mesh.chunk_count() > 10);
    for ratio in [0.5, 0.1] {
        let result = apply(&mesh, Operation::Decimate { ratio });
        let made = result.total_face_count() as f32 / mesh.total_face_count() as f32;
        assert!((made / ratio - 1.0).abs() < 0.1, "{ratio}: {made}");
        for p in &result.surface().positions {
            assert!((p.length() - 1.0).abs() < 0.01, "{ratio}: {p}");
        }
        assert!((volume(&result) / volume(&mesh) - 1.0).abs() < 0.01);
        assert_eq!(open_edges(&result), 0);
    }
}

#[test]
fn decimation_spends_faces_where_the_shape_is() {
    // A cube of many faces needs almost none of them.
    let mut cube = Mesh::from(Cuboid::new(2.0, 2.0, 2.0));
    cube.remove_attribute(Mesh::ATTRIBUTE_UV_0);
    let mut mesh = import(cube);
    set_mask(&mut mesh, |_| 1.0);
    for _ in 0..5 {
        mesh = apply(&mesh, Operation::Subdivide);
    }
    set_mask(&mut mesh, |_| 0.0);
    let result = apply(&mesh, Operation::Decimate { ratio: 0.02 });
    assert!(result.total_face_count() < mesh.total_face_count() / 30);
    assert!((volume(&result) - 8.0).abs() < 0.02, "{}", volume(&result));

    // Masked parts keep every face.
    set_mask(&mut mesh, |p| if p.x > 0.0 { 1.0 } else { 0.0 });
    let result = apply(&mesh, Operation::Decimate { ratio: 0.6 }).surface();
    let count = |surface: &SurfaceMesh| surface.positions.iter().filter(|p| p.x > 0.0).count();
    assert_eq!(count(&result), count(&mesh.surface()));
}

#[test]
fn symmetrizing_copies_the_chosen_side() {
    // An egg that is off center, so each side gives another result.
    let mut egg = sphere(24).surface();
    for p in &mut egg.positions {
        p.x = p.x * if p.x > 0.0 { 1.6 } else { 0.7 } + 0.05;
    }
    let egg = egg.into_chunks(ChunkConfig::default()).unwrap();
    for positive in [true, false] {
        let result = apply(&egg, Operation::Symmetrize { axis: 0, positive });
        assert_eq!(open_edges(&result), 0);
        let surface = result.surface();
        let high = surface
            .positions
            .iter()
            .map(|p| p.x)
            .fold(f32::MIN, f32::max);
        let low = surface
            .positions
            .iter()
            .map(|p| p.x)
            .fold(f32::MAX, f32::min);
        let expected = if positive { 1.65 } else { 0.65 };
        assert!((high - expected).abs() < 0.03 && (high + low).abs() < 1e-6);
        assert!(volume(&result) > 0.0);
        let mut points: Vec<_> = surface.positions.iter().map(|p| p.to_array()).collect();
        let mut images: Vec<_> = points.iter().map(|p| [0.0 - p[0], p[1], p[2]]).collect();
        let order = |a: &[f32; 3], b: &[f32; 3]| a.partial_cmp(b).unwrap();
        points.sort_by(order);
        images.sort_by(order);
        assert_eq!(points, images);
    }
    // Along the other axes, and when the plane runs through vertices or faces.
    for axis in 0..3 {
        let sphere = apply(
            &sphere(16),
            Operation::Symmetrize {
                axis,
                positive: true,
            },
        );
        assert_eq!(open_edges(&sphere), 0);
        let cube = import(Cuboid::new(1.0, 1.0, 1.0));
        let cube = apply(
            &cube,
            Operation::Symmetrize {
                axis,
                positive: true,
            },
        );
        assert!((volume(&cube) - 1.0).abs() < 1e-5);
    }
    let mut away = sphere(8).surface();
    away.positions.iter_mut().for_each(|p| p.y -= 3.0);
    let away = away.into_chunks(ChunkConfig::default()).unwrap();
    let operation = |positive| Operation::Symmetrize { axis: 1, positive };
    assert_eq!(
        operation(true).apply(&away).unwrap_err(),
        OperationError::Empty
    );
    let both = apply(&away, operation(false));
    assert_eq!(both.total_face_count(), away.total_face_count() * 2);
}

#[test]
fn filters_do_what_their_names_say_and_respect_the_mask() {
    let mut rough = sphere(32).surface();
    for (i, p) in rough.positions.iter_mut().enumerate() {
        *p *= 1.0 + 0.01 * (i as f32 * 7.7).sin();
    }
    let mut mesh = rough.into_chunks(ChunkConfig::default()).unwrap();
    set_mask(&mut mesh, |p| if p.y > 0.5 { 1.0 } else { 0.0 });
    let before = mesh.surface();
    let run = |filter, amount| apply(&mesh, Operation::Filter { filter, amount }).surface();
    // Mean difference in height along the edges where nothing is masked.
    let roughness = |surface: &SurfaceMesh| {
        let (mut sum, mut count) = (0.0, 0.0);
        for corners in &surface.triangles {
            let at = corners.map(|v| surface.positions[v as usize]);
            if at.iter().all(|p| p.y < 0.3) {
                sum += (at[0].length() - at[1].length()).abs();
                count += 1.0;
            }
        }
        sum / count
    };
    for filter in [
        Filter::Smooth,
        Filter::Sharpen,
        Filter::Inflate,
        Filter::Relax,
        Filter::Noise,
    ] {
        let after = run(filter, 0.5);
        assert_eq!(before.triangles, after.triangles);
        assert_ne!(before.positions, after.positions, "{filter:?}");
        for ((a, b), mask) in before
            .positions
            .iter()
            .zip(&after.positions)
            .zip(&before.mask)
        {
            assert!(*mask == 0.0 || a == b, "{filter:?}");
        }
        assert_eq!(run(filter, 0.0).positions, before.positions);
    }
    let start = roughness(&before);
    assert!(roughness(&run(Filter::Smooth, 1.0)) < start * 0.3);
    assert!(roughness(&run(Filter::Sharpen, 1.0)) > start * 1.3);
    assert!(roughness(&run(Filter::Noise, 1.0)) > start);
    let mean = |s: &SurfaceMesh| {
        s.positions.iter().map(|p| p.length()).sum::<f32>() / s.positions.len() as f32
    };
    assert!(mean(&run(Filter::Inflate, 0.5)) > mean(&before) + 0.02);
}

#[test]
fn mask_operations_change_only_the_mask() {
    let mut mesh = sphere(24);
    set_mask(&mut mesh, |p| if p.y > 0.3 { 0.8 } else { 0.0 });
    let before = mesh.surface();
    let run = |operation| {
        let after = apply(&mesh, Operation::Mask(operation)).surface();
        assert_eq!(before.positions, after.positions);
        after
    };
    let total = |surface: &SurfaceMesh| surface.mask.iter().sum::<f32>();
    assert!(run(MaskOperation::Clear).mask.is_empty());
    assert!(run(MaskOperation::Fill).mask.iter().all(|m| *m == 1.0));
    let inverted = run(MaskOperation::Invert);
    for (a, b) in before.mask.iter().zip(&inverted.mask) {
        assert!((a + b - 1.0).abs() < 1e-6);
    }
    assert!(total(&run(MaskOperation::Grow)) > total(&before));
    assert!(total(&run(MaskOperation::Shrink)) < total(&before));
    let between = |s: &SurfaceMesh| s.mask.iter().filter(|m| (0.1..0.7).contains(*m)).count();
    assert!(between(&run(MaskOperation::Blur)) > between(&before));
    assert!(run(MaskOperation::Sharpen).mask.iter().any(|m| *m > 0.97));
}

#[test]
fn an_operation_is_one_undo_step() {
    let mut mesh = sphere(24);
    let mut pipeline = SculptingPipeline::new(BrushPreset::push());
    pipeline.reset_history(3, &mut mesh, None).unwrap();
    let original = mesh.clone();
    for operation in [
        Operation::Subdivide,
        Operation::Remesh { faces: 2_000 },
        Operation::Decimate { ratio: 0.5 },
        Operation::Mask(MaskOperation::Fill),
    ] {
        let result = operation.apply(&mesh).unwrap();
        pipeline.install(&mut mesh, result.clone()).unwrap();
        assert!(mesh.same_authoritative_state(&result));
    }
    assert_eq!(pipeline.history_status().undo_strokes, 4);
    for _ in 0..4 {
        assert!(pipeline.restore_history(&mut mesh, false).unwrap());
    }
    assert!(mesh.same_authoritative_state(&original));
}
