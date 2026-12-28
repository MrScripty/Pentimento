use super::document::{PolygonDocument, is_shown_by};
use super::import::{Triangles, polygons};
use super::search::Finder;
use super::shading::{RenderMesh, render, triangle_faces};
use super::tools::*;
use super::*;
use crate::surface_mesh::SurfaceMesh;
use crate::unwrap::uvs_are_paintable;
use glam::{Mat4, Quat, Vec4};
use std::collections::HashMap;
use std::sync::Arc;

fn from_quads(points: &[[f32; 3]], faces: &[&[u32]]) -> PolyMesh {
    let points = points.iter().map(|p| Vec3::from(*p)).collect();
    let faces = faces.iter().copied();
    PolyMesh::from_polygons(points, faces, false).unwrap()
}

/// A box of size 2 around the origin, each side with a sixth of the texture.
pub(super) fn cube() -> PolyMesh {
    let points: Vec<[f32; 3]> = (0..8)
        .map(|i| [i & 1, i >> 1 & 1, i >> 2 & 1].map(|bit| bit as f32 * 2.0 - 1.0))
        .collect();
    let mesh = from_quads(
        &points,
        &[
            &[0, 2, 3, 1],
            &[4, 5, 7, 6],
            &[0, 1, 5, 4],
            &[2, 6, 7, 3],
            &[0, 4, 6, 2],
            &[1, 3, 7, 5],
        ],
    );
    let square = [[0.02, 0.02], [0.3, 0.02], [0.3, 0.3], [0.02, 0.3]];
    let uvs: Vec<Vec2> = (0..24)
        .map(|i| {
            let face = i / 4;
            let origin = Vec2::new((face % 3) as f32, (face / 3) as f32) / 3.0;
            origin + Vec2::from(square[i % 4])
        })
        .collect();
    mesh.with_uvs(uvs.into_iter())
}

/// `n` by `n` squares over the unit square, mapped straight to the texture.
pub(super) fn grid(n: u32) -> PolyMesh {
    let point = |i: u32| Vec3::new((i % (n + 1)) as f32, 0.0, -((i / (n + 1)) as f32)) / n as f32;
    let points: Vec<Vec3> = (0..(n + 1) * (n + 1)).map(point).collect();
    let faces: Vec<NewFace> = (0..n * n)
        .map(|i| {
            let a = i / n * (n + 1) + i % n;
            let corners = [a, a + 1, a + n + 2, a + n + 1].map(|vertex| Corner {
                vertex,
                uv: Vec2::new(points[vertex as usize].x, -points[vertex as usize].z),
                hard: false,
            });
            NewFace {
                corners: corners.to_vec(),
                smooth: true,
            }
        })
        .collect();
    PolyMesh::from_faces(points, faces, true).unwrap()
}

/// A closed prism with one face at each end.
pub(super) fn prism(sides: u32) -> PolyMesh {
    let ring = |y: f32| {
        (0..sides).map(move |i| {
            let a = -(i as f32) / sides as f32 * std::f32::consts::TAU;
            Vec3::new(a.cos(), y, a.sin())
        })
    };
    let points: Vec<Vec3> = ring(-1.0).chain(ring(1.0)).collect();
    let mut faces: Vec<Vec<u32>> = (0..sides)
        .map(|i| {
            let j = (i + 1) % sides;
            vec![i, j, j + sides, i + sides]
        })
        .collect();
    faces.push((0..sides).rev().collect());
    faces.push((sides..2 * sides).collect());
    PolyMesh::from_polygons(points, faces.iter().map(Vec::as_slice), true).unwrap()
}

pub(super) struct Shape {
    pub mesh: PolyMesh,
    pub links: Arc<Links>,
}

impl Shape {
    pub fn new(mesh: PolyMesh) -> Self {
        let links = Arc::new(Links::new(&mesh));
        Self { mesh, links }
    }
    pub fn topology(&self) -> Topology<'_> {
        Topology::new(&self.mesh, &self.links)
    }
    fn faces(&self, faces: &[u32]) -> Selection {
        Selection::of(self.topology(), Element::Face, faces.iter().copied())
    }
    fn vertices(&self, vertices: &[u32]) -> Selection {
        Selection::of(self.topology(), Element::Vertex, vertices.iter().copied())
    }
    fn edges(&self, edges: &[[u32; 2]]) -> Selection {
        let topology = self.topology();
        let edges = edges.iter().map(|[a, b]| topology.edge_between(*a, *b));
        Selection::of(topology, Element::Edge, edges.map(Option::unwrap))
    }
    fn all_edges(&self) -> Selection {
        Selection::all(self.topology(), Element::Edge)
    }
    fn after(&self, patch: Result<Patch, Refusal>) -> (Self, Picked) {
        let done = Patched::new(&self.mesh, &self.links, patch.unwrap()).unwrap();
        done.mesh.check().unwrap();
        // The links of a patched mesh are those of the mesh by itself.
        let fresh = Links::new(&done.mesh);
        assert_eq!(fresh.edges(), done.links.edges());
        done.links.belong_to(&done.mesh).unwrap();
        let picked = done.picked.clone();
        let shape = Self {
            mesh: done.mesh,
            links: done.links,
        };
        (shape, picked)
    }
    /// Vertices, edges and faces.
    fn counts(&self) -> [usize; 3] {
        [
            self.mesh.vertex_count(),
            self.topology().edge_count(),
            self.mesh.face_count(),
        ]
    }
    fn euler(&self) -> i64 {
        let [v, e, f] = self.counts().map(|n| n as i64);
        v - e + f
    }
    fn is_closed(&self) -> bool {
        let topology = self.topology();
        (0..topology.edge_count() as u32)
            .all(|e| topology.twin(topology.edge_corners(e)[0]).is_some())
    }
    fn has_fans(&self) -> bool {
        (0..self.mesh.vertex_count() as u32).all(|v| self.topology().fan(v).is_some())
    }
    fn volume(&self) -> f32 {
        let shown = render(self.topology());
        let point = |i: u32| Vec3::from(shown.positions[i as usize]);
        let triangles = shown.indices.as_chunks::<3>().0.iter();
        triangles
            .map(|t| {
                let [a, b, c] = t.map(point);
                a.dot(b.cross(c)) / 6.0
            })
            .sum()
    }
    fn area(&self) -> f32 {
        let faces = 0..self.mesh.face_count() as u32;
        faces.map(|f| self.mesh.area_normal(f).length() / 2.0).sum()
    }
    /// Area on the texture by the direction of the faces there.
    fn mapped_area(&self) -> (f32, f32) {
        let shown = render(self.topology());
        let uv = |i: u32| Vec2::from(shown.uvs[i as usize]);
        let (mut front, mut back) = (0.0, 0.0);
        for t in shown.indices.as_chunks::<3>().0 {
            let [a, b, c] = t.map(uv);
            let area = (b - a).perp_dot(c - a) / 2.0;
            if area > 0.0 {
                front += area;
            } else {
                back -= area;
            }
        }
        (front, back)
    }
}

