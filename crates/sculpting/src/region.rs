//! The working set of one dab: every vertex under the brush exactly once.
//!
//! All mesh access of a dab goes through a region, so its cost follows the chunks
//! under the brush. Tools change the samples; [`Region::write`] then updates every
//! copy of the vertices at once. Results do not depend on how the mesh is divided
//! into chunks.
//!
//! Each step visits the chunks in parallel.

use crate::chunking::{ChunkId, ChunkedMesh, MeshChunk};
use crate::normals::{Moved, refresh_normals};
use crate::trimesh::prev;
use glam::{DVec3, Vec3};
use rayon::prelude::*;
use std::ops::Range;

/// What a tool may know about one vertex under the brush.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Sample {
    pub position: Vec3,
    pub normal: Vec3,
    /// Influence of the brush, 0 to 1.
    pub weight: f32,
    /// Protection, 0 to 1.
    pub mask: f32,
    /// Height added by the Layer tool in this stroke.
    pub layer: f32,
}

/// The samples owned by one chunk.
#[derive(Debug, Clone)]
struct Part {
    id: ChunkId,
    samples: Range<usize>,
    /// The vertex of each sample, ascending.
    vertices: Vec<u32>,
    /// Samples owned by other chunks and their copies here.
    foreign: Vec<(u32, u32)>,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Region {
    /// In chunk order.
    parts: Vec<Part>,
    pub samples: Vec<Sample>,
}

/// Marks a neighbor outside the region.
const OUTSIDE: u32 = 1 << 31;

/// A sample of the region, or position and normal of a vertex outside.
type Neighbor = Result<u32, (Vec3, Vec3)>;

/// One-ring neighbors of the samples of one part.
#[derive(Debug, Default)]
struct PartNeighbors {
    /// End of each sample's neighbors in `items`.
    ends: Vec<u32>,
    /// A sample of the region, or `OUTSIDE` plus an index into `outside`.
    items: Vec<u32>,
    outside: Vec<(Vec3, Vec3)>,
}

/// One-ring neighbors of every sample.
pub(crate) struct Neighbors(Vec<PartNeighbors>);

/// An edge at a vertex between chunks, as seen from one of them.
struct SeamEdge {
    sample: u32,
    neighbor: u64,
    /// Whether the edge starts at the sample. An edge inside the surface is met in
    /// both directions, a border edge in one.
    leaving: bool,
    item: Neighbor,
}

impl Region {
    /// Collect the vertices for which `weight` is positive among the chunks that
    /// reach into any of the spheres `(center, radius)`.
    pub fn gather(
        mesh: &ChunkedMesh,
        spheres: &[(Vec3, f32)],
        weight: impl Fn(Vec3) -> f32 + Sync,
    ) -> Self {
        let chunks: Vec<_> = mesh
            .chunks
            .iter()
            .filter(|(_, chunk)| {
                let mut spheres = spheres.iter();
                spheres.any(|&(center, radius)| chunk.bounds.intersects_sphere(center, radius))
            })
            .collect();
        type Found = (Vec<u32>, Vec<Sample>, Vec<(u32, ChunkId, u32)>);
        let found: Vec<Found> = chunks
            .par_iter()
            .map(|(_, chunk)| {
                let mesh = &chunk.mesh;
                let (mut vertices, mut samples, mut copies) = <Found>::default();
                for (vertex, &position) in mesh.positions.iter().enumerate() {
                    let weight = weight(position);
                    if weight <= 0.0 || !chunk.owns(vertex as u32) {
                        continue;
                    }
                    let sample = vertices.len() as u32;
                    vertices.push(vertex as u32);
                    samples.push(Sample {
                        position,
                        normal: mesh.normals[vertex],
                        weight,
                        mask: mesh.mask(vertex as u32),
                        layer: mesh.layer.get(vertex).copied().unwrap_or(0.0),
                    });
                    let peers = chunk.peers(vertex as u32).iter();
                    copies.extend(peers.map(|seam| (sample, seam.chunk, seam.peer)));
                }
                (vertices, samples, copies)
            })
            .collect();
        let mut region = Self::default();
        let mut foreign: Vec<Vec<(u32, u32)>> = vec![Vec::new(); chunks.len()];
        for ((id, _), (vertices, samples, copies)) in chunks.iter().zip(found) {
            let start = region.samples.len();
            for (sample, chunk, vertex) in copies {
                // Bounds contain every vertex, so all chunks around it are here.
                if let Ok(slot) = chunks.binary_search_by_key(&chunk, |(id, _)| **id) {
                    foreign[slot].push((start as u32 + sample, vertex));
                }
            }
            region.samples.extend(samples);
            region.parts.push(Part {
                id: **id,
                samples: start..region.samples.len(),
                vertices,
                foreign: Vec::new(),
            });
        }
        for (part, foreign) in region.parts.iter_mut().zip(foreign) {
            part.foreign = foreign;
        }
        region
            .parts
            .retain(|part| !part.vertices.is_empty() || !part.foreign.is_empty());
        region
    }

