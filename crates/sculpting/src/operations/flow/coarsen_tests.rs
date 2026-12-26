use super::tests::{Quality, assessed, boxed, bumpy, chunks, edge_length, is_bumpy};
use super::*;
use crate::{Operation, validate_sculpt_surface};
use glam::{Vec2, Vec3Swizzles};

fn reduce(mesh: &ChunkedMesh, keep: f32, quads: bool) -> Rebuilt {
    let original = Original::of(mesh).unwrap();
    let settings = ReduceSettings {
        keep,
        deviation: None,
        quads,
    };
    let made = reduce_from(&original, &settings, &Cancel::default()).unwrap();
    validate_sculpt_surface(&made.mesh).unwrap();
    made
}

fn reduced(mesh: &ChunkedMesh, keep: f32) -> Quality {
    let quality = assessed(mesh, &reduce(mesh, keep, true).mesh, "reduced");
    let made = quality.surface.triangles.len() as f32 / mesh.total_face_count() as f32;
    assert!((made / keep - 1.0).abs() < 0.1, "{made} of {keep}");
    quality
}

/// An open sheet of squares with a round hill in the middle.
fn hill(steps: u32) -> SurfaceMesh {
    let mut surface = SurfaceMesh::default();
    for j in 0..=steps {
        for i in 0..=steps {
            let [x, z] = [i, j].map(|i| i as f32 / steps as f32 * 4.0 - 2.0);
            let away = Vec2::new(x, z).length();
            let height = (1.0 - away * away).max(0.0).powi(2) * 0.8;
            surface.positions.push(Vec3::new(x, height, z));
            surface.normals.push(Vec3::Y);
        }
    }
    for j in 0..steps {
        for i in 0..steps {
            let a = j * (steps + 1) + i;
            let (b, c, d) = (a + 1, a + steps + 1, a + steps + 2);
            surface.triangles.extend([[a, c, d], [a, d, b]]);
            surface.diagonals.extend([2, 0]);
        }
    }
    surface
}

#[test]
fn a_sheet_loses_its_flat_faces_first() {
    let mesh = chunks(hill(80));
    let is_hill = |p: Vec3| p.xz().length() < 0.8;
    for (keep, regular) in [(0.5, 0.75), (0.25, 0.65), (0.1, 0.5)] {
        let quality = reduced(&mesh, keep);
        assert!(quality.four_sided > 0.95, "{}", quality.four_sided);
        assert!(quality.regular > regular, "{}", quality.regular);
        let [hill, flat] = [true, false].map(|on| edge_length(&quality, |p| is_hill(p) == on));
        assert!(flat > hill * 1.2, "{keep}: {flat} {hill}");
        // The border stays where it was.
        let border = quality.surface.positions.iter();
        let border = border.filter(|p| p.xz().abs().max_element() > 1.9999);
        assert!(border.clone().all(|p| p.y == 0.0));
        let corners = border.filter(|p| p.xz().abs().min_element() > 1.9999);
        assert_eq!(corners.count(), 4);
        assert!(quality.away < 0.25, "{}", quality.away);
    }
}

#[test]
fn a_box_of_quads_becomes_rows_of_larger_quads() {
    let mesh = chunks(boxed(32, |p| p));
    let quality = reduced(&mesh, 0.1);
    assert_eq!(quality.four_sided, 1.0);
    // Only the corners of the box differ.
    let count = quality.surface.positions.len() as f32;
    assert!(quality.regular >= 1.0 - 8.5 / count, "{}", quality.regular);
    assert!(quality.away < 1e-3);
}

#[test]
fn detail_keeps_more_faces_than_flat_sides() {
    let mesh = chunks(bumpy(80));
    let quality = reduced(&mesh, 0.15);
    assert!(quality.four_sided > 0.95, "{}", quality.four_sided);
    let fine = edge_length(&quality, is_bumpy);
    let flat = edge_length(&quality, |p| p.y < -0.5);
    assert!(flat > fine * 2.0, "{flat} {fine}");
}

