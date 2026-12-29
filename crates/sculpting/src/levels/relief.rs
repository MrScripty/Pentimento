//! What a sculpt adds to a coarser level, for baking it into textures.

use super::Levels;
use crate::chunking::{ChunkedMesh, SurfaceMesh};
use crate::operations::OperationError;
use glam::Vec3;
use rayon::prelude::*;

/// The detail of one level over the smooth surface of a lower one.
#[derive(Debug, Clone, PartialEq)]
pub struct Relief {
    /// The lower level, subdivided smoothly until it has the vertices and triangles of
    /// the higher one. Its normals are the directions of the heights, and its texture
    /// coordinates those of the higher level. It has no mask and no hard vertices.
    pub lower: SurfaceMesh,
    /// Distance of the higher level from `lower` along the normal of each vertex, in
    /// mesh units. Positive is outward.
    pub heights: Vec<f32>,
}

/// Measure the level `high` of a sculpt against the level `low`, both counted from 0.
///
/// Changes since the last change of level are part of the result. The surface itself
/// stays as it is. Detail that moved along the lower surface is measured where it is
/// now, so overhangs are flattened, as in any height map. To show the result on the
/// lower level itself, get that with [`super::LevelChange::Go`].
pub fn relief(mesh: &ChunkedMesh, high: usize, low: usize) -> Result<Relief, OperationError> {
    if low > high || high >= mesh.level_count() {
        return Err(OperationError::NoLevel);
    }
    let faces = match &mesh.levels {
        Some(levels) => levels.faces(levels.current.max(high)),
        None => mesh.total_face_count(),
    };
    crate::operations::room_for(Some(faces))?;
    let (mut levels, shape) = match &mesh.levels {
        Some(levels) => ((**levels).clone(), levels.gather_shape(mesh)?),
        None => Levels::starting_with(mesh)?,
    };
    let mut steps = levels.steps(levels.current.max(high));
    levels.keep(&steps, shape, mesh);
    let mut shapes = levels.shapes(&steps, high);
    let wanted = shapes.pop().ok_or(OperationError::NoLevel)?;
    let lowest = match low == high {
        true => wanted.clone(),
        false => shapes.swap_remove(low),
    };
    drop(shapes);
    let positions = steps[low..high]
        .iter()
        .fold(lowest, |shape, step| step.round(&shape));
    let topology = levels.topology(&mut steps, high);
    let normals = topology.normals(&positions, |_| Vec3::Y);
    let heights = (wanted.par_iter().zip(&positions).zip(&normals))
        .map(|((wanted, at), normal)| (*wanted - *at).dot(*normal))
        .collect();
    Ok(Relief {
        lower: SurfaceMesh {
            positions,
            normals,
            uvs: levels.uvs(high),
            triangles: topology.triangles,
            ..SurfaceMesh::default()
        },
        heights,
    })
}
