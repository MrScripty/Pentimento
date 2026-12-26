use super::original::area;
use super::*;
use crate::{ChunkConfig, validate_sculpt_surface};
use bevy::prelude::{Cuboid, Cylinder, Mesh, MeshBuilder, Meshable, Plane3d, Sphere, Torus};
use glam::Vec3Swizzles;
use std::collections::HashMap;

fn import(mesh: impl Into<Mesh>) -> ChunkedMesh {
    ChunkedMesh::from_bevy_mesh(&mesh.into()).unwrap()
}

/// What makes a remesh good, measured from its faces alone.
pub(super) struct Quality {
    pub faces: usize,
    /// Share of faces with four sides, and of inner vertices with four faces.
    pub four_sided: f32,
    pub regular: f32,
    /// Largest distance between both surfaces, in edge lengths.
    pub away: f32,
    /// Share of the corners of four-sided faces within 30 degrees of a right angle.
    pub square: f32,
    pub surface: SurfaceMesh,
    pub polygons: crate::chunking::Polygons,
}

fn measure(before: &ChunkedMesh, settings: &FlowSettings, guides: &[GuideCurve]) -> Quality {
    let result = flow(before, settings, guides).unwrap();
    assessed(before, &result, &format!("of {}", settings.faces))
}

pub(super) fn assessed(before: &ChunkedMesh, result: &ChunkedMesh, name: &str) -> Quality {
    validate_sculpt_surface(result).unwrap();
    let surface = result.surface();
    let old = before.surface();
    let connected = |surface: &SurfaceMesh| surface.clone().connected().unwrap();
    let open = |surface: &SurfaceMesh| {
        let twins = connected(surface).twins;
        twins
            .as_flattened()
            .iter()
            .filter(|twin| **twin == NONE)
            .count()
    };
    assert_eq!(open(&old) == 0, open(&surface) == 0);
    // The same number of parts and handles.
    let characteristic = |surface: &SurfaceMesh| {
        let edges = (surface.triangles.len() * 3 + open(surface)) / 2;
        surface.positions.len() as i64 - edges as i64 + surface.triangles.len() as i64
    };
    assert_eq!(characteristic(&old), characteristic(&surface));

    let polygons = surface.polygons();
    let faces = polygons.faces.len();
    let size = (area(&old) / faces as f64).sqrt() as f32;
    let distance = |from: &SurfaceMesh, to: &SurfaceMesh, normals: bool| {
        let nearest = Nearest::new(to.positions.clone(), to.triangles.clone());
        from.triangles
            .par_iter()
            .map(|t| {
                let at = t.map(|v| from.positions[v as usize]);
                let middle = (at[0] + at[1] + at[2]) / 3.0;
                let normal = (at[1] - at[0]).cross(at[2] - at[0]).normalize_or_zero();
                let found = nearest.find(middle, size * 50.0, |_| true).unwrap();
                if normals {
                    let same = |t: u32| nearest.faces(t, normal);
                    let own = nearest.find(middle, size * 4.0, same).unwrap();
                    let [a, b, c] = nearest.corners(own.triangle);
                    let theirs = (b - a).cross(c - a).normalize_or_zero();
                    assert!(
                        normal.dot(theirs) > 0.0,
                        "a face is turned over at {middle}"
                    );
                }
                found.point.distance(middle) / size
            })
            .reduce(|| 0.0, f32::max)
    };
    let away = distance(&surface, &old, true).max(distance(&old, &surface, false));

    let mut around = vec![0; surface.positions.len()];
    let mut border = vec![false; around.len()];
    let mesh = connected(&surface);
    for edge in 0..mesh.face_count() as u32 * 3 {
        if mesh.twin(edge).is_none() {
            border[mesh.origin(edge) as usize] = true;
        }
    }
    let (mut square, mut angles) = (0, 0);
    for face in &polygons.faces {
        let own = polygons::corners(face);
        for (i, &v) in own.iter().enumerate() {
            around[v as usize] += 1;
            if own.len() == 4 {
                let at = |i: usize| surface.positions[own[i % 4] as usize];
                let angle = (at(i + 1) - at(i)).angle_between(at(i + 3) - at(i));
                angles += 1;
                square += usize::from((angle.to_degrees() - 90.0).abs() < 30.0);
            }
        }
    }
    let inner = (0..around.len()).filter(|v| !border[*v]);
    let regular = inner.clone().filter(|v| around[*v] == 4).count();
    let quality = Quality {
        faces,
        four_sided: polygons.faces.iter().filter(|f| f[3] != NONE).count() as f32 / faces as f32,
        regular: regular as f32 / inner.count() as f32,
        away,
        square: square as f32 / angles as f32,
        surface,
        polygons,
    };
    println!(
        "{} faces {name}: {:.3} four-sided, {:.3} regular, {:.3} away, {:.3} square",
        quality.faces, quality.four_sided, quality.regular, quality.away, quality.square,
    );
    quality
}

