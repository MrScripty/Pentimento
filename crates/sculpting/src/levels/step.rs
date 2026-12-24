//! One step of Loop subdivision, in both directions.
//!
//! - [`Step::round`] gives the smooth surface of the next level.
//! - [`Step::fit`] finds the change of this level that belongs to a change of the next
//!   one, so large forms made there arrive here.
//! - [`Step::record`] and [`Step::restore`] keep what the next level adds to its
//!   smooth surface. The offsets belong to a frame on that surface and turn with it.

use super::topology::{Spoke, Topology, halves, quarters};
use crate::trimesh::{NONE, next, prev};
use glam::Vec3;
use rayon::prelude::*;
use std::f32::consts::{PI, TAU};

/// Vertices worked on by one task.
const GRAIN: usize = 4096;
/// Faces whose edges are numbered by one task.
const BLOCK: usize = 1 << 14;

/// How the Loop rule treats a vertex.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Fan {
    neighbors: u32,
    /// Weight of each neighbor, or 0 at a border.
    share: f32,
}

impl Fan {
    fn is_open(self) -> bool {
        self.share == 0.0
    }
    /// Weight of the vertex itself.
    fn own(self) -> f32 {
        match self.is_open() {
            true => 0.75,
            false => 1.0 - self.share * self.neighbors as f32,
        }
    }
}

/// A level with its edges numbered as the vertices of the next one.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Step {
    pub mesh: Topology,
    fans: Vec<Fan>,
    /// The vertex that each edge becomes.
    middles: Vec<[u32; 3]>,
    /// The lower-numbered direction of each edge, in the order of the new vertices.
    leading: Vec<u32>,
}

impl Step {
    pub fn new(mesh: Topology) -> Self {
        let fans = (0..mesh.vertices as u32)
            .into_par_iter()
            .with_min_len(GRAIN)
            .map(|vertex| {
                let (mut neighbors, mut open) = (0, false);
                mesh.around(vertex, |spoke| {
                    neighbors += 1;
                    open |= !spoke.filled;
                });
                let near = 3.0 / 8.0 + (TAU / neighbors as f32).cos() / 4.0;
                let share = (5.0 / 8.0 - near * near) / neighbors as f32;
                Fan {
                    neighbors,
                    share: if open { 0.0 } else { share },
                }
            })
            .collect();
        let leads = |edge: u32| mesh.twin(edge).is_none_or(|twin| twin > edge);
        let blocks: Vec<Vec<u32>> = (0..mesh.triangles.len().div_ceil(BLOCK))
            .into_par_iter()
            .map(|block| {
                let end = ((block + 1) * BLOCK).min(mesh.triangles.len());
                let edges = (block * BLOCK) as u32 * 3..end as u32 * 3;
                edges.filter(|&edge| leads(edge)).collect()
            })
            .collect();
        let mut first = mesh.vertices as u32;
        let numbered: Vec<_> = blocks
            .iter()
            .map(|edges| {
                let start = first;
                first += edges.len() as u32;
                (start, edges)
            })
            .collect();
        let mut led = vec![[NONE; 3]; mesh.triangles.len()];
        led.par_chunks_mut(BLOCK)
            .zip(numbered)
            .enumerate()
            .for_each(|(block, (led, (start, edges)))| {
                for (number, edge) in (start..).zip(edges) {
                    let edge = *edge as usize - block * BLOCK * 3;
                    led[edge / 3][edge % 3] = number;
                }
            });
        let middles = (led.par_iter().zip(&mesh.twins))
            .map(|(own, twins)| {
                [0, 1, 2].map(|i| match own[i] {
                    NONE => led[twins[i] as usize / 3][twins[i] as usize % 3],
                    number => number,
                })
            })
            .collect();
        Self {
            fans,
            middles,
            leading: blocks.concat(),
            mesh,
        }
    }

    #[inline]
    fn middle(&self, edge: u32) -> u32 {
        self.middles[edge as usize / 3][edge as usize % 3]
    }

