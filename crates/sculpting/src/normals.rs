//! Vertex normals around edited parts of the surface, across chunk seams.

use crate::chunking::{ChunkId, ChunkedMesh};
use crate::trimesh::{TriMesh, area_normal, corner_weighted};
use glam::{DVec3, Vec3};
use rayon::prelude::*;
use std::collections::BTreeMap;

/// Vertices that moved, by chunk.
#[derive(Debug, Default)]
pub(crate) struct Moved(BTreeMap<ChunkId, Vec<bool>>);

impl Moved {
    /// Every vertex.
    #[cfg(feature = "bevy")]
    pub fn all(mesh: &ChunkedMesh) -> Self {
        let chunks = mesh.chunks.values();
        Self(
            chunks
                .map(|c| (c.id, vec![true; c.vertex_count()]))
                .collect(),
        )
    }

    /// Add vertices of a chunk. Other copies of them must be added as well.
    pub fn add(
        &mut self,
        mesh: &ChunkedMesh,
        id: ChunkId,
        vertices: impl IntoIterator<Item = u32>,
    ) {
        let count = mesh.chunks[&id].vertex_count();
        let marks = self.0.entry(id).or_insert_with(|| vec![false; count]);
        for vertex in vertices {
            marks[vertex as usize] = true;
        }
    }
}

/// Share of a triangle in the normal of each of its corners.
pub(crate) fn face_shares(at: [Vec3; 3]) -> [Vec3; 3] {
    let normal = area_normal(at).normalize_or_zero();
    [0, 1, 2].map(|i| corner_weighted(normal, at[i], at[(i + 1) % 3], at[(i + 2) % 3]))
}

/// Share of a triangle in the normal of one of its corners.
pub(crate) fn corner_share(at: [Vec3; 3], corner: usize) -> Vec3 {
    let normal = area_normal(at).normalize_or_zero();
    let [next, previous] = [1, 2].map(|step| at[(corner + step) % 3]);
    corner_weighted(normal, at[corner], next, previous)
}

/// Sum of the corner-weighted face normals around every marked vertex, counting
/// the faces of this surface only. The f64 sums of f32 terms do not depend on the
/// order of the faces.
fn corner_sums(mesh: &TriMesh, marked: &[bool]) -> Vec<DVec3> {
    let mut sums = vec![DVec3::ZERO; mesh.vertex_count()];
    for corners in mesh.triangles() {
        if !corners.iter().any(|&v| marked[v as usize]) {
            continue;
        }
        let at = corners.map(|v| mesh.positions()[v as usize]);
        for (&corner, share) in corners.iter().zip(face_shares(at)) {
            if marked[corner as usize] {
                sums[corner as usize] += share.as_dvec3();
            }
        }
    }
    sums
}

/// Recompute the normals of every vertex on a face that touches a moved vertex,
/// grow chunk bounds around the moves and mark the chunks for display.
///
/// Returns the chunks that changed. A vertex between flat faces keeps its normal.
pub(crate) fn refresh_normals(mesh: &mut ChunkedMesh, moved: Moved) -> Vec<ChunkId> {
    let moved: Vec<_> = moved.0.into_iter().collect();
    let ids: Vec<_> = moved.iter().map(|(id, _)| *id).collect();
    // A face changes with any of its corners, and with it the normals of all.
    let rings: Vec<Vec<bool>> = mesh
        .select_mut(&ids)
        .into_par_iter()
        .zip(&moved)
        .map(|(chunk, (_, moved))| {
            let mut bounds = chunk.bounds;
            for (&position, moved) in chunk.mesh.positions.iter().zip(moved) {
                if *moved {
                    bounds.include_point(position);
                }
            }
            if bounds != chunk.bounds {
                chunk.bounds = bounds;
            }
            chunk.mark_moved();
            let mut ring = moved.clone();
            for corners in &chunk.mesh.triangles {
                if corners.iter().any(|&v| moved[v as usize]) {
                    corners.iter().for_each(|&v| ring[v as usize] = true);
                }
            }
            ring
        })
        .collect();
    // The ring can cross into chunks that hold no moved vertex.
    let mut marked = Moved::default();
    for (&id, ring) in ids.iter().zip(&rings) {
        marked.add(mesh, id, []);
        for seam in mesh.chunks[&id].seams() {
            if ring[seam.vertex as usize] {
                marked.add(mesh, seam.chunk, [seam.peer]);
            }
        }
    }
    for (id, ring) in ids.iter().zip(rings) {
        let marks = marked.0.get_mut(id).expect("added above");
        marks.iter_mut().zip(ring).for_each(|(a, b)| *a |= b);
    }
    let sums: BTreeMap<ChunkId, (Vec<bool>, Vec<DVec3>)> = marked
        .0
        .into_par_iter()
        .map(|(id, marks)| {
            let sums = corner_sums(&mesh.chunks[&id].mesh, &marks);
            (id, (marks, sums))
        })
        .collect();
    let normals: Vec<Vec<(u32, Vec3)>> = sums
        .par_iter()
        .map(|(id, (marks, own))| {
            let chunk = &mesh.chunks[id];
            let marked = (0..marks.len() as u32).filter(|&v| marks[v as usize]);
            marked
                .filter_map(|vertex| {
                    let mut sum = own[vertex as usize];
                    let peers = chunk.peers(vertex);
                    if !peers.is_empty() {
                        // Adding in chunk order gives all copies the same bits.
                        let at = peers.partition_point(|seam| seam.chunk < *id);
                        let part = |seam: &crate::Seam| sums[&seam.chunk].1[seam.peer as usize];
                        let before: DVec3 = peers[..at].iter().map(part).sum();
                        sum = peers[at..]
                            .iter()
                            .map(part)
                            .fold(before + sum, |a, b| a + b);
                    }
                    let normal = sum.try_normalize()?.as_vec3();
                    // The shading at a hard vertex can change while the average
                    // stays.
                    let changed = normal != chunk.mesh.normals[vertex as usize];
                    (changed || chunk.mesh.is_hard(vertex)).then_some((vertex, normal))
                })
                .collect()
        })
        .collect();
    let all: Vec<_> = sums.into_keys().collect();
    mesh.select_mut(&all)
        .into_par_iter()
        .zip(&normals)
        .for_each(|(chunk, normals)| {
            if !normals.is_empty() {
                for &(vertex, normal) in normals {
                    chunk.mesh.normals[vertex as usize] = normal;
                }
                chunk.mark_moved();
            }
        });
    all.into_iter()
        .zip(normals)
        .filter(|(id, normals)| !normals.is_empty() || ids.binary_search(id).is_ok())
        .map(|(id, _)| id)
        .collect()
}
