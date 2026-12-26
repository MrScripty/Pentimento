//! Room on the texture for faces that have none of their own.
//!
//! Tools give new faces texture coordinates without area when no sensible place
//! follows from their neighbours. Here such faces get charts in the empty parts of
//! the texture at the same density as the rest. The other faces keep their
//! coordinates to the last bit, so their paint does not need to be copied.

use super::links::Topology;
use super::room::Room;
use super::triangulate::triangulate;
use crate::surface_brush::SurfaceAtlas;
use crate::surface_mesh::SurfaceMesh;
use crate::unwrap::{CHART_BENDS, Chart, pack};
use glam::{Vec2, Vec3};
use std::collections::BinaryHeap;
use std::sync::Arc;

/// Texture coordinates for the corners of faces that have no texels of their own, so
/// that every face has some then, by ascending corner. `None` if there is not enough free space.
pub fn complete(topology: Topology, size: (u32, u32)) -> Option<Vec<(u32, Vec2)>> {
    let mesh = topology.mesh;
    if !mesh.has_uvs() || size.0 == 0 || size.1 == 0 {
        return None;
    }
    let room = Room::new(mesh, size);
    if room.missing.is_empty() {
        return Some(Vec::new());
    }
    let density = room.density?;
    let triangles = Triangles::new(topology, room.missing.iter().copied());
    let mut charts = charts(topology, &triangles, &room.missing);
    charts.sort_by(|a, b| b.chart.size.y.total_cmp(&a.chart.size.y));
    let free = room.free();
    let scale = [1.0, 0.7, 0.5, 0.35]
        .into_iter()
        .map(|share| density * share)
        .find(|scale| {
            let charts = charts.iter_mut().map(|island| &mut island.chart);
            free.clone().hold(charts, *scale)
        })?;
    let size = Vec2::new(size.0 as f32, size.1 as f32);
    let mut uvs = Vec::with_capacity(3 * triangles.list.len());
    place(&charts, scale, size, |corner, uv| uvs.push((corner, uv)));
    // Triangles of a face share corners.
    uvs.sort_unstable_by_key(|(corner, _)| *corner);
    uvs.dedup_by_key(|(corner, _)| *corner);
    Some(uvs)
}

/// An entirely new layout. Faces are never divided between charts.
pub fn fresh(topology: Topology, width: u32, height: u32) -> Option<Vec<Vec2>> {
    let mesh = topology.mesh;
    let faces: Vec<u32> = mesh.faces().collect();
    let triangles = Triangles::new(topology, mesh.faces());
    let (corners, mut charts): (Vec<_>, Vec<_>) = charts(topology, &triangles, &faces)
        .into_iter()
        .map(|c| (c.corners, c.chart))
        .unzip();
    let scale = pack(&mut charts, width as f32, height as f32)?;
    let charts: Vec<_> = corners
        .into_iter()
        .zip(charts)
        .map(|(corners, chart)| Island { corners, chart })
        .collect();
    let mut uvs = vec![Vec2::ZERO; mesh.corner_slots()];
    let size = Vec2::new(width as f32, height as f32);
    place(&charts, scale, size, |corner, uv| uvs[corner as usize] = uv);
    Some(uvs)
}

/// Tell the texture coordinates of every corner in a chart.
fn place(charts: &[Island], scale: f32, size: Vec2, mut tell: impl FnMut(u32, Vec2)) {
    for island in charts {
        for (corners, places) in island.corners.iter().zip(&island.chart.corners) {
            for (corner, place) in corners.iter().zip(places) {
                tell(*corner, (*place * scale + island.chart.offset) / size);
            }
        }
    }
}

/// Triangles of some faces, as numbers of mesh corners.
struct Triangles {
    list: Vec<[u32; 3]>,
    /// Where those of each face are. Memory is touched only for the faces that are asked
    /// for, so a few of a large mesh stay cheap.
    ranges: Vec<[u32; 2]>,
}

impl Triangles {
    fn new(topology: Topology, faces: impl Iterator<Item = u32>) -> Self {
        let mesh = topology.mesh;
        let mut out = Self {
            list: Vec::new(),
            ranges: vec![[0; 2]; mesh.face_slots()],
        };
        let mut points = Vec::new();
        for face in faces {
            points.clear();
            points.extend(mesh.points(face));
            let from = out.list.len();
            triangulate(&points, &mut out.list);
            let first = mesh.face_range(face).start;
            for triangle in &mut out.list[from..] {
                *triangle = triangle.map(|i| i + first);
            }
            out.ranges[face as usize] = [from as u32, out.list.len() as u32];
        }
        out
    }
    fn of(&self, face: u32) -> &[[u32; 3]] {
        let [from, to] = self.ranges[face as usize];
        &self.list[from as usize..to as usize]
    }
}

struct Island {
    /// Mesh corners of the triangles in the chart.
    corners: Vec<[u32; 3]>,
    chart: Chart,
}

