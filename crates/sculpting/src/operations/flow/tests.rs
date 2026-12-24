use super::*;
use crate::{ChunkConfig, validate_sculpt_surface};
use bevy::prelude::{Cuboid, Cylinder, Mesh, MeshBuilder, Meshable, Plane3d, Sphere, Torus};
use std::collections::HashMap;

fn import(mesh: impl Into<Mesh>) -> ChunkedMesh {
    ChunkedMesh::from_bevy_mesh(&mesh.into()).unwrap()
}

/// What makes a remesh good, measured from its faces alone.
struct Quality {
    faces: usize,
    /// Share of faces with four sides, and of inner vertices with four faces.
    four_sided: f32,
    regular: f32,
    /// Largest distance between both surfaces, in edge lengths.
    away: f32,
    /// Share of the corners of four-sided faces within 30 degrees of a right angle.
    square: f32,
    surface: SurfaceMesh,
    polygons: crate::chunking::Polygons,
}

fn measure(before: &ChunkedMesh, settings: &FlowSettings, guides: &[GuideCurve]) -> Quality {
    let result = flow(before, settings, guides).unwrap();
    validate_sculpt_surface(&result).unwrap();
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
        // Large faces are tested with more than their middle.
        let long = to.triangles.iter().flat_map(|t| {
            let [a, b, c] = t.map(|v| to.positions[v as usize]);
            [a.distance(b), b.distance(c), c.distance(a)]
        });
        let cell = long.fold(size, f32::max).min(size * 20.0);
        let nearest = nearest::Nearest::new(to.positions.clone(), to.triangles.clone(), cell);
        from.triangles
            .par_iter()
            .map(|t| {
                let at = t.map(|v| from.positions[v as usize]);
                let middle = (at[0] + at[1] + at[2]) / 3.0;
                let normal = (at[1] - at[0]).cross(at[2] - at[0]).normalize_or_zero();
                let found = nearest.find(middle, size * 50.0, |_| true).unwrap();
                if normals {
                    let own = nearest.facing(middle, normal, size * 4.0).unwrap();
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
        "{} faces of {}: {:.3} four-sided, {:.3} regular, {:.3} away, {:.3} square",
        quality.faces,
        settings.faces,
        quality.four_sided,
        quality.regular,
        quality.away,
        quality.square,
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
        let along = (b - a).normalize().dot(way).abs();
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
fn rough(rings: u32) -> ChunkedMesh {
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
