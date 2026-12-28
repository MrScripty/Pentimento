//! The detail levels as flat arrays, for saving.
//!
//! The connectivity of the higher levels and their smooth shapes follow from the
//! lowest one, so only the detail is stored. That fixes the numbering of vertices and
//! the frames of `step.rs` as parts of the file format.

use super::{Base, Levels, Topology};
use crate::chunking::ChunkedMesh;
use crate::operations::{MOST_FACES, room_for};
use crate::trimesh::NO_DIAGONAL;
use glam::{Vec2, Vec3};
use painting::pixel_codec;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const MALFORMED: &str = "malformed sculpt levels";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LevelData {
    pub(super) current: usize,
    /// The lowest level.
    #[serde(with = "pixel_codec")]
    pub(super) positions: Vec<[f32; 3]>,
    #[serde(with = "pixel_codec")]
    pub(super) normals: Vec<[f32; 3]>,
    /// One for each hard vertex, or empty.
    #[serde(with = "pixel_codec")]
    pub(super) hard: Vec<u8>,
    #[serde(with = "pixel_codec")]
    pub(super) triangles: Vec<[u32; 3]>,
    /// By triangle, or empty.
    #[serde(with = "pixel_codec")]
    pub(super) uvs: Vec<[f32; 6]>,
    /// The edge inside a four-sided face by triangle, or 3. Absent if there are only
    /// triangles.
    #[serde(default, skip_serializing_if = "Vec::is_empty", with = "pixel_codec")]
    pub(super) diagonals: Vec<u8>,
    /// How many offsets and mask values each level has: all or none. The lowest has no
    /// offsets.
    pub(super) sizes: Vec<[usize; 2]>,
    /// Offsets from the smooth shape in the frame of each vertex, level by level.
    #[serde(with = "pixel_codec")]
    pub(super) details: Vec<[f32; 3]>,
    #[serde(with = "pixel_codec")]
    pub(super) masks: Vec<f32>,
    /// For the vertices of each chunk, in ID order, their numbers in the shown level.
    #[serde(with = "pixel_codec")]
    pub(super) places: Vec<u32>,
}

impl Levels {
    pub(crate) fn data(&self) -> LevelData {
        let base = &self.base;
        let details = std::iter::once(&[][..]).chain(self.details.iter().map(|d| &d[..]));
        let sizes = details.clone().zip(&self.masks);
        LevelData {
            current: self.current,
            positions: bytemuck::cast_slice(&self.cage).to_vec(),
            normals: bytemuck::cast_slice(&base.normals).to_vec(),
            hard: base.hard.iter().map(|hard| u8::from(*hard)).collect(),
            triangles: base.mesh.triangles.clone(),
            uvs: bytemuck::cast_slice(&base.uvs).to_vec(),
            diagonals: base.diagonals.clone(),
            sizes: sizes
                .map(|(detail, mask)| [detail.len(), mask.len()])
                .collect(),
            details: details.flat_map(bytemuck::cast_slice).copied().collect(),
            masks: self
                .masks
                .iter()
                .flat_map(|mask| mask.iter())
                .copied()
                .collect(),
            places: self.places.concat(),
        }
    }

    /// Rebuild and check the levels of a valid surface from data that may be damaged.
    pub(crate) fn from_data(data: LevelData, mesh: &ChunkedMesh) -> Result<Self, String> {
        // Higher levels can be kept as sparse offsets. Only the visible level
        // needs its topology regenerated to check it against the chunks.
        room_for(Some(mesh.total_face_count())).map_err(|e| e.to_string())?;
        Self::read(data, mesh).ok_or_else(|| MALFORMED.into())
    }

