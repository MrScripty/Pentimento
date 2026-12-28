//! The complete surface as a few flat arrays, for saving.
//!
//! Everything that cannot be derived is stored exactly: a surface read back equals
//! the saved one, including its chunks. Adjacency is rebuilt while reading.

use super::{ChunkId, ChunkedMesh, MeshChunk, Seam, SharedChunk};
use crate::levels::{LevelData, Levels};
use crate::trimesh::{NO_DIAGONAL, TriMesh, VertexFlags};
use crate::types::ChunkConfig;
use crate::validate_sculpt_surface;
use glam::{Vec2, Vec3};
use painting::pixel_codec;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const MALFORMED: &str = "malformed sculpt data";

/// Flat arrays over all chunks, one chunk after the other.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChunkData {
    /// Smallest, largest and desired face count of a chunk.
    sizes: [usize; 3],
    next_chunk_id: u32,
    /// ID and number of vertices, faces and seam links of each chunk.
    #[serde(with = "pixel_codec")]
    chunks: Vec<[u32; 4]>,
    #[serde(with = "pixel_codec")]
    positions: Vec<[f32; 3]>,
    #[serde(with = "pixel_codec")]
    normals: Vec<[f32; 3]>,
    /// One for each hard vertex.
    #[serde(with = "pixel_codec")]
    hard: Vec<u8>,
    /// Empty if nothing is masked.
    #[serde(with = "pixel_codec")]
    mask: Vec<f32>,
    /// Vertex numbers within the chunk.
    #[serde(with = "pixel_codec")]
    triangles: Vec<[u32; 3]>,
    /// Texture coordinate of the first corner at each vertex, or empty.
    #[serde(with = "pixel_codec")]
    uvs: Vec<[f32; 2]>,
    /// Corners with other texture coordinates than their vertex.
    #[serde(with = "pixel_codec")]
    uv_corners: Vec<u32>,
    #[serde(with = "pixel_codec")]
    uv_values: Vec<[f32; 2]>,
    /// Vertex, other chunk and vertex there.
    #[serde(with = "pixel_codec")]
    seams: Vec<[u32; 3]>,
    /// For each triangle the edge inside a four-sided face, or 3. Absent if there are
    /// only triangles.
    #[serde(default, skip_serializing_if = "Vec::is_empty", with = "pixel_codec")]
    diagonals: Vec<u8>,
    /// The other detail levels, if there are any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    levels: Option<LevelData>,
}

/// The next `count` values of an array.
fn take<'a, T>(rest: &mut &'a [T], count: usize) -> Result<&'a [T], &'static str> {
    let (taken, after) = rest.split_at_checked(count).ok_or(MALFORMED)?;
    *rest = after;
    Ok(taken)
}

