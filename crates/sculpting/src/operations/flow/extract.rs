//! From the field to a coarse triangulation.
//!
//! Vertices of the working surface that name the same grid corner are merged, edge by
//! edge. A merge that would tear the surface or join separate parts is left out, so
//! the result has the same openings and handles as the original, whatever the field
//! looks like. Where the field is regular, every square of the grid is then covered by
//! two triangles.

use super::field::{Field, Place, offset};
use super::lines::{Lines, mergeable};
use super::prepare::Work;
use crate::trimesh::{NONE, TriMesh};
use glam::Vec3;
use rayon::prelude::*;

/// The coarse triangulation.
pub(super) struct Coarse {
    pub mesh: TriMesh,
    pub lines: Lines,
    pub closing: Vec<bool>,
    pub places: Vec<Place>,
    pub directions: Vec<Vec3>,
}

struct Merging {
    mesh: TriMesh,
    lines: Lines,
    closing: Vec<bool>,
    places: Vec<Place>,
    directions: Vec<Vec3>,
    origins: Vec<Vec3>,
    /// Number of vertices merged into each.
    counts: Vec<f32>,
}

impl Merging {
    fn step(&self, a: u32, b: u32) -> ([i32; 2], f32) {
        let own = |v: u32| {
            let v = v as usize;
            (&self.places[v], self.directions[v], self.origins[v])
        };
        offset(own(a), own(b))
    }

    /// Edges between surface vertices that satisfy a test, best first.
    fn edges(&self, test: impl Fn(u32, u32) -> Option<f32> + Sync) -> Vec<(f32, u32, u32)> {
        let mut edges: Vec<(f32, u32, u32)> = (0..self.mesh.face_count() as u32 * 3)
            .into_par_iter()
            .filter_map(|edge| {
                let a = self.mesh.origin(edge);
                if a == NONE {
                    return None;
                }
                let b = self.mesh.dest(edge);
                if a > b || self.closing[a as usize] || self.closing[b as usize] {
                    return None;
                }
                Some((test(a, b)?, a, b))
            })
            .collect();
        edges.par_sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then((a.1, a.2).cmp(&(b.1, b.2))));
        edges
    }

    /// Merge neighbors that name the same corner until none is left. Returns how many
    /// were merged.
    fn merge(&mut self) -> usize {
        let mut rings = [Vec::new(), Vec::new()];
        let mut total = 0;
        // Merging one pair can make room for others beside it.
        let mut near = vec![true; self.mesh.vertex_count()];
        for _ in 0..40 {
            let same = |a: u32, b: u32| match near[a as usize] || near[b as usize] {
                true => match self.step(a, b) {
                    ([0, 0], error) => Some(error),
                    _ => None,
                },
                false => None,
            };
            let edges = self.edges(same);
            near.fill(false);
            let mut merged = 0;
            for (_, a, b) in edges {
                if !self.merge_pair(a, b, &mut rings) {
                    continue;
                }
                merged += 1;
                for v in [a, b] {
                    near[v as usize] = true;
                    if self.mesh.outgoing[v as usize] != NONE {
                        let mesh = &self.mesh;
                        mesh.for_each_outgoing(v, |edge| near[mesh.dest(edge) as usize] = true);
                    }
                }
            }
            total += merged;
            if merged == 0 {
                break;
            }
        }
        total
    }

    fn merge_pair(&mut self, a: u32, b: u32, rings: &mut [Vec<u32>; 2]) -> bool {
        let rank = |v: u32| u8::from(self.lines.contains(v)) + u8::from(self.lines.is_corner(v));
        let (keep, gone) = if rank(b) > rank(a) { (b, a) } else { (a, b) };
        if !self.lines.can_merge(keep, gone) {
            return false;
        }
        let Some(edge) = self.mesh.find_edge(keep, gone) else {
            return false;
        };
        // An earlier merge may have moved the corner of one of them.
        if self.step(keep, gone).0 != [0, 0] || !mergeable(&self.mesh, keep, gone, rings) {
            return false;
        }
        let along = self.lines.joined(keep, gone).is_some();
        let (i, j) = (keep as usize, gone as usize);
        let sum = self.counts[i] + self.counts[j];
        let share = self.counts[j] / sum;
        let normal = self.mesh.normals[i];
        self.mesh.collapse_edge(edge, self.mesh.positions[i]);
        self.mesh.normals[i] = normal;
        self.lines.merge(keep, gone);
        self.counts[i] = sum;
        let free = !self.lines.contains(keep);
        if free || along && !self.lines.is_corner(keep) {
            self.origins[i] = self.origins[i].lerp(self.origins[j], share);
            let place = self.places[j];
            let own = &mut self.places[i];
            own.position = own.position.lerp(place.position, share);
            if free {
                own.normal = own
                    .normal
                    .lerp(place.normal, share)
                    .normalize_or(own.normal);
            }
            own.size += (place.size - own.size) * share;
        }
        true
    }

    /// Replace an edge by the other diagonal of its two triangles where the grid has
    /// a shorter way there.
    fn flip(&mut self) -> usize {
        let length = |[x, y]: [i32; 2]| x * x + y * y;
        let long = |a: u32, b: u32| {
            let length = length(self.step(a, b).0);
            (length > 1).then_some(-length as f32)
        };
        let mut flipped = 0;
        for (_, a, b) in self.edges(long) {
            if self.lines.joined(a, b).is_some() {
                continue;
            }
            let Some(edge) = self.mesh.find_edge(a, b) else {
                continue;
            };
            let Some(twin) = self.mesh.twin(edge) else {
                continue;
            };
            let apex = |edge| self.mesh.origin(crate::trimesh::prev(edge));
            let (c, d) = (apex(edge), apex(twin));
            if self.closing[c as usize] || self.closing[d as usize] {
                continue;
            }
            if length(self.step(c, d).0) < length(self.step(a, b).0) && self.mesh.flip_edge(edge) {
                flipped += 1;
            }
        }
        flipped
    }

    /// Put every vertex on its corner of the grid, or among the vertices merged into
    /// it if that is a different place.
    fn place(&mut self, work: &Work) {
        let positions: Vec<Vec3> = (0..self.mesh.vertex_count())
            .into_par_iter()
            .map(|v| {
                if self.counts[v] == 0.0 || self.closing[v] {
                    return self.mesh.positions[v];
                }
                let vertex = v as u32;
                if self.lines.is_corner(vertex) {
                    return work.mesh.positions[v];
                }
                let place = &self.places[v];
                let near = self.origins[v].distance(place.position) < 0.5 * place.size;
                let at = if near {
                    self.origins[v]
                } else {
                    place.position
                };
                match self.lines.around(vertex).first() {
                    Some((_, kind)) => work
                        .ground
                        .on_line(at, *kind, 2.0 * place.size)
                        .unwrap_or(at),
                    None => {
                        let found = work
                            .ground
                            .source
                            .facing(at, place.normal, 3.0 * place.size);
                        found.map_or(at, |found| found.point)
                    }
                }
            })
            .collect();
        self.mesh.positions = positions;
    }
}

