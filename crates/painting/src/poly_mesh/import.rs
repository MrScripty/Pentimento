//! Polygons from the triangles of a render mesh.
//!
//! Vertices that lie at the same place become one. Triangles that together form a
//! flat outline without anything inside become one face, and other flat triangles
//! become quads in pairs, so a box has six faces and a grid its squares.

use super::links::Owned;
use super::{Builder, Corner, MAX_CORNERS, PolyMesh, Refusal, TOO_MANY_CORNERS, area_normal};
use crate::threads;
use crate::weld::weld;
use glam::{DVec2, DVec3, Vec2, Vec3};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};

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
    let numbers = input.indices;
    if numbers.is_empty()
        || !numbers.len().is_multiple_of(3)
        || !threads::all(numbers.len(), |i| (numbers[i as usize] as usize) < count)
        || sizes.iter().any(|n| *n != 0 && *n != count)
        || !threads::all(count, |i| {
            Vec3::from(input.positions[i as usize]).is_finite()
        })
        || !threads::all(input.uvs.len(), |i| {
            Vec2::from(input.uvs[i as usize]).is_finite()
        })
    {
        return Err(MALFORMED);
    }
    if numbers.len() > MAX_CORNERS {
        return Err(TOO_MANY_CORNERS);
    }
    let (points, place) = weld(input.positions);
    let soup = Soup::new(input, &points, &place);
    soup.join().checked(&points, !input.uvs.is_empty())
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

/// Triangles with what is known about their edges. Triangle `i` has the corners `3 i`
/// to `3 i + 2`, and the edge after a corner leads to the next one.
struct Soup<'a> {
    input: Triangles<'a>,
    points: &'a [Vec3],
    /// Render vertices of the triangles that did not collapse, and the points there.
    shown: Vec<[u32; 3]>,
    vertices: Vec<[u32; 3]>,
    /// The normal of each triangle, and how far normals of flat triangles may differ
    /// because positions are rounded. Plain numbers, whose memory starts out as zero
    /// without being written.
    planes: Vec<[f64; 4]>,
    flat_shaded: Vec<bool>,
    /// Whether the edge after a corner is a crease.
    hard: Vec<AtomicBool>,
    /// The corner on the other side of the edge after a corner, if that edge shows
    /// nothing: no bend, crease or seam. [`NONE`] otherwise.
    beyond: Vec<AtomicU32>,
    /// Triangles that are part of a pair. Threads never ask for the same one.
    paired: Vec<AtomicBool>,
}

const NONE: u32 = u32::MAX;
/// Triangles that are worth a thread.
const SHARE: usize = 1 << 15;

fn next(corner: u32) -> u32 {
    if corner % 3 == 2 {
        corner - 2
    } else {
        corner + 1
    }
}
fn face_of(corner: u32) -> u32 {
    corner / 3
}
fn corners_of(face: u32) -> [u32; 3] {
    [0, 1, 2].map(|i| 3 * face + i)
}

/// Triangles that hang together, by their lowest number. Threads join them at once.
struct Groups(Vec<AtomicU32>);

impl Groups {
    fn new(count: usize) -> Self {
        Self((0..count as u32).map(AtomicU32::new).collect())
    }
    fn lowest(&self, mut member: u32) -> u32 {
        loop {
            let parent = self.0[member as usize].load(Relaxed);
            if parent == member {
                return member;
            }
            // Shorten the way for whoever asks next.
            let above = self.0[parent as usize].load(Relaxed);
            let place = &self.0[member as usize];
            place.compare_exchange(parent, above, Relaxed, Relaxed).ok();
            member = above;
        }
    }
    fn join(&self, a: u32, b: u32) {
        loop {
            let (a, b) = (self.lowest(a), self.lowest(b));
            let (low, high) = (a.min(b), a.max(b));
            let place = &self.0[high as usize];
            if low == high || place.compare_exchange(high, low, Relaxed, Relaxed).is_ok() {
                return;
            }
        }
    }
}