impl ChunkedMesh {
    pub fn data(&self) -> ChunkData {
        let chunks: Vec<_> = self.chunks.values().map(|chunk| &**chunk).collect();
        let any = |test: fn(&TriMesh) -> bool| chunks.iter().any(|chunk| test(&chunk.mesh));
        let (hard, masked) = (any(TriMesh::has_hard), any(|m| m.masks().is_some()));
        let textured = any(|mesh| mesh.uvs().is_some());
        let mut data = ChunkData {
            sizes: [
                self.config.min_faces,
                self.config.max_faces,
                self.config.target_faces,
            ],
            next_chunk_id: self.next_chunk_id,
            chunks: Vec::with_capacity(chunks.len()),
            positions: Vec::new(),
            normals: Vec::new(),
            hard: Vec::new(),
            mask: Vec::new(),
            triangles: Vec::new(),
            uvs: Vec::new(),
            uv_corners: Vec::new(),
            uv_values: Vec::new(),
            seams: Vec::new(),
            diagonals: Vec::new(),
            levels: self.levels.as_ref().map(|levels| levels.data()),
        };
        let quads = any(TriMesh::has_quads);
        for chunk in chunks {
            let mesh = &chunk.mesh;
            if quads {
                let own = mesh.diagonals.iter().copied();
                let own = own.chain(std::iter::repeat(NO_DIAGONAL));
                data.diagonals.extend(own.take(chunk.face_count()));
            }
            let vertices = 0..chunk.vertex_count() as u32;
            data.chunks.push([
                chunk.id.0,
                vertices.end,
                chunk.face_count() as u32,
                chunk.seams.len() as u32,
            ]);
            data.positions
                .extend_from_slice(bytemuck::cast_slice(mesh.positions()));
            data.normals
                .extend_from_slice(bytemuck::cast_slice(mesh.normals()));
            if hard {
                data.hard
                    .extend(vertices.clone().map(|v| u8::from(mesh.is_hard(v))));
            }
            if masked {
                data.mask.extend(vertices.map(|v| mesh.mask(v)));
            }
            if textured {
                let base = data.uvs.len();
                let first_corner = data.triangles.len() as u32 * 3;
                data.uvs.resize(base + chunk.vertex_count(), [0.0; 2]);
                let mut seen = vec![false; chunk.vertex_count()];
                for (edge, &vertex) in mesh.triangles().as_flattened().iter().enumerate() {
                    let uv = mesh.uv(edge as u32).unwrap_or(Vec2::ZERO).to_array();
                    let first = &mut data.uvs[base + vertex as usize];
                    if !std::mem::replace(&mut seen[vertex as usize], true) {
                        *first = uv;
                    } else if first.map(f32::to_bits) != uv.map(f32::to_bits) {
                        data.uv_corners.push(first_corner + edge as u32);
                        data.uv_values.push(uv);
                    }
                }
            }
            data.triangles.extend_from_slice(mesh.triangles());
            let seams = chunk.seams.iter();
            data.seams
                .extend(seams.map(|seam| [seam.vertex, seam.chunk.0, seam.peer]));
        }
        data
    }