    /// Move every sample to its target. Non-finite targets are ignored.
    pub fn place(&mut self, targets: &[Vec3]) {
        debug_assert_eq!(targets.len(), self.samples.len());
        for (sample, target) in self.samples.iter_mut().zip(targets) {
            if target.is_finite() {
                sample.position = *target;
            }
        }
    }

    /// Write the positions of the samples to all copies and refresh the normals
    /// around them. Returns how many vertices moved and which chunks changed.
    pub fn write(&self, mesh: &mut ChunkedMesh) -> (usize, Vec<ChunkId>) {
        let moved = self.update(
            mesh,
            |chunk, vertex, sample| sample.position != chunk.mesh.positions[vertex],
            |chunk, vertex, sample| chunk.mesh.positions[vertex] = sample.position,
        );
        let count = self.count_owned(&moved);
        let mut marks = Moved::default();
        for (part, vertices) in self.parts.iter().zip(moved) {
            if !vertices.is_empty() {
                marks.add(mesh, part.id, vertices);
            }
        }
        (count, refresh_normals(mesh, marks))
    }

    /// Write the masks of the samples to all copies. Returns how many changed and
    /// in which chunks.
    pub fn write_masks(&self, mesh: &mut ChunkedMesh) -> (usize, Vec<ChunkId>) {
        let changed = self.update(
            mesh,
            |chunk, vertex, sample| sample.mask != chunk.mesh.mask(vertex as u32),
            |chunk, vertex, sample| chunk.mesh.set_mask(vertex as u32, sample.mask),
        );
        let chunks = self.parts.iter().zip(&changed);
        let chunks = chunks.filter(|(_, vertices)| !vertices.is_empty());
        (
            self.count_owned(&changed),
            chunks.map(|(part, _)| part.id).collect(),
        )
    }

    /// Write the layer heights of the samples to all copies.
    pub fn write_layers(&self, mesh: &mut ChunkedMesh) {
        self.update(
            mesh,
            |chunk, vertex, sample| {
                sample.layer != chunk.mesh.layer.get(vertex).copied().unwrap_or(0.0)
            },
            |chunk, vertex, sample| {
                let count = chunk.vertex_count();
                chunk.mesh.layer.resize(count, 0.0);
                chunk.mesh.layer[vertex] = sample.layer;
            },
        );
    }

    /// Apply `edit` to every copy of every sample for which `differs`. Chunks
    /// detach from snapshots only when something in them changes. Returns the
    /// changed vertices by part, own ones first.
    fn update(
        &self,
        mesh: &mut ChunkedMesh,
        differs: impl Fn(&MeshChunk, usize, &Sample) -> bool + Sync,
        edit: impl Fn(&mut MeshChunk, usize, &Sample) + Sync,
    ) -> Vec<Vec<u32>> {
        let ids: Vec<_> = self.parts.iter().map(|part| part.id).collect();
        mesh.select_mut(&ids)
            .into_par_iter()
            .zip(&self.parts)
            .map(|(chunk, part)| {
                let own = part.vertices.iter().copied();
                let own = own.zip(&self.samples[part.samples.clone()]);
                let foreign = part.foreign.iter();
                let foreign =
                    foreign.map(|&(sample, vertex)| (vertex, &self.samples[sample as usize]));
                let changed: Vec<_> = own
                    .chain(foreign)
                    .filter(|(vertex, sample)| differs(chunk, *vertex as usize, sample))
                    .collect();
                if !changed.is_empty() {
                    chunk.mark_moved();
                    let chunk: &mut MeshChunk = chunk;
                    for &(vertex, sample) in &changed {
                        edit(chunk, vertex as usize, sample);
                    }
                }
                changed.into_iter().map(|(vertex, _)| vertex).collect()
            })
            .collect()
    }

