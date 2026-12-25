//! Room on the texture for faces that have none of their own.
//!
//! Tools give new faces texture coordinates without area when no sensible place
//! follows from their neighbours. Here such faces get charts in the empty parts of
//! the texture at the same density as the rest. The other faces keep their
//! coordinates to the last bit, so their paint does not need to be copied.

use super::links::Topology;
use super::triangulate::triangulate;
use crate::surface_brush::SurfaceAtlas;
use crate::surface_mesh::SurfaceMesh;
use crate::unwrap::{CHART_BENDS, Chart, PADDING, pack, rasterize_interior};
use glam::{Vec2, Vec3};
use std::collections::BinaryHeap;
use std::sync::Arc;

/// Side of a cell in the map of free space, in texels.
const CELL: u32 = 2;

/// Texture coordinates by corner in which every face has its own texels. Faces that
/// already had some keep them. `None` if there is not enough free space.
pub fn complete(topology: Topology, width: u32, height: u32) -> Option<Vec<Vec2>> {
    let mesh = topology.mesh;
    if !mesh.has_uvs() || width == 0 || height == 0 {
        return None;
    }
    let size = Vec2::new(width as f32, height as f32);
    let triangles = Triangles::new(topology);
    let mut taken = vec![false; width as usize * height as usize];
    let mut missing = Vec::new();
    let mut densities = Vec::new();
    for face in mesh.faces() {
        let list = triangles.of(face);
        let texels = |t: &[u32; 3]| t.map(|c| topology.corner(c).uv * size);
        let mapped: f32 = list
            .iter()
            .map(|t| {
                let [a, b, c] = texels(t);
                (b - a).perp_dot(c - a).abs()
            })
            .sum();
        let area = mesh.area_normal(face).length();
        if mapped <= 1.0e-4 {
            if area > 0.0 {
                missing.push(face);
            }
            continue;
        }
        // Earlier faces own a shared place; new ones follow after them.
        let (mut own, mut shared) = (Vec::new(), 0);
        for triangle in list {
            rasterize_interior(texels(triangle), width, height, |i| {
                if taken[i] {
                    shared += 1;
                } else {
                    own.push(i);
                }
            });
        }
        if shared > 2 && shared * 20 > own.len() {
            missing.push(face);
            continue;
        }
        for i in own {
            taken[i] = true;
        }
        if area > 0.0 {
            densities.push((mapped / area).sqrt());
        }
    }
    let mut uvs = mesh.corner_uvs();
    if missing.is_empty() {
        return Some(uvs);
    }
    if densities.is_empty() {
        return None;
    }
    let middle = densities.len() / 2;
    let density = *densities.select_nth_unstable_by(middle, f32::total_cmp).1;
    let mut charts = charts(topology, &triangles, &missing);
    charts.sort_by(|a, b| b.chart.size.y.total_cmp(&a.chart.size.y));
    let free = Free::new(&taken, width, height);
    let scale = [1.0, 0.7, 0.5, 0.35]
        .into_iter()
        .map(|share| density * share)
        .find(|scale| free.clone().hold(&mut charts, *scale))?;
    write(&charts, scale, size, &mut uvs);
    Some(uvs)
}

/// An entirely new layout. Faces are never divided between charts.
pub fn fresh(topology: Topology, width: u32, height: u32) -> Option<Vec<Vec2>> {
    let mesh = topology.mesh;
    let triangles = Triangles::new(topology);
    let faces: Vec<u32> = mesh.faces().collect();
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
    write(
        &charts,
        scale,
        Vec2::new(width as f32, height as f32),
        &mut uvs,
    );
    Some(uvs)
}

fn write(charts: &[Island], scale: f32, size: Vec2, uvs: &mut [Vec2]) {
    for island in charts {
        for (corners, places) in island.corners.iter().zip(&island.chart.corners) {
            for (corner, place) in corners.iter().zip(places) {
                uvs[*corner as usize] = (*place * scale + island.chart.offset) / size;
            }
        }
    }
}

/// Triangles of every face, as numbers of mesh corners.
struct Triangles {
    list: Vec<[u32; 3]>,
    /// Faces have two triangles fewer than corners.
    starts: Vec<u32>,
}