    /// Rebuild and check a surface from data that may be damaged.
    pub fn from_data(data: ChunkData) -> Result<Self, String> {
        let [min_faces, max_faces, target_faces] = data.sizes;
        let vertices = data.positions.len();
        let optional = |count: usize| count == 0 || count == vertices;
        if data.chunks.is_empty()
            || min_faces == 0
            || min_faces > target_faces
            || target_faces > max_faces
            || data.normals.len() != vertices
            || !optional(data.hard.len())
            || !optional(data.mask.len())
            || !optional(data.uvs.len())
            || ![0, data.triangles.len()].contains(&data.diagonals.len())
            || data.diagonals.iter().any(|edge| *edge > NO_DIAGONAL)
            || data.uv_corners.len() != data.uv_values.len()
            || !data.uv_corners.is_sorted()
            || u32::try_from(data.triangles.len().saturating_mul(3)).is_err()
            || data
                .uv_corners
                .last()
                .is_some_and(|&corner| corner as usize >= data.triangles.len() * 3)
            || (data.uvs.is_empty() && !data.uv_corners.is_empty())
        {
            return Err(MALFORMED.into());
        }
        struct Part<'a> {
            id: ChunkId,
            first_corner: u32,
            positions: &'a [[f32; 3]],
            normals: &'a [[f32; 3]],
            hard: &'a [u8],
            mask: &'a [f32],
            triangles: &'a [[u32; 3]],
            uvs: &'a [[f32; 2]],
            seams: &'a [[u32; 3]],
            diagonals: &'a [u8],
        }
        let (mut positions, mut normals) = (&data.positions[..], &data.normals[..]);
        let (mut hard, mut mask, mut uvs) = (&data.hard[..], &data.mask[..], &data.uvs[..]);
        let (mut triangles, mut seams) = (&data.triangles[..], &data.seams[..]);
        let mut diagonals = &data.diagonals[..];
        let mut work = data.rebuild_workspace();
        work.keep::<Part<'_>>(data.chunks.len());
        painting::memory::room_for(work.bytes())
            .map_err(|e| format!("Cannot rebuild the sculpt topology. {e}"))?;
        let mut parts = Vec::new();
        parts
            .try_reserve_exact(data.chunks.len())
            .map_err(|e| format!("Not enough memory for the sculpt chunks. {e}"))?;
        for &[id, vertices, faces, links] in &data.chunks {
            let (vertices, faces) = (vertices as usize, faces as usize);
            let hard_count = if data.hard.is_empty() { 0 } else { vertices };
            let mask_count = if data.mask.is_empty() { 0 } else { vertices };
            let uv_count = if data.uvs.is_empty() { 0 } else { vertices };
            let diagonal_count = if data.diagonals.is_empty() { 0 } else { faces };
            parts.push(Part {
                id: ChunkId(id),
                first_corner: (data.triangles.len() - triangles.len()) as u32 * 3,
                positions: take(&mut positions, vertices)?,
                normals: take(&mut normals, vertices)?,
                hard: take(&mut hard, hard_count)?,
                mask: take(&mut mask, mask_count)?,
                triangles: take(&mut triangles, faces)?,
                uvs: take(&mut uvs, uv_count)?,
                seams: take(&mut seams, links as usize)?,
                diagonals: take(&mut diagonals, diagonal_count)?,
            });
        }
        let ordered = parts.windows(2).all(|pair| pair[0].id < pair[1].id);
        if !ordered || !positions.is_empty() || !triangles.is_empty() || !seams.is_empty() {
            return Err(MALFORMED.into());
        }
        let build = |part: &Part| -> Result<SharedChunk, String> {
            let count = part.positions.len();
            let corners = part.triangles.as_flattened();
            if corners.iter().any(|&vertex| vertex as usize >= count)
                || part.seams.iter().any(|seam| seam[0] as usize >= count)
            {
                return Err(MALFORMED.into());
            }
            let mut corner_uvs: Vec<[Vec2; 3]> = Vec::new();
            if !part.uvs.is_empty() {
                let uv = |vertex: u32| Vec2::from_array(part.uvs[vertex as usize]);
                corner_uvs.extend(part.triangles.iter().map(|corners| corners.map(uv)));
                let end = part.first_corner + corners.len() as u32;
                let first = data
                    .uv_corners
                    .partition_point(|&corner| corner < part.first_corner);
                let own = data.uv_corners[first..]
                    .iter()
                    .zip(&data.uv_values[first..]);
                for (&corner, &uv) in own.take_while(|(corner, _)| **corner < end) {
                    let corner = (corner - part.first_corner) as usize;
                    corner_uvs[corner / 3][corner % 3] = Vec2::from_array(uv);
                }
            }
            let mut mesh = TriMesh::new(
                bytemuck::cast_slice::<_, Vec3>(part.positions).to_vec(),
                bytemuck::cast_slice::<_, Vec3>(part.normals).to_vec(),
                part.triangles.to_vec(),
                corner_uvs,
            )
            .map_err(|error| error.to_string())?;
            for (flags, &hard) in mesh.flags.iter_mut().zip(part.hard) {
                flags.set(VertexFlags::HARD, hard != 0);
            }
            mesh.mask = part.mask.to_vec();
            if part.diagonals.iter().any(|edge| *edge != NO_DIAGONAL) {
                mesh.diagonals = part.diagonals.to_vec();
            }
            mesh.drop_empty_mask();
            let mut chunk = MeshChunk::new(mesh);
            chunk.id = part.id;
            for &[vertex, other, peer] in part.seams {
                chunk.mesh.flags[vertex as usize].set(VertexFlags::SEAM, true);
                chunk.seams.push(Seam {
                    vertex,
                    chunk: ChunkId(other),
                    peer,
                });
            }
            let mut chunk = SharedChunk::from(chunk);
            chunk.mark_topology_changed();
            Ok(chunk)
        };
        let chunks = parts
            .par_iter()
            .map(|part| Ok((part.id, build(part)?)))
            .collect::<Result<_, String>>()?;
        let mut mesh = Self {
            chunks,
            next_chunk_id: data.next_chunk_id,
            config: ChunkConfig {
                min_faces,
                max_faces,
                target_faces,
            },
            ..Self::default()
        };
        mesh.recalculate_bounds();
        validate_sculpt_surface(&mesh).map_err(|error| error.to_string())?;
        if let Some(levels) = data.levels {
            mesh.levels = Some(Arc::new(Levels::from_data(levels, &mesh)?));
        }
        Ok(mesh)
    }
}

