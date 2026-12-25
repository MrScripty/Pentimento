use super::edit::CollapseCheck;
use super::*;

/// A closed grid-like surface: a tube bent into a ring, with every vertex of
/// valence six.
fn torus(n: u32, m: u32) -> TriMesh {
    let at = |i: u32, j: u32| (i % n) * m + j % m;
    let mut positions = Vec::new();
    for i in 0..n {
        for j in 0..m {
            let (u, v) = (
                i as f32 / n as f32 * std::f32::consts::TAU,
                j as f32 / m as f32 * std::f32::consts::TAU,
            );
            let r = 2.0 + v.cos() * 0.6;
            positions.push(Vec3::new(r * u.cos(), r * u.sin(), v.sin() * 0.6));
        }
    }
    let mut triangles = Vec::new();
    for i in 0..n {
        for j in 0..m {
            let [a, b, c, d] = [at(i, j), at(i + 1, j), at(i + 1, j + 1), at(i, j + 1)];
            triangles.extend([[a, b, c], [a, c, d]]);
        }
    }
    let uvs = triangles.iter().map(|_| [Vec2::ZERO; 3]).collect();
    TriMesh::new(positions.clone(), positions, triangles, uvs).unwrap()
}

fn assert_closed(mesh: &TriMesh, euler: i64) {
    mesh.validate().unwrap();
    assert!(mesh.twins.as_flattened().iter().all(|&twin| twin != NONE));
    let faces = mesh.face_count() as i64;
    assert_eq!(mesh.vertex_count() as i64 - faces * 3 / 2 + faces, euler);
}

#[test]
fn connecting_finds_neighbors_and_rejects_a_third_face() {
    let mesh = torus(8, 6);
    assert_closed(&mesh, 0);
    assert_eq!(mesh.neighbors(0).len(), 6);
    for edge in 0..mesh.triangles.len() as u32 * 3 {
        assert_eq!(
            mesh.find_edge(mesh.origin(edge), mesh.dest(edge)),
            Some(edge)
        );
    }
    assert_eq!(mesh.find_edge(0, 21), None);
    let fan = vec![[0, 1, 2], [1, 0, 3], [0, 1, 4]];
    let points = vec![Vec3::ZERO; 5];
    assert_eq!(
        TriMesh::new(points.clone(), points, fan, Vec::new()),
        Err(NonManifold)
    );
}

#[test]
fn repeated_edits_keep_a_closed_consistent_surface() {
    let mut mesh = torus(16, 12);
    mesh.set_mask(5, 1.0);
    // A fixed pseudo-random order reaches many different neighborhoods.
    let mut state = 1u32;
    let mut random = |limit: usize| {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (state >> 8) % limit as u32
    };
    let (mut splits, mut flips, mut merges) = (0, 0, 0);
    for round in 0..40 {
        for _ in 0..60 {
            let edge = random(mesh.triangles.len() * 3);
            if mesh.triangles[edge as usize / 3][0] == NONE {
                continue;
            }
            if round % 2 == 0 {
                let [a, b] = [mesh.origin(edge), mesh.dest(edge)];
                let middle = (mesh.positions[a as usize] + mesh.positions[b as usize]) * 0.5;
                splits += usize::from(mesh.split_edge(edge, middle, Vec3::Z).is_some());
                flips += usize::from(mesh.flip_edge(random(mesh.triangles.len() * 3)));
            } else if let CollapseCheck::Safe(position) = mesh.check_collapse(edge) {
                mesh.collapse_edge(edge, position);
                merges += 1;
            }
        }
        let before = mesh.positions.clone();
        let place = mesh.remove_dead();
        assert_eq!(place.len(), before.len());
        for (old, &new) in place.iter().enumerate() {
            if new != NONE {
                assert_eq!(mesh.positions[new as usize], before[old]);
            }
        }
        assert_closed(&mesh, 0);
    }
    assert!(
        splits > 500 && flips > 100 && merges > 200,
        "{splits} {flips} {merges}"
    );
    assert!(mesh.mask.iter().any(|&m| m > 0.0));
}

#[test]
fn an_open_border_splits_and_stays_open() {
    let points = vec![Vec3::ZERO, Vec3::X, Vec3::Y];
    let mut mesh = TriMesh::new(points.clone(), points, vec![[0, 1, 2]], Vec::new()).unwrap();
    assert_eq!(mesh.split_edge(0, Vec3::X * 0.5, Vec3::Z), Some(3));
    mesh.validate().unwrap();
    assert_eq!(mesh.triangles, [[0, 3, 2], [3, 1, 2]]);
    assert!(mesh.is_open(3));
    assert_eq!(mesh.neighbors(3).len(), 3);
}

#[test]
fn a_tetrahedron_does_not_collapse() {
    let points = vec![Vec3::ZERO, Vec3::X, Vec3::Y, Vec3::Z];
    let faces = vec![[0, 2, 1], [0, 1, 3], [1, 2, 3], [2, 0, 3]];
    let mesh = TriMesh::new(points.clone(), points, faces, Vec::new()).unwrap();
    for edge in 0..12 {
        assert_eq!(mesh.check_collapse(edge), CollapseCheck::Rejected);
    }
}

#[test]
fn a_merge_that_turns_or_flattens_a_remaining_face_is_found() {
    let points = [[0., 0.], [1., 0.], [0., 1.], [1., 1.], [2., 0.]];
    let points = points.map(|[x, y]| Vec3::new(x, y, 0.0)).to_vec();
    let faces = vec![[0, 1, 2], [1, 3, 2], [1, 4, 3]];
    let mesh = TriMesh::new(points.clone(), points, faces, Vec::new()).unwrap();
    let folds = |x, y| mesh.would_fold(0, 1, Vec3::new(x, y, 0.0));
    assert!(!folds(0.5, 0.0), "both faces that remain keep their side");
    assert!(folds(-2.0, 2.0), "a face turns over");
    assert!(folds(-1.0, 1.0), "a face loses its area");
    assert!(folds(f32::NAN, 0.0) && folds(f32::INFINITY, 0.0));
}
