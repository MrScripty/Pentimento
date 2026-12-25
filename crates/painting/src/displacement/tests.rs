use super::*;
use crate::relief::{self, Ground, Heights, Rectangle, Relief};
use crate::surface_brush::SurfaceAtlas;
use crate::surface_mesh::{FaceSides, NO_FACE};
use std::collections::HashMap;
use std::sync::Arc;

struct Model {
    positions: Vec<[f32; 3]>,
    normals: Vec<[f32; 3]>,
    uvs: Vec<[f32; 2]>,
    triangles: Vec<[u32; 3]>,
}

impl Model {
    /// A ball of radius one with a texture seam and several vertices at its poles.
    fn ball(columns: u32, rows: u32) -> Self {
        let mut ball = Self::empty();
        for j in 0..=rows {
            for i in 0..=columns {
                let (u, v) = (i as f32 / columns as f32, j as f32 / rows as f32);
                // Both ends of a row are the same place to the last bit.
                let turn = (i % columns) as f32 / columns as f32 * std::f32::consts::TAU;
                let tilt = v * std::f32::consts::PI;
                let ring = if j % rows == 0 { 0.0 } else { tilt.sin() };
                let at = Vec3::new(ring * turn.cos(), tilt.cos(), -ring * turn.sin());
                ball.positions.push(at.to_array());
                ball.normals.push(at.normalize().to_array());
                ball.uvs.push([u * 0.96 + 0.02, v * 0.96 + 0.02]);
                if i < columns && j < rows {
                    let a = j * (columns + 1) + i;
                    let b = a + columns + 1;
                    if j > 0 {
                        ball.triangles.push([a, b, a + 1]);
                    }
                    if j + 1 < rows {
                        ball.triangles.push([a + 1, b, b + 1]);
                    }
                }
            }
        }
        ball
    }

    /// A cube of side two whose six sides have hard edges and charts of their own.
    fn cube() -> Self {
        let mut cube = Self::empty();
        for side in 0..6 {
            let mut normal = Vec3::ZERO;
            normal[side / 2] = if side % 2 == 0 { 1.0 } else { -1.0 };
            let across = if side / 2 == 1 {
                Vec3::X
            } else {
                Vec3::Y.cross(normal)
            };
            let up = normal.cross(across);
            let first = cube.positions.len() as u32;
            for (x, y) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
                cube.positions
                    .push((normal + across * x + up * y).to_array());
                cube.normals.push(normal.to_array());
                let corner = Vec2::new((side % 3) as f32, (side / 3) as f32);
                let within = Vec2::new(x, -y) * 0.4 + 0.5;
                cube.uvs.push(((corner + within) / 3.0).to_array());
            }
            cube.triangles.push([first, first + 1, first + 2]);
            cube.triangles.push([first, first + 2, first + 3]);
        }
        cube
    }

    fn empty() -> Self {
        Self {
            positions: Vec::new(),
            normals: Vec::new(),
            uvs: Vec::new(),
            triangles: Vec::new(),
        }
    }

    fn mesh(&self) -> Arc<SurfaceMesh> {
        let indices = self.triangles.concat().into_iter();
        Arc::new(SurfaceMesh::new(&self.positions, &self.uvs, indices).unwrap())
    }
    fn tangents(&self) -> Vec<[f32; 4]> {
        let triangles = self.triangles.iter().copied();
        relief::tangents(&self.positions, &self.normals, &self.uvs, triangles)
    }
    fn vertices(&self, mesh: &SurfaceMesh) -> Vertices {
        let tangents = self.tangents();
        Vertices::new(mesh, &self.positions, &self.normals, &tangents, &self.uvs).unwrap()
    }
    fn shown(&self, splits: u32, map: &HeightMap, amount: f32) -> (Arc<SurfaceMesh>, ShownSurface) {
        let mesh = self.mesh();
        let shown = ShownSurface::new(&mesh, self.vertices(&mesh), splits, map, amount);
        (mesh, shown)
    }

    /// A height given by the place on the object, painted as a brush would.
    fn painted(&self, size: u32, height: impl Fn(Vec3) -> f32) -> HeightMap {
        let mesh = self.mesh();
        let atlas = SurfaceAtlas::new(mesh.clone(), size, size).unwrap();
        let mut values = vec![0.0; (size * size) as usize];
        for face in 0..mesh.face_count() as u32 {
            atlas.visit_face(face, |texel, weights| {
                let p = mesh.face_positions(face);
                values[texel as usize] = height(mix(p, weights));
            });
        }
        HeightMap::new((size, size), values)
    }
}

fn mix(p: [Vec3; 3], w: Vec3) -> Vec3 {
    p[0] * w.x + p[1] * w.y + p[2] * w.z
}