impl ChunkData {
    /// The flat arrays are already in memory. Keep room for all chunks, as
    /// different workers can be connecting their triangles at the same time.
    fn rebuild_workspace(&self) -> painting::memory::Workspace {
        use painting::memory::Workspace;
        let mut work = Workspace::default();
        let vertices = self.positions.len();
        let faces = self.triangles.len();
        work.keep::<MeshChunk>(self.chunks.len());
        work.keep::<(Vec3, Vec3)>(vertices);
        work.keep::<VertexFlags>(vertices);
        work.keep::<u32>(vertices);
        work.keep::<f32>(self.mask.len());
        work.keep::<[[u32; 3]; 2]>(faces); // triangles and twins
        if !self.uvs.is_empty() {
            work.keep::<[Vec2; 3]>(faces);
        }
        work.keep::<u8>(self.diagonals.len());
        work.keep::<Seam>(self.seams.len());
        // Two vertex offset tables and the outgoing edges in TriMesh::connect.
        let mut scratch = Workspace::default();
        scratch.keep::<[u32; 2]>(vertices);
        scratch.keep::<[u32; 3]>(faces);
        work.temporary = scratch.bytes();
        work
    }
}

#[cfg(all(test, feature = "bevy"))]
mod tests {
    use super::*;
    use crate::test_mesh;
    use bevy::prelude::{Cuboid, Mesh, Meshable, Sphere};

    #[test]
    fn a_surface_reads_back_exactly() {
        for source in [
            Sphere::new(1.0).mesh().uv(48, 24),
            Mesh::from(Cuboid::new(1.0, 2.0, 3.0)),
        ] {
            let mut mesh = test_mesh(&source, 100);
            let chunk = mesh.chunks.values_mut().next().unwrap();
            let mut vertices = 0..chunk.vertex_count() as u32;
            if let Some(vertex) = vertices.find(|&v| !chunk.mesh.is_seam(v)) {
                chunk.mesh.set_mask(vertex, 0.25);
            }
            let read = ChunkedMesh::from_data(mesh.data()).unwrap();
            assert!(read.same_authoritative_state(&mesh));
        }
    }

    #[test]
    fn four_sided_faces_read_back() {
        let mut mesh = test_mesh(&Mesh::from(Cuboid::new(1.0, 2.0, 3.0)), 100);
        let chunk = mesh.chunks.values_mut().next().unwrap();
        let twin = chunk.mesh.twin(0).unwrap();
        chunk.mesh.diagonals = vec![NO_DIAGONAL; chunk.face_count()];
        assert!(mesh.data().diagonals.is_empty());
        let chunk = mesh.chunks.values_mut().next().unwrap();
        chunk.mesh.diagonals[0] = 0;
        chunk.mesh.diagonals[twin as usize / 3] = (twin % 3) as u8;
        let data = mesh.data();
        let read = ChunkedMesh::from_data(data.clone()).unwrap();
        assert!(read.same_authoritative_state(&mesh));
        assert_eq!(read.surface().polygons().faces.len(), 11);
        for edit in [
            |data: &mut ChunkData| data.diagonals[3] = 4,
            |data: &mut ChunkData| data.diagonals.truncate(3),
        ] {
            let mut data = data.clone();
            edit(&mut data);
            assert!(ChunkedMesh::from_data(data).is_err());
        }
    }

    #[test]
    fn damaged_data_is_refused() {
        let mesh = test_mesh(&Sphere::new(1.0).mesh().uv(48, 24), 100);
        let good = mesh.data();
        assert!(good.chunks.len() > 3 && !good.uv_corners.is_empty());
        let edits: [fn(&mut ChunkData); 14] = [
            |data| data.sizes[0] = 0,
            |data| data.next_chunk_id = 1,
            |data| data.chunks.clear(),
            |data| data.chunks[0][1] += 1,
            |data| data.chunks[0][2] = u32::MAX,
            |data| data.chunks[1][0] = 0,
            |data| data.positions[7][1] = f32::NAN,
            |data| data.positions[7][1] = f32::INFINITY,
            |data| data.normals.truncate(5),
            |data| data.triangles[3][1] = u32::MAX,
            |data| data.triangles[3] = data.triangles[4],
            |data| data.uv_corners[0] = u32::MAX,
            |data| data.seams[2][2] += 1,
            |data| {
                data.seams.pop();
            },
        ];
        for (index, edit) in edits.into_iter().enumerate() {
            let mut data = good.clone();
            edit(&mut data);
            assert!(ChunkedMesh::from_data(data).is_err(), "edit {index}");
        }
    }
}
