//! Geometry moved by painted height.
//!
//! See the README next to this file for how vertices move and why it stays closed.

mod finer;
mod height_map;
mod offset;
mod polygons;
mod shown;
#[cfg(test)]
mod tests;
mod whole;

pub use finer::splits_for;
pub use height_map::HeightMap;
pub use offset::{Side, offset, settle};
pub use polygons::{displaced_polygons, triangles_when_divided};
pub use shown::{Piece, ShownHit, ShownSurface};
pub use whole::Whole;

use crate::surface_mesh::SurfaceMesh;
use glam::{Vec2, Vec3};

/// The vertices of a render mesh, which has several at one place wherever normals or
/// texture coordinates differ.
#[derive(Clone, Debug)]
pub struct Vertices {
    positions: Vec<Vec3>,
    normals: Vec<Vec3>,
    tangents: Vec<[f32; 4]>,
    uvs: Vec<Vec2>,
    uv1: Vec<Vec2>,
    /// Empty for a mesh without colours.
    colors: Vec<[f32; 4]>,
    /// Number of each vertex's place.
    welds: Vec<u32>,
    places: u32,
}

impl Vertices {
    /// `None` if the attributes do not belong to the render mesh of `mesh`.
    pub fn new(
        mesh: &SurfaceMesh,
        positions: &[[f32; 3]],
        normals: &[[f32; 3]],
        tangents: &[[f32; 4]],
        uvs: &[[f32; 2]],
    ) -> Option<Self> {
        let count = positions.len();
        if [normals.len(), tangents.len(), uvs.len()] != [count; 3] {
            return None;
        }
        // Vertices without a triangle have no place on the surface. They are not shown,
        // so sharing one more place does no harm.
        let mut places = mesh.vertex_count() as u32;
        let mut welds = vec![places; count];
        places += 1;
        for face in 0..mesh.face_count() as u32 {
            for (corner, place) in mesh
                .render_corners(face)
                .into_iter()
                .zip(mesh.triangle(face))
            {
                *welds.get_mut(corner as usize)? = place;
            }
        }
        let points = |values: &[[f32; 3]]| values.iter().map(|v| Vec3::from(*v)).collect();
        Some(Self {
            positions: points(positions),
            normals: points(normals),
            tangents: tangents.to_vec(),
            uvs: uvs.iter().map(|uv| Vec2::from(*uv)).collect(),
            uv1: Vec::new(),
            colors: Vec::new(),
            welds,
            places,
        })
    }

    /// Preserve a second texture layout through subdivision.
    pub fn with_uv1(mut self, uvs: &[[f32; 2]]) -> Self {
        if uvs.len() == self.positions.len() {
            self.uv1 = uvs.iter().copied().map(Vec2::from).collect();
        }
        self
    }

    /// The same with a colour for every vertex.
    pub fn with_colors(mut self, colors: &[[f32; 4]]) -> Self {
        if colors.len() == self.positions.len() {
            self.colors = colors.to_vec();
        }
        self
    }

    /// Add the vertex halfway between two.
    fn push_between(&mut self, a: usize, b: usize) {
        self.positions
            .push((self.positions[a] + self.positions[b]) * 0.5);
        let normal = self.normals[a] + self.normals[b];
        self.normals
            .push(normal.try_normalize().unwrap_or(self.normals[a]));
        let ([ax, ay, az, side], [bx, by, bz, _]) = (self.tangents[a], self.tangents[b]);
        let tangent = Vec3::new(ax + bx, ay + by, az + bz);
        let tangent = tangent.try_normalize().unwrap_or(Vec3::new(ax, ay, az));
        self.tangents.push([tangent.x, tangent.y, tangent.z, side]);
        self.uvs.push((self.uvs[a] + self.uvs[b]) * 0.5);
        if !self.uv1.is_empty() {
            self.uv1.push((self.uv1[a] + self.uv1[b]) * 0.5);
        }
        if !self.colors.is_empty() {
            let (a, b) = (self.colors[a], self.colors[b]);
            let mean = std::array::from_fn(|i| (a[i] + b[i]) * 0.5);
            self.colors.push(mean);
        }
        self.welds.push(0);
    }
}