fn waves(p: Vec3) -> f32 {
    let p = p.normalize();
    0.2 + 0.1 * (p.x * 5.0).sin() * (p.y * 4.0).cos()
}

/// Every edge of the shown triangles has one neighbour, comparing the last bits.
fn assert_closed(shown: &ShownSurface) {
    let mut edges: HashMap<[[u32; 3]; 2], i32> = HashMap::new();
    for piece in shown.pieces() {
        for face in piece.indices.chunks(3) {
            let p = [0, 1, 2].map(|i| piece.positions[usize::from(face[i])]);
            // Zero has two signs that are the same place.
            let p = p.map(|p| (p + Vec3::ZERO).to_array().map(f32::to_bits));
            for i in 0..3 {
                *edges.entry([p[i], p[(i + 1) % 3]]).or_default() += 1;
                *edges.entry([p[(i + 1) % 3], p[i]]).or_default() -= 1;
            }
        }
    }
    assert!(edges.values().all(|count| *count == 0));
}

#[test]
fn every_vertex_lies_as_far_out_as_the_height_map_says() {
    let ball = Model::ball(96, 48);
    let map = ball.painted(512, waves);
    for amount in [1.0, 0.35, -0.5] {
        let (_, shown) = ball.shown(0, &map, amount);
        let (mut furthest, mut seams) = (0.0f32, 0);
        for piece in shown.pieces() {
            for i in 0..piece.positions.len() {
                let normal = piece.normals[i];
                let height = map.sample(piece.uvs[i]) * amount;
                let distance = piece.positions[i].distance(normal * (1.0 + height));
                // Texture seams take the middle of both sides.
                if distance > 1e-6 {
                    seams += 1;
                }
                let exact = normal * (1.0 + waves(normal) * amount);
                furthest = furthest.max(piece.positions[i].distance(exact));
            }
        }
        assert!(seams <= 49 * 2 + 97 * 2, "{seams}");
        assert!(furthest < 1.5e-3, "{amount}: {furthest}");
        assert_closed(&shown);
    }
}

#[test]
fn a_cube_grows_evenly_and_stays_closed_at_its_hard_edges() {
    let cube = Model::cube();
    let map = cube.painted(128, |_| 0.25);
    for splits in 0..5 {
        let (_, shown) = cube.shown(splits, &map, 1.0);
        assert_eq!(shown.face_count(), 12 << (2 * splits));
        assert_closed(&shown);
        for piece in shown.pieces() {
            for (p, normal) in piece.positions.iter().zip(&piece.normals) {
                assert!((p.dot(*normal) - 1.25).abs() < 1e-5, "{p}");
                assert!((p.abs().max_element() - 1.25).abs() < 1e-5, "{p}");
            }
        }
    }
    // Sides of different heights still meet without a gap.
    let uneven = cube.painted(128, |p| 0.1 + 0.1 * p.x + 0.05 * p.y);
    assert_closed(&cube.shown(3, &uneven, 1.0).1);
}

#[test]
fn a_change_moves_only_the_pieces_that_read_it() {
    let ball = Model::ball(300, 150);
    let mut map = ball.painted(512, waves);
    let (mesh, mut shown) = ball.shown(0, &map, 1.0);
    assert!(shown.pieces().len() > 4);
    let region: Rectangle = (250, 200, 9, 7);
    map.update(&Heights {
        region,
        values: vec![0.7; 63],
    });
    let touched = shown.update(&[region], &map, 1.0);
    assert!(!touched.is_empty() && touched.len() < shown.pieces().len());
    let fresh = ShownSurface::new(&mesh, ball.vertices(&mesh), 0, &map, 1.0);
    for (a, b) in shown.pieces().iter().zip(fresh.pieces()) {
        assert_eq!(a.positions, b.positions);
    }
    shown.update_all(&map, 0.5);
    let fresh = ShownSurface::new(&mesh, ball.vertices(&mesh), 0, &map, 0.5);
    for (a, b) in shown.pieces().iter().zip(fresh.pieces()) {
        assert_eq!(a.positions, b.positions);
    }
}