fn assert_near(a: f32, b: f32) {
    assert!((a - b).abs() <= 1.0e-4 * b.abs().max(1.0), "{a} is not {b}");
}

/// Triangles as an ordinary render mesh would have them, with a vertex per corner.
fn soup(mesh: &PolyMesh) -> RenderMesh {
    let links = Links::new(mesh);
    let shown = render(Topology::new(mesh, &links));
    let pick = |i: &u32| *i as usize;
    RenderMesh {
        positions: shown
            .indices
            .iter()
            .map(|i| shown.positions[pick(i)])
            .collect(),
        normals: shown
            .indices
            .iter()
            .map(|i| shown.normals[pick(i)])
            .collect(),
        uvs: shown.indices.iter().map(|i| shown.uvs[pick(i)]).collect(),
        indices: (0..shown.indices.len() as u32).collect(),
        tangents: Vec::new(),
    }
}

fn imported(shown: &RenderMesh) -> Shape {
    let mesh = polygons(Triangles {
        positions: &shown.positions,
        normals: &shown.normals,
        uvs: &shown.uvs,
        indices: &shown.indices,
    });
    Shape::new(mesh.unwrap())
}

#[test]
fn triangles_become_the_polygons_a_user_expects() {
    let cube = imported(&soup(&cube()));
    assert_eq!(cube.counts(), [8, 12, 6]);
    assert!((0..6).all(|f| cube.mesh.face(f).len() == 4 && !cube.mesh.smooth(f)));

    let prism = imported(&soup(&prism(32)));
    assert_eq!(prism.counts(), [64, 96, 34]);
    let caps = (0..34).filter(|f| prism.mesh.face(*f).len() == 32).count();
    assert_eq!(caps, 2);
    // Smooth all round, but with a crease at the caps.
    let topology = prism.topology();
    let creases = (0..96).filter(|e| topology.is_crease(*e)).count();
    assert_eq!(creases, 0, "a prism that shades smooth has no creases");

    let grid = imported(&soup(&grid(7)));
    assert_eq!(grid.counts(), [64, 112, 49]);
    assert!((0..49).all(|f| grid.mesh.face(f).len() == 4));
}

#[test]
fn shaded_creases_survive_as_hard_edges() {
    let sides = 24;
    let mesh = prism(sides);
    let shape = Shape::new(mesh);
    let caps = shape.faces(&[sides, sides + 1]);
    let (hard, _) = shape.after(mark_hard(shape.topology(), &caps, true));
    let again = imported(&soup(&hard.mesh));
    let topology = again.topology();
    let creases = (0..topology.edge_count() as u32)
        .filter(|e| topology.is_crease(*e))
        .count();
    assert_eq!(creases, 2 * sides as usize);
    // Shown the same way as before.
    let (a, b) = (soup(&hard.mesh), soup(&again.mesh));
    let sorted = |shown: &RenderMesh| {
        let mut all: Vec<[i32; 6]> = shown
            .positions
            .iter()
            .zip(&shown.normals)
            .map(|(p, n)| {
                let round = |v: f32| (v * 1000.0).round() as i32;
                [p[0], p[1], p[2], n[0], n[1], n[2]].map(round)
            })
            .collect();
        all.sort_unstable();
        all.dedup();
        all
    };
    assert_eq!(sorted(&a).len(), sorted(&b).len());
}

#[test]
fn a_texture_seam_keeps_flat_triangles_apart() {
    let mut shown = soup(&grid(2));
    // Move the texture of the last triangle.
    let count = shown.uvs.len();
    for uv in &mut shown.uvs[count - 3..] {
        uv[0] += 0.5;
    }
    let shape = imported(&shown);
    assert_eq!(shape.mesh.face_count(), 5);
    assert_eq!(shape.counts()[0], 9);
}

#[test]
fn project_validation_rejects_short_surplus_and_invalid_triangle_streams() {
    use super::document::{Polygons, matches_triangles};
    let shape = Shape::new(cube());
    let shown = render(shape.topology());
    let indices = || shown.indices.iter().map(|&i| i as usize);
    assert!(!matches_triangles(
        &shape.mesh,
        &shown.positions,
        indices().skip(1)
    ));
    assert!(!matches_triangles(
        &shape.mesh,
        &shown.positions,
        indices().chain([0])
    ));
    assert!(!matches_triangles(
        &shape.mesh,
        &shown.positions,
        std::iter::repeat(usize::MAX)
    ));
    let stored = Polygons::Saved(PolygonDocument::new(&shape.mesh));
    assert!(
        stored.restore_workspace().retained
            >= (shape.mesh.corner_count() * size_of::<Corner>()) as u64
    );
    assert_eq!(Polygons::Mesh(shape.mesh).restore_workspace().bytes(), 0);
}

#[test]
fn what_is_shown_comes_back_as_the_same_polygons() {
    for mesh in [cube(), grid(5)] {
        let shape = Shape::new(mesh);
        let edges = shape.all_edges();
        let (cut, _) = shape.after(subdivide(shape.topology(), &edges, 1));
        let shown = render(cut.topology());
        assert!(is_shown_by(&cut.mesh, &shown));
        assert_eq!(
            triangle_faces(cut.topology()).len() * 3,
            shown.indices.len()
        );
        assert_eq!(imported(&shown).counts(), cut.counts());
        assert!(!is_shown_by(&shape.mesh, &shown));
    }
}