impl Quality {
    fn check(&self, wanted: usize, away: f32) {
        let ratio = self.faces as f32 / wanted as f32;
        assert!((0.85..1.15).contains(&ratio), "{} of {wanted}", self.faces);
        assert!(self.four_sided > 0.95, "{} four-sided", self.four_sided);
        assert!(self.regular > 0.9, "{} regular", self.regular);
        assert!(self.square > 0.9, "{} square", self.square);
        assert!(self.away < away, "{} away", self.away);
    }

    /// Edges between faces, without the diagonals inside them.
    fn edges(&self) -> Vec<[Vec3; 2]> {
        let mut edges = HashMap::new();
        for face in &self.polygons.faces {
            let own = polygons::corners(face);
            for (i, &a) in own.iter().enumerate() {
                let b = own[(i + 1) % own.len()];
                edges.insert(
                    (a.min(b), a.max(b)),
                    [a, b].map(|v| self.surface.positions[v as usize]),
                );
            }
        }
        edges.into_values().collect()
    }
}

fn faces(faces: usize) -> FlowSettings {
    FlowSettings {
        faces,
        ..Default::default()
    }
}

#[test]
fn a_ball_becomes_even_four_sided_faces() {
    let mesh = import(Sphere::new(1.0).mesh().uv(256, 128));
    for wanted in [300, 4000] {
        measure(&mesh, &faces(wanted), &[]).check(wanted, 0.2);
    }
}

#[test]
fn a_ring_keeps_its_hole() {
    let torus = Torus::new(0.6, 1.4).mesh();
    let mesh = import(torus.major_resolution(200).minor_resolution(100).build());
    let quality = measure(&mesh, &faces(3000), &[]);
    quality.check(3000, 0.2);
    // Every direction on it bends differently, so all edges can follow that.
    let mut astray = 0;
    let edges = quality.edges();
    for [a, b] in &edges {
        let middle = (*a + *b) * 0.5;
        let around = Vec3::Y.cross(middle).normalize();
        let along = (*b - *a).normalize().dot(around).abs();
        astray += usize::from((0.2..0.98).contains(&along));
    }
    assert!(
        astray * 10 < edges.len(),
        "{astray} of {} edges",
        edges.len()
    );
}

#[test]
fn a_cube_keeps_its_edges_and_corners() {
    let mesh = import(Cuboid::new(2.0, 2.0, 2.0));
    let quality = measure(&mesh, &faces(1500), &[]);
    quality.check(1500, 0.01);
    let surface = &quality.surface;
    let on_sides = |p: &Vec3| p.abs().to_array().iter().filter(|x| **x > 0.9999).count();
    assert_eq!(
        surface
            .positions
            .iter()
            .filter(|p| on_sides(p) == 3)
            .count(),
        8
    );
    // No face reaches around an edge.
    for corners in &surface.triangles {
        let [a, b, c] = corners.map(|v| surface.positions[v as usize]);
        let normal = (b - a).cross(c - a).normalize().abs();
        assert!(normal.max_element() > 0.9999, "{normal}");
    }
    assert!(
        surface
            .hard
            .iter()
            .zip(&surface.positions)
            .all(|(h, p)| *h == (on_sides(p) > 1))
    );
}

/// A line that winds around a cylinder of radius 1.
fn spiral() -> GuideCurve {
    let points = (0..=200).map(|i| {
        let t = i as f32 / 200.0;
        Vec3::new((t * 4.0).cos(), t * 3.4 - 1.7, (t * 4.0).sin())
    });
    GuideCurve {
        points: points.collect(),
        radius: 5.0,
        strength: 1.0,
    }
}