    /// Connectivity of the next level.
    pub fn refine(&self) -> Topology {
        let mesh = &self.mesh;
        let mut triangles = vec![[0; 3]; mesh.triangles.len() * 4];
        (triangles.par_chunks_mut(4).with_min_len(1024))
            .zip(mesh.triangles.par_iter().zip(&self.middles))
            .for_each(|(children, (&corners, &middles))| {
                children.copy_from_slice(&quarters(corners, middles));
            });
        let mut twins = vec![[NONE; 3]; triangles.len()];
        let children = twins.par_chunks_mut(4).with_min_len(1024);
        children.enumerate().for_each(|(face, children)| {
            let base = face as u32 * 12;
            // The middle triangle and its neighbors.
            for (inner, outer) in [(9, 5), (10, 6), (11, 1)] {
                children[inner / 3][inner % 3] = base + outer as u32;
                children[outer / 3][outer % 3] = base + inner as u32;
            }
            for edge in face as u32 * 3..face as u32 * 3 + 3 {
                let Some(twin) = mesh.twin(edge) else {
                    continue;
                };
                let [first, second] = halves(edge).map(|half| (half - base) as usize);
                let [across, before] = halves(twin);
                children[first / 3][first % 3] = before;
                children[second / 3][second % 3] = across;
            }
        });
        // Subdividing keeps the order of the edges around a vertex of this level.
        let kept = mesh.starts.par_iter().map(|&start| halves(start)[0]);
        let added = self.leading.par_iter().map(|&edge| match mesh.twin(edge) {
            None => halves(edge)[1],
            Some(_) => edge / 3 * 12 + [1, 5, 2][edge as usize % 3],
        });
        Topology {
            vertices: mesh.vertices + self.leading.len(),
            starts: kept.chain(added).collect(),
            triangles,
            twins,
        }
    }

    /// The smooth shape of the next level.
    pub fn round(&self, at: &[Vec3]) -> Vec<Vec3> {
        self.each(
            |vertex| self.round_vertex(at, vertex),
            |edge| self.round_edge(at, edge),
        )
    }

    /// The same, but masked vertices stay, and the new ones between them lie on the
    /// old edges.
    pub fn round_masked(&self, at: &[Vec3], mask: &[f32]) -> Vec<Vec3> {
        if mask.is_empty() {
            return self.round(at);
        }
        let ends = |edge| [self.mesh.origin(edge), self.mesh.dest(edge)].map(|v| v as usize);
        self.each(
            |vertex| {
                let old = at[vertex as usize];
                self.round_vertex(at, vertex)
                    .lerp(old, mask[vertex as usize])
            },
            |edge| {
                let [a, b] = ends(edge);
                let old = (at[a] + at[b]) * 0.5;
                self.round_edge(at, edge)
                    .lerp(old, (mask[a] + mask[b]) * 0.5)
            },
        )
    }

    /// One value for every vertex of the next level: by vertex, then by edge.
    fn each<T: Send>(
        &self,
        vertex: impl Fn(u32) -> T + Sync + Send,
        edge: impl Fn(u32) -> T + Sync + Send,
    ) -> Vec<T> {
        let vertices = 0..self.mesh.vertices as u32;
        let vertices = vertices.into_par_iter().with_min_len(GRAIN).map(vertex);
        let edges = self.leading.par_iter().with_min_len(GRAIN);
        vertices.chain(edges.map(|&e| edge(e))).collect()
    }

    /// Values of the next level: every vertex keeps its own, and `between` gives those
    /// of the new vertices from both ends of the edge and the number of the new one.
    pub fn spread<T: Copy + Send + Sync>(
        &self,
        values: &[T],
        between: impl Fn(u32, u32, u32) -> T + Sync + Send,
    ) -> Vec<T> {
        let ends = |edge| (self.mesh.origin(edge), self.mesh.dest(edge));
        self.each(
            |vertex| values[vertex as usize],
            |edge| {
                let (a, b) = ends(edge);
                between(a, b, self.middle(edge))
            },
        )
    }