#[test]
fn extruding_a_face_adds_a_block() {
    let cube = Shape::new(cube());
    for along in [
        Extrusion::Together,
        Extrusion::AlongNormals,
        Extrusion::Each,
    ] {
        let patch = extrude_faces(cube.topology(), &cube.faces(&[1]), along, 0.5);
        let (shape, picked) = cube.after(patch);
        assert_eq!(shape.counts(), [12, 20, 10]);
        assert!(shape.is_closed() && shape.has_fans());
        assert_near(shape.volume(), 8.0 + 4.0 * 0.5);
        let Picked::Faces(faces) = picked else {
            panic!()
        };
        assert_eq!(faces.len(), 1);
        assert_near(shape.mesh.face_center(faces[0]).z, 1.5);
    }
    // Two sides that meet move apart along their normals and keep their thickness.
    let patch = extrude_faces(
        cube.topology(),
        &cube.faces(&[1, 5]),
        Extrusion::AlongNormals,
        0.5,
    );
    let (shape, _) = cube.after(patch);
    assert_near(shape.volume(), 2.0 * 2.5 * 2.5);
    let patch = extrude_faces(cube.topology(), &cube.faces(&[1, 5]), Extrusion::Each, 0.5);
    let (shape, _) = cube.after(patch);
    assert_near(shape.volume(), 12.0);
    assert!(shape.is_closed());
}

#[test]
fn an_extruded_sheet_becomes_solid_and_a_closed_object_is_refused() {
    let sheet = Shape::new(grid(3));
    let all = Selection::all(sheet.topology(), Element::Face);
    let patch = extrude_faces(sheet.topology(), &all, Extrusion::Together, 0.2);
    let (solid, _) = sheet.after(patch);
    assert!(solid.is_closed());
    assert_eq!(solid.euler(), 2);
    assert_near(solid.volume(), 0.2);
    let cube = Shape::new(cube());
    let all = Selection::all(cube.topology(), Element::Face);
    assert!(extrude_faces(cube.topology(), &all, Extrusion::Together, 0.2).is_err());
    let (each, _) = cube.after(extrude_faces(cube.topology(), &all, Extrusion::Each, 0.5));
    assert_near(each.volume(), 8.0 + 6.0 * 2.0);
}

#[test]
fn faces_that_touch_only_at_a_corner_are_lifted_apart() {
    let sheet = Shape::new(grid(2));
    let patch = extrude_faces(
        sheet.topology(),
        &sheet.faces(&[0, 3]),
        Extrusion::Together,
        0.5,
    );
    let (shape, _) = sheet.after(patch);
    assert!(shape.has_fans());
    assert_eq!(shape.counts()[0], 9 + 8);
}

#[test]
fn open_edges_pull_out_new_faces() {
    let sheet = Shape::new(grid(2));
    let border = sheet.edges(&[[0, 1], [1, 2]]);
    let (shape, picked) = sheet.after(extrude_edges(sheet.topology(), &border, Vec3::Z * 0.5));
    assert_eq!(shape.counts(), [12, 17, 6]);
    assert_near(shape.area(), 1.5);
    let normal = shape.mesh.area_normal(shape.mesh.face_count() as u32 - 1);
    assert!(normal.y > 0.0, "the new face looks the same way");
    assert!(matches!(picked, Picked::Edges(edges) if edges.len() == 2));
    let inner = sheet.edges(&[[1, 4]]);
    assert!(extrude_edges(sheet.topology(), &inner, Vec3::Z).is_err());
}

#[test]
fn an_inset_keeps_the_surface_and_its_texture() {
    let cube = Shape::new(cube());
    let before = cube.mapped_area();
    let (shape, _) = cube.after(inset(cube.topology(), &cube.faces(&[1]), false, 0.25, 0.0));
    assert_eq!(shape.counts(), [12, 20, 10]);
    assert_near(shape.area(), 24.0);
    assert_near(shape.volume(), 8.0);
    let after = shape.mapped_area();
    assert_near(after.0 + after.1, before.0 + before.1);
    let inner = shape.mesh.area_normal(5).length() / 2.0;
    assert_near(inner, 1.5 * 1.5);

    // A region goes in as one, single faces each by themselves.
    let sheet = Shape::new(grid(4));
    let middle = sheet.faces(&[5, 6, 9, 10]);
    let (region, _) = sheet.after(inset(sheet.topology(), &middle, false, 0.05, 0.0));
    assert_eq!(region.mesh.face_count(), 16 + 8);
    let (each, _) = sheet.after(inset(sheet.topology(), &middle, true, 0.05, 0.0));
    assert_eq!(each.mesh.face_count(), 16 + 16);
    for shape in [region, each] {
        assert_near(shape.area(), 1.0);
        assert_near(shape.mapped_area().0, 1.0);
        assert_near(shape.mapped_area().1, 0.0);
    }
}

#[test]
fn an_inset_stops_before_a_face_turns_inside_out() {
    let cube = Shape::new(cube());
    let (shape, _) = cube.after(inset(cube.topology(), &cube.faces(&[1]), false, 50.0, 0.0));
    assert_near(shape.area(), 24.0);
    // A face shaped like a V, whose inner corner would run through the other side.
    let v = from_quads(
        &[
            [0., 0., 0.],
            [4., 0., 0.],
            [4., 0., -4.],
            [2., 0., -0.5],
            [0., 0., -4.],
        ],
        &[&[0, 1, 2, 3, 4]],
    );
    let v = Shape::new(v);
    let area = v.area();
    let (shape, _) = v.after(inset(v.topology(), &v.faces(&[0]), false, 50.0, 0.0));
    assert!(shape.area() < area * 1.001, "{} {area}", shape.area());
}

#[test]
fn a_bevelled_box_is_closed_with_round_corners() {
    let cube = Shape::new(cube());
    for segments in 1..=6 {
        let patch = bevel(cube.topology(), &cube.all_edges(), 0.3, segments);
        let (shape, _) = cube.after(patch);
        assert!(shape.is_closed() && shape.has_fans());
        assert_eq!(shape.euler(), 2, "{segments}");
        if segments > 1 {
            // All corners lie on a sphere around the inner corner of the box.
            for p in shape.mesh.positions() {
                let away = p.abs() - Vec3::splat(0.7);
                if away.min_element() > 1.0e-4 {
                    assert_near(away.length(), 0.3);
                }
            }
        }
        assert!(shape.volume() < 8.0 && shape.volume() > 7.0);
    }
    let faces = |segments| {
        let patch = bevel(cube.topology(), &cube.all_edges(), 0.3, segments);
        cube.after(patch).0.mesh.face_count()
    };
    assert_eq!(faces(1), 6 + 12 + 8);
    assert_eq!(faces(2), 6 + 24 + 8 * 3);
}