/// `rounds` is how often edges are turned at most.
pub(super) fn extract(work: &Work, field: &Field, rounds: usize) -> Coarse {
    let count = work.mesh.vertex_count();
    let mut merging = Merging {
        mesh: work.mesh.clone(),
        lines: work.lines.clone(),
        closing: work.closing.clone(),
        places: field.places().to_vec(),
        directions: field.directions.clone(),
        origins: field.origins.clone(),
        counts: vec![1.0; count],
    };
    merging.merge();
    for v in 0..count {
        if merging.mesh.outgoing[v] == NONE {
            merging.counts[v] = 0.0;
        }
    }
    merging.place(work);
    for _ in 0..rounds {
        if merging.flip() + merging.merge() == 0 {
            break;
        }
    }
    let Merging {
        mut mesh,
        mut lines,
        closing,
        places,
        directions,
        ..
    } = merging;
    let numbers = mesh.remove_dead();
    lines.renumber(&numbers);
    let mut sources = vec![0usize; mesh.vertex_count()];
    for (old, &new) in numbers.iter().enumerate() {
        if new != NONE {
            sources[new as usize] = old;
        }
    }
    for (new, &old) in sources.iter().enumerate() {
        mesh.normals[new] = places[old].normal;
    }
    Coarse {
        lines,
        closing: sources.iter().map(|&old| closing[old]).collect(),
        places: sources.iter().map(|&old| places[old]).collect(),
        directions: sources.iter().map(|&old| directions[old]).collect(),
        mesh,
    }
}
