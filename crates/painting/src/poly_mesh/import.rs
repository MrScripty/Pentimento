//! Polygons from the triangles of a render mesh.
//!
//! Vertices that lie at the same place become one. Triangles that together form a
//! flat outline without anything inside become one face, and other flat triangles
//! become quads in pairs, so a box has six faces and a grid its squares.

use super::links::{Links, Topology};
use super::{Builder, Corner, PolyMesh, Refusal, area_normal};
use crate::surface_mesh::weld;
use crate::threads;
use glam::{DVec2, DVec3, Vec2, Vec3};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};

/// Attributes of a triangle list. `normals` and `uvs` may be empty.
#[derive(Clone, Copy)]
pub struct Triangles<'a> {
    pub positions: &'a [[f32; 3]],
    pub normals: &'a [[f32; 3]],
    pub uvs: &'a [[f32; 2]],
    pub indices: &'a [u32],
}

/// Normals that differ by more at the two sides of an edge show a crease.
const SAME_NORMAL: f32 = 2.0e-3;

/// Build polygons from triangles, or say why that is not possible.
pub fn polygons(input: Triangles) -> Result<PolyMesh, Refusal> {
    const MALFORMED: Refusal = Refusal::new("The triangles of this object are damaged.");
    let count = input.positions.len();
    let sizes = [input.normals.len(), input.uvs.len()];
    if input.indices.is_empty()
        || !input.indices.len().is_multiple_of(3)
        || input.indices.iter().any(|i| *i as usize >= count)
        || sizes.iter().any(|n| *n != 0 && *n != count)
        || input.positions.iter().flatten().any(|v| !v.is_finite())
        || input.uvs.iter().flatten().any(|v| !v.is_finite())
    {
        return Err(MALFORMED);
    }
    let (positions, place) = weld(input.positions);
    let mapped = !input.uvs.is_empty();
    // Render vertices of the triangles that did not collapse.
    let corners: Vec<[u32; 3]> = input
        .indices
        .as_chunks::<3>()
        .0
        .iter()
        .copied()
        .filter(|t| {
            let [a, b, c] = t.map(|i| place[i as usize]);
            a != b && b != c && c != a
        })
        .collect();
    let mut builder = Builder::new(corners.len());
    for triangle in &corners {
        let corner = |i: u32| Corner {
            vertex: place[i as usize],
            uv: (input.uvs.get(i as usize)).map_or(Vec2::ZERO, |uv| Vec2::from(*uv)),
            hard: false,
        };
        builder.face(&triangle.map(corner), true);
        if builder.is_full() {
            break;
        }
    }
    let mesh = builder.checked(&positions, mapped)?;
    let links = Links::new(&mesh);
    let soup = Soup::new(Topology::new(&mesh, &links), input.normals, &corners);
    soup.join().checked(&mesh.positions(), mapped)
}

/// A value for each number below `count`, worked out by several threads.
fn each<T: Send>(count: usize, work: impl Fn(u32) -> T + Sync) -> Vec<T> {
    const SHARE: usize = 1 << 16;
    let jobs = count.div_ceil(SHARE);
    let parts = threads::in_order(threads::for_work(count, SHARE), jobs, |job| {
        let range = job * SHARE..((job + 1) * SHARE).min(count);
        range.map(|i| work(i as u32)).collect::<Vec<T>>()
    });
    let mut all = Vec::with_capacity(count);
    all.extend(parts.into_iter().flatten());
    all
}

/// The faces found so far, in the order in which they were found.
#[derive(Default)]
struct Found {
    /// The first triangle of each face, its corners as a range, and whether it is smooth.
    faces: Vec<(u32, u32, u32, bool)>,
    corners: Vec<Corner>,
}

impl Found {
    fn face(&mut self, first: u32, corners: impl Iterator<Item = Corner>, smooth: bool) {
        let start = self.corners.len() as u32;
        self.corners.extend(corners);
        self.faces
            .push((first, start, self.corners.len() as u32, smooth));
    }
}

/// Triangles with what is known about their edges.
struct Soup<'a> {
    topology: Topology<'a>,
    /// Unit normals.
    normals: Vec<DVec3>,
    /// How far normals of flat triangles may differ because positions are rounded.
    tolerance: Vec<f64>,
    hard: Vec<bool>,
    flat_shaded: Vec<bool>,
    /// The edge after a corner shows nothing: no bend, crease or seam.
    hidden: Vec<bool>,
    /// Triangles that are part of a pair. Threads never ask for the same one.
    paired: Vec<AtomicBool>,
}