#[test]
fn bevels_that_end_or_turn_stay_joined() {
    let cube = Shape::new(cube());
    // One edge, two that meet, a path of three, and the ring around a side.
    let edges: [&[[u32; 2]]; 4] = [
        &[[0, 1]],
        &[[0, 1], [1, 3]],
        &[[0, 1], [1, 3], [3, 7]],
        &[[0, 1], [1, 3], [2, 3], [0, 2]],
    ];
    for edges in edges {
        for segments in [1, 2, 3, 5] {
            let selection = cube.edges(edges);
            let (shape, _) = cube.after(bevel(cube.topology(), &selection, 0.4, segments));
            assert!(shape.is_closed() && shape.has_fans());
            assert_eq!(shape.euler(), 2);
            assert!(shape.volume() < 8.0);
        }
    }
    let one = cube.edges(&[[0, 1]]);
    let (shape, _) = cube.after(bevel(cube.topology(), &one, 0.5, 1));
    assert_near(shape.volume(), 8.0 - 0.5 * 0.5 / 2.0 * 2.0);
}

#[test]
fn a_bevel_inside_a_flat_sheet_keeps_area_and_texture() {
    let sheet = Shape::new(grid(6));
    // A cross, an end between four edges, and edges up to the border.
    let choices: [&[[u32; 2]]; 3] = [
        &[[23, 24], [24, 25], [17, 24], [24, 31]],
        &[[23, 24], [24, 25]],
        &[[3, 10], [10, 17]],
    ];
    for edges in choices {
        for segments in [1, 2, 3, 4] {
            let selection = sheet.edges(edges);
            let (shape, _) = sheet.after(bevel(sheet.topology(), &selection, 0.05, segments));
            assert!(shape.has_fans());
            assert_eq!(shape.euler(), 1);
            assert_near(shape.area(), 1.0);
            let (front, back) = shape.mapped_area();
            assert_near(front, 1.0);
            assert!(back < 1.0e-4, "{back}");
        }
    }
}

#[test]
fn a_loop_goes_round_and_slides() {
    let cube = Shape::new(cube());
    let edge = cube.topology().edge_between(0, 1).unwrap();
    let (shape, picked) = cube.after(loop_cut(cube.topology(), edge, 1, 0.0));
    assert_eq!(shape.counts(), [12, 20, 10]);
    assert!(matches!(picked, Picked::Edges(edges) if edges.len() == 4));
    assert_eq!(loop_lines(cube.topology(), edge, 3, 0.0).len(), 12);
    let (slid, _) = cube.after(loop_cut(cube.topology(), edge, 1, 0.5));
    let x: Vec<f32> = slid.mesh.positions()[8..].iter().map(|p| p.x).collect();
    assert!(x.iter().all(|x| (x.abs() - 0.5).abs() < 1e-6), "{x:?}");
    let sign = x[0].signum();
    assert!(x.iter().all(|x| x.signum() == sign));
    let (many, _) = cube.after(loop_cut(cube.topology(), edge, 4, 0.0));
    assert_eq!(many.mesh.face_count(), 6 + 4 * 4);
    assert_near(many.volume(), 8.0);

    // It ends at a face with another number of sides, which gets the vertices.
    let prism = Shape::new(prism(8));
    let upright = prism.topology().edge_between(0, 8).unwrap();
    let (ring, _) = prism.after(loop_cut(prism.topology(), upright, 1, 0.0));
    assert_eq!(ring.mesh.face_count(), 18);
    let across = prism.topology().edge_between(0, 1).unwrap();
    let (cut, _) = prism.after(loop_cut(prism.topology(), across, 1, 0.0));
    assert!(cut.is_closed());
    assert_eq!(cut.mesh.face_count(), 11);
}

#[test]
fn subdividing_keeps_the_surface_whatever_the_faces() {
    for (mesh, sides) in [(cube(), 4), (grid(3), 4), (prism(5), 5), (prism(3), 3)] {
        let shape = Shape::new(mesh);
        for cuts in 1..=4 {
            let (cut, _) = shape.after(subdivide(shape.topology(), &shape.all_edges(), cuts));
            assert_near(cut.area(), shape.area());
            assert_eq!(cut.euler(), shape.euler(), "{sides} sides, {cuts} cuts");
            assert_eq!(cut.is_closed(), shape.is_closed());
            let (a, b) = (cut.mapped_area(), shape.mapped_area());
            assert_near(a.0 + a.1, b.0 + b.1);
        }
    }
    // Some edges only: the faces beside them are divided as far as they are cut.
    let sheet = Shape::new(grid(3));
    let all: Vec<[u32; 2]> = sheet.links.edges().to_vec();
    for first in 0..all.len() {
        for step in [3, 5, 7] {
            let some: Vec<[u32; 2]> = all.iter().skip(first).step_by(step).copied().collect();
            let (cut, _) = sheet.after(subdivide(sheet.topology(), &sheet.edges(&some), 2));
            assert_near(cut.area(), 1.0);
            assert_near(cut.mapped_area().0, 1.0);
            assert_eq!(cut.euler(), 1);
        }
    }
    let face = sheet.faces(&[4]);
    let (cut, picked) = sheet.after(subdivide(sheet.topology(), &face, 1));
    assert!(matches!(picked, Picked::Faces(faces) if faces.len() == 4));
    assert_eq!(cut.mesh.face_count(), 12);
}

#[test]
fn connecting_and_dissolving_undo_each_other() {
    let cube = Shape::new(cube());
    let corners = cube.vertices(&[4, 7]);
    let (cut, picked) = cube.after(connect(cube.topology(), &corners));
    assert_eq!(cut.counts(), [8, 13, 7]);
    let Picked::Edges(edges) = picked else {
        panic!()
    };
    let (back, _) = cut.after(dissolve(cut.topology(), &cut.edges(&edges), Element::Edge));
    assert_eq!(back.counts(), [8, 12, 6]);
    assert!(connect(cube.topology(), &cube.vertices(&[4, 5])).is_err());

    let sheet = Shape::new(grid(4));
    let (merged, _) = sheet.after(dissolve(
        sheet.topology(),
        &sheet.vertices(&[12]),
        Element::Vertex,
    ));
    assert_eq!(merged.counts(), [24, 40 - 4, 13]);
    assert_near(merged.area(), 1.0);
    let faces = Selection::all(sheet.topology(), Element::Face);
    let (one, _) = sheet.after(dissolve(sheet.topology(), &faces, Element::Face));
    assert_eq!(one.mesh.face_count(), 1);
    assert_near(one.area(), 1.0);
    // Everything of a closed object has no outline.
    let all = Selection::all(cube.topology(), Element::Face);
    assert!(dissolve(cube.topology(), &all, Element::Face).is_err());
    // A ring of faces around another one has two outlines.
    let ring = sheet.faces(&[0, 1, 2, 4, 6, 8, 9, 10]);
    assert!(dissolve(sheet.topology(), &ring, Element::Face).is_err());
}