impl Triangles {
    fn new(topology: Topology) -> Self {
        let mesh = topology.mesh;
        let mut out = Self {
            list: Vec::with_capacity(mesh.triangle_count()),
            starts: vec![0],
        };
        let mut points = Vec::new();
        for face in 0..mesh.face_slots() as u32 {
            if !mesh.has_face(face) {
                out.starts.push(out.list.len() as u32);
                continue;
            }
            points.clear();
            points.extend(mesh.points(face));
            let from = out.list.len();
            triangulate(&points, &mut out.list);
            let first = mesh.face_range(face).start;
            for triangle in &mut out.list[from..] {
                *triangle = triangle.map(|i| i + first);
            }
            out.starts.push(out.list.len() as u32);
        }
        out
    }
    fn of(&self, face: u32) -> &[[u32; 3]] {
        let face = face as usize;
        &self.list[self.starts[face] as usize..self.starts[face + 1] as usize]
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
    let normals: Vec<Vec3> = (0..count as u32)
        .map(|f| match topology.mesh.has_face(f) {
            true => topology.mesh.area_normal(f).normalize_or_zero(),
            false => Vec3::ZERO,
        })
        .collect();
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
    normals: &[Vec3],
    seed: u32,
    bend: f32,
    round: u32,
    open: &mut [u32],
) -> Vec<u32> {
    let axis = normals[seed as usize];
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
            let alignment = normals[next as usize].dot(axis);
            if open[next as usize] == round && alignment >= bend {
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

/// Free cells of the texture.
#[derive(Clone)]
struct Free {
    columns: usize,
    rows: usize,
    /// Free cells from each cell on to the right.
    runs: Vec<u32>,
}

impl Free {
    fn new(taken: &[bool], width: u32, height: u32) -> Self {
        let (columns, rows) = ((width / CELL) as usize, (height / CELL) as usize);
        let mut free = Self {
            columns,
            rows,
            runs: vec![1; columns * rows],
        };
        // Keep the gutters around existing charts, too.
        let gutter = (PADDING * 0.5 / CELL as f32).ceil() as usize;
        let mut near = vec![false; columns * rows];
        for (i, _) in taken.iter().enumerate().filter(|(_, taken)| **taken) {
            let (x, y) = (i % width as usize, i / width as usize);
            let (x, y) = (x / CELL as usize, y / CELL as usize);
            if x < columns && y < rows {
                near[y * columns + x] = true;
            }
        }
        for y in 0..rows {
            for x in (0..columns).filter(|x| near[y * columns + x]) {
                for row in y.saturating_sub(gutter)..(y + gutter + 1).min(rows) {
                    let from = x.saturating_sub(gutter);
                    let to = (x + gutter + 1).min(columns);
                    free.runs[row * columns + from..row * columns + to].fill(0);
                }
            }
        }
        for row in 0..rows {
            free.count(row);
        }
        free
    }
    fn count(&mut self, row: usize) {
        let mut run = 0;
        for cell in self.runs[row * self.columns..][..self.columns]
            .iter_mut()
            .rev()
        {
            run = if *cell == 0 { 0 } else { run + 1 };
            *cell = run;
        }
    }
    /// Give every chart a place, or stop at the first that finds none.
    fn hold(mut self, charts: &mut [Island], scale: f32) -> bool {
        let mut start = (0, 0);
        for island in charts {
            let size = island.chart.size * scale + Vec2::splat(PADDING);
            let cells = (size / CELL as f32).ceil();
            let (w, h) = (cells.x as usize, cells.y as usize);
            // Charts come in falling height, so the last place is a good beginning.
            let found = self.find(w, h, start).or_else(|| self.find(w, h, (0, 0)));
            let Some((x, y)) = found else {
                return false;
            };
            start = (x + w, y);
            island.chart.offset =
                Vec2::new(x as f32, y as f32) * CELL as f32 + Vec2::splat(PADDING * 0.5);
            for row in y..y + h {
                self.runs[row * self.columns + x..][..w].fill(0);
                self.count(row);
            }
        }
        true
    }
    fn find(&self, w: usize, h: usize, start: (usize, usize)) -> Option<(usize, usize)> {
        if w > self.columns || h > self.rows {
            return None;
        }
        let mut from = start.0;
        for y in start.1..=self.rows - h {
            let mut x = from;
            from = 0;
            while x + w <= self.columns {
                let run = |row: usize| self.runs[row * self.columns + x] as usize;
                let Some(short) = (y..y + h).map(run).find(|run| *run < w) else {
                    return Some((x, y));
                };
                x += short + 1;
            }
        }
        None
    }
}

/// Where the texels of a new layout were before: for every texel of a face that got
/// another place, its place in the coordinates the mesh still has. Other texels stay
/// if `keep` is set, and have no finite place otherwise.
pub fn places(
    topology: Topology,
    uvs: &[Vec2],
    (width, height): (u32, u32),
    keep: bool,
) -> Option<Vec<Vec2>> {
    let mesh = topology.mesh;
    let any = mesh.position(mesh.corner_vertices().next()?.1);
    let mut positions = vec![any.to_array(); mesh.corner_slots()];
    for (corner, vertex) in mesh.corner_vertices() {
        positions[corner as usize] = mesh.position(vertex).to_array();
    }
    let layout: Vec<[f32; 2]> = uvs.iter().map(|uv| uv.to_array()).collect();
    let triangles = Triangles::new(topology);
    let corners = triangles.list.as_flattened().iter().copied();
    let surface = SurfaceMesh::new(&positions, &layout, corners).ok()?;
    let atlas = SurfaceAtlas::new(Arc::new(surface), width, height)?;
    let size = Vec2::new(width as f32, height as f32);
    let center = |i: u32| (Vec2::new((i % width) as f32, (i / width) as f32) + 0.5) / size;
    let mut places: Vec<Vec2> = match keep {
        true => (0..width * height).map(center).collect(),
        false => vec![Vec2::NAN; width as usize * height as usize],
    };
    let surface = atlas.mesh();
    for face in 0..surface.face_count() as u32 {
        let corners = surface.render_corners(face);
        let before = corners.map(|c| mesh.corner(c).uv);
        if corners.map(|c| uvs[c as usize]) == before {
            if !keep {
                atlas.visit_face(face, |texel, _| places[texel as usize] = center(texel));
            }
            continue;
        }
        atlas.visit_face(face, |texel, w| {
            places[texel as usize] = before[0] * w.x + before[1] * w.y + before[2] * w.z;
        });
    }
    Some(places)
}