impl<'a> Soup<'a> {
    fn new(input: Triangles<'a>, points: &'a [Vec3], place: &[u32]) -> Self {
        let triangles = input.indices.as_chunks::<3>().0;
        let shown = threads::parts(triangles.len(), SHARE, |range| {
            let own = triangles[range.start as usize..range.end as usize].iter();
            let whole = own.copied().filter(|t| {
                let [a, b, c] = t.map(|i| place[i as usize]);
                a != b && b != c && c != a
            });
            whole.collect::<Vec<_>>()
        })
        .concat();
        let count = shown.len();
        let vertices = threads::each(count, |face| {
            shown[face as usize].map(|i| place[i as usize])
        });
        let reach = threads::parts(count, SHARE, |range| {
            let corners = vertices[range.start as usize..range.end as usize].as_flattened();
            corners.iter().fold(0.0f32, |far, vertex| {
                far.max(points[*vertex as usize].abs().max_element())
            })
        });
        let extent = reach.into_iter().fold(0.0, f32::max) as f64;
        let planes = threads::each(count, |face| {
            let [a, b, c] = vertices[face as usize].map(|v| points[v as usize].as_dvec3());
            let area = (b - a).cross(c - a);
            let longest = (b - a).length().max((c - b).length()).max((a - c).length());
            let height = area.length() / longest.max(1.0e-300);
            let tolerance = extent * 6.0e-7 / height.max(1.0e-300);
            let normal = area.normalize_or_zero();
            normal.extend(tolerance.clamp(1.0e-4, 2.0e-3)).to_array()
        });
        let mut soup = Self {
            input,
            points,
            shown,
            vertices,
            planes,
            flat_shaded: Vec::new(),
            hard: (0..3 * count).map(|_| AtomicBool::new(false)).collect(),
            beyond: (0..3 * count).map(|_| AtomicU32::new(NONE)).collect(),
            paired: (0..count).map(|_| AtomicBool::new(false)).collect(),
        };
        soup.flat_shaded = threads::each(count, |face| {
            let normal = soup.plane(face).0.as_vec3();
            corners_of(face).into_iter().all(|c| {
                let shown = soup.shown_normal(c);
                shown.is_some_and(|n| n.distance(normal) < SAME_NORMAL)
            })
        });
        soup.look_at_edges();
        soup
    }

    /// Normal and tolerance of a triangle.
    fn plane(&self, face: u32) -> (DVec3, f64) {
        let [x, y, z, tolerance] = self.planes[face as usize];
        (DVec3::new(x, y, z), tolerance)
    }
    fn vertex(&self, corner: u32) -> u32 {
        self.vertices[face_of(corner) as usize][corner as usize % 3]
    }
    fn point(&self, corner: u32) -> Vec3 {
        self.points[self.vertex(corner) as usize]
    }
    fn render_vertex(&self, corner: u32) -> usize {
        self.shown[face_of(corner) as usize][corner as usize % 3] as usize
    }
    fn uv(&self, corner: u32) -> Vec2 {
        let uv = self.input.uvs.get(self.render_vertex(corner));
        uv.map_or(Vec2::ZERO, |uv| Vec2::from(*uv))
    }
    fn shown_normal(&self, corner: u32) -> Option<Vec3> {
        let normal = self.input.normals.get(self.render_vertex(corner))?;
        Vec3::from(*normal).try_normalize()
    }

    /// Find the creases and the edges that show nothing.
    fn look_at_edges(&self) {
        let threads = threads::for_work(self.vertices.len(), SHARE);
        let owners = super::links::parts(self.points.len(), threads);
        // Every edge belongs to its lower end.
        let by_low = Owned::new(3 * self.vertices.len(), |corner| {
            self.vertex(corner).min(self.vertex(next(corner)))
        });
        threads::in_order(threads, owners.len(), |part| {
            let (starts, corners) = by_low.of(owners[part].clone());
            let mut around: Vec<(u32, u32)> = Vec::new();
            for bounds in starts.windows(2) {
                let own = &corners[bounds[0] as usize..bounds[1] as usize];
                around.clear();
                around.extend(own.iter().map(|&corner| {
                    let high = self.vertex(corner).max(self.vertex(next(corner)));
                    (high, corner)
                }));
                around.sort_unstable();
                for edge in around.chunk_by(|a, b| a.0 == b.0) {
                    if let &[(_, a), (_, b)] = edge {
                        self.look_between(a, b);
                    }
                }
            }
        });
    }

