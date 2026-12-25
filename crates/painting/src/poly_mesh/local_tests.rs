//! Changing a part of a mesh must give the same as making everything again.

use super::search::Finder;
use super::shading::{render, render_faces};
use super::tests::{
    Dice, Shape, cube, described, grid, prism, random_patch, random_selection, view,
};
use super::*;

/// A corner without its number: place, texture coordinates and crease.
type Seen = ([u32; 3], [u32; 2], bool);

fn face_seen(mesh: &PolyMesh, face: u32) -> (Vec<Seen>, bool) {
    let corners = mesh.face(face).iter().map(|c| {
        let place = mesh.position(c.vertex).to_array().map(f32::to_bits);
        (place, c.uv.to_array().map(f32::to_bits), c.hard)
    });
    (corners.collect(), mesh.smooth(face))
}

/// All faces in an order that does not depend on their numbers.
fn faces_seen(mesh: &PolyMesh, faces: impl Iterator<Item = u32>) -> Vec<(Vec<Seen>, bool)> {
    let mut all: Vec<_> = faces.map(|f| face_seen(mesh, f)).collect();
    all.sort();
    all
}

fn picked_seen(done: &Patched) -> Vec<Vec<[u32; 3]>> {
    let place = |v: &u32| done.mesh.position(*v).to_array().map(f32::to_bits);
    let mut all: Vec<Vec<[u32; 3]>> = match &done.picked {
        Picked::Vertices(all) => all.iter().map(|v| vec![place(v)]).collect(),
        Picked::Edges(all) => all.iter().map(|e| e.iter().map(place).collect()).collect(),
        Picked::Faces(all) => {
            let corners = |f: &u32| {
                done.mesh
                    .face(*f)
                    .iter()
                    .map(|c| place(&c.vertex))
                    .collect()
            };
            all.iter().map(corners).collect()
        }
    };
    all.sort();
    all
}

/// What differs between a local change and a whole one.
fn difference(local: &Patched, whole: &Patched) -> Option<String> {
    if let Err(error) = local.mesh.check() {
        return Some(error.to_string());
    }
    if let Err(error) = local.links.belong_to(&local.mesh) {
        return Some(error);
    }
    let counts = |done: &Patched| {
        let edges = done.topology().edge_count();
        (done.mesh.vertex_count(), edges, done.mesh.face_count())
    };
    if counts(local) != counts(whole) {
        return Some(format!("{:?}, not {:?}", counts(local), counts(whole)));
    }
    let seen = |mesh: &PolyMesh| faces_seen(mesh, mesh.faces());
    if seen(&local.mesh) != seen(&whole.mesh) {
        return Some("faces differ".into());
    }
    if picked_seen(local) != picked_seen(whole) {
        return Some("other elements are selected".into());
    }
    let compact = local.mesh.compact();
    if compact.check().is_err() || seen(&compact) != seen(&whole.mesh) {
        return Some("closing the gaps changes the mesh".into());
    }
    None
}

