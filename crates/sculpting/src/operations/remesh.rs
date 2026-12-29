//! Rebuilding a surface from a grid.
//!
//! Lines along the three axes are cut with the surface. Counting how often a line
//! enters and leaves tells which grid points lie inside, wherever parts overlap.
//! Every cell between inside and outside then gets one vertex, in the middle of the
//! cuts around it, and every grid edge with a cut a quad. The result is closed and
//! even, whatever the surface was like.

use super::{Cancel, MOST_FACES, OperationError, room_for};
use crate::chunking::{ChunkedMesh, SurfaceMesh};
use crate::trimesh::{TriMesh, next};
use glam::{DVec3, Vec3};
use rayon::prelude::*;
use std::collections::HashSet;

const MIN_FACES: usize = 100;
/// Bits for each coordinate of a grid point.
const BITS: u32 = 21;
/// Empty grid layers around the surface, so neighbors of its points exist.
const MARGIN: f64 = 4.0;
/// Passes that even out the vertices along the surface.
const RELAX_PASSES: usize = 3;

pub(super) fn remesh(
    mesh: &ChunkedMesh,
    faces: usize,
    cancel: &Cancel,
) -> Result<SurfaceMesh, OperationError> {
    room_for(Some(faces))?;
    let faces = faces.max(MIN_FACES);
    let source = Source::new(mesh.surface())?;
    // An even grid of size h has about three triangles per h² of surface. How much
    // of the surface remains where parts overlap shows on a coarse grid.
    let mut area = source.area;
    if !(area > 0.0 && area.is_finite()) {
        return Err(OperationError::Empty);
    }
    let coarse = (faces / 16).max(faces.min(4000));
    for _ in 0..2 {
        let size = (3.0 * area / coarse as f64).sqrt();
        let found = source.build(size, cancel)?.triangles.len();
        if found == 0 {
            // Too thin for this grid; keep the first estimate.
            break;
        }
        area = found as f64 * size * size / 3.0;
    }
    source.build((3.0 * area / faces as f64).sqrt(), cancel)
}

/// The surface with its openings closed.
struct Source {
    positions: Vec<Vec3>,
    mask: Vec<f32>,
    triangles: Vec<[u32; 3]>,
    area: f64,
    low: DVec3,
    size: DVec3,
}

/// A cut of a grid line.
#[derive(Debug, Clone, Copy)]
struct Cut {
    line: u64,
    /// The grid point before the cut and the way from there to the next.
    point: u32,
    rest: f32,
    /// Before `Lines::new`: 1 where the line enters, -1 where it leaves. Afterward
    /// how many times the line is inside behind the cut.
    depth: i32,
    mask: f32,
}

/// All cuts of the grid lines along one axis.
struct Lines {
    cuts: Vec<Cut>,
    /// The lines with cuts and where theirs start.
    index: Vec<(u64, u32)>,
}

fn pack(u: u32, v: u32) -> u64 {
    u64::from(u) << BITS | u64::from(v)
}

fn key(point: [u32; 3]) -> u64 {
    u64::from(point[0]) << (2 * BITS) | pack(point[1], point[2])
}

fn unpack(key: u64) -> [u32; 3] {
    let part = |shift: u32| (key >> shift) as u32 & ((1 << BITS) - 1);
    [part(2 * BITS), part(BITS), part(0)]
}

impl Lines {
    fn new(mut cuts: Vec<Cut>) -> Self {
        cuts.par_sort_unstable_by(|a, b| {
            let place = |cut: &Cut| (cut.line, cut.point);
            place(a)
                .cmp(&place(b))
                .then(a.rest.total_cmp(&b.rest))
                .then(b.depth.cmp(&a.depth))
        });
        let mut index: Vec<(u64, u32)> = Vec::new();
        let mut depth = 0;
        for (i, cut) in cuts.iter_mut().enumerate() {
            if index.last().is_none_or(|(line, _)| *line != cut.line) {
                index.push((cut.line, i as u32));
                depth = 0;
            }
            depth += cut.depth;
            cut.depth = depth;
        }
        Self { cuts, index }
    }

    fn line(&self, line: u64) -> &[Cut] {
        let Ok(at) = self.index.binary_search_by_key(&line, |(line, _)| *line) else {
            return &[];
        };
        let end = self.index.get(at + 1).map(|(_, start)| *start as usize);
        &self.cuts[self.index[at].1 as usize..end.unwrap_or(self.cuts.len())]
    }
}

