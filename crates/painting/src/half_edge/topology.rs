//! Topology query methods for HalfEdgeMesh.

use super::HalfEdgeMesh;
use super::types::{Face, FaceId, HalfEdge, HalfEdgeId, Vertex, VertexId};

impl HalfEdgeMesh {
    // ========================================================================
    // Accessors
    // ========================================================================

    /// Get vertex by ID
    pub fn vertex(&self, id: VertexId) -> Option<&Vertex> {
        self.vertices.get(id.0 as usize)
    }

    /// Get half-edge by ID
    pub fn half_edge(&self, id: HalfEdgeId) -> Option<&HalfEdge> {
        self.half_edges.get(id.0 as usize)
    }

    /// Get face by ID
    pub fn face(&self, id: FaceId) -> Option<&Face> {
        self.faces.get(id.0 as usize)
    }

    /// Get all vertices
    pub fn vertices(&self) -> &[Vertex] {
        &self.vertices
    }

    /// Get all half-edges
    pub fn half_edges(&self) -> &[HalfEdge] {
        &self.half_edges
    }

    /// Get all faces
    pub fn faces(&self) -> &[Face] {
        &self.faces
    }

    /// Number of vertices
    pub fn vertex_count(&self) -> usize {
        self.vertices.len()
    }

    /// Number of faces
    pub fn face_count(&self) -> usize {
        self.faces.len()
    }

    /// Number of edges (each edge has two half-edges, boundary edges have one)
    pub fn edge_count(&self) -> usize {
        // Count half-edges with twins + boundary half-edges
        let paired = self
            .half_edges
            .iter()
            .filter(|he| he.twin.is_some())
            .count();
        let boundary = self
            .half_edges
            .iter()
            .filter(|he| he.twin.is_none())
            .count();
        paired / 2 + boundary
    }

    // ========================================================================
    // Topology Queries
    // ========================================================================

    /// Visit every outgoing half-edge in the vertex's connected fan without
    /// allocating. A boundary can occur on either side of the arbitrary outgoing
    /// seed; it must not truncate the other side.
    pub fn for_each_outgoing(&self, vertex_id: VertexId, mut visit: impl FnMut(HalfEdgeId)) {
        let Some(start) = self.vertex(vertex_id).and_then(|v| v.outgoing_half_edge) else {
            return;
        };
        let live = |id: HalfEdgeId| {
            self.half_edge(id)
                .filter(|edge| edge.origin == vertex_id && edge.face.is_some())
        };
        // Symmetric twins make each rotation injective, so a walk either closes
        // or reaches a boundary. The bound only stops malformed twin cycles.
        let mut remaining = self.half_edges.len();
        let mut current = start;
        while let Some(edge) = live(current) {
            visit(current);
            remaining -= 1;
            match self.half_edge(edge.prev).and_then(|prev| prev.twin) {
                Some(next) if next == start || remaining == 0 => return,
                Some(next) => current = next,
                None => break,
            }
        }
        current = start;
        while let Some(next) = live(current)
            .and_then(|edge| self.half_edge(edge.twin?))
            .map(|twin| twin.next)
            .filter(|&next| next != start && remaining > 0 && live(next).is_some())
        {
            visit(next);
            remaining -= 1;
            current = next;
        }
    }

    /// Get all faces in the vertex's connected fan, including both boundary sides.
    pub fn get_vertex_faces(&self, vertex_id: VertexId) -> Vec<FaceId> {
        let mut faces = Vec::with_capacity(8);
        self.for_each_outgoing(vertex_id, |id| {
            faces.extend(self.half_edge(id).and_then(|edge| edge.face));
        });
        faces
    }

    /// Get all neighbors in the vertex's connected fan, including the incoming
    /// boundary neighbor which has no outgoing half-edge from this vertex.
    pub fn get_adjacent_vertices(&self, vertex_id: VertexId) -> Vec<VertexId> {
        let mut neighbors = Vec::with_capacity(8);
        self.for_each_outgoing(vertex_id, |id| {
            let edge = &self.half_edges[id.0 as usize];
            for adjacent in [edge.next, edge.prev] {
                if let Some(other) = self.half_edge(adjacent)
                    && !neighbors.contains(&other.origin)
                {
                    neighbors.push(other.origin);
                }
            }
        });
        neighbors
    }

    /// UV for a face corner. Legacy/raw meshes may store only per-vertex UVs.
    pub fn corner_uv(&self, edge: HalfEdgeId) -> Option<bevy::prelude::Vec2> {
        let edge = self.half_edge(edge)?;
        edge.corner_uv.or_else(|| self.vertex(edge.origin)?.uv)
    }

    /// Read a live triangle without allocating a temporary vertex vector.
    /// Returns None for tombstones, malformed cycles, or non-triangular faces.
    pub fn get_triangle_vertices(&self, face_id: FaceId) -> Option<[VertexId; 3]> {
        let start = self.face(face_id)?.half_edge;
        let a = self.half_edge(start)?;
        let b = self.half_edge(a.next)?;
        let c = self.half_edge(b.next)?;
        if a.face != Some(face_id)
            || b.face != Some(face_id)
            || c.face != Some(face_id)
            || a.next == start
            || b.next == start
            || c.next != start
        {
            return None;
        }
        Some([a.origin, b.origin, c.origin])
    }