#[test]
fn merging_leaves_no_folded_faces() {
    let sheet = Shape::new(grid(3));
    let four = sheet.vertices(&[5, 6, 9, 10]);
    let (merged, picked) = sheet.after(merge(sheet.topology(), &four, MergeAt::Center));
    assert_eq!(merged.counts(), [13, 20, 8]);
    assert_near(merged.area(), 1.0);
    assert!(matches!(picked, Picked::Vertices(v) if v.len() == 1));

    let cube = Shape::new(cube());
    let mut clicked = Selection::none(cube.topology(), Element::Vertex);
    clicked.click(4, true);
    clicked.click(5, true);
    let (last, _) = cube.after(merge(cube.topology(), &clicked, MergeAt::Last));
    assert_eq!(last.counts(), [7, 11, 6]);
    assert!(last.mesh.positions().contains(&Vec3::new(1., -1., 1.)));
    assert!(!last.mesh.positions().contains(&Vec3::new(-1., -1., 1.)));

    // Pressing two sides together leaves nothing between them.
    let side = cube.edges(&[[0, 4], [1, 5], [2, 6], [3, 7]]);
    assert!(merge(cube.topology(), &side, MergeAt::Collapse).is_err());
    let all = Selection::all(cube.topology(), Element::Vertex);
    assert!(merge(cube.topology(), &all, MergeAt::Distance(0.5)).is_err());
    let (cut, _) = cube.after(loop_cut(cube.topology(), 0, 1, 0.99));
    let all = Selection::all(cut.topology(), Element::Vertex);
    let (back, _) = cut.after(merge(cut.topology(), &all, MergeAt::Distance(0.05)));
    assert_eq!(back.counts(), [8, 12, 6]);
}

#[test]
fn holes_are_filled_and_borders_bridged() {
    let cube = Shape::new(cube());
    let (open, _) = cube.after(delete(cube.topology(), &cube.faces(&[0, 1]), Element::Face));
    assert_eq!(open.counts(), [8, 12, 4]);
    let (filled, _) = open.after(fill(open.topology(), &open.edges(&[[0, 1]])));
    assert_eq!(filled.mesh.face_count(), 5);
    let border = open.edges(&[
        [0, 1],
        [1, 3],
        [2, 3],
        [0, 2],
        [4, 5],
        [5, 7],
        [6, 7],
        [4, 6],
    ]);
    let (both, _) = open.after(fill(open.topology(), &border));
    assert!(both.is_closed());
    assert_near(both.volume(), 8.0);

    // A tunnel between two opposite sides.
    let (tunnel, _) = cube.after(inset(cube.topology(), &cube.faces(&[0, 1]), true, 0.5, 0.0));
    let ends = tunnel.faces(&[4, 5]);
    for segments in [1, 3] {
        let (through, _) = tunnel.after(bridge(tunnel.topology(), &ends, segments, 0));
        assert!(through.is_closed() && through.has_fans());
        assert_eq!(through.euler(), 0, "a ring");
        assert_near(through.volume(), 8.0 - 2.0);
    }
    // Borders with different numbers of edges.
    let sheet = Shape::new(grid(2));
    let (more, _) = sheet.after(delete(sheet.topology(), &sheet.faces(&[0]), Element::Face));
    assert!(
        fill(
            more.topology(),
            &Selection::none(more.topology(), Element::Edge)
        )
        .is_err()
    );
    assert!(bridge(cube.topology(), &cube.faces(&[0]), 1, 0).is_err());
}

#[test]
fn rings_of_different_size_are_bridged_without_gaps() {
    let ring = |sides: u32, y: f32, up: bool| -> (Vec<Vec3>, Vec<u32>) {
        let points = (0..sides).map(|i| {
            let a = -(i as f32) / sides as f32 * std::f32::consts::TAU;
            Vec3::new(a.cos(), y, a.sin())
        });
        let order: Vec<u32> = if up {
            (0..sides).collect()
        } else {
            (0..sides).rev().collect()
        };
        (points.collect(), order)
    };
    for (n, m) in [(12, 12), (12, 7), (5, 16)] {
        let (mut points, low) = ring(n, 0.0, true);
        let (more, high) = ring(m, 1.0, false);
        points.extend(more);
        let high: Vec<u32> = high.iter().map(|v| v + n).collect();
        // Two discs that look at each other.
        let mesh = PolyMesh::from_polygons(points, [&low[..], &high[..]], true).unwrap();
        let shape = Shape::new(mesh);
        for segments in [1, 4] {
            let (tube, _) =
                shape.after(bridge(shape.topology(), &shape.faces(&[0, 1]), segments, 0));
            let topology = tube.topology();
            let borders = (0..topology.edge_count() as u32)
                .filter(|e| topology.is_border(*e))
                .count();
            assert_eq!(borders, (n + m) as usize);
            assert_eq!(tube.euler(), 0);
            let (closed, _) = tube.after(fill(topology, &tube.all_edges()));
            assert!(closed.is_closed());
        }
    }
}

#[test]
fn flipped_faces_are_found_and_turned_back() {
    let cube = Shape::new(cube());
    assert!(face_outside(cube.topology(), &cube.faces(&[])).is_err());
    let (inside_out, _) = cube.after(flip(cube.topology(), &cube.faces(&[2])));
    assert_near(inside_out.volume(), -8.0);
    let none = inside_out.faces(&[]);
    let (back, _) = inside_out.after(face_outside(inside_out.topology(), &none));
    assert_near(back.volume(), 8.0);
}

#[test]
fn flat_and_smooth_faces_get_their_normals() {
    let prism = Shape::new(prism(16));
    let none = prism.faces(&[]);
    let unique = |shape: &Shape| render(shape.topology()).positions.len();
    assert_eq!(unique(&prism), 32);
    let (flat, _) = prism.after(shade(prism.topology(), &none, false));
    assert_eq!(unique(&flat), 16 * 6);
    let caps = prism.faces(&[16, 17]);
    let (hard, _) = prism.after(mark_hard(prism.topology(), &caps, true));
    assert_eq!(unique(&hard), 64);
    for normal in render(hard.topology()).normals {
        let upright = Vec3::from(normal).y.abs();
        assert!(upright < 1e-5 || upright > 1.0 - 1e-5);
    }
}

