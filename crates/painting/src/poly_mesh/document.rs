//! The saved form of a polygon mesh.

use super::shading::RenderMesh;
use super::triangulate::{scratch_bytes, try_triangulate};
use super::{Builder, Corner, PolyMesh};
use crate::memory::Workspace;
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
        crate::memory::room_for(self.workspace().bytes()).map_err(|e| e.to_string())?;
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

    fn workspace(&self) -> Workspace {
        let mut work = polygon_storage(self.positions.len(), self.vertices.len(), self.sizes.len());
        // The builder holds a face at a time next to the paged result.
        let longest = self.sizes.iter().copied().max().unwrap_or_default() as u64;
        work.temporary = work
            .temporary
            .saturating_add(longest * size_of::<Corner>() as u64);
        work
    }
}

fn polygon_storage(vertices: usize, corners: usize, faces: usize) -> Workspace {
    let mut work = Workspace::default();
    work.keep::<Vec3>(vertices);
    work.keep::<super::Head>(faces);
    // Positions and face headers start as linear arrays and are copied into
    // pages. Corner pages move straight into the mesh.
    work.temporary = work.retained;
    work.keep::<Corner>(corners);
    work
}

/// The polygons in a project: a mesh to be saved, which is put into its saved form only
/// while the file is written, or that form as it was read.
#[derive(Clone, Debug)]
pub enum Polygons {
    Mesh(PolyMesh),
    Saved(PolygonDocument),
}

impl Polygons {
    /// Additional arrays needed to make these polygons editable.
    pub fn restore_workspace(&self) -> Workspace {
        match self {
            Self::Saved(document) => document.workspace(),
            Self::Mesh(mesh)
                if mesh.face_count() == mesh.face_slots()
                    && mesh.vertex_count() == mesh.vertex_slots() =>
            {
                Workspace::default()
            }
            Self::Mesh(mesh) => {
                let mut work =
                    polygon_storage(mesh.vertex_count(), mesh.corner_count(), mesh.face_count());
                work.temporary = work
                    .temporary
                    .saturating_add(mesh.vertex_slots() as u64 * 4);
                work
            }
        }
    }

    /// Whether the authored corners have texture coordinates, before rendering.
    pub fn has_uvs(&self) -> bool {
        match self {
            Self::Mesh(mesh) => mesh.has_uvs(),
            Self::Saved(document) => !document.uvs.is_empty(),
        }
    }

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
    matches_triangles(
        mesh,
        &shown.positions,
        shown.indices.iter().map(|&i| i as usize),
    )
}

/// Check a borrowed triangle stream without copying its other vertex attributes.
pub fn matches_triangles(
    mesh: &PolyMesh,
    positions: &[[f32; 3]],
    indices: impl Iterator<Item = usize>,
) -> bool {
    try_matches_triangles(mesh, positions, indices).unwrap_or(false)
}

/// Compare each saved face without committing an incomplete result when
/// triangulation runs out of memory.
pub fn try_matches_triangles(
    mesh: &PolyMesh,
    positions: &[[f32; 3]],
    mut indices: impl Iterator<Item = usize>,
) -> Result<bool, String> {
    let shortage = |e| format!("Not enough memory to verify the saved polygons. {e}");
    let (mut points, mut triangles) = (Vec::new(), Vec::new());
    for face in mesh.faces() {
        let size = mesh.face(face).len();
        let per_point = size_of::<Vec3>() + size_of::<[u32; 3]>();
        let bytes =
            scratch_bytes(size).saturating_add((size as u64).saturating_mul(per_point as u64));
        crate::memory::room_for(bytes).map_err(|e| e.to_string())?;
        points.clear();
        triangles.clear();
        points.try_reserve(size).map_err(shortage)?;
        points.extend(mesh.points(face));
        try_triangulate(&points, &mut triangles).map_err(shortage)?;
        if triangles.len() != points.len().saturating_sub(2) {
            return Ok(false);
        }
        for &i in triangles.as_flattened() {
            let place = indices.next().and_then(|v| positions.get(v));
            if !place.is_some_and(|place| Vec3::from(*place) == points[i as usize]) {
                return Ok(false);
            }
        }
    }
    Ok(indices.next().is_none())
}