    fn read(data: LevelData, mesh: &ChunkedMesh) -> Option<Self> {
        let vertices = data.positions.len();
        let optional = |count: usize, all: usize| count == 0 || count == all;
        let highest = data.sizes.len().checked_sub(1)?;
        let faces = |level: usize| {
            let scale = 1usize.checked_shl(2 * level as u32)?;
            data.triangles.len().checked_mul(scale)
        };
        let sound = highest > 0
            && highest < 16
            && data.current <= highest
            && faces(highest).is_some_and(|count| count <= MOST_FACES)
            && faces(data.current) == Some(mesh.total_face_count())
            && data.normals.len() == vertices
            && optional(data.hard.len(), vertices)
            && optional(data.uvs.len(), data.triangles.len())
            && optional(data.diagonals.len(), data.triangles.len())
            && data.diagonals.iter().all(|edge| *edge <= NO_DIAGONAL)
            && data
                .triangles
                .as_flattened()
                .iter()
                .all(|&v| (v as usize) < vertices)
            && is_finite(&data.positions)
            && is_finite(&data.normals)
            && is_finite(&data.uvs)
            && is_finite(&data.details)
            && data.masks.iter().all(|mask| (0.0..=1.0).contains(mask));
        if !sound {
            return None;
        }
        let (mut details, mut masks) = (Vec::new(), Vec::new());
        let (mut detail_rest, mut mask_rest) = (&data.details[..], &data.masks[..]);
        let topology = Topology::of(vertices, data.triangles).ok()?;
        if !topology.has_single_fans() {
            return None;
        }
        // Every level has a new vertex for each edge, two halves of each edge and three
        // edges within each face.
        let (mut count, mut edges) = (vertices, topology.edges());
        let mut face_count = topology.triangles.len();
        for (level, &[detail, mask]) in data.sizes.iter().enumerate() {
            let known = if level == 0 { 0 } else { count };
            if !optional(detail, known) || !optional(mask, count) {
                return None;
            }
            let (own, rest) = detail_rest.split_at_checked(detail)?;
            detail_rest = rest;
            if level > 0 {
                details.push(Arc::new(bytemuck::cast_slice(own).to_vec()));
            }
            let (own, rest) = mask_rest.split_at_checked(mask)?;
            mask_rest = rest;
            masks.push(Arc::new(own.to_vec()));
            if level < highest {
                (count, edges) = (
                    count.checked_add(edges)?,
                    edges
                        .checked_mul(2)?
                        .checked_add(face_count.checked_mul(3)?)?,
                );
                face_count = face_count.checked_mul(4)?;
            }
        }
        let mut place_rest = &data.places[..];
        let mut places = Vec::with_capacity(mesh.chunk_count());
        for chunk in mesh.chunks.values() {
            let (own, rest) = place_rest.split_at_checked(chunk.vertex_count())?;
            place_rest = rest;
            places.push(own.to_vec());
        }
        if !detail_rest.is_empty() || !mask_rest.is_empty() || !place_rest.is_empty() {
            return None;
        }
        let levels = Self {
            base: Arc::new(Base {
                mesh: topology,
                uvs: bytemuck::cast_slice::<_, [Vec2; 3]>(&data.uvs).to_vec(),
                diagonals: data.diagonals,
                hard: data.hard.iter().map(|hard| *hard != 0).collect(),
                normals: bytemuck::cast_slice(&data.normals).to_vec(),
            }),
            cage: Arc::new(bytemuck::cast_slice::<_, Vec3>(&data.positions).to_vec()),
            details,
            masks,
            current: data.current,
            places: Arc::new(places),
        };
        levels.matches(mesh).then_some(levels)
    }

    /// Whether the triangles in the chunks are exactly those of the shown level.
    pub(super) fn matches(&self, mesh: &ChunkedMesh) -> bool {
        let mut steps = self.steps(self.current);
        let shown = self.topology(&mut steps, self.current);
        drop(steps);
        let numbers: std::collections::BTreeMap<_, _> =
            mesh.chunks.keys().zip(&*self.places).collect();
        let faces: Option<Vec<Vec<u32>>> = (mesh.chunks.par_iter())
            .map(|(id, chunk)| {
                let places = numbers[id];
                let known = places.iter().all(|&v| (v as usize) < shown.vertices);
                // Copies of a vertex must be the same vertex of the level.
                let linked = chunk.seams().iter().all(|seam| {
                    let other = numbers[&seam.chunk].get(seam.peer as usize);
                    other == Some(&places[seam.vertex as usize])
                });
                if !known || !linked {
                    return None;
                }
                let triangles = chunk.mesh.triangles().iter();
                triangles
                    .map(|corners| shown.face(corners.map(|v| places[v as usize])))
                    .collect()
            })
            .collect();
        let Some(faces) = faces else {
            return false;
        };
        let mut met = vec![false; shown.triangles.len()];
        for face in faces.into_iter().flatten() {
            if std::mem::replace(&mut met[face as usize], true) {
                return false;
            }
        }
        // With all triangles in place, equal counts leave no vertex divided in two.
        met.into_iter().all(|met| met) && mesh.total_vertex_count() == shown.vertices
    }
}

fn is_finite<const N: usize>(values: &[[f32; N]]) -> bool {
    values
        .par_iter()
        .all(|value| value.iter().all(|v| v.is_finite()))
}