#[test]
fn selections_grow_and_follow_the_faces() {
    let sheet = Shape::new(grid(4));
    let topology = sheet.topology();
    let one = sheet.vertices(&[12]);
    let more = one.grown(topology);
    assert_eq!(more.count(), 5);
    assert_eq!(more.shrunk(topology), one);
    assert_eq!(one.linked(topology).count(), 25);
    assert_eq!(one.invert(topology).count(), 24);
    let face = sheet.faces(&[5]);
    assert_eq!(face.converted(topology, Element::Edge).count(), 4);
    assert_eq!(face.converted(topology, Element::Vertex).count(), 4);
    let vertices = face.converted(topology, Element::Vertex);
    assert_eq!(vertices.converted(topology, Element::Face), face);
    let straight = topology.edge_between(11, 12).unwrap();
    assert_eq!(select::edge_loop(topology, straight).len(), 4);
    let border = topology.edge_between(0, 1).unwrap();
    assert_eq!(select::edge_loop(topology, border).len(), 16);
}

#[test]
fn soft_selection_fades_with_the_distance() {
    let sheet = Shape::new(grid(10));
    let selected = sheet.vertices(&[60]).vertices(sheet.topology());
    let weights = select::soft_weights(sheet.topology(), &selected, 0.35);
    let at = |v: u32| weights.iter().find(|w| w.0 == v).map(|w| w.1);
    assert_eq!(at(60), Some(1.0));
    assert!(at(61) > at(62) && at(62) > at(63) && at(64).is_none());
    assert_eq!(
        select::soft_weights(sheet.topology(), &selected, 0.0),
        [(60, 1.0)]
    );
    let moved = transform(&sheet.mesh, &weights, Motion::Move(Vec3::Y));
    let half = Patch {
        moved,
        ..Patch::default()
    };
    let (shape, _) = sheet.after(Ok(half));
    assert_eq!(shape.mesh.position(60).y, 1.0);
    assert!(shape.mesh.same_faces(&sheet.mesh));
    // Vertices out of reach keep their exact place.
    assert_eq!(shape.mesh.position(0), sheet.mesh.position(0));
}

#[test]
fn a_changed_number_gives_the_same_as_starting_again() {
    let cube = Shape::new(cube());
    let topology = cube.topology();
    let selection = cube.faces(&[1, 5]);
    let edges = cube.all_edges();
    type Operation<'a> = Box<dyn Fn(f32) -> Patch + 'a>;
    let operations: [Operation; 4] = [
        Box::new(|x| extrude_faces(topology, &selection, Extrusion::AlongNormals, x).unwrap()),
        Box::new(|x| inset(topology, &selection, false, x, x * 0.1).unwrap()),
        Box::new(|x| bevel(topology, &edges, x, 3).unwrap()),
        Box::new(|x| loop_cut(topology, 0, 2, x).unwrap()),
    ];
    for operation in operations {
        let mut shown = Patched::new(&cube.mesh, &cube.links, operation(0.1)).unwrap();
        for amount in [0.2, 0.45, 0.05] {
            let changed = shown.follow(&cube.mesh, operation(amount)).unwrap();
            assert!(!changed.is_empty());
            let again = Patched::new(&cube.mesh, &cube.links, operation(amount)).unwrap();
            assert_eq!(shown.mesh, again.mesh);
        }
    }
}

/// Look at the front of the box from far away or near by.
fn sight() -> Sight {
    Sight::From(Vec3::new(0.3, 0.2, 9.0))
}

fn on_face(face: u32, x: f32, y: f32) -> KnifePoint {
    KnifePoint {
        spot: Spot::Face(face),
        place: Vec3::new(x, y, 1.0),
    }
}

fn on_edge(shape: Topology, a: u32, b: u32, at: f32) -> KnifePoint {
    let edge = shape.edge_between(a, b).unwrap();
    let [low, high] = shape.edge_points(edge);
    KnifePoint {
        spot: Spot::Edge { edge, at },
        place: low.lerp(high, at),
    }
}

#[test]
fn a_knife_cuts_faces_between_edges() {
    let cube = Shape::new(cube());
    let mut knife = Knife::new(&cube.mesh, &cube.links);
    assert!(knife.finish().is_err());
    // Up the front side by way of two points on it.
    knife
        .add(on_edge(cube.topology(), 4, 5, 0.25), sight())
        .unwrap();
    knife.add(on_face(1, -0.4, 0.0), sight()).unwrap();
    knife.add(on_face(1, 0.5, 0.1), sight()).unwrap();
    assert!(knife.finish().is_err());
    let end = on_edge(knife.topology(), 6, 7, 0.75);
    assert_eq!(knife.way_to(&end, sight()).unwrap().len(), 2);
    knife.add(end, sight()).unwrap();
    let (mesh, links, picked) = knife.finish().unwrap();
    let cut = Shape { mesh, links };
    assert_eq!(cut.counts(), [12, 17, 7]);
    assert!(cut.is_closed());
    assert_near(cut.area(), 24.0);
    assert!(matches!(&picked, Picked::Edges(edges) if edges.len() == 3));
    let area = cut.mapped_area();
    assert_near(area.0 + area.1, cube.mapped_area().0 + cube.mapped_area().1);

    // On from there across the first cut to the right side.
    let last = *knife.last().unwrap();
    assert!(matches!(last.spot, Spot::Vertex(_)));
    knife.undo();
    assert!(knife.finish().is_err());
}

#[test]
fn a_straight_cut_crosses_many_faces() {
    let sheet = Shape::new(grid(8));
    let above = Sight::Along(Vec3::NEG_Y);
    let mut knife = Knife::new(&sheet.mesh, &sheet.links);
    let point = |face: u32, x: f32, z: f32| KnifePoint {
        spot: Spot::Face(face),
        place: Vec3::new(x, 0.0, z),
    };
    knife.add(point(8, 0.06, -0.19), above).unwrap();
    knife.add(point(63 - 8, 0.94, -0.83), above).unwrap();
    let (mesh, links, _) = knife.finish().unwrap();
    let cut = Shape { mesh, links };
    assert_near(cut.area(), 1.0);
    assert_near(cut.mapped_area().0, 1.0);
    assert_eq!(cut.euler(), 1);
    assert!(cut.mesh.face_count() > 70);
    // A second cut across the first meets it in new vertices.
    let before = cut.mesh.face_count();
    let topology = knife.topology();
    let finder = Finder::new(topology);
    let start = pick::face_at(&finder, Vec3::new(0.1, 1., -0.9), Vec3::NEG_Y).unwrap();
    let mut other = Knife::new(topology.mesh, &Arc::new(topology.links.clone()));
    let spot = |hit: pick::Hit| KnifePoint {
        spot: Spot::Face(hit.face),
        place: hit.place,
    };
    let end = pick::face_at(&finder, Vec3::new(0.9, 1., -0.1), Vec3::NEG_Y).unwrap();
    other.add(spot(start), above).unwrap();
    other.add(spot(end), above).unwrap();
    let (mesh, links, _) = other.finish().unwrap();
    let cut = Shape { mesh, links };
    assert_near(cut.area(), 1.0);
    assert!(cut.mesh.face_count() > before + 6);
    assert!(cut.has_fans());
}