#[test]
fn a_ray_finds_the_shown_surface_and_the_point_below_it() {
    let ball = Model::ball(150, 80);
    let map = ball.painted(256, waves);
    for splits in [0, 1] {
        let (mesh, shown) = ball.shown(splits, &map, 1.0);
        for i in 0..200 {
            let turn = i as f32 * 0.7;
            let origin = Vec3::new(turn.cos(), (i as f32 * 0.13).sin(), turn.sin()) * 4.0;
            let aim = Vec3::new((i as f32).sin(), (i as f32 * 1.7).cos(), 0.3) * 0.5;
            let direction = aim - origin;
            let hit = shown.raycast(&mesh, origin, direction, f32::MAX, FaceSides::Front);
            let hit = hit.unwrap();
            assert!((origin + direction * hit.t).distance(hit.position) < 1e-4);
            // The nearest of all triangles.
            let nearest = shown
                .pieces()
                .iter()
                .flat_map(|piece| {
                    let faces = piece.indices.chunks(3);
                    faces.map(|f| [0, 1, 2].map(|i| piece.positions[usize::from(f[i])]))
                })
                .filter_map(|p| {
                    let front = FaceSides::Front;
                    crate::surface_mesh::ray_triangle(origin, direction, p, front)
                })
                .fold(f32::MAX, |least, (t, _)| least.min(t));
            assert_eq!(hit.t, nearest);
            assert!(shown.position(&hit.point).distance(hit.position) < 1e-5);
            // The point below lies under the same height.
            let out = hit.position.length() - hit.point.position.length();
            let uv = mesh.uv(&hit.point).unwrap();
            assert!((out - map.sample(uv)).abs() < 5e-3, "{out}");
        }
        assert!(
            shown
                .raycast(&mesh, Vec3::Z * 4.0, Vec3::Z, f32::MAX, FaceSides::Both)
                .is_none()
        );
    }
}

#[test]
fn relief_on_displaced_geometry_faces_as_the_true_surface_does() {
    let ball = Model::ball(256, 128);
    let size = 512;
    let map = ball.painted(size, waves);
    let mesh = ball.mesh();
    let atlas = Arc::new(SurfaceAtlas::new(mesh.clone(), size, size).unwrap());
    let relief = Relief::new(atlas.clone());
    let tangents = ball.tangents();
    let vertices = relief::Vertices {
        normals: &ball.normals,
        tangents: &tangents,
    };
    let whole = (0, 0, size, size);
    let heights = Heights {
        region: whole,
        values: map.values().to_vec(),
    };
    let worst = |ground| {
        let normals = relief.normals(&vertices, &heights, whole, ground);
        let mut worst = 0.0f32;
        for face in 0..mesh.face_count() as u32 {
            assert_ne!(face, NO_FACE);
            atlas.visit_inside(face, |texel, w| {
                let corners = mesh.render_corners(face).map(|c| c as usize);
                let p = mix(corners.map(|c| ball.normals[c].into()), w).normalize();
                if p.y.abs() > 0.9 {
                    return;
                }
                let up = mix(corners.map(|c| ball.normals[c].into()), w);
                let tangent = corners.map(|c| Vec3::from_slice(&tangents[c][..3]));
                let tangent = mix(tangent, w);
                let side = tangents[corners[0]][3];
                let n = normals[texel as usize];
                let shown = tangent * n.x + up.cross(tangent) * side * n.y + up * n.z;
                // The normal of the surface p (1 + h(p)), from two short steps on it.
                let (a, b) = p.any_orthonormal_pair();
                let at = |q: Vec3| q.normalize() * (1.0 + waves(q));
                let step = 1.0e-2;
                let along = at(p + a * step) - at(p - a * step);
                let across = at(p + b * step) - at(p - b * step);
                let exact = along.cross(across).normalize();
                let exact = exact * exact.dot(p).signum();
                worst = worst.max(shown.normalize().angle_between(exact));
            });
        }
        worst.to_degrees()
    };
    let (flat, displaced) = (worst(Ground::Flat), worst(Ground::Displaced));
    assert!(displaced < 1.2, "{displaced} {flat} degrees");
    assert!(displaced < flat * 0.5, "{displaced} {flat} degrees");
}

/// The map that is shown on a displaced surface, and what is left of it for `whole`,
/// with the place on the object of every texel.
struct Maps {
    shown: Vec<Vec3>,
    left: Vec<Vec3>,
    places: Vec<Option<(u32, Vec3)>>,
}

fn maps(model: &Model, shown: &ShownSurface, whole: &Whole, map: &HeightMap) -> Maps {
    let (width, height) = map.size();
    let atlas = SurfaceAtlas::new(model.mesh(), width, height).unwrap();
    let relief = Relief::new(Arc::new(atlas));
    let tangents = model.tangents();
    let vertices = relief::Vertices {
        normals: &model.normals,
        tangents: &tangents,
    };
    let all = (0, 0, width, height);
    let normals = relief.normals(&vertices, &map.times(1.0), all, Ground::Displaced);
    let mut places = Vec::new();
    relief.places(all, |place| places.push(place));
    Maps {
        left: whole.remaining(shown, &relief, all, &normals),
        shown: normals,
        places,
    }
}