struct Grid {
    lines: [Lines; 3],
    /// Points added to the inside, where the surface would touch itself in an edge
    /// or a point.
    filled: HashSet<u64>,
}

impl Grid {
    fn is_inside(&self, point: [u32; 3]) -> bool {
        let line = self.lines[0].line(pack(point[1], point[2]));
        let before = line.partition_point(|cut| cut.point < point[0]);
        before > 0 && line[before - 1].depth != 0
            || !self.filled.is_empty() && self.filled.contains(&key(point))
    }

    /// Which corners of the cell at a point are inside, as bits x + 2y + 4z.
    fn corners(&self, [x, y, z]: [u32; 3]) -> u8 {
        (0..8).fold(0, |bits, i| {
            let corner = [x + (i & 1), y + (i >> 1 & 1), z + (i >> 2)];
            bits | u8::from(self.is_inside(corner)) << i
        })
    }

    /// Grid edges with one end inside, as point key and axis, given all points that
    /// can be such an end.
    fn borders(&self, points: &[u64]) -> Vec<(u64, u8)> {
        let mut edges: Vec<(u64, u8)> = points
            .par_iter()
            .flat_map_iter(|&at| {
                let point = unpack(at);
                let inside = self.is_inside(point);
                (0..6u8).filter_map(move |side| {
                    let axis = side / 2;
                    let mut other = point;
                    if side % 2 == 0 {
                        other[axis as usize] += 1;
                    } else {
                        other[axis as usize] -= 1;
                    }
                    let low = if side % 2 == 0 { at } else { key(other) };
                    (self.is_inside(other) != inside).then_some((low, axis))
                })
            })
            .collect();
        edges.par_sort_unstable();
        edges.dedup();
        edges
    }

    /// Fill points until the inside has a proper surface everywhere: no two cells
    /// of it touch in only an edge or a corner. Returns the filled points.
    fn repair(&mut self, borders: &[(u64, u8)]) -> Vec<u64> {
        let around = |point: [u32; 3]| {
            (0..8u32).map(move |i| {
                let [x, y, z] = point;
                key([x - (i & 1), y - (i >> 1 & 1), z - (i >> 2)])
            })
        };
        let mut cells: Vec<u64> = borders
            .par_iter()
            .flat_map_iter(|&(point, _)| around(unpack(point)))
            .collect();
        cells.par_sort_unstable();
        cells.dedup();
        let mut added = Vec::new();
        while !cells.is_empty() {
            let grid = &*self;
            let mut fill: Vec<u64> = cells
                .par_iter()
                .filter_map(|&cell| {
                    let [x, y, z] = unpack(cell);
                    let i = u32::from(touching_corner(grid.corners([x, y, z]))?);
                    Some(key([x + (i & 1), y + (i >> 1 & 1), z + (i >> 2)]))
                })
                .collect();
            fill.sort_unstable();
            fill.dedup();
            cells = fill
                .iter()
                .flat_map(|&point| around(unpack(point)))
                .collect();
            cells.sort_unstable();
            cells.dedup();
            self.filled.extend(&fill);
            added.extend(fill);
        }
        added
    }
}

/// An outside corner to fill if the inside corners of a cell touch only across the
/// diagonal of a side or of the cell, or the outside corners do.
fn touching_corner(inside: u8) -> Option<u8> {
    const SIDES: [[u8; 4]; 6] = [
        [0, 1, 3, 2],
        [4, 5, 7, 6],
        [0, 1, 5, 4],
        [2, 3, 7, 6],
        [0, 2, 6, 4],
        [1, 3, 7, 5],
    ];
    let is = |corner: u8| inside >> corner & 1 == 1;
    for [a, b, c, d] in SIDES {
        if is(a) == is(c) && is(b) == is(d) && is(a) != is(b) {
            return Some(if is(a) { b } else { a });
        }
    }
    for corner in 0..4u8 {
        let pair = 1 << corner | 1 << (7 - corner);
        if inside == pair {
            return Some(if corner == 0 { 1 } else { 0 });
        }
        if inside == !pair {
            return Some(corner);
        }
    }
    None
}