#[test]
fn edges_run_along_a_guide() {
    let round = Cylinder::new(1.0, 4.0).mesh().resolution(200);
    let mesh = import(round.segments(120).build());
    let guide = spiral();
    let quality = measure(&mesh, &faces(4000), std::slice::from_ref(&guide));
    quality.check(4000, 0.25);
    let size = (area(&mesh.surface()) / 4000.0).sqrt() as f32;
    let nearest = |p: Vec3| {
        let parts = guide.points.windows(2);
        let near = parts.map(|ends| {
            let way = ends[1] - ends[0];
            let share = ((p - ends[0]).dot(way) / way.length_squared()).clamp(0.0, 1.0);
            (p.distance(ends[0] + way * share), way.normalize())
        });
        near.min_by(|a, b| a.0.total_cmp(&b.0)).unwrap()
    };
    let (mut sum, mut count, mut covered) = (0.0, 0, 0.0);
    for [a, b] in quality.edges() {
        let (distance, way) = nearest((a + b) * 0.5);
        if distance > size * 1.5 {
            continue;
        }
        let along = (b - a).normalize().dot(way).abs().min(1.0);
        let angle = along.acos().min(along.asin()).to_degrees();
        sum += angle;
        count += 1;
        if nearest(a).0.max(nearest(b).0) < size * 0.05 && along > 0.95 {
            covered += a.distance(b);
        }
    }
    let mean = sum / count as f32;
    let length: f32 = guide.points.windows(2).map(|p| p[0].distance(p[1])).sum();
    println!("mean angle {mean}, {covered} of {length} on edges");
    assert!(
        count > 100 && mean < 8.0,
        "{mean} degrees over {count} edges"
    );
    // A row of edges lies on the line itself.
    assert!(covered > length * 0.93, "{covered} of {length}");
}

/// A sculpt with relief of several sizes.
pub(super) fn rough(rings: u32) -> ChunkedMesh {
    let mut surface = import(Sphere::new(1.0).mesh().uv(rings * 2, rings)).surface();
    let wave = |p: Vec3, scale: f32| {
        let q = p * scale;
        (q.x + 1.3 * q.y).sin() * (q.y - 0.7 * q.z + 1.0).sin() + (q.z + q.x * 0.6).cos() * 0.5
    };
    for p in &mut surface.positions {
        let relief = 0.12 * wave(*p, 4.0) + 0.03 * wave(*p, 17.0) + 0.006 * wave(*p, 71.0);
        *p = *p * Vec3::new(1.0, 1.5, 0.8) * (1.0 + relief);
    }
    surface.mask = surface
        .positions
        .iter()
        .map(|p| f32::from(p.y > 0.0))
        .collect();
    let config = ChunkConfig::for_faces(surface.triangles.len());
    surface.into_chunks(config).unwrap()
}

#[test]
fn a_rough_sculpt_becomes_regular_and_keeps_its_mask() {
    let mesh = rough(300);
    let quality = measure(&mesh, &faces(6000), &[]);
    quality.check(6000, 0.6);
    let surface = &quality.surface;
    let size = (area(surface) / 6000.0).sqrt() as f32;
    for (p, mask) in surface.positions.iter().zip(&surface.mask) {
        if p.y.abs() > size {
            assert_eq!(*mask > 0.5, p.y > 0.0, "{p}");
        }
    }
    // Smaller faces where it is masked, for the same number of them.
    let settings = FlowSettings {
        finer_in_mask: true,
        ..faces(6000)
    };
    let finer = measure(&mesh, &settings, &[]);
    let above = |quality: &Quality| {
        let middles = quality.surface.positions.iter();
        middles.filter(|p| p.y > 0.0).count() as f32 / quality.surface.positions.len() as f32
    };
    assert!(
        above(&finer) > above(&quality) + 0.1,
        "{} {}",
        above(&finer),
        above(&quality)
    );
}

#[test]
fn roughness_as_coarse_as_the_faces_is_no_obstacle() {
    // Many of its triangles meet at sharp angles, in lines too close for whole faces.
    let mesh = rough(70);
    for (wanted, adapt) in [(3000, 1.0), (5000, 1.0), (5000, 0.0)] {
        let settings = FlowSettings {
            adapt,
            ..faces(wanted)
        };
        let quality = measure(&mesh, &settings, &[]);
        assert!(quality.four_sided > 0.9, "{}", quality.four_sided);
    }
}

