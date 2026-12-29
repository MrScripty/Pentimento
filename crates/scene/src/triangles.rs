//! Portable, editable triangle data. Arrays use the render vertex order so
//! seams, vertex colors and joint weights can all use the same index.
use super::{IndexDocument, MeshDocument};
use serde::{Deserialize, Serialize};

/// Positions are object-local metres. Faces have counterclockwise winding.
/// Omit indices for a triangle list and normals to generate them on insertion.
#[cfg_attr(feature = "agent", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct TriangleMesh {
    pub positions: Vec<[f32; 3]>,
    pub indices: Option<Vec<u32>>,
    pub normals: Option<Vec<[f32; 3]>>,
    pub uv0: Option<Vec<[f32; 2]>>,
    pub uv1: Option<Vec<[f32; 2]>>,
    pub tangents: Option<Vec<[f32; 4]>>,
    /// Linear RGBA per vertex.
    pub colors: Option<Vec<[f32; 4]>>,
}

impl From<MeshDocument> for TriangleMesh {
    fn from(mesh: MeshDocument) -> Self {
        Self {
            positions: mesh.positions,
            indices: match mesh.indices {
                IndexDocument::None => None,
                IndexDocument::U16(v) => Some(v.into_iter().map(u32::from).collect()),
                IndexDocument::U32(v) => Some(v),
            },
            normals: mesh.normals,
            uv0: mesh.uv0,
            uv1: mesh.uv1,
            tangents: mesh.tangents,
            colors: mesh.colors,
        }
    }
}

impl TryFrom<TriangleMesh> for MeshDocument {
    type Error = String;
    fn try_from(mesh: TriangleMesh) -> Result<Self, Self::Error> {
        let mut document = Self {
            positions: mesh.positions,
            indices: mesh
                .indices
                .map(IndexDocument::U32)
                .unwrap_or(IndexDocument::None),
            normals: mesh.normals,
            uv0: mesh.uv0,
            uv1: mesh.uv1,
            tangents: mesh.tangents,
            colors: None,
        };
        document.set_colors(mesh.colors)?;
        document.validate()?;
        if document.normals.is_none() {
            let mut rendered = document.restore();
            rendered.compute_normals();
            document = Self::capture(&rendered)?;
        }
        Ok(document)
    }
}

impl MeshDocument {
    pub(crate) fn set_colors(&mut self, colors: Option<Vec<[f32; 4]>>) -> Result<(), String> {
        if let Some(values) = &colors
            && (values.len() != self.positions.len()
                || values.iter().flatten().any(|v| !(0.0..=1.0).contains(v)))
        {
            return Err("Supply one linear RGBA color in [0, 1] per vertex".into());
        }
        self.colors = colors;
        Ok(())
    }
}

impl MeshDocument {
    /// Build the spatial index directly in render order. No copy of tangents,
    /// normals, secondary UVs, or per-vertex colors is needed for picking.
    pub(crate) fn ray_mesh(&self) -> Result<painting::RayMesh, String> {
        let count = match &self.indices {
            IndexDocument::None => self.positions.len(),
            IndexDocument::U16(indices) => indices.len(),
            IndexDocument::U32(indices) => indices.len(),
        } / 3;
        let bytes = (self.positions.len() as u64)
            .saturating_mul(20)
            .saturating_add((count as u64).saturating_mul(80));
        painting::memory::room_for(bytes).map_err(|e| e.to_string())?;
        let triangles = match &self.indices {
            IndexDocument::None => (0..count as u32)
                .map(|i| [i * 3, i * 3 + 1, i * 3 + 2])
                .collect(),
            IndexDocument::U16(indices) => indices
                .as_chunks::<3>()
                .0
                .iter()
                .map(|t| t.map(u32::from))
                .collect(),
            IndexDocument::U32(indices) => indices.as_chunks::<3>().0.to_vec(),
        };
        let positions = self
            .positions
            .iter()
            .copied()
            .map(bevy::math::Vec3::from)
            .collect();
        painting::RayMesh::new(positions, triangles, self.uv0.clone().unwrap_or_default())
            .map_err(|e| e.to_string())
    }
}