impl Source {
    fn new(surface: SurfaceMesh) -> Result<Self, OperationError> {
        let mesh = surface.connected()?;
        let area = mesh
            .triangles
            .par_iter()
            .map(|t| {
                let [a, b, c] = t.map(|v| mesh.positions[v as usize].as_dvec3());
                (b - a).cross(c - a).length() * 0.5
            })
            .sum();
        let low = mesh.positions.iter().copied().reduce(Vec3::min);
        let high = mesh.positions.iter().copied().reduce(Vec3::max);
        let (low, high) = (low.unwrap_or_default(), high.unwrap_or_default());
        let caps = caps(&mesh);
        let mut source = Self {
            positions: mesh.positions,
            mask: mesh.mask,
            triangles: mesh.triangles,
            area,
            low: low.as_dvec3(),
            size: (high - low).as_dvec3(),
        };
        for border in caps {
            let center = source.positions.len() as u32;
            let mean = |of: &dyn Fn(u32) -> Vec3| {
                border.iter().map(|&(v, _)| of(v)).sum::<Vec3>() / border.len() as f32
            };
            let middle = mean(&|v| source.positions[v as usize]);
            source.positions.push(middle);
            if !source.mask.is_empty() {
                source.mask.push(0.0);
            }
            let closing = border.iter().map(|&(a, b)| [b, a, center]);
            source.triangles.extend(closing);
        }
        Ok(source)
    }

    /// Cut the grid lines along an axis.
    fn cut(&self, axis: usize, origin: DVec3, scale: f64) -> Lines {
        let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
        let place = |vertex: u32| {
            let p = (self.positions[vertex as usize].as_dvec3() - origin) * scale;
            [p[u], p[v], p[axis]]
        };
        let cuts = self.triangles.par_iter().flat_map_iter(|corners| {
            let at = corners.map(place);
            let range = |i: usize| {
                let values = at.map(|p| p[i]);
                let low = values.iter().copied().fold(f64::INFINITY, f64::min);
                let high = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
                low.ceil() as i64..high.floor() as i64 + 1
            };
            let (across, along) = (range(0), range(1));
            across
                .flat_map(move |i| along.clone().map(move |j| (i, j)))
                .filter_map(move |(i, j)| {
                    let sides = [0, 1, 2].map(|c| {
                        let d = (c + 1) % 3;
                        side(
                            (corners[c], at[c]),
                            (corners[d], at[d]),
                            [i as f64, j as f64],
                        )
                    });
                    let left = sides[0].1;
                    if sides.iter().any(|side| side.1 != left) {
                        return None;
                    }
                    // Each corner weighs as much as the area opposite to it.
                    let weights = [sides[1].0, sides[2].0, sides[0].0].map(f64::abs);
                    let total = weights.iter().sum::<f64>();
                    if total == 0.0 {
                        return None;
                    }
                    let height = (0..3).map(|c| weights[c] * at[c][2]).sum::<f64>() / total;
                    let mask = (0..3)
                        .map(|c| {
                            let mask = self.mask.get(corners[c] as usize).copied();
                            weights[c] * f64::from(mask.unwrap_or(0.0))
                        })
                        .sum::<f64>();
                    let point = height.floor();
                    Some(Cut {
                        line: match axis {
                            // Lines are named by their other coordinates in order.
                            1 => pack(j as u32, i as u32),
                            _ => pack(i as u32, j as u32),
                        },
                        point: point as u32,
                        rest: (height - point) as f32,
                        // The line enters where the surface faces against it.
                        depth: if left { -1 } else { 1 },
                        mask: (mask / total) as f32,
                    })
                })
        });
        Lines::new(cuts.collect())
    }

