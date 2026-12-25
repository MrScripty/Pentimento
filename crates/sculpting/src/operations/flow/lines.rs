//! Lines that edges of the result have to follow: open borders, sharp edges and the
//! guides an artist drew. They run along edges of the working surface.

use crate::trimesh::{NONE, TriMesh};
use glam::Vec3;
use std::collections::{HashMap, HashSet};

/// Shortest sharp line that is kept, in edge lengths of the result.
const SHORTEST_LINE: f32 = 3.0;
/// Side branches of a sharp line shorter than this are roughness.
const SHORTEST_BRANCH: f32 = 1.0;
/// A line that turns more than this has a corner (cosine of 50 degrees).
const CORNER_COS: f32 = 0.643;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Border,
    Sharp,
    /// Drawn line, by number.
    Guide(u32),
    /// Border between two charts of the texture.
    Seam,
}

impl Kind {
    /// Whether both sides of the line have directions of their own.
    pub fn is_ridge(self) -> bool {
        self == Self::Sharp
    }
}

#[derive(Debug, Clone, Default)]
pub(super) struct Lines {
    links: HashMap<u32, Vec<(u32, Kind)>>,
    /// Vertices where a line turns sharply or meets others. They keep their place.
    corners: HashSet<u32>,
}

impl Lines {
    pub fn join(&mut self, a: u32, b: u32, kind: Kind) {
        if a == b || self.joined(a, b).is_some() {
            return;
        }
        self.links.entry(a).or_default().push((b, kind));
        self.links.entry(b).or_default().push((a, kind));
    }

    fn part(&mut self, a: u32, b: u32) {
        for (from, to) in [(a, b), (b, a)] {
            if let Some(links) = self.links.get_mut(&from) {
                links.retain(|(other, _)| *other != to);
                if links.is_empty() {
                    self.links.remove(&from);
                }
            }
        }
    }

    pub fn joined(&self, a: u32, b: u32) -> Option<Kind> {
        let mut links = self.around(a).iter();
        links.find(|(other, _)| *other == b).map(|(_, kind)| *kind)
    }

    /// Vertices joined to a vertex by a line.
    pub fn around(&self, vertex: u32) -> &[(u32, Kind)] {
        self.links.get(&vertex).map_or(&[], |links| links)
    }

    /// Whether a vertex lies on a line or has to keep its place.
    pub fn contains(&self, vertex: u32) -> bool {
        self.links.contains_key(&vertex) || self.is_corner(vertex)
    }

    pub fn is_corner(&self, vertex: u32) -> bool {
        self.corners.contains(&vertex)
    }

    pub fn has_sharp(&self) -> bool {
        let mut links = self.links.values().flatten();
        links.any(|(_, kind)| *kind == Kind::Sharp)
    }

    /// Every vertex on a line, in ascending order.
    pub fn vertices(&self) -> Vec<u32> {
        let mut vertices: Vec<u32> = self.links.keys().copied().collect();
        vertices.sort_unstable();
        vertices
    }

    /// Every part of a line once.
    pub fn edges(&self) -> Vec<(u32, u32, Kind)> {
        let vertices = self.vertices().into_iter();
        let edges =
            vertices.flat_map(|a| self.around(a).iter().map(move |&(b, kind)| (a, b, kind)));
        edges.filter(|(a, b, _)| a < b).collect()
    }

    /// A vertex was inserted between two others.
    pub fn split(&mut self, a: u32, b: u32, middle: u32) {
        if let Some(kind) = self.joined(a, b) {
            self.part(a, b);
            self.join(a, middle, kind);
            self.join(middle, b, kind);
        }
    }

    /// Whether `gone` may become `keep` without losing or joining lines.
    pub fn can_merge(&self, keep: u32, gone: u32) -> bool {
        if !self.contains(gone) {
            return true;
        }
        if self.is_corner(gone) || self.joined(keep, gone).is_none() {
            return false;
        }
        // Something of the line must be left, and a loop needs three parts.
        let others = |of: u32, not: u32| {
            let links = self.around(of).iter().map(|(other, _)| *other);
            links.filter(move |other| *other != not)
        };
        let next: Vec<u32> = others(gone, keep).collect();
        (!next.is_empty() || others(keep, gone).next().is_some())
            && !others(keep, gone).any(|other| next.contains(&other))
    }

