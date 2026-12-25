//! Polygons whose painted height becomes geometry.

use super::{HeightMap, Side, offset, settle};
use crate::poly_mesh::shading::corner_normals;
use crate::poly_mesh::triangulate::triangulate;
use crate::poly_mesh::{Corner, Links, NewFace, PolyMesh, Refusal, Topology};
use crate::threads;
use glam::{Vec2, Vec3};

/// Corners or vertices worked on by one task.
const PART: usize = 4096;

/// Move the vertices of polygons out by painted height, after dividing every face
/// `splits` times. All new faces have four sides. Hard edges stay hard, and before it
/// moves the divided surface is exactly the one that was drawn.
pub fn displaced_polygons(
    mesh: &PolyMesh,
    splits: u32,
    map: &HeightMap,
    amount: f32,
) -> Result<PolyMesh, Refusal> {
    // Local edits leave out numbers, and everything here is by number.
    let mesh = mesh.compact().into_owned();
    let normals = corner_normals(Topology::new(&mesh, &Links::new(&mesh)));
    let mut shape = (mesh, normals);
    for _ in 0..splits {
        shape = divided(&shape.0, &shape.1)?;
    }
    let (mut mesh, normals) = shape;
    let links = Links::new(&mesh);
    let topology = Topology::new(&mesh, &links);
    let places = in_parts(mesh.vertex_count(), |vertex| {
        let corners = topology.vertex_corners(vertex as u32).iter();
        let mut sides: Vec<Side> = corners
            .map(|corner| Side {
                normal: normals[*corner as usize],
                uv: mesh.corner(*corner).uv,
            })
            .collect();
        settle(&mut sides);
        mesh.position(vertex as u32) + offset(&sides, map, amount)
    });
    drop(links);
    for (vertex, place) in places.into_iter().enumerate() {
        mesh.place_vertex(vertex as u32, place);
    }
    Ok(mesh)
}

/// Triangles that draw the polygons after dividing them once. Dividing them again makes
/// four times as many.
pub fn triangles_when_divided(mesh: &PolyMesh) -> usize {
    let of_face = |face| match mesh.face(face).len() {
        4 => 8,
        corners => 6 * (corners - 2),
    };
    mesh.faces().map(of_face).sum()
}

fn in_parts<T: Send>(count: usize, value: impl Fn(usize) -> T + Sync) -> Vec<T> {
    let threads = threads::for_work(count, 1 << 14);
    let parts = threads::in_order(threads, count.div_ceil(PART), |part| {
        let end = ((part + 1) * PART).min(count);
        (part * PART..end).map(&value).collect::<Vec<_>>()
    });
    parts.into_iter().flatten().collect()
}

/// A corner with the normal it is drawn with.
#[derive(Clone, Copy)]
struct Shown {
    vertex: u32,
    uv: Vec2,
    normal: Vec3,
}

/// The place halfway between two.
fn between(a: Shown, b: Shown, vertex: u32) -> Shown {
    Shown {
        vertex,
        uv: (a.uv + b.uv) * 0.5,
        normal: (a.normal + b.normal).normalize_or(a.normal),
    }
}

