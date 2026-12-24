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
use crate::trimesh::{area_normal, prev};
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

/// Position, normal and mask of a vertex.
type Point = (Vec3, Vec3, f32);

/// A sample of the region, or a vertex outside.
type Neighbor = Result<u32, Point>;

/// One-ring neighbors of the samples of one part.
#[derive(Debug, Default)]
struct PartNeighbors {
    /// End of each sample's neighbors in `items`.
    ends: Vec<u32>,
    /// A sample of the region, or `OUTSIDE` plus an index into `outside`.
    items: Vec<u32>,
    outside: Vec<Point>,
}

/// One-ring neighbors of every sample.
pub(crate) struct Neighbors(Vec<PartNeighbors>);

/// The faces of one part that touch a sample.
#[derive(Debug, Default)]
struct PartFaces {
    /// Corners: a sample of the region, or `OUTSIDE` plus an index into `outside`.
    corners: Vec<[u32; 3]>,
    /// Position and normal.
    outside: Vec<(Vec3, Vec3)>,
}

/// Every face that touches a sample, once.
pub(crate) struct Faces(Vec<PartFaces>);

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
    /// Collect the vertices for which `weight` of position, normal and mask is
    /// positive among the chunks that reach into any of the spheres `(center, radius)`.
    pub fn gather(
        mesh: &ChunkedMesh,
        spheres: &[(Vec3, f32)],
        weight: impl Fn(Vec3, Vec3, f32) -> f32 + Sync,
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
                    let (normal, mask) = (mesh.normals[vertex], mesh.mask(vertex as u32));
                    let weight = weight(position, normal, mask);
                    if weight <= 0.0 || !chunk.owns(vertex as u32) {
                        continue;
                    }
                    let sample = vertices.len() as u32;
                    vertices.push(vertex as u32);
                    samples.push(Sample {
                        position,
                        normal,
                        weight,
                        mask,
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

    /// The sample shown by each vertex of the chunks, or `OUTSIDE`, by part.
    fn shown(&self, mesh: &ChunkedMesh) -> Vec<Vec<u32>> {
        let parts = self.parts.par_iter().map(|part| {
            let mut shown = vec![OUTSIDE; mesh.chunks[&part.id].vertex_count()];
            for (&vertex, sample) in part.vertices.iter().zip(part.samples.clone()) {
                shown[vertex as usize] = sample as u32;
            }
            for &(sample, vertex) in &part.foreign {
                shown[vertex as usize] = sample;
            }
            shown
        });
        parts.collect()
    }

    /// Find the faces around the samples.
    pub fn faces(&self, mesh: &ChunkedMesh) -> Faces {
        let parts = self.parts.par_iter().zip(self.shown(mesh));
        let parts = parts.map(|(part, shown)| {
            let mesh = &mesh.chunks[&part.id].mesh;
            let mut faces = PartFaces::default();
            for corners in &mesh.triangles {
                let samples = corners.map(|vertex| shown[vertex as usize]);
                if samples == [OUTSIDE; 3] {
                    continue;
                }
                let mut corner = |i: usize| {
                    if samples[i] != OUTSIDE {
                        return samples[i];
                    }
                    let vertex = corners[i] as usize;
                    let outside = (mesh.positions[vertex], mesh.normals[vertex]);
                    faces.outside.push(outside);
                    OUTSIDE | (faces.outside.len() as u32 - 1)
                };
                let corners = [corner(0), corner(1), corner(2)];
                faces.corners.push(corners);
            }
            faces
        });
        Faces(parts.collect())
    }

    /// Whether each sample has a face that leans away by more than the angle with
    /// this cosine from the surface around one of its corners.
    pub fn crumpled(&self, faces: &Faces, cosine: f32) -> Vec<bool> {
        let normals = faces.0.par_iter().map(|part| {
            let at = |corner: u32| match corner & OUTSIDE {
                0 => self.samples[corner as usize].position,
                _ => part.outside[(corner ^ OUTSIDE) as usize].0,
            };
            let normal = |corners: &[u32; 3]| area_normal(corners.map(at)).normalize_or_zero();
            let normals = part.corners.par_iter().with_min_len(2048).map(normal);
            normals.collect()
        });
        let normals: Vec<Vec<Vec3>> = normals.collect();
        let inside = |corners: [u32; 3]| {
            let samples = corners.into_iter().filter(|corner| corner & OUTSIDE == 0);
            samples.map(|sample| sample as usize)
        };
        let mut means = vec![Vec3::ZERO; self.samples.len()];
        for (part, normals) in faces.0.iter().zip(&normals) {
            for (corners, normal) in part.corners.iter().zip(normals) {
                for sample in inside(*corners) {
                    means[sample] += normal;
                }
            }
        }
        for mean in &mut means {
            *mean = mean.normalize_or_zero();
        }
        let means = &means;
        let found = faces
            .0
            .par_iter()
            .zip(&normals)
            .flat_map_iter(|(part, normals)| {
                let around = move |corner: u32| match corner & OUTSIDE {
                    0 => means[corner as usize],
                    _ => part.outside[(corner ^ OUTSIDE) as usize].1,
                };
                let leans = move |(corners, normal): &(&[u32; 3], &Vec3)| {
                    // Faces without area have no direction.
                    **normal != Vec3::ZERO
                        && corners
                            .iter()
                            .any(|corner| normal.dot(around(*corner)) < cosine)
                };
                let leaning = part.corners.iter().zip(normals).filter(leans);
                leaning.map(|(corners, _)| *corners)
            });
        let found: Vec<[u32; 3]> = found.collect();
        let mut crumpled = vec![false; self.samples.len()];
        for sample in found.into_iter().flat_map(inside) {
            crumpled[sample] = true;
        }
        crumpled
    }

    /// Find the one-ring of every sample. Interior vertices have every neighbor.
    /// Vertices on an open border have only their two border neighbors, so
    /// smoothing slides along the border instead of shrinking the sheet.
    pub fn neighbors(&self, mesh: &ChunkedMesh) -> Neighbors {
        let shown = self.shown(mesh);
        let item = |chunk: &MeshChunk, shown: &[u32], vertex: u32| -> Neighbor {
            let mask = chunk.mesh.mask(vertex);
            let vertex = vertex as usize;
            match shown[vertex] {
                OUTSIDE => Err((
                    chunk.mesh.positions[vertex],
                    chunk.mesh.normals[vertex],
                    mask,
                )),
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

    /// Combine each sample with positions, normals and masks of its neighbors.
    pub fn map_neighbors<T: Send>(
        &self,
        neighbors: &Neighbors,
        value: impl Fn(&Sample, &mut dyn Iterator<Item = Point>) -> T + Sync,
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
                        (neighbor.position, neighbor.normal, neighbor.mask)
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
            for (position, ..) in around {
                sum += position.as_dvec3();
                count += 1;
            }
            match count {
                0 => sample.position,
                _ => (sum / f64::from(count)).as_vec3(),
            }
        })
    }

    /// Mean mask of each sample's neighbors.
    pub fn neighbor_masks(&self, neighbors: &Neighbors) -> Vec<f32> {
        self.map_neighbors(neighbors, |sample, around| {
            let (mut sum, mut count) = (0.0, 0.0);
            for (.., mask) in around {
                sum += mask;
                count += 1.0;
            }
            if count > 0.0 {
                sum / count
            } else {
                sample.mask
            }
        })
    }

    /// Bounding sphere of the samples with a positive weight in `weights`.
    pub fn bounding_sphere(&self, weights: &[f32]) -> Option<(Vec3, f32)> {
        let mut bounds = crate::chunking::Aabb::empty();
        for (sample, _) in self.samples.iter().zip(weights).filter(|(_, w)| **w > 0.0) {
            bounds.include_point(sample.position);
        }
        let any = weights.iter().any(|weight| *weight > 0.0);
        any.then(|| (bounds.center(), bounds.size().length() * 0.5))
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
