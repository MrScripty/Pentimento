//! Room on the texture, compared with plain rules that look at one thing at a time.

use super::layout::{complete, moves};
use super::local_tests::work_locally;
use super::room::{Room, is_paintable};
use super::tests::{Dice, Shape, cube, grid};
use super::triangulate::triangulate;
use super::*;
use crate::surface_brush::SurfaceAtlas;
use crate::surface_mesh::SurfaceMesh;
use crate::unwrap::{rasterize_interior, uvs_are_paintable};
use std::collections::HashSet;
use std::sync::Arc;

const SIZE: u32 = 256;

/// Triangles of a face as numbers of corners.
fn triangles(mesh: &PolyMesh, face: u32) -> Vec<[u32; 3]> {
    let points: Vec<Vec3> = mesh.points(face).collect();
    let mut out = Vec::new();
    triangulate(&points, &mut out);
    let first = mesh.face_range(face).start;
    out.iter().map(|t| t.map(|i| i + first)).collect()
}

/// Which texels are taken, faces without some, and the density of the others: one face
/// after the other.
fn plain_room(mesh: &PolyMesh) -> (Vec<bool>, Vec<u32>, Option<f32>) {
    let mut taken = vec![false; (SIZE * SIZE) as usize];
    let (mut missing, mut densities) = (Vec::new(), Vec::new());
    for face in mesh.faces() {
        let texels = |t: &[u32; 3]| t.map(|c| mesh.corner(c).uv * SIZE as f32);
        let list: Vec<[Vec2; 3]> = triangles(mesh, face).iter().map(texels).collect();
        let doubled = |[a, b, c]: &[Vec2; 3]| (*b - *a).perp_dot(*c - *a).abs();
        let mapped: f32 = list.iter().map(doubled).sum();
        let area = mesh.area_normal(face).length();
        if mapped <= 1.0e-4 {
            missing.extend((area > 0.0).then_some(face));
            continue;
        }
        let (mut own, mut shared) = (Vec::new(), 0);
        for triangle in list {
            rasterize_interior(triangle, SIZE, SIZE, |i| match taken[i] {
                true => shared += 1,
                false => own.push(i),
            });
        }
        if shared > 2 && shared * 20 > own.len() {
            missing.push(face);
            continue;
        }
        own.into_iter().for_each(|i| taken[i] = true);
        if area > 0.0 {
            densities.push((mapped / area).sqrt());
        }
    }
    densities.sort_by(f32::total_cmp);
    (taken, missing, densities.get(densities.len() / 2).copied())
}

fn surface(mesh: &PolyMesh) -> (Vec<[u32; 3]>, SurfaceMesh) {
    let list: Vec<[u32; 3]> = mesh.faces().flat_map(|f| triangles(mesh, f)).collect();
    let corners = list.as_flattened().iter().map(|c| mesh.corner(*c));
    let positions = corners.clone().map(|c| mesh.position(c.vertex).to_array());
    let (positions, uvs): (Vec<_>, Vec<_>) =
        positions.zip(corners.map(|c| c.uv.to_array())).unzip();
    let count = positions.len() as u32;
    (list, SurfaceMesh::new(&positions, &uvs, 0..count).unwrap())
}

fn trouble(mesh: &PolyMesh) -> Option<String> {
    let room = Room::new(mesh, (SIZE, SIZE));
    let (taken, missing, density) = plain_room(mesh);
    if room.missing != missing {
        return Some(format!("{:?} lack room, not {missing:?}", room.missing));
    }
    if room.density != density || !room.taken().eq(taken) {
        return Some("other texels are taken".into());
    }
    let expected = uvs_are_paintable(&surface(mesh).1, SIZE, SIZE);
    (is_paintable(mesh, (SIZE, SIZE)) != expected).then(|| format!("paintable: not {expected}"))
}

/// Move some texture coordinates, so that faces overlap.
fn shuffled(mesh: &PolyMesh, dice: &mut Dice, most: usize) -> PolyMesh {
    let count = mesh.corner_slots();
    let mut uvs = Vec::new();
    for _ in 0..dice.roll(most) {
        let [from, to] = [0, 1].map(|_| dice.roll(count) as u32);
        uvs.push((to, mesh.corner(from).uv));
    }
    uvs.sort_unstable_by_key(|(corner, _)| *corner);
    uvs.dedup_by_key(|(corner, _)| *corner);
    let used = |corner: &u32| mesh.faces().any(|f| mesh.face_range(f).contains(corner));
    uvs.retain(|(corner, _)| used(corner));
    mesh.with_some_uvs(&uvs)
}