/// Divide every face into four-sided ones. `normals` and those returned are by corner.
fn divided(mesh: &PolyMesh, normals: &[Vec3]) -> Result<(PolyMesh, Vec<Vec3>), Refusal> {
    let links = Links::new(mesh);
    let topology = Topology::new(mesh, &links);
    let mut positions = mesh.positions();
    let middles = positions.len() as u32;
    positions.extend((0..topology.edge_count() as u32).map(|edge| {
        let [a, b] = topology.edge_points(edge);
        (a + b) * 0.5
    }));
    let mut faces = Vec::with_capacity(mesh.corner_count());
    let mut new_normals = Vec::with_capacity(mesh.corner_count() * 4);
    let (mut points, mut triangles) = (Vec::new(), Vec::new());
    for face in 0..mesh.face_count() as u32 {
        let range = mesh.face_range(face);
        let corners: Vec<Shown> = range
            .clone()
            .map(|c| Shown {
                vertex: mesh.corner(c).vertex,
                uv: mesh.corner(c).uv,
                normal: normals[c as usize],
            })
            .collect();
        let count = corners.len();
        let mut add = |quad: [(Shown, bool); 4]| {
            new_normals.extend(quad.map(|(corner, _)| corner.normal));
            faces.push(NewFace {
                corners: quad
                    .map(|(corner, hard)| Corner {
                        vertex: corner.vertex,
                        uv: corner.uv,
                        hard,
                    })
                    .to_vec(),
                smooth: mesh.smooth(face),
            });
        };
        // Middles of the edges of this face, and whether they are hard.
        let edges: Vec<(Shown, bool)> = (0..count)
            .map(|i| {
                let corner = range.start + i as u32;
                let vertex = middles + topology.edge_of(corner);
                let middle = between(corners[i], corners[(i + 1) % count], vertex);
                (middle, mesh.corner(corner).hard)
            })
            .collect();
        points.clear();
        points.extend(mesh.points(face));
        triangles.clear();
        triangulate(&points, &mut triangles);
        // The faces between a centre, the corners around it and the edges to the next.
        let mut around = |centre: Shown, ring: &[(Shown, (Shown, bool))]| {
            for (i, &(corner, (next, hard))) in ring.iter().enumerate() {
                let (_, (before, hard_before)) = ring[(i + ring.len() - 1) % ring.len()];
                add([
                    (corner, hard),
                    (next, false),
                    (centre, false),
                    (before, hard_before),
                ]);
            }
        };
        if count == 4 {
            // On the diagonal along which the face is drawn, so it stays where it was.
            let across = usize::from(triangles[0] == [1, 2, 3]);
            let ends = [across, across + 2].map(|i| corners[i]);
            positions.push((points[across] + points[across + 2]) * 0.5);
            let centre = between(ends[0], ends[1], positions.len() as u32 - 1);
            let ring: Vec<_> = corners.iter().copied().zip(edges).collect();
            around(centre, &ring);
            continue;
        }
        // Middles of the edges between the triangles of this face.
        let mut inner: Vec<([u32; 2], Shown)> = Vec::new();
        for triangle in &triangles {
            let ring = [0, 1, 2].map(|i| {
                let [a, b] = [triangle[i], triangle[(i + 1) % 3]];
                let corner = corners[a as usize];
                if (a + 1) % count as u32 == b {
                    return (corner, edges[a as usize]);
                }
                let key = [a.min(b), a.max(b)];
                if let Some((_, known)) = inner.iter().find(|(edge, _)| *edge == key) {
                    return (corner, (*known, false));
                }
                positions.push((points[a as usize] + points[b as usize]) * 0.5);
                let vertex = positions.len() as u32 - 1;
                let middle = between(corners[key[0] as usize], corners[key[1] as usize], vertex);
                inner.push((key, middle));
                (corner, (middle, false))
            });
            let [a, b, c] = triangle.map(|i| corners[i as usize]);
            positions.push(triangle.map(|i| points[i as usize]).iter().sum::<Vec3>() / 3.0);
            let centre = Shown {
                vertex: positions.len() as u32 - 1,
                uv: (a.uv + b.uv + c.uv) / 3.0,
                normal: (a.normal + b.normal + c.normal).normalize_or(a.normal),
            };
            around(centre, &ring);
        }
    }
    let mesh = PolyMesh::from_faces(positions, faces, mesh.has_uvs())?;
    Ok((mesh, new_normals))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::poly_mesh::shading::render;

    /// A bent sheet: a quad, a triangle and a face of six corners, folded at a hard
    /// edge. Texture coordinates are the plane seen from above.
    fn sheet() -> PolyMesh {
        let points = [
            (0.0, 0.0, 0.0),
            (1.0, 0.0, 0.2),
            (1.0, 1.0, 0.0),
            (0.0, 1.0, 0.1),
            (2.0, 0.0, 0.8),
            (3.0, 0.0, 1.5),
            (3.0, 0.6, 1.5),
            (2.6, 1.0, 1.2),
            (2.0, 1.0, 0.8),
        ];
        let positions: Vec<Vec3> = points.iter().map(|p| Vec3::new(p.0, p.1, p.2)).collect();
        let faces: [&[u32]; 3] = [&[0, 1, 2, 3], &[1, 4, 2], &[4, 5, 6, 7, 8, 2]];
        let faces = faces.map(|face| NewFace {
            corners: face
                .iter()
                .enumerate()
                .map(|(i, vertex)| Corner {
                    vertex: *vertex,
                    uv: positions[*vertex as usize].truncate() / Vec2::new(3.0, 1.0),
                    hard: [*vertex, face[(i + 1) % face.len()]] == [1, 2]
                        || [*vertex, face[(i + 1) % face.len()]] == [2, 1],
                })
                .collect(),
            smooth: true,
        });
        PolyMesh::from_faces(positions.clone(), faces, true).unwrap()
    }

    fn flat(value: f32) -> HeightMap {
        HeightMap::new((8, 8), vec![value; 64])
    }

    fn area(mesh: &PolyMesh) -> f32 {
        let links = Links::new(mesh);
        let shown = render(Topology::new(mesh, &links));
        let at = |i: u32| Vec3::from(shown.positions[i as usize]);
        let triangles = shown.indices.as_chunks::<3>().0.iter();
        triangles
            .map(|t| (at(t[1]) - at(t[0])).cross(at(t[2]) - at(t[0])).length() * 0.5)
            .sum()
    }

    #[test]
    fn many_triangles_move_like_a_few() {
        // More corners than fit into a page, whose last places stay empty.
        let side = 40;
        let place = |i: u32| Vec3::new((i % side) as f32, (i / side) as f32, 0.0) / side as f32;
        let points: Vec<Vec3> = (0..side * side).map(place).collect();
        let cells = (0..side * (side - 1)).filter(|i| i % side != side - 1);
        let triangles = cells.flat_map(|a| [[a, a + 1, a + side], [a + 1, a + side + 1, a + side]]);
        let faces: Vec<NewFace> = triangles
            .map(|triangle| NewFace {
                corners: triangle
                    .map(|vertex| Corner {
                        vertex,
                        uv: points[vertex as usize].truncate(),
                        hard: false,
                    })
                    .to_vec(),
                smooth: true,
            })
            .collect();
        let mesh = PolyMesh::from_faces(points, faces, true).unwrap();
        assert!(mesh.corner_slots() > mesh.corner_count());
        for splits in 0..2 {
            let moved = displaced_polygons(&mesh, splits, &flat(0.5), 1.0).unwrap();
            let is_up = |p: &Vec3| (p.z - 0.5).abs() < 1e-5;
            assert!(moved.positions().iter().all(is_up), "{splits}");
        }
    }

    #[test]
    fn dividing_keeps_the_drawn_surface_the_texture_and_hard_edges() {
        let mesh = sheet();
        for splits in 0..4 {
            let fine = displaced_polygons(&mesh, splits, &flat(0.0), 1.0).unwrap();
            assert!((area(&fine) - area(&mesh)).abs() < 1e-5, "{splits}");
            let wanted = match splits {
                0 => mesh.triangle_count(),
                _ => triangles_when_divided(&mesh) << (2 * (splits - 1)),
            };
            assert_eq!(fine.triangle_count(), wanted);
            for face in 0..fine.face_count() as u32 {
                assert!(splits == 0 || fine.face(face).len() == 4);
                for corner in fine.face(face) {
                    let at = fine.position(corner.vertex).truncate();
                    assert!(at.distance(corner.uv * Vec2::new(3.0, 1.0)) < 1e-6);
                }
            }
            let links = Links::new(&fine);
            let topology = Topology::new(&fine, &links);
            let hard = (0..topology.edge_count() as u32).filter(|e| {
                let corners = topology.edge_corners(*e).iter();
                corners.clone().any(|c| topology.corner(*c).hard)
            });
            assert_eq!(hard.count(), 1 << splits);
        }
    }

    #[test]
    fn faces_move_by_their_own_height_and_stay_joined() {
        let mesh = sheet();
        // Up the hill to the right.
        let slope = HeightMap::new((8, 1), (0..8).map(|x| x as f32 * 0.01).collect());
        for splits in 0..3 {
            let still = displaced_polygons(&mesh, splits, &flat(0.0), 1.0).unwrap();
            let moved = displaced_polygons(&mesh, splits, &slope, 2.0).unwrap();
            assert_eq!(still.vertex_count(), moved.vertex_count());
            for vertex in 0..still.vertex_count() as u32 {
                let (a, b) = (still.position(vertex), moved.position(vertex));
                let height = slope.sample(a.truncate() / Vec2::new(3.0, 1.0)) * 2.0;
                let way = (b - a).length();
                // Farther at the fold only, where two faces keep their distance.
                assert!(way >= height * 0.999, "{splits} {vertex}: {way} {height}");
                assert!(
                    way <= height * 1.3 + 1e-6,
                    "{splits} {vertex}: {way} {height}"
                );
            }
        }
    }
}