pub(super) fn view(eye: Vec3, see_through: bool) -> pick::View {
    // Infinite reversed depth, as the renderer uses.
    let look = glam::camera::rh::view::look_at_mat4(eye, Vec3::ZERO, Vec3::Y);
    let project = Mat4::from_cols(
        Vec4::new(1.5, 0., 0., 0.),
        Vec4::new(0., 1.5, 0., 0.),
        Vec4::new(0., 0., 0., -1.),
        Vec4::new(0., 0., 0.1, 0.),
    );
    pick::View {
        clip_from_mesh: project * look,
        sight: Sight::From(eye),
        size: Vec2::new(800.0, 800.0),
        see_through,
    }
}

#[test]
fn picking_finds_what_is_visible() {
    let cube = Shape::new(cube());
    let topology = cube.topology();
    let finder = &Finder::new(topology);
    let eye = Vec3::new(2.0, 3.0, 6.0);
    let solid = view(eye, false);
    let clear = view(eye, true);
    let pixel = |v: u32| solid.project(cube.mesh.position(v)).unwrap().0;
    let vertex = |view: &pick::View, v: u32| {
        pick::nearest(finder, view, Element::Vertex, pixel(v) + 3.0, 10.0).map(|f| f.0)
    };
    assert_eq!(vertex(&solid, 7), Some(7));
    // The corner behind and below is hidden.
    assert_eq!(vertex(&solid, 0), None);
    assert_eq!(vertex(&clear, 0), Some(0));
    let middle = (pixel(6) + pixel(7)) / 2.0;
    let (edge, share) = pick::nearest(finder, &solid, Element::Edge, middle, 5.0).unwrap();
    assert_eq!(topology.ends(edge), [6, 7]);
    assert!(share > 0.4 && share < 0.6);
    let all = |view: &pick::View, kind| {
        pick::in_box(finder, view, kind, Vec2::ZERO, Vec2::splat(800.0)).len()
    };
    assert_eq!(all(&solid, Element::Vertex), 7);
    assert_eq!(all(&clear, Element::Vertex), 8);
    assert_eq!(all(&solid, Element::Edge), 9);
    assert_eq!(all(&solid, Element::Face), 3);
    let hit = pick::face_at(finder, eye, -eye).unwrap();
    assert_eq!(hit.face, 1);
}

#[test]
fn new_faces_find_room_beside_the_painted_ones() {
    let cube = Shape::new(cube());
    let patch = extrude_faces(cube.topology(), &cube.faces(&[1]), Extrusion::Together, 0.6);
    let (shape, _) = cube.after(patch);
    let uvs = layout::complete(shape.topology(), (512, 512)).unwrap();
    let mesh = shape.mesh.with_some_uvs(&uvs);
    // What had a place keeps it exactly.
    for corner in 0..24 {
        assert_eq!(mesh.corner(corner).uv, shape.mesh.corner(corner).uv);
    }
    assert!(paintable(&mesh, 512));
    // No free room: a new layout fits, and divides no face.
    let sheet = Shape::new(grid(4));
    let patch = extrude_faces(
        sheet.topology(),
        &sheet.faces(&[5]),
        Extrusion::Together,
        0.3,
    );
    let (shape, _) = sheet.after(patch);
    assert!(layout::complete(shape.topology(), (256, 256)).is_none());
    let uvs = layout::fresh(shape.topology(), 256, 256).unwrap();
    assert!(paintable(&shape.mesh.with_uvs(uvs.into_iter()), 256));
}

fn paintable(mesh: &PolyMesh, size: u32) -> bool {
    let shown = soup(mesh);
    let surface = SurfaceMesh::new(&shown.positions, &shown.uvs, shown.indices.iter().copied());
    uvs_are_paintable(&surface.unwrap(), size, size)
}

#[test]
fn a_saved_mesh_comes_back_exactly_and_damage_is_noticed() {
    let cube = Shape::new(cube());
    let (shape, _) = cube.after(bevel(cube.topology(), &cube.all_edges(), 0.2, 3));
    let document = PolygonDocument::new(&shape.mesh);
    let text = serde_json::to_string(&document).unwrap();
    let read: PolygonDocument = serde_json::from_str(&text).unwrap();
    assert_eq!(read.restore().unwrap(), shape.mesh);
    let broken = |change: &dyn Fn(&mut serde_json::Value)| {
        let mut value = serde_json::to_value(PolygonDocument::new(&cube.mesh)).unwrap();
        change(&mut value);
        let read = serde_json::from_value::<PolygonDocument>(value);
        read.map_err(|e| e.to_string()).and_then(|d| d.restore())
    };
    assert!(broken(&|_| {}).is_ok());
    assert!(broken(&|v| v["vertices"][0] = 99.into()).is_err());
    assert!(broken(&|v| v["vertices"][0] = v["vertices"][1].clone()).is_err());
    assert!(broken(&|v| v["sizes"][0] = 5.into()).is_err());
    assert!(broken(&|v| v["hard"][0] = 7.into()).is_err());
    assert!(broken(&|v| v["positions"][0][0] = 1.0e60.into()).is_err());
}

/// A small generator, so a failure can be repeated.
pub(super) struct Dice(pub u64);

impl Dice {
    pub fn roll(&mut self, sides: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 20) as usize % sides.max(1)
    }
    pub fn share(&mut self) -> f32 {
        self.roll(1000) as f32 / 1000.0
    }
}

pub(super) fn random_selection(shape: &Shape, dice: &mut Dice) -> Selection {
    let topology = shape.topology();
    let kind = [Element::Vertex, Element::Edge, Element::Face][dice.roll(3)];
    let all: Vec<u32> = Selection::all(topology, kind).items().collect();
    let wanted = 1 + dice.roll(4);
    let items: Vec<u32> = (0..wanted).map(|_| all[dice.roll(all.len())]).collect();
    let mut selection = Selection::of(topology, kind, items);
    if dice.roll(3) == 0 {
        selection = selection.grown(topology);
    }
    selection
}