    pub fn merge(&mut self, keep: u32, gone: u32) {
        self.part(keep, gone);
        for (other, kind) in self.around(gone).to_vec() {
            self.part(gone, other);
            self.join(keep, other, kind);
        }
    }

    pub fn renumber(&mut self, places: &[u32]) {
        let place = |v: u32| places[v as usize];
        let links = std::mem::take(&mut self.links);
        self.links = links
            .into_iter()
            .map(|(vertex, mut links)| {
                debug_assert_ne!(place(vertex), NONE);
                links
                    .iter_mut()
                    .for_each(|(other, _)| *other = place(*other));
                (place(vertex), links)
            })
            .collect();
        self.corners = self.corners.iter().map(|&v| place(v)).collect();
    }

    /// Find the vertices that have to stay where they are.
    pub fn find_corners(&mut self, positions: &[Vec3]) {
        let at = |v: u32| positions[v as usize];
        let turns = |(&vertex, links): (&u32, &Vec<(u32, Kind)>)| {
            let sharp = match links[..] {
                [_] => false,
                [(a, _), (b, _)] => {
                    let arriving = (at(vertex) - at(a)).normalize_or_zero();
                    let leaving = (at(b) - at(vertex)).normalize_or_zero();
                    arriving.dot(leaving) < CORNER_COS
                }
                _ => true,
            };
            sharp.then_some(vertex)
        };
        self.corners = self.links.iter().filter_map(turns).collect();
    }

    /// Let a vertex keep its place, whether it is on a line or not.
    pub fn fix(&mut self, vertex: u32) {
        self.corners.insert(vertex);
    }

    /// Direction of the line at a vertex.
    pub fn direction(&self, vertex: u32, positions: &[Vec3]) -> Vec3 {
        let at = |v: u32| positions[v as usize];
        match *self.around(vertex) {
            [(a, _)] => (at(a) - at(vertex)).normalize_or_zero(),
            [(a, _), (b, _)] => (at(b) - at(a)).normalize_or_zero(),
            _ => Vec3::ZERO,
        }
    }

    /// Give up sharp edges near some places. Returns whether there were any.
    pub fn drop_sharp(&mut self, places: &[Vec3], positions: &[Vec3]) -> bool {
        const REACH: f32 = 2.0;
        let near = |v: u32| {
            let at = positions[v as usize];
            places
                .iter()
                .any(|p| p.distance_squared(at) < REACH * REACH)
        };
        let edges = self.edges().into_iter();
        let dropped: Vec<_> = edges
            .filter(|&(a, b, kind)| kind == Kind::Sharp && (near(a) || near(b)))
            .collect();
        for &(a, b, _) in &dropped {
            self.part(a, b);
        }
        self.find_corners(positions);
        !dropped.is_empty()
    }