/// How far a map leans away from the surface, on average over the object.
fn leaning(map: &[Vec3], places: &[Option<(u32, Vec3)>]) -> f32 {
    let on = map.iter().zip(places).filter(|(_, place)| place.is_some());
    let (sum, count) = on.fold((0.0, 0.0), |(sum, count), (normal, _)| {
        (sum + normal.truncate().length(), count + 1.0)
    });
    sum / count
}

#[test]
fn a_joined_surface_looks_the_same_with_the_map_that_is_left() {
    let ball = Model::ball(96, 48);
    let map = ball.painted(256, waves);
    let mut before = f32::INFINITY;
    for splits in [0, 1] {
        let (mesh, shown) = ball.shown(splits, &map, 1.0);
        let whole = shown.whole();
        // The same triangles, without copies at the borders of the pieces.
        let corners = whole.indices.iter().map(|i| whole.positions[*i as usize]);
        let pieces = shown.pieces().iter();
        let of_pieces = pieces.flat_map(|p| p.indices.iter().map(|i| p.positions[usize::from(*i)]));
        assert!(corners.eq(of_pieces.map(|p| p.to_array())));
        let bits = |v: &[f32]| v.iter().map(|v| v.to_bits()).collect::<Vec<_>>();
        let looks: std::collections::HashSet<_> = (0..whole.positions.len())
            .map(|v| {
                let at = [bits(&whole.positions[v]), bits(&whole.normals[v])];
                (at, bits(&whole.uvs[v]))
            })
            .collect();
        assert_eq!(looks.len(), whole.positions.len());

        // The normal that a renderer finds at each texel, against that of the ball with
        // waves.
        let maps = maps(&ball, &shown, &whole, &map);
        let truth = |p: Vec3| {
            let (a, b) = p.any_orthonormal_pair();
            let at = |q: Vec3| q.normalize() * (1.0 + waves(q));
            let step = |d: Vec3| at(p + d * 1.0e-2) - at(p - d * 1.0e-2);
            step(a).cross(step(b)).normalize()
        };
        let (mut worst, mut sum, mut count) = (0.0f32, 0.0, 0.0);
        for (left, place) in maps.left.iter().zip(&maps.places) {
            let Some((face, weights)) = *place else {
                continue;
            };
            let on = mix(mesh.face_positions(face), weights);
            if on.y.abs() > 0.9 {
                // Texels are long and thin there, and so is what they measure.
                continue;
            }
            let (part, weights) = super::finer::in_part(splits, weights);
            let (piece, corners) = shown.corners_of(face, part);
            let vertices = corners.map(|v| whole.vertex(piece, v));
            let seen = super::whole::frame(
                vertices.map(|v| whole.normals[v].into()),
                vertices.map(|v| whole.tangents[v]),
                weights,
            ) * *left;
            let wrong = seen.angle_between(truth(on.normalize())).to_degrees();
            worst = worst.max(wrong);
            sum += wrong;
            count += 1.0;
        }
        assert!(count > 40_000.0);
        assert!(worst < 4.0 && sum / count < 1.0, "{worst} {}", sum / count);

        // Triangles show the waves, so they are gone from the map.
        let [shown, left] = [&maps.shown, &maps.left].map(|map| leaning(map, &maps.places));
        println!("{splits} splits: map leans by {shown}, then by {left}");
        assert!(shown > 0.1 && left < shown * 0.2, "{shown} {left}");
        assert!(left < before, "finer triangles leave less");
        before = left;
    }
}

#[test]
fn a_joined_surface_keeps_its_hard_edges_and_what_did_not_move() {
    let cube = Model::cube();
    let map = cube.painted(192, |_| 0.25);
    let (_, shown) = cube.shown(2, &map, 1.0);
    let whole = shown.whole();
    for (at, normal) in whole.positions.iter().zip(&whole.normals) {
        let (at, normal) = (Vec3::from(*at), Vec3::from(*normal));
        assert!((normal.abs().max_element() - 1.0).abs() < 1e-5, "{normal}");
        assert!((at.dot(normal) - 1.25).abs() < 1e-5, "{at}");
    }
    let maps = maps(&cube, &shown, &whole, &map);
    let flat = |n: &Vec3| n.distance(Vec3::Z) < 1e-4;
    assert!(maps.left.iter().all(flat));

    // Smooth shading of coarse geometry stays as it was given.
    let ball = Model::ball(12, 6);
    let none = HeightMap::new((64, 64), vec![0.0; 64 * 64]);
    let (_, shown) = ball.shown(0, &none, 1.0);
    let whole = shown.whole();
    for (at, normal) in whole.positions.iter().zip(&whole.normals) {
        assert!(Vec3::from(*at).distance((*normal).into()) < 1e-5);
    }
}