    /// Look at the edge that only these two corners have.
    fn look_between(&self, a: u32, b: u32) {
        let differ = |a: u32, b: u32| match (self.shown_normal(a), self.shown_normal(b)) {
            (Some(a), Some(b)) => a.distance(b) > SAME_NORMAL,
            _ => false,
        };
        let same_uv = |a: u32, b: u32| self.uv(a).distance_squared(self.uv(b)) <= 1.0e-12;
        if differ(a, next(b)) || differ(next(a), b) {
            self.hard[a as usize].store(true, Relaxed);
            self.hard[b as usize].store(true, Relaxed);
        } else if self.vertex(a) != self.vertex(b)
            && self.is_flat_between(face_of(a), face_of(b))
            && same_uv(a, next(b))
            && same_uv(next(a), b)
        {
            self.beyond[a as usize].store(b, Relaxed);
            self.beyond[b as usize].store(a, Relaxed);
        }
    }

    fn is_flat_between(&self, a: u32, b: u32) -> bool {
        let [(a, reach_a), (b, reach_b)] = [a, b].map(|face| self.plane(face));
        a.distance(b) <= reach_a.max(reach_b) && a != DVec3::ZERO
    }

    /// The corner across an edge that shows nothing.
    fn beyond(&self, corner: u32) -> Option<u32> {
        let other = self.beyond[corner as usize].load(Relaxed);
        (other != NONE).then_some(other)
    }

    fn join(&self) -> Builder {
        let count = self.vertices.len();
        let region: Vec<AtomicU32> = (0..count).map(|_| AtomicU32::new(NONE)).collect();
        let members = self.regions(&region);
        let shares: Vec<&[u32]> = members
            .iter()
            .flat_map(|(members, starts)| {
                let ends = starts.iter().copied().skip(1).chain([members.len()]);
                let bounds = starts.iter().copied().zip(ends);
                bounds.map(move |(start, end)| &members[start..end])
            })
            .collect();
        let of = |face: &u32| region[*face as usize].load(Relaxed);
        let found = threads::in_order(threads::for_work(count, SHARE), shares.len(), |share| {
            let mut out = Found::default();
            for members in shares[share].chunk_by(|a, b| of(a) == of(b)) {
                if !self.outline(members, &of, &mut out) {
                    self.pair(members, &of, &mut out);
                }
            }
            out
        });
        // Faces stay near the triangles they came from, which keeps them together in
        // memory. For the first triangle of each: one more than the number of the share,
        // and the place there.
        let places: Vec<AtomicU64> = (0..count).map(|_| AtomicU64::new(0)).collect();
        threads::in_order(threads::for_work(count, SHARE), found.len(), |share| {
            for (i, (first, ..)) in found[share].faces.iter().enumerate() {
                let place = (share as u64 + 1) << 32 | i as u64;
                places[*first as usize].store(place, Relaxed);
            }
        });
        let parts = threads::parts(count, 2 * SHARE, |range| {
            let places = &places[range.start as usize..range.end as usize];
            let mut builder = Builder::new(places.len());
            for place in places.iter().map(|place| place.load(Relaxed)) {
                if place != 0 {
                    let Found { faces, corners } = &found[(place >> 32) as usize - 1];
                    let (_, start, end, smooth) = faces[place as u32 as usize];
                    builder.face(&corners[start as usize..end as usize], smooth);
                }
            }
            builder
        });
        Builder::joined(parts)
    }