    /// Drop what is not a line but the roughness of the surface: short pieces, short
    /// side branches and dense nets.
    pub fn drop_roughness(&mut self, positions: &[Vec3]) {
        let length = |a: u32, b: u32| positions[a as usize].distance(positions[b as usize]);
        loop {
            let ends: Vec<u32> = self
                .vertices()
                .into_iter()
                .filter(|v| self.around(*v).len() == 1)
                .collect();
            let mut changed = false;
            for end in ends {
                let mut chain = vec![end];
                let mut total = 0.0;
                // A part removed before may have ended here.
                while let Some(&(next, _)) = self
                    .around(chain[chain.len() - 1])
                    .iter()
                    .find(|(next, _)| chain.len() < 2 || *next != chain[chain.len() - 2])
                {
                    total += length(chain[chain.len() - 1], next);
                    chain.push(next);
                    if self.around(next).len() != 2 || total > SHORTEST_BRANCH {
                        break;
                    }
                }
                let joins = self.around(chain[chain.len() - 1]).len() > 2;
                if joins && total <= SHORTEST_BRANCH {
                    for pair in chain.windows(2) {
                        self.part(pair[0], pair[1]);
                    }
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
        let mut seen: HashSet<u32> = HashSet::new();
        for start in self.vertices() {
            if !seen.insert(start) {
                continue;
            }
            let mut group = vec![start];
            let (mut at, mut total, mut joints) = (0, 0.0, 0);
            while let Some(&vertex) = group.get(at) {
                at += 1;
                joints += usize::from(self.around(vertex).len() > 2);
                for &(other, _) in self.around(vertex) {
                    total += length(vertex, other) * 0.5;
                    if seen.insert(other) {
                        group.push(other);
                    }
                }
            }
            if total < SHORTEST_LINE || joints as f32 > 2.0 + total {
                for vertex in group {
                    for (other, _) in self.around(vertex).to_vec() {
                        self.part(vertex, other);
                    }
                }
            }
        }
    }
}

/// Whether merging two vertices of a closed surface keeps it a surface: they share
/// exactly the two vertices opposite to their edge.
pub(super) fn mergeable(mesh: &TriMesh, a: u32, b: u32, rings: &mut [Vec<u32>; 2]) -> bool {
    for (ring, vertex) in rings.iter_mut().zip([a, b]) {
        ring.clear();
        mesh.for_each_outgoing(vertex, |edge| ring.push(mesh.dest(edge)));
    }
    let [first, second] = rings;
    let common = first.iter().filter(|v| second.contains(v)).count();
    // A tetrahedron would lose its inside.
    common == 2 && (first.len() > 3 || second.len() > 3)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roughness_goes_and_lines_stay() {
        // A long line with a short branch, a short piece apart and a dense net.
        let mut positions: Vec<Vec3> = (0..20).map(|i| Vec3::X * i as f32 * 0.5).collect();
        let mut lines = Lines::default();
        for i in 1..20 {
            lines.join(i - 1, i, Kind::Sharp);
        }
        positions.push(Vec3::new(2.0, 0.4, 0.0));
        lines.join(4, 20, Kind::Sharp);
        positions.extend([Vec3::Z * 9.0, Vec3::new(1.0, 0.0, 9.0)]);
        lines.join(21, 22, Kind::Sharp);
        let first = positions.len() as u32;
        for i in 0..100u32 {
            let at = Vec3::new((i % 10) as f32, (i / 10) as f32, 0.0) * 0.2;
            positions.push(at - Vec3::Z * 9.0);
            if i % 10 > 0 {
                lines.join(first + i - 1, first + i, Kind::Sharp);
            }
            if i >= 10 {
                lines.join(first + i - 10, first + i, Kind::Sharp);
            }
        }
        lines.drop_roughness(&positions);
        assert_eq!(lines.vertices(), (0..20).collect::<Vec<_>>());
        lines.find_corners(&positions);
        assert!((0..20).all(|v| !lines.is_corner(v)));
    }

    #[test]
    fn sharp_edges_are_given_up_near_a_place_only() {
        let positions: Vec<Vec3> = (0..20).map(|i| Vec3::X * i as f32).collect();
        let mut lines = Lines::default();
        for i in 1..10 {
            lines.join(i - 1, i, Kind::Sharp);
            lines.join(i + 9, i + 10, Kind::Border);
        }
        assert!(!lines.drop_sharp(&[], &positions));
        assert!(!lines.drop_sharp(&[Vec3::X * 15.0], &positions));
        assert!(lines.drop_sharp(&[Vec3::X * 5.0], &positions));
        assert!(lines.joined(1, 2).is_some() && lines.joined(8, 9).is_some());
        assert!(lines.joined(4, 5).is_none() && lines.joined(5, 6).is_none());
        assert_eq!(lines.edges().len(), 9 + 5);
    }

    #[test]
    fn merging_keeps_lines_whole() {
        let mut lines = Lines::default();
        for (a, b) in [(0, 1), (1, 2), (2, 3), (3, 0)] {
            lines.join(a, b, Kind::Border);
        }
        assert!(!lines.can_merge(0, 2), "not neighbors on the line");
        assert!(lines.can_merge(9, 7), "neither is on a line");
        assert!(lines.can_merge(0, 1));
        lines.merge(0, 1);
        assert_eq!(lines.edges().len(), 3);
        assert!(lines.joined(0, 2).is_some());
        assert!(!lines.can_merge(0, 2), "a loop needs three parts");
    }
}
