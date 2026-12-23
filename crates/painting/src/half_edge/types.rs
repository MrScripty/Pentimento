//! Type definitions for the half-edge mesh data structure.

use bevy::prelude::*;

/// Type-safe vertex identifier
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct VertexId(pub u32);

/// Type-safe half-edge identifier
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct HalfEdgeId(pub u32);

/// Type-safe face identifier
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FaceId(pub u32);

/// A vertex in the half-edge mesh
#[derive(Debug, Clone, PartialEq)]
pub struct Vertex {
    pub id: VertexId,
    pub position: Vec3,
    pub normal: Vec3,
    /// Representative/fallback UV. Imported UV0 is authoritative on face corners.
    pub uv: Option<Vec2>,
    /// One outgoing half-edge from this vertex (arbitrary choice if multiple)
    pub outgoing_half_edge: Option<HalfEdgeId>,
    /// Original index in the source Bevy mesh (for attribute mapping)
    pub source_index: u32,
    /// Whether the source gave this vertex several normals, as at the edges of a
    /// cube. `normal` is then their average, for tools that move the vertex, and
    /// [`shading_normal`] gives the normal each face shows.
    pub hard: bool,
}

/// Faces around a hard vertex that turn less than this shade as one surface.
const HARD_ANGLE_COS: f32 = 0.766; // 40 degrees

/// Share of a face in the normal of its corner `at`: the face normal weighted by
/// the angle of the corner, so slivers and the choice of diagonals do not tilt it.
pub fn corner_weighted(normal: Vec3, at: Vec3, next: Vec3, previous: Vec3) -> Vec3 {
    normal * (next - at).angle_between(previous - at).max(0.0)
}

/// Normal shown at a hard vertex by a face, given the [`corner_weighted`] normals
/// of all faces around the vertex. It does not depend on the order of the faces.
pub fn shading_normal(face: Vec3, around: impl IntoIterator<Item = Vec3>) -> Vec3 {
    around
        .into_iter()
        .filter(|normal| normal.dot(face) >= HARD_ANGLE_COS * normal.length())
        .map(|normal| normal.as_dvec3())
        .sum::<bevy::math::DVec3>()
        .try_normalize()
        .map_or(face, |normal| normal.as_vec3())
}

/// A half-edge in the mesh
///
/// Each edge in the mesh is represented by two half-edges pointing in opposite
/// directions. Half-edges store connectivity information for traversing the mesh.
#[derive(Debug, Clone, PartialEq)]
pub struct HalfEdge {
    pub id: HalfEdgeId,
    /// The vertex this half-edge originates from
    pub origin: VertexId,
    /// UV at this face corner; independent of the topological vertex at seams.
    pub corner_uv: Option<Vec2>,
    /// The opposite half-edge (None for boundary edges)
    pub twin: Option<HalfEdgeId>,
    /// The next half-edge around the face (counter-clockwise)
    pub next: HalfEdgeId,
    /// The previous half-edge around the face (counter-clockwise)
    pub prev: HalfEdgeId,
    /// The face this half-edge borders (None for boundary half-edges)
    pub face: Option<FaceId>,
}

/// A face (polygon) in the mesh
#[derive(Debug, Clone, PartialEq)]
pub struct Face {
    pub id: FaceId,
    /// One half-edge on the boundary of this face
    pub half_edge: HalfEdgeId,
    /// Cached face normal
    pub normal: Vec3,
}

/// Errors that can occur during half-edge mesh operations
#[derive(Debug, thiserror::Error)]
pub enum HalfEdgeError {
    #[error("Mesh has no position attribute")]
    NoPositions,
    #[error("Mesh has no indices")]
    NoIndices,
    #[error("Invalid mesh topology: {0}")]
    InvalidTopology(String),
    #[error("Non-manifold edge detected")]
    NonManifoldEdge,
}