pub(super) fn random_patch(
    shape: &Shape,
    selection: &Selection,
    dice: &mut Dice,
) -> (&'static str, Result<Patch, Refusal>) {
    let topology = shape.topology();
    let amount = dice.share() * 0.4;
    let kind = [Element::Vertex, Element::Edge, Element::Face][dice.roll(3)];
    let along = [
        Extrusion::Together,
        Extrusion::AlongNormals,
        Extrusion::Each,
    ][dice.roll(3)];
    match dice.roll(15) {
        0 => ("extrude", extrude_faces(topology, selection, along, amount)),
        1 => {
            let each = dice.roll(2) == 0;
            ("inset", inset(topology, selection, each, amount, 0.0))
        }
        2 | 3 => {
            let segments = 1 + dice.roll(4) as u32;
            ("bevel", bevel(topology, selection, amount, segments))
        }
        4 | 5 => {
            let edge = topology
                .edges()
                .nth(dice.roll(topology.edge_count()))
                .unwrap();
            let cuts = 1 + dice.roll(3) as u32;
            ("loop cut", loop_cut(topology, edge, cuts, amount))
        }
        6 => {
            let cuts = 1 + dice.roll(2) as u32;
            ("subdivide", subdivide(topology, selection, cuts))
        }
        7 => ("connect", connect(topology, selection)),
        8 => ("merge", merge(topology, selection, MergeAt::Center)),
        9 => ("collapse", merge(topology, selection, MergeAt::Collapse)),
        10 => ("dissolve", dissolve(topology, selection, kind)),
        11 => ("delete", delete(topology, selection, kind)),
        12 => ("fill", fill(topology, selection)),
        13 => {
            let (segments, twist) = (1 + dice.roll(3) as u32, dice.roll(3) as i32 - 1);
            ("bridge", bridge(topology, selection, segments, twist))
        }
        _ => {
            let vertices = selection.vertices(topology);
            let weights = select::soft_weights(topology, &vertices, amount);
            let motion = Motion::Rotate {
                center: Vec3::ZERO,
                axis: Vec3::Y,
                angle: amount,
            };
            let patch = Patch {
                moved: transform(topology.mesh, &weights, motion),
                ..Patch::default()
            };
            ("rotate", Ok(patch))
        }
    }
}

/// Edges that join more than two faces, or two that look in opposite directions.
pub(super) fn badly_joined(topology: Topology) -> usize {
    let bad = |edge: &u32| {
        let corners = topology.edge_corners(*edge);
        corners.len() != 1 && topology.twin(corners[0]).is_none()
    };
    (0..topology.edge_count() as u32).filter(bad).count()
}

/// What is wrong with a mesh that came from another one.
fn trouble(before: &Shape, after: &Shape, work: &str) -> Option<String> {
    if let Err(error) = after.mesh.check() {
        return Some(error.to_string());
    }
    let bad = badly_joined(after.topology());
    if bad > 0 {
        return Some(format!("{bad} edges are joined badly"));
    }
    if work != "delete" && before.is_closed() && !after.is_closed() {
        return Some("a closed surface has a hole".into());
    }
    let shown = render(after.topology());
    if !shown.normals.iter().flatten().all(|v| v.is_finite()) {
        return Some("a normal is not finite".into());
    }
    if !is_shown_by(&after.mesh, &shown) {
        return Some("the triangles do not belong to the polygons".into());
    }
    let restored = PolygonDocument::new(&after.mesh).restore();
    (restored.as_ref() != Ok(&after.mesh)).then(|| "saving changes it".into())
}

/// A small mesh in a form that a test can start from.
pub(super) fn described(shape: &Shape, selection: &Selection) -> String {
    let outline = |f: u32| -> Vec<u32> { shape.mesh.face(f).iter().map(|c| c.vertex).collect() };
    let faces: Vec<Vec<u32>> = (0..shape.mesh.face_count() as u32).map(outline).collect();
    let items: Vec<u32> = selection.items().collect();
    let text = format!(
        "{:?} {items:?} of {:?} {faces:?}",
        selection.kind(),
        shape.mesh.positions()
    );
    text.chars().take(3000).collect()
}

#[test]
fn random_work_never_breaks_a_mesh() {
    let mut applied: HashMap<&str, usize> = HashMap::new();
    let mut failures = Vec::new();
    for seed in 1..=60u64 {
        let mut dice = Dice(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15));
        let mut shape = Shape::new([cube(), grid(4), prism(7)][seed as usize % 3].clone());
        let mut history: Vec<(PolyMesh, PolyMesh)> = Vec::new();
        for step in 0..40 {
            let selection = random_selection(&shape, &mut dice);
            let work = || {
                let (work, patch) = random_patch(&shape, &selection, &mut dice);
                let done = patch.and_then(|p| Patched::new(&shape.mesh, &shape.links, p));
                (work, done.ok())
            };
            // Go on with the next seed after a panic, so one run shows all of them.
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(work));
            let Ok((work, done)) = result else {
                let mesh = described(&shape, &selection);
                failures.push(format!("seed {seed}, step {step}: panic, {mesh}"));
                break;
            };
            let Some(done) = done else {
                continue;
            };
            let next = Shape {
                mesh: done.mesh.clone(),
                links: done.links.clone(),
            };
            if let Some(trouble) = trouble(&shape, &next, work) {
                let mesh = described(&shape, &selection);
                failures.push(format!(
                    "seed {seed}, step {step}, {work}: {trouble}, {mesh}"
                ));
                break;
            }
            *applied.entry(work).or_default() += 1;
            history.push((shape.mesh.clone(), next.mesh.clone()));
            shape = next;
            if shape.topology().edge_count() > 4000 {
                break;
            }
        }
        // Earlier states are untouched by everything that came after them.
        for pair in history.windows(2) {
            assert_eq!(pair[0].1, pair[1].0);
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    // Every operation had its turn.
    assert_eq!(applied.len(), 13, "{applied:?}");
    assert!(applied.values().sum::<usize>() > 500, "{applied:?}");
}

#[test]
fn scaling_moves_vertices_away_from_the_center_by_axis() {
    let cube = Shape::new(cube());
    let weights: Vec<(u32, f32)> = (0..8).map(|v| (v, 1.0)).collect();
    let motion = Motion::Scale {
        center: Vec3::ONE,
        basis: Quat::IDENTITY,
        factors: Vec3::new(1.0, 2.0, 0.5),
    };
    let moved = transform(&cube.mesh, &weights, motion);
    assert_eq!(moved[7].1, Vec3::ONE);
    assert_eq!(moved[0].1, Vec3::new(-1.0, -3.0, 0.0));
}