    /// Flat regions: their triangles, one region after the other, and where shares of
    /// them for one thread begin. `region` gets the first triangle of the one that each
    /// belongs to.
    fn regions(&self, region: &[AtomicU32]) -> Vec<(Vec<u32>, Vec<usize>)> {
        let count = self.vertices.len();
        // Regions only grow over edges that show nothing. What such edges hold together
        // can be looked at by itself.
        let groups = Groups::new(count);
        threads::parts(count, SHARE, |range| {
            for corner in range.flat_map(corners_of) {
                if let Some(other) = self.beyond(corner).filter(|other| *other > corner) {
                    groups.join(face_of(corner), face_of(other));
                }
            }
        });
        let group = threads::each(count, |face| groups.lowest(face));
        drop(groups);
        let threads = threads::for_work(count, SHARE);
        let owners = super::links::parts(count, 3 * threads);
        let by_group = Owned::new(count, |face| group[face as usize]);
        threads::in_order(threads, owners.len(), |part| {
            let (starts, faces) = by_group.of(owners[part].clone());
            let mut members: Vec<u32> = Vec::with_capacity(faces.len());
            let mut shares = vec![0];
            for bounds in starts.windows(2) {
                for &seed in &faces[bounds[0] as usize..bounds[1] as usize] {
                    if region[seed as usize].load(Relaxed) != NONE {
                        continue;
                    }
                    let start = members.len();
                    if start >= shares.last().expect("the first share") + SHARE {
                        shares.push(start);
                    }
                    self.grow(seed, region, &mut members);
                }
            }
            (members, shares)
        })
    }

    /// Add the region of a triangle to `members`.
    fn grow(&self, seed: u32, region: &[AtomicU32], members: &mut Vec<u32>) {
        let mut next = members.len();
        members.push(seed);
        region[seed as usize].store(seed, Relaxed);
        while let Some(&face) = members.get(next) {
            next += 1;
            for other in corners_of(face).into_iter().filter_map(|c| self.beyond(c)) {
                let other = face_of(other);
                // Compared with the first, so a gentle curve does not go on.
                let is_free = region[other as usize].load(Relaxed) == NONE;
                if is_free && self.is_flat_between(seed, other) {
                    region[other as usize].store(seed, Relaxed);
                    members.push(other);
                }
            }
        }
    }

    fn smooth(&self, face: u32) -> bool {
        !self.flat_shaded[face as usize]
    }

    fn corner_out(&self, corner: u32) -> Corner {
        Corner {
            vertex: self.vertex(corner),
            uv: self.uv(corner),
            hard: self.hard[corner as usize].load(Relaxed),
        }
    }

    /// One face for a region, if its vertices are the corners of a single outline. Says
    /// whether that is so.
    fn outline(&self, members: &[u32], region: impl Fn(&u32) -> u32, out: &mut Found) -> bool {
        let Some(corners) = self.corners_around(members, region) else {
            return false;
        };
        let smooth = members.iter().any(|f| self.smooth(*f));
        let corners = corners.iter().map(|c| self.corner_out(*c));
        out.face(members[0], corners, smooth);
        true
    }

    fn corners_around(&self, members: &[u32], region: impl Fn(&u32) -> u32) -> Option<Vec<u32>> {
        if members.len() < 3 {
            return None;
        }
        let own = region(&members[0]);
        let mut after: HashMap<u32, u32> = HashMap::with_capacity(members.len() + 2);
        for &face in members {
            for corner in corners_of(face) {
                let inner = self
                    .beyond(corner)
                    .is_some_and(|twin| region(&face_of(twin)) == own);
                if !inner && after.insert(self.vertex(corner), corner).is_some() {
                    return None;
                }
            }
        }
        // Without a vertex inside, n corners need n - 2 triangles.
        if after.len() != members.len() + 2 {
            return None;
        }
        let first = corners_of(members[0]);
        let start = first
            .into_iter()
            .find(|c| after.get(&self.vertex(*c)) == Some(c))?;
        let mut corners = Vec::with_capacity(after.len());
        let mut at = start;
        loop {
            corners.push(at);
            at = *after.get(&self.vertex(next(at)))?;
            if at == start {
                break;
            }
            if corners.len() > after.len() {
                return None;
            }
        }
        if corners.len() != after.len() {
            return None;
        }
        let points: Vec<Vec3> = corners.iter().map(|c| self.point(*c)).collect();
        let straight = (0..points.len()).any(|i| is_straight(&points, i));
        if straight || !self.is_evenly_mapped(members, &corners, &points) {
            return None;
        }
        Some(corners)
    }