/// Group faces that look nearly the same way and lie next to each other.
fn charts(topology: Topology, triangles: &Triangles, faces: &[u32]) -> Vec<Island> {
    let count = topology.mesh.face_slots();
    // Plain numbers, whose memory is only touched where it is used.
    let mut normals = vec![[0.0f32; 3]; count];
    for &face in faces {
        let normal = topology.mesh.area_normal(face).normalize_or_zero();
        normals[face as usize] = normal.to_array();
    }
    let mut open = vec![0u32; count];
    let mut out = Vec::new();
    let mut queue = vec![(faces.to_vec(), 0)];
    let mut round = 0;
    while let Some((faces, bend)) = queue.pop() {
        // Faces of this round that no chart has taken yet.
        round += 1;
        for &face in &faces {
            open[face as usize] = round;
        }
        for &seed in &faces {
            if open[seed as usize] != round {
                continue;
            }
            let group = grow(
                topology,
                &normals,
                seed,
                CHART_BENDS[bend],
                round,
                &mut open,
            );
            let island = flatten(topology, triangles, &group);
            if bend + 1 < CHART_BENDS.len() && group.len() > 1 && island.chart.folds_over_itself() {
                queue.push((group, bend + 1));
            } else {
                out.push(island);
            }
        }
    }
    out
}

fn grow(
    topology: Topology,
    normals: &[[f32; 3]],
    seed: u32,
    bend: f32,
    round: u32,
    open: &mut [u32],
) -> Vec<u32> {
    let normal = |face: u32| Vec3::from(normals[face as usize]);
    let axis = normal(seed);
    let mut group = Vec::new();
    // Straightest first, then by number, so the result is always the same.
    let mut near = BinaryHeap::from([(i32::MAX, std::cmp::Reverse(seed))]);
    while let Some((_, std::cmp::Reverse(face))) = near.pop() {
        if open[face as usize] != round {
            continue;
        }
        open[face as usize] = 0;
        group.push(face);
        for corner in topology.mesh.face_range(face) {
            let Some(twin) = topology.twin(corner) else {
                continue;
            };
            let next = topology.face_of(twin);
            if open[next as usize] != round {
                continue;
            }
            let alignment = normal(next).dot(axis);
            if alignment >= bend {
                near.push(((alignment * 1.0e6) as i32, std::cmp::Reverse(next)));
            }
        }
    }
    group
}

fn flatten(topology: Topology, triangles: &Triangles, group: &[u32]) -> Island {
    let axis = group
        .iter()
        .map(|f| topology.mesh.area_normal(*f))
        .sum::<Vec3>()
        .normalize_or(Vec3::Y);
    let (x, y) = axis.any_orthonormal_pair();
    let list = group.iter().flat_map(|f| triangles.of(*f).iter().copied());
    let corners: Vec<[u32; 3]> = list.collect();
    let flat = |corner: u32| {
        let p = topology.point(corner);
        Vec2::new(p.dot(x), p.dot(y))
    };
    let places = corners.iter().map(|t| t.map(flat)).collect();
    Island {
        corners,
        chart: Chart::lying(group.to_vec(), places),
    }
}

/// Where the texels of an entirely new layout were before: for every texel of a face,
/// its place in the coordinates that the mesh still has. Others have no finite place.
pub fn places(topology: Topology, uvs: &[Vec2], size: (u32, u32)) -> Option<Vec<Vec2>> {
    let triangles = Triangles::new(topology, topology.mesh.faces());
    let mut places = vec![Vec2::NAN; size.0 as usize * size.1 as usize];
    let tell = |texel: u32, place| places[texel as usize] = place;
    visit(topology, triangles.list, |c| uvs[c as usize], size, tell)?;
    Some(places)
}

/// The same for faces that got these coordinates from [`complete`]: their texels, and
/// where each was before. All other texels stay.
pub fn moves(
    topology: Topology,
    uvs: &[(u32, Vec2)],
    size: (u32, u32),
) -> Option<Vec<(u32, Vec2)>> {
    let new = |corner: u32| {
        let place = uvs.binary_search_by_key(&corner, |(corner, _)| *corner);
        uvs[place.expect("all corners of a face get some")].1
    };
    let mut faces: Vec<u32> = uvs.iter().map(|(c, _)| topology.face_of(*c)).collect();
    faces.dedup();
    let triangles = Triangles::new(topology, faces.into_iter());
    let mut moves = Vec::new();
    // Charts keep a distance from the texels of other faces, so nothing else is needed
    // to know the texels around them.
    visit(topology, triangles.list, new, size, |texel, place| {
        moves.push((texel, place));
    })?;
    Some(moves)
}

/// Tell every texel that these triangles have in the coordinates `uv`, and its place in
/// the coordinates of the mesh.
fn visit(
    topology: Topology,
    triangles: Vec<[u32; 3]>,
    uv: impl Fn(u32) -> Vec2,
    (width, height): (u32, u32),
    mut tell: impl FnMut(u32, Vec2),
) -> Option<()> {
    let corners = triangles.as_flattened();
    let positions: Vec<_> = corners
        .iter()
        .map(|c| topology.point(*c).to_array())
        .collect();
    let layout: Vec<_> = corners.iter().map(|c| uv(*c).to_array()).collect();
    let surface = SurfaceMesh::new(&positions, &layout, 0..corners.len() as u32).ok()?;
    let atlas = SurfaceAtlas::new(Arc::new(surface), width, height)?;
    for (face, corners) in triangles.iter().enumerate() {
        let before = corners.map(|c| topology.corner(c).uv);
        atlas.visit_face(face as u32, |texel, w| {
            tell(texel, before[0] * w.x + before[1] * w.y + before[2] * w.z);
        });
    }
    Some(())
}