    /// The mask of the next level: new vertices get the mean of their edge.
    pub fn spread_mask(&self, mask: &[f32]) -> Vec<f32> {
        if mask.is_empty() {
            return Vec::new();
        }
        self.spread(mask, |a, b, _| (mask[a as usize] + mask[b as usize]) * 0.5)
    }

    fn round_vertex(&self, at: &[Vec3], vertex: u32) -> Vec3 {
        let fan = self.fans[vertex as usize];
        let (mut sum, mut met) = (Vec3::ZERO, 0);
        self.mesh.around(vertex, |spoke| {
            if !fan.is_open() || met == 0 || !spoke.filled {
                sum += at[spoke.to as usize];
            }
            met += 1;
        });
        let share = if fan.is_open() { 0.125 } else { fan.share };
        at[vertex as usize] * fan.own() + sum * share
    }

    fn round_edge(&self, at: &[Vec3], edge: u32) -> Vec3 {
        let at = |vertex: u32| at[vertex as usize];
        let middle = (at(self.mesh.origin(edge)) + at(self.mesh.dest(edge))) * 0.5;
        let Some(twin) = self.mesh.twin(edge) else {
            return middle;
        };
        let beside = at(self.mesh.origin(prev(edge))) + at(self.mesh.origin(prev(twin)));
        middle * 0.75 + beside * 0.125
    }

    /// The mean change around each vertex, weighted by how much of the vertex goes into
    /// each new one when rounding.
    fn average(&self, change: &[Vec3]) -> Vec<Vec3> {
        let change = |vertex: u32| change[vertex as usize];
        (0..self.mesh.vertices as u32)
            .into_par_iter()
            .with_min_len(GRAIN)
            .map(|vertex| {
                let mut weight = self.fans[vertex as usize].own();
                let mut sum = change(vertex) * weight;
                let mut take = |vertex: u32, share: f32| {
                    sum += change(vertex) * share;
                    weight += share;
                };
                self.mesh.around(vertex, |Spoke { edge, to, filled }| {
                    let (half, share) = match self.mesh.twin(edge) {
                        Some(_) => (0.375, self.fans[to as usize].share),
                        // A border vertex follows its neighbors along the border.
                        None => (0.5, 0.125),
                    };
                    take(self.middle(edge), half);
                    take(to, share);
                    let across = next(edge);
                    if filled && self.mesh.twin(across).is_some() {
                        take(self.middle(across), 0.125);
                    }
                });
                sum / weight
            })
            .collect()
    }

    /// The change of this level that goes with a change of the next one.
    ///
    /// Averaging blurs a form a little, and rounding blurs it again. Averaging what is
    /// missed once more makes up for that. Repeating it further would come closer, but
    /// only by turning fine grain into bumps of this level and exaggerating forms to
    /// survive the rounding. Places away from any change get exactly zero.
    pub fn fit(&self, change: &[Vec3]) -> Vec<Vec3> {
        let mut result = self.average(change);
        let mut missed = self.round(&result);
        (missed.par_iter_mut().with_min_len(GRAIN).zip(change))
            .for_each(|(rounded, change)| *rounded = *change - *rounded);
        let missed = self.average(&missed);
        (result.par_iter_mut().with_min_len(GRAIN).zip(&missed))
            .for_each(|(result, missed)| *result += *missed);
        result
    }

    /// Offsets of `wanted` from the `smooth` shape of the next level, each in the
    /// frame of its vertex: two directions along the surface, then its normal.
    pub fn record(&self, smooth: &[Vec3], wanted: &[Vec3]) -> Vec<Vec3> {
        self.with_frames(smooth, wanted, |at, wanted, frame| {
            let offset = wanted - at;
            match offset == Vec3::ZERO {
                true => offset,
                false => Vec3::from(frame().map(|axis| axis.dot(offset))),
            }
        })
    }