impl<'a> Soup<'a> {
    fn new(topology: Topology<'a>, shown: &[[f32; 3]], corners: &[[u32; 3]]) -> Self {
        let mesh = topology.mesh;
        let (low, high) = mesh.bounds();
        let extent = low.abs().max(high.abs()).max_element() as f64;
        let faces = mesh.face_count() as u32;
        let (normals, tolerance) = each(faces as usize, |face| {
            let [a, b, c] = [0, 1, 2].map(|i| {
                let corner = mesh.face_range(face).start + i;
                topology.point(corner).as_dvec3()
            });
            let area = (b - a).cross(c - a);
            let longest = (b - a).length().max((c - b).length()).max((a - c).length());
            let height = area.length() / longest.max(1.0e-300);
            let tolerance = extent * 6.0e-7 / height.max(1.0e-300);
            (area.normalize_or_zero(), tolerance.clamp(1.0e-4, 2.0e-3))
        })
        .into_iter()
        .unzip::<DVec3, f64, Vec<_>, Vec<_>>();
        let shown = |corner: u32| {
            let face = topology.face_of(corner);
            let own = corner - mesh.face_range(face).start;
            let normal = shown.get(corners[face as usize][own as usize] as usize)?;
            Vec3::from(*normal).try_normalize()
        };
        let hard = each(topology.edge_count(), |edge| {
            let &[a, b] = topology.edge_corners(edge) else {
                return false;
            };
            let differ = |a: u32, b: u32| match (shown(a), shown(b)) {
                (Some(a), Some(b)) => a.distance(b) > SAME_NORMAL,
                _ => false,
            };
            differ(a, topology.next(b)) || differ(topology.next(a), b)
        });
        let flat_shaded = each(faces as usize, |face| {
            let normal = normals[face as usize].as_vec3();
            mesh.face_range(face)
                .all(|c| shown(c).is_some_and(|n| n.distance(normal) < SAME_NORMAL))
        });
        let mut soup = Self {
            topology,
            normals,
            tolerance,
            hard,
            flat_shaded,
            hidden: Vec::new(),
            paired: (0..faces).map(|_| AtomicBool::new(false)).collect(),
        };
        soup.hidden = each(mesh.corner_slots(), |corner| soup.is_hidden(corner));
        soup
    }

    fn is_flat_between(&self, a: u32, b: u32) -> bool {
        let limit = self.tolerance[a as usize].max(self.tolerance[b as usize]);
        self.normals[a as usize].distance(self.normals[b as usize]) <= limit
            && self.normals[a as usize] != DVec3::ZERO
    }

    fn is_hidden(&self, corner: u32) -> bool {
        let topology = self.topology;
        // Some numbers belong to no corner.
        let twin = topology.is_used(corner).then(|| topology.twin(corner));
        let Some(twin) = twin.flatten() else {
            return false;
        };
        let same_uv = |a: u32, b: u32| {
            let [a, b] = [a, b].map(|corner| topology.corner(corner).uv);
            a.distance_squared(b) <= 1.0e-12
        };
        !self.hard[topology.edge_of(corner) as usize]
            && self.is_flat_between(topology.face_of(corner), topology.face_of(twin))
            && same_uv(corner, topology.next(twin))
            && same_uv(topology.next(corner), twin)
    }

    /// The corner across an edge that shows nothing.
    fn beyond(&self, corner: u32) -> Option<u32> {
        let twin = self.hidden[corner as usize].then(|| self.topology.twin(corner));
        twin.flatten()
    }