    /// Number of samples among the changed copies.
    fn count_owned(&self, changed: &[Vec<u32>]) -> usize {
        let parts = self.parts.iter().zip(changed);
        parts
            .map(|(part, changed)| {
                let own = |vertex: &&u32| part.vertices.binary_search(vertex).is_ok();
                changed.iter().filter(own).count()
            })
            .sum()
    }

    /// Find the one-ring of every sample. Interior vertices have every neighbor.
    /// Vertices on an open border have only their two border neighbors, so
    /// smoothing slides along the border instead of shrinking the sheet.
    pub fn neighbors(&self, mesh: &ChunkedMesh) -> Neighbors {
        // The sample shown by each vertex of the chunks, or OUTSIDE.
        let shown: Vec<Vec<u32>> = self
            .parts
            .par_iter()
            .map(|part| {
                let mut shown = vec![OUTSIDE; mesh.chunks[&part.id].vertex_count()];
                for (&vertex, sample) in part.vertices.iter().zip(part.samples.clone()) {
                    shown[vertex as usize] = sample as u32;
                }
                for &(sample, vertex) in &part.foreign {
                    shown[vertex as usize] = sample;
                }
                shown
            })
            .collect();
        let item = |chunk: &MeshChunk, shown: &[u32], vertex: u32| -> Neighbor {
            let vertex = vertex as usize;
            match shown[vertex] {
                OUTSIDE => Err((chunk.mesh.positions[vertex], chunk.mesh.normals[vertex])),
                sample => Ok(sample),
            }
        };
        // A vertex between chunks has faces in several of them.
        let mut seams: Vec<SeamEdge> = self
            .parts
            .par_iter()
            .zip(&shown)
            .flat_map_iter(|(part, shown)| {
                let chunk = &*mesh.chunks[&part.id];
                let mut edges = Vec::new();
                for corners in &chunk.mesh.triangles {
                    for i in 0..3 {
                        let sample = shown[corners[i] as usize];
                        if sample == OUTSIDE || !chunk.mesh.is_seam(corners[i]) {
                            continue;
                        }
                        for (step, leaving) in [(1, true), (2, false)] {
                            let other = corners[(i + step) % 3];
                            edges.push(SeamEdge {
                                sample,
                                neighbor: chunk.identity(other),
                                leaving,
                                item: item(chunk, shown, other),
                            });
                        }
                    }
                }
                edges
            })
            .collect();
        seams.par_sort_unstable_by_key(|edge| (edge.sample, edge.neighbor, edge.leaving));

        let parts = self.parts.par_iter().zip(&shown);
        let parts = parts.map(|(part, shown)| {
            let chunk = &*mesh.chunks[&part.id];
            let mut result = PartNeighbors::default();
            let first = seams.partition_point(|edge| (edge.sample as usize) < part.samples.start);
            let mut seams = &seams[first..];
            for (&vertex, sample) in part.vertices.iter().zip(part.samples.clone()) {
                if chunk.mesh.is_seam(vertex) {
                    let own = seams
                        .iter()
                        .take_while(|edge| edge.sample as usize == sample);
                    let (own, rest) = seams.split_at(own.count());
                    result.add_seam(own);
                    seams = rest;
                } else {
                    result.add_fan(chunk, vertex, |other| item(chunk, shown, other));
                }
                result.ends.push(result.items.len() as u32);
            }
            result
        });
        Neighbors(parts.collect())
    }