#[test]
fn an_open_sheet_keeps_its_border() {
    let mesh = import(Plane3d::default().mesh().size(4.0, 2.0).subdivisions(20));
    let quality = measure(&mesh, &faces(800), &[]);
    quality.check(800, 0.01);
    let corners = |surface: &SurfaceMesh| {
        let ends = surface.positions.iter();
        ends.filter(|p| p.x.abs() > 1.9999 && p.z.abs() > 0.9999)
            .count()
    };
    assert_eq!(corners(&quality.surface), 4);
}

#[test]
fn very_small_parts_do_not_disturb_the_rest() {
    let mut mesh = Sphere::new(1.0).mesh().uv(64, 32);
    let speck = Sphere::new(0.004)
        .mesh()
        .uv(12, 6)
        .translated_by(Vec3::X * 1.5);
    mesh.merge(&speck).unwrap();
    let result = flow(&import(mesh), &faces(500), &[]).unwrap();
    validate_sculpt_surface(&result).unwrap();
    let surface = result.surface();
    assert!((400..600).contains(&surface.polygons().faces.len()));
    // The speck is still there, with far fewer triangles.
    let speck = |t: &&[u32; 3]| surface.positions[t[0] as usize].x > 1.2;
    let left = surface.triangles.iter().filter(speck).count();
    assert!((4..60).contains(&left), "{left} triangles");
}

/// The welded sides of a cube from -1 to 1, moved by a function.
pub(super) fn boxed(steps: u32, change: impl Fn(Vec3) -> Vec3) -> SurfaceMesh {
    let mut places = HashMap::new();
    let mut surface = SurfaceMesh::default();
    for (normal, along, across) in [
        (Vec3::X, Vec3::Y, Vec3::Z),
        (Vec3::NEG_X, Vec3::Z, Vec3::Y),
        (Vec3::Y, Vec3::Z, Vec3::X),
        (Vec3::NEG_Y, Vec3::X, Vec3::Z),
        (Vec3::Z, Vec3::X, Vec3::Y),
        (Vec3::NEG_Z, Vec3::Y, Vec3::X),
    ] {
        let mut vertex = |i: u32, j: u32| {
            let share = |i: u32| i as f32 * 2.0 / steps as f32 - 1.0;
            let at = normal + along * share(i) + across * share(j);
            let key = at.to_array().map(|x| (x * 1e5).round() as i32);
            *places.entry(key).or_insert_with(|| {
                surface.positions.push(change(at));
                surface.normals.push(normal);
                surface.positions.len() as u32 - 1
            })
        };
        for i in 0..steps {
            for j in 0..steps {
                let corners = [(0, 0), (1, 0), (1, 1), (0, 1)];
                let [a, b, c, d] = corners.map(|(x, y)| vertex(i + x, j + y));
                surface.triangles.extend([[a, b, c], [a, c, d]]);
                surface.diagonals.extend([2, 0]);
            }
        }
    }
    surface
}

pub(super) fn chunks(surface: SurfaceMesh) -> ChunkedMesh {
    let config = ChunkConfig::for_faces(surface.triangles.len());
    surface.into_chunks(config).unwrap()
}

/// Whether a place belongs to the bumps of [`bumpy`].
pub(super) fn is_bumpy(p: Vec3) -> bool {
    p.y > 0.5 && p.xz().length() < 0.5
}

/// A flat box with fine bumps in the middle of its top.
pub(super) fn bumpy(steps: u32) -> SurfaceMesh {
    boxed(steps, |p| {
        let share = (1.0 - p.xz().length_squared() * 4.0).max(0.0);
        let bump = 0.15 + 0.05 * (p.x * 22.0).sin() * (p.z * 22.0).cos();
        p + Vec3::Y
            * if p.y > 0.999 {
                share * share * bump
            } else {
                0.0
            }
    })
}

/// Mean length of the edges at places that pass a test.
pub(super) fn edge_length(quality: &Quality, test: impl Fn(Vec3) -> bool) -> f32 {
    let lengths = quality.edges().into_iter();
    let lengths = lengths.filter(|[a, b]| test((*a + *b) * 0.5));
    let lengths: Vec<f32> = lengths.map(|[a, b]| a.distance(b)).collect();
    lengths.iter().sum::<f32>() / lengths.len() as f32
}

