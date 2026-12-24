//! The saved form of a polygon mesh.

use super::shading::RenderMesh;
use super::triangulate::triangulate;
use super::{Corner, NewFace, PolyMesh};
use glam::{Vec2, Vec3};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PolygonDocument {
    #[serde(with = "crate::pixel_codec")]
    positions: Vec<[f32; 3]>,
    /// Corners of each face.
    #[serde(with = "crate::pixel_codec")]
    sizes: Vec<u32>,
    #[serde(with = "crate::pixel_codec")]
    smooth: Vec<u8>,
    #[serde(with = "crate::pixel_codec")]
    vertices: Vec<u32>,
    #[serde(with = "crate::pixel_codec")]
    hard: Vec<u8>,
    /// Texture coordinates of the corners, or nothing.
    #[serde(
        with = "crate::pixel_codec",
        default,
        skip_serializing_if = "Vec::is_empty"
    )]
    uvs: Vec<[f32; 2]>,
}

impl PolygonDocument {
    pub fn new(mesh: &PolyMesh) -> Self {
        let corners = mesh.corners();
        let faces = 0..mesh.face_count() as u32;
        Self {
            positions: mesh.positions().iter().map(|p| p.to_array()).collect(),
            sizes: faces.clone().map(|f| mesh.face(f).len() as u32).collect(),
            smooth: faces.map(|f| mesh.smooth(f).into()).collect(),
            vertices: corners.iter().map(|c| c.vertex).collect(),
            hard: corners.iter().map(|c| c.hard.into()).collect(),
            uvs: if mesh.has_uvs() {
                corners.iter().map(|c| c.uv.to_array()).collect()
            } else {
                Vec::new()
            },
        }
    }

    /// Read the mesh back. Every vertex must be used, so that numbers stay the same.
    pub fn restore(&self) -> Result<PolyMesh, String> {
        let count = self.vertices.len();
        let total: u64 = self.sizes.iter().map(|n| *n as u64).sum();
        let mapped = !self.uvs.is_empty();
        if total != count as u64
            || self.smooth.len() != self.sizes.len()
            || self.hard.len() != count
            || mapped && self.uvs.len() != count
            || self.smooth.iter().chain(&self.hard).any(|flag| *flag > 1)
        {
            return Err("polygons with missing or surplus data".into());
        }
        let mut at = 0;
        let faces = self.sizes.iter().zip(&self.smooth).map(|(size, smooth)| {
            let range = at..at + *size as usize;
            at = range.end;
            let corner = |i: usize| Corner {
                vertex: self.vertices[i],
                uv: self.uvs.get(i).map_or(Vec2::ZERO, |uv| Vec2::from(*uv)),
                hard: self.hard[i] == 1,
            };
            NewFace {
                corners: range.map(corner).collect(),
                smooth: *smooth == 1,
            }
        });
        let positions: Vec<Vec3> = self.positions.iter().map(|p| Vec3::from(*p)).collect();
        let mesh =
            PolyMesh::from_faces(positions, faces, mapped).map_err(|error| error.to_string())?;
        if mesh.vertex_count() != self.positions.len() {
            return Err("polygons with unused vertices".into());
        }
        Ok(mesh)
    }
}

/// Whether these triangles show these polygons, one after the other.
pub fn is_shown_by(mesh: &PolyMesh, shown: &RenderMesh) -> bool {
    if shown.indices.len() != mesh.triangle_count() * 3 {
        return false;
    }
    let mut next = shown.indices.iter();
    let (mut points, mut triangles) = (Vec::new(), Vec::new());
    (0..mesh.face_count() as u32).all(|face| {
        points.clear();
        triangles.clear();
        points.extend(mesh.points(face));
        triangulate(&points, &mut triangles);
        triangles.as_flattened().iter().all(|i| {
            let place = next.next().and_then(|v| shown.positions.get(*v as usize));
            place.is_some_and(|place| Vec3::from(*place) == points[*i as usize])
        })
    })
}