#[test]
fn what_is_masked_stays() {
    let mut surface = hill(60);
    surface.mask = surface
        .positions
        .iter()
        .map(|p| f32::from(p.x > 0.5))
        .collect();
    let quality = reduced(&chunks(surface.clone()), 0.5);
    let masked = |p: &&Vec3| p.x > 0.5;
    let old: Vec<_> = surface.positions.iter().filter(masked).collect();
    let new = quality.surface.positions.iter().filter(masked);
    assert_eq!(new.clone().count(), old.len());
    for p in new {
        assert!(old.iter().any(|q| q.distance(*p) < 1e-5), "{p}");
    }
}

#[test]
fn the_texture_stays_in_place() {
    // Two charts that meet in the middle of the sheet.
    let mut surface = hill(60);
    let place = |p: Vec3, right: bool| {
        Vec2::new(p.x * 0.1 + if right { 0.7 } else { 0.25 }, p.z * 0.2 + 0.5)
    };
    let of = |surface: &SurfaceMesh, t: &[u32; 3]| {
        let at = t.map(|v| surface.positions[v as usize]);
        at.map(|p| place(p, at[0].x + at[1].x + at[2].x > 0.0))
    };
    surface.uvs = surface.triangles.iter().map(|t| of(&surface, t)).collect();
    let mesh = chunks(surface);
    let quality = reduced(&mesh, 0.2);
    assert_eq!(quality.surface.uvs.len(), quality.surface.triangles.len());
    for (t, uvs) in quality.surface.triangles.iter().zip(&quality.surface.uvs) {
        for (uv, wanted) in uvs.iter().zip(of(&quality.surface, t)) {
            assert!(uv.distance(wanted) < 2e-3, "{uv} {wanted}");
        }
    }
}

#[test]
fn an_object_of_triangles_is_paired_first() {
    let mesh = crate::test_mesh(
        &bevy::prelude::Mesh::from(bevy::prelude::Sphere::new(1.0)),
        5000,
    );
    let settings = Operation::Subdivide.apply(&Operation::Subdivide.apply(&mesh).unwrap());
    let mesh = settings.unwrap();
    let quality = reduced(&mesh, 0.25);
    assert!(quality.four_sided > 0.9, "{}", quality.four_sided);
}

#[test]
fn reducing_stops_at_a_distance() {
    let mesh = chunks(bumpy(80));
    let original = Original::of(&mesh).unwrap();
    for quads in [true, false] {
        let made = [0.002, 0.01].map(|deviation| {
            let settings = ReduceSettings {
                keep: 0.5,
                deviation: Some(deviation),
                quads,
            };
            let made = reduce_from(&original, &settings, &Cancel::default()).unwrap();
            assert!(made.deviation <= deviation, "{}", made.deviation);
            made.mesh.total_face_count()
        });
        assert!(
            made[1] < made[0] && made[0] < mesh.total_face_count() / 2,
            "{made:?}"
        );
    }
}

#[test]
fn repeated_reducing_from_one_original_gives_the_same() {
    let mesh = chunks(bumpy(40));
    let original = Original::of(&mesh).unwrap();
    let run = |keep: f32| {
        let settings = ReduceSettings {
            keep,
            deviation: None,
            quads: true,
        };
        reduce_from(&original, &settings, &Cancel::default())
            .unwrap()
            .mesh
            .surface()
    };
    let first = run(0.3);
    assert_eq!(first, run(0.3));
    // Nor does it matter what was asked for before.
    let mut reducer = coarsen::Reducer::new(Arc::clone(&original));
    for keep in [0.05, 0.6, 0.3, 0.12, 0.3] {
        let settings = ReduceSettings {
            keep,
            deviation: None,
            quads: true,
        };
        let made = reducer.reduced(&settings, &Cancel::default()).unwrap();
        assert_eq!(made.mesh.surface(), run(keep), "{keep}");
    }
}

#[test]
fn crooked_faces_do_not_stop_the_reduction() {
    let mut surface = super::tests::rough(120).surface();
    surface.mask.clear();
    let mesh = chunks(surface);
    let quality = reduced(&mesh, 0.08);
    assert!(quality.four_sided > 0.9, "{}", quality.four_sided);
}