    fn join(&self) -> Builder {
        /// Triangles of the regions that a thread works on at a time.
        const SHARE: usize = 1 << 16;
        let faces = self.topology.mesh.face_count();
        let mut region = vec![u32::MAX; faces];
        // The triangles of all regions, one region after the other, and where a thread
        // begins.
        let mut members: Vec<u32> = Vec::with_capacity(faces);
        let mut shares = vec![0];
        for seed in 0..faces as u32 {
            if region[seed as usize] != u32::MAX {
                continue;
            }
            let mut next = members.len();
            if next >= shares.last().expect("the first share") + SHARE {
                shares.push(next);
            }
            members.push(seed);
            region[seed as usize] = seed;
            while let Some(&face) = members.get(next) {
                next += 1;
                for corner in self.topology.mesh.face_range(face) {
                    let Some(twin) = self.beyond(corner) else {
                        continue;
                    };
                    let other = self.topology.face_of(twin);
                    // Compared with the first, so a gentle curve does not go on.
                    if region[other as usize] == u32::MAX && self.is_flat_between(seed, other) {
                        region[other as usize] = seed;
                        members.push(other);
                    }
                }
            }
        }
        shares.push(faces);
        let threads = threads::for_work(faces, SHARE);
        let parts = threads::in_order(threads, shares.len() - 1, |share| {
            let mut out = Found::default();
            let members = &members[shares[share]..shares[share + 1]];
            let of = |face: &u32| region[*face as usize];
            for members in members.chunk_by(|a, b| of(a) == of(b)) {
                if !self.outline(members, &region, &mut out) {
                    self.pair(members, &region, &mut out);
                }
            }
            // Faces stay near the triangles they came from, which keeps them together
            // in memory.
            out.faces.sort_unstable_by_key(|(first, ..)| *first);
            out
        });
        let mut faces: Vec<(u32, u32, u32)> = Vec::new();
        for (part, found) in parts.iter().enumerate() {
            let all = found.faces.iter().enumerate();
            faces.extend(all.map(|(i, (first, ..))| (*first, part as u32, i as u32)));
        }
        // The parts are sorted already, which this makes use of.
        faces.sort();
        let mut builder = Builder::new(faces.len());
        for (_, part, i) in faces {
            let Found { faces, corners } = &parts[part as usize];
            let (_, start, end, smooth) = faces[i as usize];
            builder.face(&corners[start as usize..end as usize], smooth);
        }
        builder
    }

    fn smooth(&self, face: u32) -> bool {
        !self.flat_shaded[face as usize]
    }

    fn corner_out(&self, corner: u32) -> Corner {
        Corner {
            hard: self.hard[self.topology.edge_of(corner) as usize],
            ..*self.topology.corner(corner)
        }
    }

    /// One face for a region, if its vertices are the corners of a single outline. Says
    /// whether that is so.
    fn outline(&self, members: &[u32], region: &[u32], out: &mut Found) -> bool {
        let Some(corners) = self.corners_around(members, region) else {
            return false;
        };
        let smooth = members.iter().any(|f| self.smooth(*f));
        let corners = corners.iter().map(|c| self.corner_out(*c));
        out.face(members[0], corners, smooth);
        true
    }

    fn corners_around(&self, members: &[u32], region: &[u32]) -> Option<Vec<u32>> {
        let topology = self.topology;
        if members.len() < 3 {
            return None;
        }
        let own = region[members[0] as usize];
        let mut next: HashMap<u32, u32> = HashMap::with_capacity(members.len() + 2);
        for &face in members {
            for corner in topology.mesh.face_range(face) {
                let inner = self
                    .beyond(corner)
                    .is_some_and(|twin| region[topology.face_of(twin) as usize] == own);
                if !inner && next.insert(topology.vertex(corner), corner).is_some() {
                    return None;
                }
            }
        }
        // Without a vertex inside, n corners need n - 2 triangles.
        if next.len() != members.len() + 2 {
            return None;
        }
        let first = topology.mesh.face_range(members[0]);
        let start = first
            .clone()
            .find(|c| next.get(&topology.vertex(*c)) == Some(c))?;
        let mut corners = Vec::with_capacity(next.len());
        let mut at = start;
        loop {
            corners.push(at);
            at = *next.get(&topology.vertex(topology.next(at)))?;
            if at == start {
                break;
            }
            if corners.len() > next.len() {
                return None;
            }
        }
        if corners.len() != next.len() {
            return None;
        }
        let points: Vec<Vec3> = corners.iter().map(|c| topology.point(*c)).collect();
        let straight = (0..points.len()).any(|i| is_straight(&points, i));
        if straight || !self.is_evenly_mapped(members, &corners, &points) {
            return None;
        }
        Some(corners)
    }