    /// Combine each sample with the positions and normals of its neighbors.
    pub fn map_neighbors<T: Send>(
        &self,
        neighbors: &Neighbors,
        value: impl Fn(&Sample, &mut dyn Iterator<Item = (Vec3, Vec3)>) -> T + Sync,
    ) -> Vec<T> {
        let parts = self.parts.par_iter().zip(&neighbors.0);
        let parts = parts.map(|(part, neighbors)| {
            let mut start = 0;
            let samples = self.samples[part.samples.clone()].iter();
            let samples = samples.zip(&neighbors.ends).map(|(sample, &end)| {
                let start = std::mem::replace(&mut start, end);
                let items = neighbors.items[start as usize..end as usize].iter();
                let mut around = items.map(|&item| {
                    if item & OUTSIDE == 0 {
                        let neighbor = &self.samples[item as usize];
                        (neighbor.position, neighbor.normal)
                    } else {
                        neighbors.outside[(item ^ OUTSIDE) as usize]
                    }
                });
                value(sample, &mut around)
            });
            samples.collect::<Vec<_>>()
        });
        parts.collect::<Vec<_>>().into_iter().flatten().collect()
    }

    /// Mean position of each sample's neighbors.
    pub fn neighbor_means(&self, neighbors: &Neighbors) -> Vec<Vec3> {
        self.map_neighbors(neighbors, |sample, around| {
            let (mut sum, mut count) = (DVec3::ZERO, 0u32);
            for (position, _) in around {
                sum += position.as_dvec3();
                count += 1;
            }
            match count {
                0 => sample.position,
                _ => (sum / f64::from(count)).as_vec3(),
            }
        })
    }

    /// Replace each sample's normal by the average over about `passes` rings of its
    /// neighborhood, so that it describes the shape rather than single triangles.
    /// Following edges keeps the two sides of a thin part apart.
    pub fn average_normals(&mut self, neighbors: &Neighbors, passes: usize) {
        for _ in 0..passes {
            let normals = self.map_neighbors(neighbors, |sample, around| {
                around
                    .fold(sample.normal, |sum, (_, normal)| sum + normal)
                    .try_normalize()
                    .unwrap_or(sample.normal)
            });
            for (sample, normal) in self.samples.iter_mut().zip(normals) {
                sample.normal = normal;
            }
        }
    }

    /// Bounding sphere of the samples.
    pub fn bounding_sphere(&self) -> Option<(Vec3, f32)> {
        let mut bounds = crate::chunking::Aabb::empty();
        for sample in &self.samples {
            bounds.include_point(sample.position);
        }
        (!self.samples.is_empty()).then(|| (bounds.center(), bounds.size().length() * 0.5))
    }

    pub fn is_empty(&self) -> bool {
        self.samples.is_empty()
    }
}

impl PartNeighbors {
    fn add(&mut self, item: Neighbor) {
        let item = item.unwrap_or_else(|outside| {
            self.outside.push(outside);
            OUTSIDE | (self.outside.len() as u32 - 1)
        });
        self.items.push(item);
    }

    /// Add the neighbors of a vertex whose faces all lie in one chunk.
    fn add_fan(&mut self, chunk: &MeshChunk, vertex: u32, item: impl Fn(u32) -> Neighbor) {
        let mesh = &chunk.mesh;
        let (items, outside) = (self.items.len(), self.outside.len());
        let mut border = [None; 2];
        // In a closed fan each neighbor follows the vertex in exactly one face.
        mesh.for_each_outgoing(vertex, |edge| {
            self.add(item(mesh.dest(edge)));
            if mesh.twin(edge).is_none() {
                border[0] = Some(mesh.dest(edge));
            }
            if mesh.twin(prev(edge)).is_none() {
                border[1] = Some(mesh.origin(prev(edge)));
            }
        });
        if border.iter().any(Option::is_some) {
            self.items.truncate(items);
            self.outside.truncate(outside);
            for vertex in border.into_iter().flatten() {
                self.add(item(vertex));
            }
        }
    }

    /// Add the neighbors of a vertex between chunks from all edges around it.
    fn add_seam(&mut self, edges: &[SeamEdge]) {
        let neighbors = || edges.chunk_by(|a, b| a.neighbor == b.neighbor);
        let open = |edges: &[SeamEdge]| edges.iter().all(|edge| edge.leaving == edges[0].leaving);
        let on_border = neighbors().any(open);
        for edges in neighbors().filter(|edges| !on_border || open(edges)) {
            self.add(edges[0].item);
        }
    }
}
