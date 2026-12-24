//! Loop subdivision.

use super::{MAX_FACES, OperationError};
use crate::chunking::{ChunkedMesh, SurfaceMesh};
use crate::levels::{Step, Topology, refine_diagonals, refine_uvs};
use glam::Vec3;

/// Split every triangle in four and round the result. Masked vertices stay, and the
/// new ones between them lie on the old edges.
pub(super) fn subdivide(mesh: &ChunkedMesh) -> Result<SurfaceMesh, OperationError> {
    if mesh.total_face_count() * 4 > MAX_FACES {
        return Err(OperationError::TooLarge);
    }
    let old = mesh.surface();
    let mesh = Topology::of(old.positions.len(), old.triangles)
        .map_err(|e| OperationError::Invalid(e.to_string()))?;
    let step = Step::new(mesh);
    let normal = |vertex: u32| old.normals[vertex as usize];
    let normals = step.spread(&old.normals, |a, b, _| {
        (normal(a) + normal(b)).normalize_or(Vec3::Y)
    });
    let positions = step.round_masked(&old.positions, &old.mask);
    let fine = step.refine();
    Ok(SurfaceMesh {
        normals: fine.normals(&positions, |vertex| normals[vertex]),
        diagonals: refine_diagonals(&old.diagonals),
        // Rounding removes hard edges.
        hard: Vec::new(),
        mask: step.spread_mask(&old.mask),
        triangles: fine.triangles,
        uvs: refine_uvs(&old.uvs),
        positions,
    })
}