    /// Texture coordinates change evenly over the outline, so it does not matter
    /// which triangles draw it.
    fn is_evenly_mapped(&self, members: &[u32], corners: &[u32], points: &[Vec3]) -> bool {
        if !self.topology.mesh.has_uvs() {
            return true;
        }
        let flat = super::triangulate::flatten(points);
        let place: HashMap<u32, DVec2> = corners
            .iter()
            .zip(&flat)
            .map(|(c, p)| (self.topology.vertex(*c), *p))
            .collect();
        // The map of the largest triangle must hold for all corners.
        let size = |face: u32| self.topology.mesh.area_normal(face).length_squared();
        let largest = *members
            .iter()
            .max_by(|a, b| size(**a).total_cmp(&size(**b)))
            .expect("a member");
        let range = self.topology.mesh.face_range(largest);
        let known = [0, 1, 2].map(|i| {
            let corner = range.start + i;
            let vertex = self.topology.vertex(corner);
            (place[&vertex], self.topology.corner(corner).uv.as_dvec2())
        });
        let area = (known[1].0 - known[0].0).perp_dot(known[2].0 - known[0].0);
        if area == 0.0 {
            return false;
        }
        corners.iter().zip(&flat).all(|(corner, p)| {
            let v = (*p - known[0].0).perp_dot(known[2].0 - known[0].0) / area;
            let w = (known[1].0 - known[0].0).perp_dot(*p - known[0].0) / area;
            let uv = known[0].1 * (1.0 - v - w) + known[1].1 * v + known[2].1 * w;
            uv.distance(self.topology.corner(*corner).uv.as_dvec2()) < 1.0e-4
        })
    }

    /// Join the triangles of a region in pairs, the most rectangular ones first.
    fn pair(&self, members: &[u32], region: &[u32], out: &mut Found) {
        let topology = self.topology;
        let own = region[members[0] as usize];
        let mut choices: Vec<(f64, u32, u32)> = Vec::new();
        for &face in members.iter() {
            for corner in topology.mesh.face_range(face) {
                let Some(twin) = self.beyond(corner).filter(|t| *t > corner) else {
                    continue;
                };
                if region[topology.face_of(twin) as usize] != own {
                    continue;
                }
                let points = self.around(corner, twin).map(|c| topology.point(c));
                if let Some(skew) = skew(&points) {
                    choices.push((skew, corner, twin));
                }
            }
        }
        // Equally good choices keep the pairs that were written one after the other.
        choices.sort_unstable_by(|a, b| {
            let near =
                |(_, a, b): &(f64, u32, u32)| (topology.face_of(*b) - topology.face_of(*a), *a);
            let rough = |skew: f64| (skew * 1.0e3).round();
            rough(a.0)
                .total_cmp(&rough(b.0))
                .then_with(|| near(a).cmp(&near(b)))
        });
        let is_paired = |face: u32| self.paired[face as usize].load(Ordering::Relaxed);
        for (_, corner, twin) in choices {
            let (a, b) = (topology.face_of(corner), topology.face_of(twin));
            if is_paired(a) || is_paired(b) {
                continue;
            }
            for face in [a, b] {
                self.paired[face as usize].store(true, Ordering::Relaxed);
            }
            let corners = self.around(corner, twin);
            let corners = corners.iter().map(|c| self.corner_out(*c));
            out.face(a.min(b), corners, self.smooth(a) || self.smooth(b));
        }
        for &face in members.iter().filter(|face| !is_paired(**face)) {
            let corners = topology.mesh.face_range(face);
            let corners = corners.map(|c| self.corner_out(c));
            out.face(face, corners, self.smooth(face));
        }
    }

    /// Corners of the quad made of the two triangles at an edge.
    fn around(&self, corner: u32, twin: u32) -> [u32; 4] {
        let next = |c: u32| self.topology.next(c);
        [
            next(corner),
            next(next(corner)),
            next(twin),
            next(next(twin)),
        ]
    }
}

/// Whether an outline goes straight on at a corner, or turns back.
fn is_straight(points: &[Vec3], i: usize) -> bool {
    let n = points.len();
    let to = (points[(i + 1) % n] - points[i]).normalize_or_zero();
    let from = (points[i] - points[(i + n - 1) % n]).normalize_or_zero();
    to.cross(from).length() < 5.0e-3
}

/// How far the angles of a quad are from right ones, or `None` if it is not convex.
fn skew(points: &[Vec3; 4]) -> Option<f64> {
    let normal = area_normal(points.iter().copied())
        .as_dvec3()
        .try_normalize()?;
    let mut worst = 0.0f64;
    for i in 0..4 {
        let to = (points[(i + 1) % 4] - points[i])
            .as_dvec3()
            .try_normalize()?;
        let from = (points[(i + 3) % 4] - points[i])
            .as_dvec3()
            .try_normalize()?;
        if to.cross(from).dot(normal) < 0.05 {
            return None;
        }
        worst = worst.max(to.dot(from).abs());
    }
    Some(worst)
}