    /// The inverse of [`Self::record`], also for a smooth shape that has changed.
    /// Empty detail adds nothing.
    pub fn restore(&self, smooth: Vec<Vec3>, detail: &[Vec3]) -> Vec<Vec3> {
        if detail.is_empty() {
            return smooth;
        }
        self.with_frames(&smooth, detail, |at, detail, frame| {
            match detail == Vec3::ZERO {
                true => at,
                false => {
                    let [along, across, out] = frame();
                    at + (along * detail.x + across * detail.y + out * detail.z)
                }
            }
        })
    }

    fn with_frames(
        &self,
        smooth: &[Vec3],
        values: &[Vec3],
        change: impl Fn(Vec3, Vec3, &dyn Fn() -> [Vec3; 3]) -> Vec3 + Sync + Send,
    ) -> Vec<Vec3> {
        let work = |vertex: u32, frame: &dyn Fn() -> [Vec3; 3]| {
            let vertex = vertex as usize;
            change(smooth[vertex], values[vertex], frame)
        };
        self.each(
            |vertex| work(vertex, &|| self.vertex_frame(smooth, vertex)),
            |edge| work(self.middle(edge), &|| self.edge_frame(smooth, edge)),
        )
    }

    fn vertex_frame(&self, smooth: &[Vec3], vertex: u32) -> [Vec3; 3] {
        let fan = self.fans[vertex as usize];
        let mut tangents = Tangents::new(smooth[vertex as usize], fan.neighbors, fan.is_open());
        self.mesh.around(vertex, |spoke| {
            tangents.meet(smooth[self.middle(spoke.edge) as usize]);
        });
        tangents.frame()
    }

    fn edge_frame(&self, smooth: &[Vec3], edge: u32) -> [Vec3; 3] {
        let half = |edge: u32| {
            [
                self.mesh.dest(edge),
                self.middle(next(edge)),
                self.middle(prev(edge)),
            ]
        };
        let twin = self.mesh.twin(edge);
        let count = if twin.is_some() { 6 } else { 4 };
        let here = smooth[self.middle(edge) as usize];
        let mut tangents = Tangents::new(here, count, twin.is_none());
        for vertex in half(edge) {
            tangents.meet(smooth[vertex as usize]);
        }
        match twin {
            Some(twin) => {
                for vertex in half(twin) {
                    tangents.meet(smooth[vertex as usize]);
                }
            }
            None => tangents.meet(smooth[self.mesh.origin(edge) as usize]),
        }
        tangents.frame()
    }
}

/// Two directions of the smooth surface at a vertex, from its neighbors in order.
///
/// Around an inner vertex they are the exact tangents of the surface that endless
/// Loop subdivision would give. Every neighbor counts, so uneven neighbors do not
/// make the frame jump from one vertex to the next.
struct Tangents {
    here: Vec3,
    /// Direction of the next neighbor in the plane, and the turn to the one after.
    toward: (f32, f32),
    turn: (f32, f32),
    sums: [Vec3; 2],
}

impl Tangents {
    fn new(here: Vec3, neighbors: u32, open: bool) -> Self {
        let turn = if open { PI } else { TAU } / neighbors as f32;
        let first = if open { turn * 0.5 } else { 0.0 };
        Self {
            here,
            toward: (first.cos(), first.sin()),
            turn: (turn.cos(), turn.sin()),
            sums: [Vec3::ZERO; 2],
        }
    }

    #[inline]
    fn meet(&mut self, neighbor: Vec3) {
        let offset = neighbor - self.here;
        let ((x, y), (cos, sin)) = (self.toward, self.turn);
        self.sums[0] += offset * x;
        self.sums[1] += offset * y;
        self.toward = (x * cos - y * sin, x * sin + y * cos);
    }

    /// An orthonormal frame that turns with the tangents. If they are stretched or
    /// sheared, the turn is the one that fits both best, the same for all vertices
    /// of an evenly deformed area.
    fn frame(&self) -> [Vec3; 3] {
        let [a, b] = self.sums;
        let out = a.cross(b).normalize_or(Vec3::Z);
        let along = a + b.cross(out);
        let along = (along - out * out.dot(along)).try_normalize();
        let along = along.unwrap_or_else(|| out.any_orthonormal_vector());
        [along, out.cross(along), out]
    }
}