    /// The surface on a grid of a given size.
    fn build(&self, size: f64, cancel: &Cancel) -> Result<SurfaceMesh, OperationError> {
        let scale = 1.0 / size;
        let limit = f64::from(1u32 << BITS) - 2.0 * MARGIN;
        if !(scale.is_finite() && (self.size * scale).max_element() < limit) {
            return Err(OperationError::TooLarge);
        }
        // Odd offsets keep flat sides between the grid points.
        let shift = DVec3::new(0.387_426, 0.418_733, 0.361_594);
        let origin = self.low - (shift + MARGIN) * size;
        cancel.check()?;
        let mut grid = Grid {
            lines: [0, 1, 2].map(|axis| self.cut(axis, origin, scale)),
            filled: HashSet::new(),
        };
        cancel.check()?;
        let mut points: Vec<u64> = Vec::new();
        for (axis, lines) in grid.lines.iter().enumerate() {
            points.par_extend(lines.cuts.par_iter().flat_map_iter(|cut| {
                [0, 1].map(|step| key(on_line(axis, cut.line, cut.point + step)))
            }));
        }
        points.par_sort_unstable();
        points.dedup();
        cancel.check()?;
        let mut borders = grid.borders(&points);
        let filled = grid.repair(&borders);
        if !filled.is_empty() {
            points.extend(filled);
            points.par_sort_unstable();
            points.dedup();
            borders = grid.borders(&points);
        }
        if borders.is_empty() {
            return Ok(SurfaceMesh::default());
        }
        if borders.len() * 2 > MOST_FACES {
            return Err(OperationError::TooLarge);
        }

        // Where the surface crosses each edge, and its mask there.
        cancel.check()?;
        let crossings: Vec<(f32, f32)> = borders
            .par_iter()
            .map(|&(point, axis)| {
                let point = unpack(point);
                let (line, at) = line_of(axis as usize, point);
                let cuts = grid.lines[axis as usize].line(line);
                let first = cuts.partition_point(|cut| cut.point < at);
                let here = cuts[first..].iter().take_while(|cut| cut.point == at);
                let (mut rest, mut mask, mut count) = (0.0, 0.0, 0.0);
                for cut in here {
                    rest += cut.rest;
                    mask += cut.mask;
                    count += 1.0;
                }
                match count > 0.0 {
                    true => (rest / count, mask / count),
                    false => (0.5, 0.0),
                }
            })
            .collect();
        // Four cells meet at each edge, counterclockwise seen from its end.
        cancel.check()?;
        let mut corners: Vec<(u64, u32)> = borders
            .par_iter()
            .enumerate()
            .flat_map_iter(|(edge, &(point, axis))| {
                let (u, v) = ((axis as usize + 1) % 3, (axis as usize + 2) % 3);
                [(0, 0), (1, 0), (1, 1), (0, 1)]
                    .into_iter()
                    .enumerate()
                    .map(move |(slot, (back_u, back_v))| {
                        let mut cell = unpack(point);
                        cell[u] -= back_u;
                        cell[v] -= back_v;
                        (key(cell), (edge * 4 + slot) as u32)
                    })
            })
            .collect();
        corners.par_sort_unstable();
        let mut quads = vec![[0u32; 4]; borders.len()];
        cancel.check()?;
        let mut positions: Vec<Vec3> = Vec::with_capacity(borders.len());
        let mut mask: Vec<f32> = Vec::new();
        let masked = !self.mask.is_empty();
        for around in corners.chunk_by(|a, b| a.0 == b.0) {
            let cell = unpack(around[0].0).map(|x| x as f32);
            let cell = Vec3::from_array(cell);
            let (mut sum, mut protection) = (Vec3::ZERO, 0.0);
            for &(_, corner) in around {
                let edge = corner as usize / 4;
                let (rest, mask) = crossings[edge];
                let (point, axis) = borders[edge];
                let mut at = Vec3::from_array(unpack(point).map(|x| x as f32)) - cell;
                at[axis as usize] += rest;
                sum += at;
                protection += mask;
                quads[edge][corner as usize % 4] = positions.len() as u32;
            }
            let count = around.len() as f32;
            // Vertices of different cells never meet.
            let inner = (sum / count).clamp(Vec3::splat(0.05), Vec3::splat(0.95));
            positions.push(cell + inner);
            if masked {
                mask.push(protection / count);
            }
        }
        for (quad, &(point, _)) in quads.iter_mut().zip(&borders) {
            if !grid.is_inside(unpack(point)) {
                quad.reverse();
            }
        }
        let on_surface: Vec<Vec3> = borders
            .iter()
            .zip(&crossings)
            .map(|(&(point, axis), (rest, _))| {
                let mut at = Vec3::from_array(unpack(point).map(|x| x as f32));
                at[axis as usize] += rest;
                at
            })
            .collect();
        cancel.check()?;
        relax(&mut positions, &quads, &on_surface);
        let triangles = quads
            .par_iter()
            .flat_map_iter(|&[a, b, c, d]| {
                let at = |v: u32| positions[v as usize];
                match at(a).distance_squared(at(c)) <= at(b).distance_squared(at(d)) {
                    true => [[a, b, c], [a, c, d]],
                    false => [[a, b, d], [b, c, d]],
                }
            })
            .collect();
        let normals = vec![Vec3::Y; positions.len()];
        cancel.check()?;
        let place = |p: Vec3| (origin + p.as_dvec3() * size).as_vec3();
        let mut surface = SurfaceMesh {
            positions: positions.into_par_iter().map(place).collect(),
            normals,
            mask,
            triangles,
            ..Default::default()
        };
        surface.refresh_normals();
        Ok(surface)
    }
}

