//! Reading a surface from a render mesh.

use super::{BuildError, ChunkedMesh, SurfaceMesh};
use crate::safety::{SafetyError, validate_sculpt_surface};
use crate::trimesh::{area_normal, corner_weighted};
use crate::types::ChunkConfig;
use bevy::mesh::{Indices, Mesh, PrimitiveTopology, VertexAttributeValues};
use glam::{DVec3, Vec2, Vec3};
use rayon::prelude::*;
use std::hash::{BuildHasher, BuildHasherDefault};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ImportError {
    #[error("only complete triangle lists with positions can be sculpted")]
    Unsupported,
    #[error(transparent)]
    Build(#[from] BuildError),
    #[error(transparent)]
    Surface(#[from] SafetyError),
}

impl ChunkedMesh {
    /// Prepare a render mesh for sculpting.
    ///
    /// Vertices at the same place are joined, so the surface is continuous across
    /// texture seams and hard edges. Parts that only touch, along an edge or at a
    /// point, stay separate there. Where the surface would still be invalid, the
    /// connections of the mesh are kept as they are.
    pub fn from_bevy_mesh(mesh: &Mesh) -> Result<Self, ImportError> {
        let mut result = Self::import(mesh, true, false);
        // Few meshes need the other ways, so they are only tried when the usual one fails.
        for (weld, part) in [(true, true), (false, false), (false, true)] {
            if !matches!(&result, Err(error) if *error != ImportError::Unsupported) {
                break;
            }
            result = Self::import(mesh, weld, part);
        }
        result
    }

    fn import(mesh: &Mesh, weld: bool, part: bool) -> Result<Self, ImportError> {
        let mut surface = SurfaceMesh::from_bevy_mesh(mesh, weld)?;
        if part {
            surface.part_touching_sheets();
        }
        let config = ChunkConfig::for_faces(surface.triangles.len());
        let mesh = surface.into_chunks(config)?;
        validate_sculpt_surface(&mesh)?;
        Ok(mesh)
    }
}

impl SurfaceMesh {
    /// Read positions, normals, texture coordinates and triangles. With `weld`,
    /// vertices less than about 1e-6 apart become one, and a vertex whose
    /// originals had different normals becomes hard.
    pub fn from_bevy_mesh(mesh: &Mesh, weld: bool) -> Result<Self, ImportError> {
        if mesh.primitive_topology() != PrimitiveTopology::TriangleList {
            return Err(ImportError::Unsupported);
        }
        let positions = mesh
            .attribute(Mesh::ATTRIBUTE_POSITION)
            .and_then(VertexAttributeValues::as_float3)
            .ok_or(ImportError::Unsupported)?;
        let positions: &[Vec3] = bytemuck::cast_slice(positions);
        let mut normals: Vec<Vec3> = mesh
            .attribute(Mesh::ATTRIBUTE_NORMAL)
            .and_then(VertexAttributeValues::as_float3)
            .map_or_else(
                || vec![Vec3::Y; positions.len()],
                |normals| bytemuck::cast_slice(normals).to_vec(),
            );
        let uvs: Option<&[Vec2]> = match mesh.attribute(Mesh::ATTRIBUTE_UV_0) {
            Some(VertexAttributeValues::Float32x2(uvs)) => Some(bytemuck::cast_slice(uvs)),
            _ => None,
        };
        let mut triangles: Vec<[u32; 3]> = match mesh.indices() {
            Some(Indices::U16(indices)) if indices.len() % 3 == 0 => indices
                .as_chunks::<3>()
                .0
                .iter()
                .map(|t| [t[0].into(), t[1].into(), t[2].into()])
                .collect(),
            Some(Indices::U32(indices)) if indices.len() % 3 == 0 => {
                bytemuck::cast_slice(indices).to_vec()
            }
            None if positions.len().is_multiple_of(3) => {
                let count = u32::try_from(positions.len()).map_err(|_| ImportError::Unsupported)?;
                (0..count).step_by(3).map(|i| [i, i + 1, i + 2]).collect()
            }
            _ => return Err(ImportError::Unsupported),
        };
        if normals.len() != positions.len()
            || uvs.is_some_and(|uvs| uvs.len() != positions.len())
            || !positions.par_iter().all(|p| p.is_finite())
            || !normals.par_iter().all(|n| n.is_finite())
            || !uvs.unwrap_or_default().par_iter().all(|uv| uv.is_finite())
            || !triangles
                .par_iter()
                .all(|t| t.iter().all(|&v| (v as usize) < positions.len()))
        {
            return Err(BuildError::Attributes.into());
        }
        let mut uvs = uvs.map_or_else(Vec::new, |uvs| {
            let corners = triangles.par_iter();
            corners.map(|t| t.map(|v| uvs[v as usize])).collect()
        });
        let mut hard = Vec::new();
        if weld {
            let joined = weld_positions(positions);
            for (vertex, &first) in joined.iter().enumerate() {
                let [a, b] = [vertex, first as usize].map(|v| normals[v].normalize_or_zero());
                if vertex != first as usize && a.dot(b) < 0.999 {
                    hard.resize(positions.len(), false);
                    hard[first as usize] = true;
                }
            }
            let corners = triangles.as_flattened_mut().par_iter_mut();
            corners.for_each(|v| *v = joined[*v as usize]);
            // Faces without width, such as those of an inset of zero, are gone now. The
            // faces beside them meet instead.
            let whole = |[a, b, c]: &[u32; 3]| a != b && b != c && c != a;
            if !triangles.par_iter().all(whole) {
                if !uvs.is_empty() {
                    let kept = uvs.iter().zip(&triangles).filter(|(_, t)| whole(t));
                    uvs = kept.map(|(uvs, _)| *uvs).collect();
                }
                triangles.retain(whole);
            }
        }
        let valid = triangles.par_iter().all(|corners| {
            let normal = area_normal(corners.map(|v| positions[v as usize]));
            normal.is_finite() && normal.normalize_or_zero() != Vec3::ZERO
        });
        if !valid {
            return Err(BuildError::Degenerate.into());
        }
        if !hard.is_empty() {
            // The first original describes only one side of a hard vertex.
            let mut sums = vec![DVec3::ZERO; positions.len()];
            for corners in &triangles {
                if corners.iter().all(|&v| !hard[v as usize]) {
                    continue;
                }
                let at = corners.map(|v| positions[v as usize]);
                let normal = area_normal(at).normalize_or_zero();
                for i in 0..3 {
                    let share = corner_weighted(normal, at[i], at[(i + 1) % 3], at[(i + 2) % 3]);
                    sums[corners[i] as usize] += share.as_dvec3();
                }
            }
            for ((normal, sum), hard) in normals.iter_mut().zip(sums).zip(&hard) {
                if let Some(sum) = sum.try_normalize().filter(|_| *hard) {
                    *normal = sum.as_vec3();
                }
            }
        }
        Ok(Self {
            positions: positions.to_vec(),
            normals,
            hard,
            mask: Vec::new(),
            triangles,
            uvs,
            ..Default::default()
        })
    }
}

/// The first vertex at the place of each vertex, on a grid of 1e-6.
fn weld_positions(positions: &[Vec3]) -> Vec<u32> {
    // Round: typical coordinates such as 0.5 must not lie between two cells.
    let cell = |v: u32| (positions[v as usize].to_array()).map(|x| (x * 1e6).round() as i64);
    // Sorting by hash brings equal places together without a table of all cells.
    let hasher = BuildHasherDefault::<std::hash::DefaultHasher>::default();
    let mut order: Vec<(u64, u32)> = (0..positions.len() as u32)
        .into_par_iter()
        .map(|v| (hasher.hash_one(cell(v)), v))
        .collect();
    order.par_sort_unstable();
    let mut first: Vec<u32> = (0..positions.len() as u32).collect();
    for group in order.chunk_by(|a, b| a.0 == b.0) {
        for (i, &(_, vertex)) in group.iter().enumerate() {
            let same = group[..i].iter().find(|(_, v)| cell(*v) == cell(vertex));
            if let Some(&(_, same)) = same {
                first[vertex as usize] = same;
            }
        }
    }
    first
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::prelude::{Cuboid, Meshable, Plane3d, Sphere};

    #[test]
    fn joining_closes_texture_seams_and_marks_hard_edges() {
        let sphere = ChunkedMesh::from_bevy_mesh(&Sphere::new(1.0).mesh().uv(32, 16)).unwrap();
        let chunk = sphere.chunks.values().next().unwrap();
        assert_eq!(chunk.vertex_count(), 32 * 15 + 2);
        assert!(!chunk.mesh.has_hard());
        assert!((0..chunk.vertex_count() as u32).all(|v| !chunk.mesh.is_open(v)));
        assert!((0..chunk.vertex_count() as u32).any(|v| chunk.mesh.is_uv_seam_vertex(v)));

        let cube = Mesh::from(Cuboid::new(1.0, 2.0, 3.0));
        let cube = ChunkedMesh::from_bevy_mesh(&cube).unwrap();
        let mesh = &cube.chunks.values().next().unwrap().mesh;
        assert_eq!((mesh.vertex_count(), mesh.face_count()), (8, 12));
        for vertex in 0..8 {
            assert!(mesh.is_hard(vertex));
            // Every side counts the same, whatever its size.
            let corner = mesh.positions()[vertex as usize].signum() / 3f32.sqrt();
            assert!(mesh.normals()[vertex as usize].distance(corner) < 1e-6);
        }
    }

    #[test]
    fn faces_without_width_are_left_out() {
        let mut cube = Mesh::from(Cuboid::new(1.0, 2.0, 3.0));
        let Some(VertexAttributeValues::Float32x3(positions)) =
            cube.attribute(Mesh::ATTRIBUTE_POSITION)
        else {
            panic!()
        };
        let (count, first) = (positions.len() as u32, positions[0]);
        let mut thin = Mesh::from(Cuboid::new(1.0, 1.0, 1.0));
        thin.insert_attribute(Mesh::ATTRIBUTE_POSITION, vec![first; 24]);
        cube.merge(&thin).unwrap();
        assert!(cube.count_vertices() as u32 > count);
        let cube = ChunkedMesh::from_bevy_mesh(&cube).unwrap();
        assert_eq!(
            (cube.total_vertex_count(), cube.total_face_count()),
            (8, 12)
        );
    }

    #[test]
    fn parts_that_touch_stay_separate() {
        // Three sheets on one line would share an edge if they were joined.
        let mut mesh = Mesh::from(Plane3d::default().mesh().size(1.0, 1.0));
        for turn in [2.0f32, 4.0] {
            let mut other = Mesh::from(Plane3d::default().mesh().size(1.0, 1.0));
            other.translate_by(Vec3::X * 0.5);
            other.rotate_by(glam::Quat::from_rotation_z(turn));
            if turn == 2.0 {
                mesh.translate_by(Vec3::X * 0.5);
            }
            mesh.merge(&other).unwrap();
        }
        let joined = SurfaceMesh::from_bevy_mesh(&mesh, true).unwrap();
        let unique: std::collections::BTreeSet<_> =
            joined.triangles.as_flattened().iter().collect();
        assert_eq!(unique.len(), 8);
        let imported = ChunkedMesh::from_bevy_mesh(&mesh).unwrap();
        assert_eq!(imported.total_vertex_count(), 12);
    }

    #[test]
    fn triangle_soup_keeps_its_corner_uvs_and_welds_for_sculpting() {
        let mut mesh = Mesh::from(Cuboid::new(1.0, 1.0, 1.0));
        let indexed = SurfaceMesh::from_bevy_mesh(&mesh, true).unwrap();
        mesh.duplicate_vertices();
        assert!(mesh.indices().is_none());
        let unindexed = SurfaceMesh::from_bevy_mesh(&mesh, true).unwrap();
        assert_eq!(unindexed.uvs, indexed.uvs);
        let sculpt = ChunkedMesh::from_bevy_mesh(&mesh).unwrap();
        assert_eq!(sculpt.total_face_count(), 12);
        assert_eq!(sculpt.total_vertex_count(), 8);
    }

    #[test]
    fn malformed_meshes_are_refused() {
        let good = Mesh::from(Cuboid::new(1.0, 1.0, 1.0));
        let mut no_area = good.clone();
        no_area.remove_indices();
        no_area.insert_attribute(
            Mesh::ATTRIBUTE_POSITION,
            (0..24).map(|i| [i as f32, 0.0, 0.0]).collect::<Vec<_>>(),
        );
        no_area.insert_indices(Indices::U32((0..24).collect()));
        assert_eq!(
            ChunkedMesh::from_bevy_mesh(&no_area).unwrap_err(),
            ImportError::Build(BuildError::Degenerate)
        );
        let mut bad_index = good.clone();
        bad_index.insert_indices(Indices::U32(vec![0, 1, 99]));
        assert_eq!(
            ChunkedMesh::from_bevy_mesh(&bad_index).unwrap_err(),
            ImportError::Build(BuildError::Attributes)
        );
        let mut points = Mesh::from(bevy::prelude::Rectangle::new(1.0, 1.0));
        points.remove_indices();
        assert_eq!(
            ChunkedMesh::from_bevy_mesh(&points).unwrap_err(),
            ImportError::Unsupported
        );
    }
}