#[test]
fn room_on_the_texture_follows_the_plain_rules() {
    let mut lacking = 0;
    work_locally(|shape, dice| {
        lacking += Room::new(&shape.mesh, (SIZE, SIZE)).missing.len();
        trouble(&shape.mesh).or_else(|| trouble(&shuffled(&shape.mesh, dice, 6)))
    });
    assert!(lacking > 1000, "{lacking}");
}

#[test]
fn many_threads_divide_the_texture_like_one() {
    // Each face covers about a texel, but some lie over many others.
    let sheet = grid(240);
    let uvs = (0..sheet.corner_slots() as u32).map(|corner| {
        let uv = sheet.corner(corner).uv;
        let (face, corner) = (corner / 4, corner as usize % 4);
        if face % 97 != 50 {
            return uv;
        }
        let first = sheet.corner(face * 4).uv;
        (first - [Vec2::ZERO, Vec2::X, Vec2::ONE, Vec2::Y][corner] * 0.02).max(Vec2::ZERO)
    });
    let overlapping = sheet.with_uvs(uvs);
    assert_eq!(trouble(&sheet), None);
    for _ in 0..4 {
        assert_eq!(trouble(&overlapping), None);
    }
    assert!(!Room::new(&overlapping, (SIZE, SIZE)).missing.is_empty());
}

#[test]
fn only_new_faces_move_on_the_texture() {
    let (mut moved, mut others) = (0, 0);
    work_locally(|shape, _| {
        let (mesh, topology) = (&shape.mesh, shape.topology());
        let uvs = complete(topology, (SIZE, SIZE))?;
        if uvs.is_empty() {
            return None;
        }
        let laid_out = mesh.with_some_uvs(&uvs);
        let missing = Room::new(mesh, (SIZE, SIZE)).missing;
        let changed = laid_out.changes_since(mesh).corners;
        let of_missing = |corner: &u32| missing.contains(&topology.face_of(*corner));
        if !changed.iter().all(of_missing) {
            return Some("a face with room moved".into());
        }
        let left = Room::new(&laid_out, (SIZE, SIZE)).missing;
        if left.iter().any(|face| !missing.contains(face)) {
            return Some(format!("{left:?} lost their room"));
        }
        // Looking at all texels of the whole new layout finds the same.
        let (list, surface) = surface(&laid_out);
        let atlas = SurfaceAtlas::new(Arc::new(surface), SIZE, SIZE)?;
        let bits = |place: Vec2| place.to_array().map(f32::to_bits);
        let (mut inside, mut around) = (Vec::new(), Vec::new());
        for (face, corners) in list.iter().enumerate() {
            let before = corners.map(|c| mesh.corner(c).uv);
            if of_missing(&corners[0]) {
                let place = |w: Vec3| bits(before[0] * w.x + before[1] * w.y + before[2] * w.z);
                atlas.visit_inside(face as u32, |texel, w| inside.push((texel, place(w))));
                let texels = atlas.gutter_texels(face as u32);
                around.extend(texels.map(|(texel, w)| (texel, place(w))));
            }
        }
        let found = moves(topology, &uvs, (SIZE, SIZE))?;
        let taken = Room::new(mesh, (SIZE, SIZE)).taken().collect::<Vec<_>>();
        if found.iter().any(|(texel, _)| taken[*texel as usize]) {
            return Some("paint of another face is replaced".into());
        }
        let found: HashSet<_> = found
            .into_iter()
            .map(|(t, place)| (t, bits(place)))
            .collect();
        let lost = inside.iter().filter(|texel| !found.contains(texel)).count();
        // Slivers without texels may lie anywhere, and compete for texels beside a face.
        let other = around.iter().filter(|texel| !found.contains(texel)).count();
        moved += found.len();
        others += other;
        (lost > 0).then(|| format!("{lost} of {} texels are lost", inside.len()))
    });
    assert!(others * 200 < moved, "{others} of {moved}");
    assert!(moved > 10_000, "{moved}");
}