#[test]
fn flat_walls_get_few_large_faces_beside_fine_detail() {
    let mesh = chunks(bumpy(160));
    let flat = |p: Vec3| p.y < -0.5;
    let mut before = 1.0;
    for (adapt, largest, ratio) in [
        (0.0, 8.0, 0.8),
        (0.5, 8.0, 2.0),
        (1.0, 8.0, 4.0),
        (1.0, 20.0, 8.0),
    ] {
        let settings = FlowSettings {
            adapt,
            largest,
            ..faces(6000)
        };
        let quality = measure(&mesh, &settings, &[]);
        let made = edge_length(&quality, flat) / edge_length(&quality, is_bumpy);
        println!("{adapt} of {largest}: {made} times as long");
        assert!(made > ratio && made > before * 0.8, "{made}");
        assert!((0.8..1.2).contains(&(quality.faces as f32 / 6000.0)));
        assert!(quality.four_sided > 0.9, "{}", quality.four_sided);
        assert!(quality.regular > 0.7, "{}", quality.regular);
        before = made;
    }
}

#[test]
fn faces_get_smaller_along_sharp_edges_if_asked() {
    let round = Cylinder::new(1.0, 2.0).mesh().resolution(200);
    let mesh = import(round.segments(60).build());
    let rim = |p: Vec3| p.y.abs() > 0.97 && p.xz().length() > 0.97;
    let far = |p: Vec3| p.y.abs() < 0.4;
    let made = [false, true].map(|finer_at_edges| {
        let settings = FlowSettings {
            finer_at_edges,
            ..faces(3000)
        };
        let quality = measure(&mesh, &settings, &[]);
        quality.check(3000, 0.3);
        // Rows still run along the rims.
        let on_rim = quality
            .edges()
            .into_iter()
            .filter(|ends| ends.iter().all(|p| rim(*p)));
        let length: f32 = on_rim.map(|[a, b]| a.distance(b)).sum();
        assert!(
            (length / (4.0 * std::f32::consts::PI) - 1.0).abs() < 0.03,
            "{length}"
        );
        edge_length(&quality, rim) / edge_length(&quality, far)
    });
    assert!(made[0] > 0.8 && made[1] < 0.65, "{made:?}");
}

#[test]
fn a_guide_is_followed_across_large_faces() {
    let mesh = chunks(bumpy(160));
    // A wide bow on a flat side, where the faces are largest.
    let points = (0..=60).map(|i| {
        let t = i as f32 / 60.0 * 2.4 - 1.2;
        Vec3::new(t.sin() * 0.7, t.cos() * 0.8 - 0.7, 1.0)
    });
    let guide = GuideCurve {
        points: points.collect(),
        radius: 4.0,
        strength: 1.0,
    };
    let settings = FlowSettings {
        adapt: 1.0,
        largest: 12.0,
        ..faces(5000)
    };
    let quality = measure(&mesh, &settings, std::slice::from_ref(&guide));
    let near = |p: Vec3| {
        let parts = guide.points.windows(2).map(|ends| {
            let way = ends[1] - ends[0];
            let share = ((p - ends[0]).dot(way) / way.length_squared()).clamp(0.0, 1.0);
            p.distance(ends[0] + way * share)
        });
        parts.fold(f32::MAX, f32::min) < 0.01
    };
    let on_line = quality
        .edges()
        .into_iter()
        .filter(|ends| ends.iter().all(|p| near(*p)));
    let covered: f32 = on_line.map(|[a, b]| a.distance(b)).sum();
    let length: f32 = guide.points.windows(2).map(|p| p[0].distance(p[1])).sum();
    assert!(covered > length * 0.85, "{covered} of {length}");
    assert!(quality.four_sided > 0.9);
}