/// Twice the signed area between an edge and a point, and whether the point lies to
/// the left. Both triangles at an edge get the same answer, so a line never slips
/// through between them.
fn side(a: (u32, [f64; 3]), b: (u32, [f64; 3]), [x, y]: [f64; 2]) -> (f64, bool) {
    let flip = a.0 > b.0;
    let ((_, a), (_, b)) = if flip { (b, a) } else { (a, b) };
    let area = (b[0] - a[0]) * (y - a[1]) - (b[1] - a[1]) * (x - a[0]);
    (area, (area >= 0.0) != flip)
}

/// The grid point at a place on a line.
fn on_line(axis: usize, line: u64, at: u32) -> [u32; 3] {
    let (first, second) = ((line >> BITS) as u32, line as u32 & ((1 << BITS) - 1));
    match axis {
        0 => [at, first, second],
        1 => [first, at, second],
        _ => [first, second, at],
    }
}

/// The line along an axis through a point, and the place on it.
fn line_of(axis: usize, [x, y, z]: [u32; 3]) -> (u64, u32) {
    match axis {
        0 => (pack(y, z), x),
        1 => (pack(x, z), y),
        _ => (pack(x, y), z),
    }
}

/// The edges around each opening of a surface.
pub(super) fn caps(mesh: &TriMesh) -> Vec<Vec<(u32, u32)>> {
    let mut visited = vec![false; mesh.triangles.len() * 3];
    let mut caps = Vec::new();
    for start in 0..visited.len() as u32 {
        if visited[start as usize] || mesh.twin(start).is_some() {
            continue;
        }
        let mut border = Vec::new();
        let mut edge = start;
        while !visited[edge as usize] {
            visited[edge as usize] = true;
            border.push((mesh.origin(edge), mesh.dest(edge)));
            // Turn around the end until the next open edge.
            edge = next(edge);
            while let Some(twin) = mesh.twin(edge) {
                edge = next(twin);
            }
        }
        caps.push(border);
    }
    caps
}

/// Move vertices toward the middle of their neighbors along the surface, and across
/// it until the quads meet the points where the original surface was cut. The middle
/// of a cell is a little off the surface by a different amount in every cell, which
/// would show as a fine grain.
fn relax(positions: &mut [Vec3], quads: &[[u32; 4]], on_surface: &[Vec3]) {
    for _ in 0..RELAX_PASSES {
        let mut around = vec![(Vec3::ZERO, Vec3::ZERO, 0.0f32, 0.0f32); positions.len()];
        for (quad, cut) in quads.iter().zip(on_surface) {
            let at = quad.map(|v| positions[v as usize]);
            let normal = (at[2] - at[0]).cross(at[3] - at[1]);
            let middle = (at[0] + at[1] + at[2] + at[3]) * 0.25;
            let height = (*cut - middle).dot(normal.normalize_or_zero());
            for i in 0..4 {
                let (sum, normals, heights, count) = &mut around[quad[i] as usize];
                *sum += at[(i + 1) % 4];
                *normals += normal;
                *heights += height;
                *count += 1.0;
            }
        }
        for (position, (sum, normal, heights, count)) in positions.iter_mut().zip(around) {
            let (Some(normal), true) = (normal.try_normalize(), count > 0.0) else {
                continue;
            };
            let offset = sum / count - *position;
            *position += (offset - normal * offset.dot(normal)) * 0.5
                + normal * (heights / count).clamp(-0.25, 0.25);
        }
    }
}