#[test]
fn a_changed_corner_keeps_everything_else() {
    let sheet = Shape::new(grid(80));
    let uvs = [(5, Vec2::new(0.5, 0.25)), (20_000, Vec2::ONE)];
    let changed = sheet.mesh.with_some_uvs(&uvs);
    assert_eq!(changed.changes_since(&sheet.mesh).corners, [5, 20_000]);
    assert_eq!(changed.corner(20_000).uv, Vec2::ONE);
    assert_eq!(changed.corner(5).vertex, sheet.mesh.corner(5).vertex);
}

#[test]
fn many_boxes_are_read_from_triangles_like_one() {
    const BOXES: u32 = 20_000;
    let one = cube();
    let shown = shading::render(Topology::new(&one, &Links::new(&one)));
    let place = |i: u32| Vec3::new((i % 200) as f32, 0.0, (i / 200) as f32) * 4.0;
    let read = |boxes: u32| {
        let all =
            |i: u32| (shown.positions.iter()).map(move |p| (place(i) + Vec3::from(*p)).into());
        let count = shown.positions.len() as u32;
        let numbers = |i: u32| shown.indices.iter().map(move |n| n + i * count);
        import::polygons(import::Triangles {
            positions: &(0..boxes).flat_map(all).collect::<Vec<[f32; 3]>>(),
            normals: &shown.normals.repeat(boxes as usize),
            uvs: &shown.uvs.repeat(boxes as usize),
            indices: &(0..boxes).flat_map(numbers).collect::<Vec<u32>>(),
        })
        .unwrap()
    };
    let (alone, many) = (read(1), read(BOXES));
    assert_eq!(alone.face_count(), 6);
    assert_eq!(many.face_count(), 6 * BOXES as usize);
    assert_eq!(many.vertex_count(), 8 * BOXES as usize);
    for face in many.faces() {
        let (own, at) = (face % 6, place(face / 6));
        assert_eq!(many.smooth(face), alone.smooth(own));
        assert!(many.points(face).eq(alone.points(own).map(|p| p + at)));
        let uvs = |mesh: &PolyMesh, face| {
            let corners = mesh.face(face).iter();
            corners.map(|corner| corner.uv).collect::<Vec<_>>()
        };
        assert_eq!(uvs(&many, face), uvs(&alone, own));
    }
}

#[test]
fn tangents_do_not_depend_on_how_the_mesh_is_drawn() {
    work_locally(|shape, _| {
        let shown = shading::render_with_tangents(shape.topology());
        let triangles = shown.indices.as_chunks::<3>().0.iter().copied();
        let (positions, normals) = (&shown.positions, &shown.normals);
        let plain = crate::relief::tangents(positions, normals, &shown.uvs, triangles);
        (shown.tangents != plain).then(|| "other tangents".into())
    });
}

#[test]
fn drawing_only_what_changed_gives_the_same_mesh() {
    const PART: usize = 16;
    let (mut before, mut again): (Option<PolyMesh>, usize) = (None, 0);
    work_locally(|shape, dice| {
        let topology = shape.topology();
        let tangents = dice.roll(2) == 0;
        let shown = shading::all_drawn(topology, tangents, PART);
        // Another shape of the same work may follow, which has nothing in common.
        let old = before.replace(shape.mesh.clone())?;
        let links = Links::new(&old);
        let old_shown = shading::all_drawn(Topology::new(&old, &links), tangents, PART);
        let known = shading::drawn_again(topology, &old, old_shown.shown(), PART)?;
        again += 1;
        (known != shown).then(|| "another look".into())
    });
    assert!(again > 100, "{again}");
    // Drawn with another size of the parts, it does not fit.
    let sheet = Shape::new(grid(40));
    let mut moved = sheet.mesh.clone();
    moved.place_vertex(3, Vec3::Y);
    let old = shading::all_drawn(sheet.topology(), false, 40);
    let topology = Topology::new(&moved, &sheet.links);
    assert!(shading::drawn_again(topology, &sheet.mesh, old.shown(), PART).is_none());
    assert!(shading::drawn_again(topology, &sheet.mesh, old.shown(), 40).is_some());
}