/// The largest distance between two surfaces as a share of the longest side, by its own
/// dense search.
fn distance(a: &ChunkedMesh, b: &ChunkedMesh) -> f32 {
    let [a, b] = [a, b].map(|mesh| mesh.surface());
    let nearest = |s: &SurfaceMesh| Nearest::new(s.positions.clone(), s.triangles.clone());
    let farthest = |from: &SurfaceMesh, to: &Nearest| {
        let points = from.triangles.par_iter().flat_map_iter(|t| {
            let [a, b, c] = t.map(|v| from.positions[v as usize]);
            [
                a,
                b,
                c,
                (a + b) * 0.5,
                (b + c) * 0.5,
                (c + a) * 0.5,
                (a + b + c) / 3.0,
            ]
        });
        let away = points.map(|p| to.find(p, 100.0, |_| true).unwrap().point.distance(p));
        away.reduce(|| 0.0, f32::max)
    };
    let side = |axis: usize| {
        let along = a.positions.iter().map(|p| p[axis]);
        along.clone().fold(f32::MIN, f32::max) - along.fold(f32::MAX, f32::min)
    };
    let side = side(0).max(side(1)).max(side(2));
    farthest(&a, &nearest(&b)).max(farthest(&b, &nearest(&a))) / side
}

#[test]
fn a_wanted_distance_decides_the_number_of_faces() {
    let shapes = [
        ("ball", import(Sphere::new(1.0).mesh().uv(256, 128)), 0.002),
        ("box", chunks(bumpy(120)), 0.002),
        ("sculpt", rough(200), 0.004),
        ("cube", import(Cuboid::new(2.0, 1.0, 1.0)), 0.001),
    ];
    for (name, mesh, wanted) in shapes {
        let original = Original::of(&mesh).unwrap();
        let made = [wanted, wanted * 3.0].map(|deviation| {
            let settings = FlowSettings {
                deviation: Some(deviation),
                ..Default::default()
            };
            let made = flow_from(&original, &settings, &[], &Cancel::default()).unwrap();
            validate_sculpt_surface(&made.mesh).unwrap();
            let away = distance(&mesh, &made.mesh);
            let count = made.mesh.surface().polygons().faces.len();
            println!(
                "{name} within {deviation}: {count} faces, {} ({away})",
                made.deviation
            );
            assert!(made.deviation <= deviation, "{name}: {}", made.deviation);
            assert!(away <= made.deviation * 1.1 + 1e-5, "{name}: {away}");
            count
        });
        assert!(name == "cube" || made[1] < made[0], "{name}: {made:?}");
    }
}

#[test]
fn a_cancelled_remesh_stops() {
    let original = Original::of(&rough(60)).unwrap();
    let cancel = Cancel::default();
    cancel.cancel();
    let error = flow_from(&original, &faces(1000), &[], &cancel).unwrap_err();
    assert_eq!(error, OperationError::Cancelled);
    let settings = ReduceSettings {
        keep: 0.5,
        deviation: None,
        quads: true,
    };
    let error = reduce_from(&original, &settings, &cancel).unwrap_err();
    assert_eq!(error, OperationError::Cancelled);
}

#[test]
fn results_do_not_depend_on_what_was_tried_before() {
    let mesh = rough(120);
    let guide = GuideCurve {
        points: vec![Vec3::new(-0.6, 0.8, 0.0), Vec3::Y, Vec3::new(0.6, 0.8, 0.0)],
        radius: 4.0,
        strength: 1.0,
    };
    let flow = |faces: usize, adapt: f32, guides: &[GuideCurve]| {
        let settings = FlowSettings {
            faces,
            adapt,
            ..Default::default()
        };
        Rebuild::Flow(settings, guides.to_vec())
    };
    let guides = std::slice::from_ref(&guide);
    let tried = [
        flow(1500, 0.0, &[]),
        flow(3000, 0.7, &[]),
        flow(3000, 0.7, guides),
        flow(1500, 0.0, guides),
    ];
    let cancel = Cancel::default();
    let mut planner = Planner::new(&mesh, &cancel).unwrap();
    for rebuild in tried.iter().chain(&tried) {
        planner.draft(rebuild, 2_000, &cancel).unwrap().unwrap();
        let made = planner.finished(rebuild, &cancel).unwrap();
        let Rebuild::Flow(settings, guides) = rebuild else {
            unreachable!();
        };
        let original = Original::of(&mesh).unwrap();
        let single = flow_from(&original, settings, guides, &cancel).unwrap();
        assert_eq!(made.mesh.surface(), single.mesh.surface());
        assert_eq!(made.deviation, single.deviation);
    }
}