/// Random work on a mesh that is never made again as a whole.
pub(super) fn work_locally(mut visit: impl FnMut(&Shape, &mut Dice) -> Option<String>) {
    let mut failures = Vec::new();
    let mut applied = 0;
    for seed in 1..=60u64 {
        let mut dice = Dice(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15));
        let mut shape = Shape::new([cube(), grid(4), prism(7)][seed as usize % 3].clone());
        for step in 0..30 {
            let selection = random_selection(&shape, &mut dice);
            let (work, patch) = random_patch(&shape, &selection, &mut dice);
            let Ok(patch) = patch else {
                continue;
            };
            let whole = Patched::rebuild(&shape.mesh, &shape.links, patch.clone());
            let trouble = if patch.faces.is_empty() && patch.removed.is_empty() {
                let done = Patched::new(&shape.mesh, &shape.links, patch).unwrap();
                shape = Shape {
                    mesh: done.mesh,
                    links: done.links,
                };
                None
            } else {
                match (Patched::local(&shape.mesh, &shape.links, patch), whole) {
                    (Ok(local), Ok(whole)) => {
                        let trouble = difference(&local, &whole);
                        shape = Shape {
                            mesh: local.mesh,
                            links: local.links,
                        };
                        trouble
                    }
                    (Err(one), Err(other)) if one == other => continue,
                    (one, other) => Some(format!("{:?} and {:?}", one.err(), other.err())),
                }
            };
            applied += 1;
            if let Some(trouble) = trouble.or_else(|| visit(&shape, &mut dice)) {
                let mesh = described(&shape, &selection);
                failures.push(format!(
                    "seed {seed}, step {step}, {work}: {trouble}, {mesh}"
                ));
                break;
            }
            if shape.topology().edge_count() > 3000 {
                break;
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    assert!(applied > 500, "{applied}");
}

#[test]
fn local_changes_equal_a_whole_rebuild() {
    let mut gaps = 0;
    work_locally(|shape, _| {
        gaps += usize::from(shape.mesh.face_slots() > shape.mesh.face_count());
        None
    });
    assert!(gaps > 300, "{gaps}");
}

#[test]
fn painted_height_moves_a_mesh_with_gaps_like_one_without() {
    use crate::displacement::{HeightMap, displaced_polygons, triangles_when_divided};
    let map = HeightMap::new((4, 4), (0..16).map(|i| i as f32 * 0.01).collect());
    let mut gaps = 0;
    work_locally(|shape, _| {
        let mesh = &shape.mesh;
        if mesh.face_slots() == mesh.face_count() || mesh.face_count() > 200 {
            return None;
        }
        gaps += 1;
        let compact = mesh.compact();
        if triangles_when_divided(mesh) != triangles_when_divided(&compact) {
            return Some("other triangles are counted".into());
        }
        let moved =
            |mesh| displaced_polygons(mesh, 1, &map, 0.5).map(|m| faces_seen(&m, m.faces()));
        (moved(mesh) != moved(&compact)).then(|| "the height moves it elsewhere".into())
    });
    assert!(gaps > 100, "{gaps}");
}

#[test]
fn selections_skip_numbers_without_an_element() {
    work_locally(|shape, dice| {
        let topology = shape.topology();
        let whole = |kind| Selection::all(topology, kind);
        let counts = [Element::Vertex, Element::Edge, Element::Face].map(|k| whole(k).count());
        let real = [
            shape.mesh.vertex_count(),
            topology.edge_count(),
            shape.mesh.face_count(),
        ];
        if counts != real {
            return Some(format!("{counts:?} selected of {real:?}"));
        }
        let some = random_selection(shape, dice);
        if some.invert(topology).invert(topology).marks() != some.marks() {
            return Some("inverting twice changes a selection".into());
        }
        // Compare with the plain rules, one element at a time.
        let vertices = some.vertices(topology);
        let on = |v: u32| vertices.has(v);
        let edges = some.edges(topology);
        let faces = some.faces(topology);
        let fine = topology.edges().all(|e| {
            let by_vertex = topology
                .ends(e)
                .into_iter()
                .all(|v| some.kind() == Element::Vertex && some.has(v));
            let by_face = topology
                .edge_faces(e)
                .any(|f| some.kind() == Element::Face && some.has(f));
            edges.has(e) == (by_vertex || by_face || some.kind() == Element::Edge && some.has(e))
        }) && shape.mesh.faces().all(|f| {
            let expected = match some.kind() {
                Element::Vertex => shape.mesh.face(f).iter().all(|c| some.has(c.vertex)),
                Element::Edge => topology.face_edges(f).all(|e| some.has(e)),
                Element::Face => some.has(f),
            };
            faces.has(f) == expected
        });
        if !fine {
            return Some("a selection follows wrongly".into());
        }
        let grown = some.grown(topology);
        let expected: usize = match some.kind() {
            Element::Vertex => shape
                .mesh
                .vertices()
                .filter(|v| {
                    on(*v)
                        || topology
                            .vertex_edges(*v)
                            .iter()
                            .any(|e| on(topology.across(*e, *v)))
                })
                .count(),
            Element::Edge => topology
                .edges()
                .filter(|e| topology.ends(*e).into_iter().any(on))
                .count(),
            Element::Face => shape
                .mesh
                .faces()
                .filter(|f| shape.mesh.face(*f).iter().any(|c| on(c.vertex)))
                .count(),
        };
        if grown.count() != expected {
            return Some("a selection grows wrongly".into());
        }
        let shrunk = some.shrunk(topology);
        let same = some.invert(topology).grown(topology).invert(topology);
        (shrunk.marks() != same.marks()).then(|| "a selection shrinks wrongly".into())
    });
}

#[test]
fn searching_finds_what_a_look_at_everything_finds() {
    let mut finder: Option<Finder> = None;
    let mut hits = 0;
    work_locally(|shape, dice| {
        let topology = shape.topology();
        let mesh = &shape.mesh;
        // The same one goes on through all changes, and over to other meshes.
        let finder = finder.get_or_insert_with(|| Finder::new(topology));
        finder.follow(topology);
        let mut place = || Vec3::new(dice.share(), dice.share(), dice.share()) * 2.0 - 1.0;
        let eye = (place().normalize_or(Vec3::X) + place() * 0.2) * 4.0;
        let direction = (place() * 0.8 - eye).normalize();
        let pointer = Vec2::new(place().x, place().y) * 200.0 + 400.0;
        let ray = |origin: Vec3, direction: Vec3| {
            let mut outline = pick::Outline::default();
            let faces = mesh.faces();
            faces
                .filter_map(|f| outline.meet(mesh, f, origin, direction, |_| true))
                .min_by(f32::total_cmp)
        };
        let found = pick::face_at(finder, eye, direction).map(|hit| hit.distance);
        // Searching gives a direction the length one again, which can change its last bit.
        let expected = ray(eye, direction.normalize());
        if found != expected {
            return Some(format!("a ray finds {found:?}, not {expected:?}"));
        }
        hits += usize::from(found.is_some());
        let clear = view(eye, true);
        let pixel = |v: u32| Some(clear.project(mesh.position(v))?.0);
        let near = |v: &u32| pixel(*v).map_or(f32::INFINITY, |p| p.distance(pointer));
        let vertex = pick::nearest(finder, &clear, Element::Vertex, pointer, 60.0).map(|f| f.0);
        let expected = mesh.vertices().filter(|v| near(v) <= 60.0);
        let expected = expected.min_by(|a, b| near(a).total_cmp(&near(b)).then(a.cmp(b)));
        if vertex != expected {
            return Some(format!("near the pointer is {vertex:?}, not {expected:?}"));
        }
        let (low, high) = (pointer - 70.0, pointer + 90.0);
        let inside = |v: &u32| pixel(*v).is_some_and(|p| p.cmpge(low).all() && p.cmple(high).all());
        let boxed = pick::in_box(finder, &clear, Element::Vertex, low, high);
        if !mesh.vertices().filter(inside).eq(boxed) {
            return Some("a box finds other vertices".into());
        }
        // With hidden parts, compare with a tree made for just this mesh.
        let fresh = Finder::new(topology);
        for view in [clear, view(eye, false)] {
            for kind in [Element::Vertex, Element::Edge, Element::Face] {
                let near = |f: &Finder| pick::nearest(f, &view, kind, pointer, 40.0);
                let boxed = |f: &Finder| pick::in_box(f, &view, kind, low, high);
                if near(finder) != near(&fresh) || boxed(finder) != boxed(&fresh) {
                    return Some(format!("{kind:?} found by an old tree differ"));
                }
            }
        }
        None
    });
    assert!(hits > 100, "{hits}");
}

#[test]
fn differences_name_all_changed_faces() {
    let mut before: Option<PolyMesh> = None;
    work_locally(|shape, _| {
        let mesh = &shape.mesh;
        let earlier = before.replace(mesh.clone());
        let old = earlier.filter(|old| old.face_slots() <= mesh.face_slots())?;
        let change = mesh.changes_since(&old);
        let listed = |face: u32| {
            let corners = mesh.face(face);
            change.faces.contains(&face)
                || mesh.face_range(face).any(|c| change.corners.contains(&c))
                || corners.iter().any(|c| change.vertices.contains(&c.vertex))
        };
        for face in 0..mesh.face_slots() as u32 {
            let known = (face as usize) < old.face_slots();
            if (!known || face_seen(mesh, face) != face_seen(&old, face)) && !listed(face) {
                return Some(format!("face {face} is not listed as changed"));
            }
        }
        None
    });
}

#[test]
fn a_large_mesh_keeps_its_numbers_and_shares_its_memory() {
    let sheet = Shape::new(grid(200));
    let topology = sheet.topology();
    let one = Selection::of(topology, Element::Face, [20_100]);
    let patch = tools::extrude_faces(topology, &one, tools::Extrusion::Together, 0.1).unwrap();
    let done = Patched::new(&sheet.mesh, &sheet.links, patch).unwrap();
    assert_eq!(done.first_face, 40_000);
    assert_eq!(done.mesh.face_count(), 40_004);
    assert!(!done.mesh.has_face(20_100));
    done.links.belong_to(&done.mesh).unwrap();
    let whole = done.mesh.bytes_beside(None) + done.links.bytes_beside(None);
    let own =
        done.mesh.bytes_beside(Some(&sheet.mesh)) + done.links.bytes_beside(Some(&sheet.links));
    assert!(own * 4 < whole, "{own} of {whole}");
    // Groups of faces give the same triangles as the whole.
    let shown = render(done.topology());
    let slots = done.mesh.face_slots() as u32;
    let parts = (0..slots.div_ceil(1000)).map(|i| i * 1000..slots.min((i + 1) * 1000));
    let count: usize = parts
        .map(|p| render_faces(done.topology(), p).indices.len())
        .sum();
    assert_eq!(count, shown.indices.len());
    assert_eq!(count, done.mesh.triangle_count() * 3);
}

#[test]
fn many_threads_link_a_mesh_like_one() {
    let sheet = grid(60);
    let one = Links::with_threads(&sheet, 1);
    let many = Links::with_threads(&sheet, 7);
    assert_eq!(one.edges(), many.edges());
    many.belong_to(&sheet).unwrap();
    let (one, many) = (Topology::new(&sheet, &one), Topology::new(&sheet, &many));
    for corner in 0..sheet.corner_slots() as u32 {
        assert_eq!(one.edge_of(corner), many.edge_of(corner));
    }
}

#[test]
fn numbers_are_found_by_their_owner() {
    use super::links::{GONE, Owned};
    // Near numbers have near owners at first, then any.
    let owner = |i: u32| match i {
        _ if i.is_multiple_of(7) => GONE,
        0..70_000 => i / 100,
        _ => i.wrapping_mul(0x9e37_79b9) % 1000,
    };
    let owned = Owned::new(150_000, owner);
    for owners in [0..1000, 300..301, 690..800, 5000..5001] {
        let (starts, items) = owned.of(owners.clone());
        assert_eq!(starts.len(), owners.len() + 1);
        for (place, own) in owners.enumerate() {
            let found = &items[starts[place] as usize..starts[place + 1] as usize];
            assert!(
                found
                    .iter()
                    .copied()
                    .eq((0..150_000).filter(|i| owner(*i) == own))
            );
        }
    }
}
