//! The saved form of a polygon mesh.

use super::shading::RenderMesh;
use super::triangulate::triangulate;
use super::{Builder, Corner, PolyMesh};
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
        let mesh = &*mesh.compact();
        let faces = mesh.faces();
        let corners = || faces.clone().flat_map(|f| mesh.face(f));
        Self {
            positions: mesh.positions().iter().map(|p| p.to_array()).collect(),
            sizes: faces.clone().map(|f| mesh.face(f).len() as u32).collect(),
            smooth: faces.clone().map(|f| mesh.smooth(f).into()).collect(),
            vertices: corners().map(|c| c.vertex).collect(),
            hard: corners().map(|c| c.hard.into()).collect(),
            uvs: if mesh.has_uvs() {
                corners().map(|c| c.uv.to_array()).collect()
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
        let mut builder = Builder::new(self.sizes.len());
        let (mut at, mut face) = (0, Vec::new());
        for (size, smooth) in self.sizes.iter().zip(&self.smooth) {
            let range = at..at + *size as usize;
            at = range.end;
            face.clear();
            face.extend(range.map(|i| Corner {
                vertex: self.vertices[i],
                uv: self.uvs.get(i).map_or(Vec2::ZERO, |uv| Vec2::from(*uv)),
                hard: self.hard[i] == 1,
            }));
            builder.face(&face, *smooth == 1);
        }
        let positions: Vec<Vec3> = self.positions.iter().map(|p| Vec3::from(*p)).collect();
        let mesh = builder.checked(&positions, mapped);
        let mesh = mesh.map_err(|error| error.to_string())?;
        if mesh.vertex_count() != self.positions.len() {
            return Err("polygons with unused vertices".into());
        }
        Ok(mesh)
    }
}

/// The polygons in a project: a mesh to be saved, which is put into its saved form only
/// while the file is written, or that form as it was read.
#[derive(Clone, Debug)]
pub enum Polygons {
    Mesh(PolyMesh),
    Saved(PolygonDocument),
}

impl Polygons {
    pub fn restore(&self) -> Result<PolyMesh, String> {
        match self {
            Self::Mesh(mesh) => Ok(mesh.compact().into_owned()),
            Self::Saved(document) => document.restore(),
        }
    }
}

impl Serialize for Polygons {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Mesh(mesh) => PolygonDocument::new(mesh).serialize(serializer),
            Self::Saved(document) => document.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for Polygons {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        PolygonDocument::deserialize(deserializer).map(Self::Saved)
    }
}

/// Whether these triangles show these polygons, one after the other.
pub fn is_shown_by(mesh: &PolyMesh, shown: &RenderMesh) -> bool {
    if shown.indices.len() != mesh.triangle_count() * 3 {
        return false;
    }
    let mut next = shown.indices.iter();
    let (mut points, mut triangles) = (Vec::new(), Vec::new());
    mesh.faces().all(|face| {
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