    /// Get the vertices of a face in order
    pub fn get_face_vertices(&self, face_id: FaceId) -> Vec<VertexId> {
        // Maximum edges per face - prevents infinite loops on corrupted mesh
        const MAX_FACE_EDGES: usize = 100;

        let mut vertices = Vec::new();
        let face = match self.face(face_id) {
            Some(f) => f,
            None => return vertices,
        };

        let start_he = face.half_edge;

        // CONSISTENCY CHECK: Verify face's half_edge actually belongs to this face
        if let Some(he) = self.half_edge(start_he) {
            if he.face != Some(face_id) {
                // Check if this is expected (face was collapsed) vs unexpected (topology bug)
                if he.face.is_none() {
                    // Face was "removed" by edge collapse - half-edges are orphaned (face = None)
                    // This is expected; the face should be skipped during mesh iteration
                    // Files of earlier versions may contain such faces
                    tracing::trace!(
                        "Face {:?} was removed by collapse (half_edge {:?} is orphaned)",
                        face_id,
                        start_he
                    );
                } else {
                    // Half-edge belongs to a different face - this is a topology bug
                    tracing::warn!(
                        "Face {:?} has stale half_edge {:?} (belongs to face {:?}).",
                        face_id,
                        start_he,
                        he.face
                    );
                }
                return vertices; // Return empty rather than garbage
            }
        } else {
            tracing::warn!("Face {:?} has invalid half_edge {:?}", face_id, start_he);
            return vertices;
        }

        let mut current = start_he;
        let mut iterations = 0;

        loop {
            iterations += 1;
            if iterations > MAX_FACE_EDGES {
                tracing::warn!(
                    "Face {:?} traversal exceeded {} iterations, possible mesh corruption",
                    face_id,
                    MAX_FACE_EDGES
                );
                break;
            }

            if let Some(he) = self.half_edge(current) {
                vertices.push(he.origin);
                current = he.next;
            } else {
                break;
            }

            if current == start_he {
                break;
            }
        }

        vertices
    }

    /// Get the half-edges forming the boundary of a face
    pub fn get_face_half_edges(&self, face_id: FaceId) -> Vec<HalfEdgeId> {
        // Maximum edges per face - prevents infinite loops on corrupted mesh
        const MAX_FACE_EDGES: usize = 100;

        let mut edges = Vec::new();
        let face = match self.face(face_id) {
            Some(f) => f,
            None => return edges,
        };

        let start_he = face.half_edge;

        // CONSISTENCY CHECK: Verify face's half_edge actually belongs to this face
        if let Some(he) = self.half_edge(start_he) {
            if he.face != Some(face_id) {
                // Check if this is expected (face was collapsed) vs unexpected (topology bug)
                if he.face.is_none() {
                    // Face was removed by collapse - expected during tessellation
                    tracing::trace!(
                        "get_face_half_edges: Face {:?} was removed by collapse",
                        face_id
                    );
                } else {
                    // Half-edge belongs to different face - topology bug
                    tracing::warn!(
                        "get_face_half_edges: Face {:?} has stale half_edge {:?} (belongs to face {:?})",
                        face_id,
                        start_he,
                        he.face
                    );
                }
                return edges;
            }
        } else {
            return edges;
        }

        let mut current = start_he;
        let mut iterations = 0;

        loop {
            iterations += 1;
            if iterations > MAX_FACE_EDGES {
                tracing::warn!(
                    "Face {:?} half-edge traversal exceeded {} iterations, possible mesh corruption",
                    face_id,
                    MAX_FACE_EDGES
                );
                break;
            }

            edges.push(current);
            if let Some(he) = self.half_edge(current) {
                current = he.next;
            } else {
                break;
            }

            if current == start_he {
                break;
            }
        }

        edges
    }

    /// Get the destination vertex of a half-edge
    pub fn get_half_edge_dest(&self, he_id: HalfEdgeId) -> Option<VertexId> {
        let he = self.half_edge(he_id)?;
        let next = self.half_edge(he.next)?;
        Some(next.origin)
    }

    /// Check if a vertex is on the boundary
    pub fn is_boundary_vertex(&self, vertex_id: VertexId) -> bool {
        let Some(vertex) = self.vertex(vertex_id) else {
            return false;
        };
        if vertex.outgoing_half_edge.is_none() {
            return true; // Isolated vertex
        }
        let mut boundary = false;
        self.for_each_outgoing(vertex_id, |id| {
            let edge = &self.half_edges[id.0 as usize];
            boundary |= edge.twin.is_none()
                || self
                    .half_edge(edge.prev)
                    .is_some_and(|prev| prev.twin.is_none());
        });
        boundary
    }
}