    /// Texture coordinates change evenly over the outline, so it does not matter
    /// which triangles draw it.
    fn is_evenly_mapped(&self, members: &[u32], corners: &[u32], points: &[Vec3]) -> bool {
        if self.input.uvs.is_empty() {
            return true;
        }
        let flat = super::triangulate::flatten(points);
        let place: HashMap<u32, DVec2> = corners
            .iter()
            .zip(&flat)
            .map(|(c, p)| (self.vertex(*c), *p))
            .collect();
        // The map of the largest triangle must hold for all corners.
        let size = |face: u32| {
            area_normal(corners_of(face).into_iter().map(|c| self.point(c))).length_squared()
        };
        let largest = *members
            .iter()
            .max_by(|a, b| size(**a).total_cmp(&size(**b)))
            .expect("a member");
        let known = corners_of(largest).map(|corner| {
            let vertex = self.vertex(corner);
            (place[&vertex], self.uv(corner).as_dvec2())
        });
        let area = (known[1].0 - known[0].0).perp_dot(known[2].0 - known[0].0);
        if area == 0.0 {
            return false;
        }
        corners.iter().zip(&flat).all(|(corner, p)| {
            let v = (*p - known[0].0).perp_dot(known[2].0 - known[0].0) / area;
            let w = (known[1].0 - known[0].0).perp_dot(*p - known[0].0) / area;
            let uv = known[0].1 * (1.0 - v - w) + known[1].1 * v + known[2].1 * w;
            uv.distance(self.uv(*corner).as_dvec2()) < 1.0e-4
        })
    }

    /// Join the triangles of a region in pairs, the most rectangular ones first.
    fn pair(&self, members: &[u32], region: impl Fn(&u32) -> u32, out: &mut Found) {
        let own = region(&members[0]);
        let mut choices: Vec<(f64, u32, u32)> = Vec::new();
        for &face in members.iter() {
            for corner in corners_of(face) {
                let Some(twin) = self.beyond(corner).filter(|t| *t > corner) else {
                    continue;
                };
                if region(&face_of(twin)) != own {
                    continue;
                }
                let points = self.around(corner, twin).map(|c| self.point(c));
                if let Some(skew) = skew(&points) {
                    choices.push((skew, corner, twin));
                }
            }
        }
        // Equally good choices keep the pairs that were written one after the other.
        choices.sort_unstable_by(|a, b| {
            let near = |(_, a, b): &(f64, u32, u32)| (face_of(*b) - face_of(*a), *a);
            let rough = |skew: f64| (skew * 1.0e3).round();
            rough(a.0)
                .total_cmp(&rough(b.0))
                .then_with(|| near(a).cmp(&near(b)))
        });
        let is_paired = |face: u32| self.paired[face as usize].load(Relaxed);
        for (_, corner, twin) in choices {
            let (a, b) = (face_of(corner), face_of(twin));
            if is_paired(a) || is_paired(b) {
                continue;
            }
            for face in [a, b] {
                self.paired[face as usize].store(true, Relaxed);
            }
            let corners = self.around(corner, twin);
            let corners = corners.iter().map(|c| self.corner_out(*c));
            out.face(a.min(b), corners, self.smooth(a) || self.smooth(b));
        }
        for &face in members.iter().filter(|face| !is_paired(**face)) {
            let corners = corners_of(face).map(|c| self.corner_out(c));
            out.face(face, corners.into_iter(), self.smooth(face));
        }
    }

    /// Corners of the quad made of the two triangles at an edge.
    fn around(&self, corner: u32, twin: u32) -> [u32; 4] {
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
