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

    /// The vertices in boundary order. Removed or damaged faces give an empty list.
    pub fn get_face_vertices(&self, face_id: FaceId) -> Vec<VertexId> {
        self.face_loop(face_id, |edge| edge.origin)
    }

    /// The half-edges in boundary order. Removed or damaged faces give an empty list.
    pub fn get_face_half_edges(&self, face_id: FaceId) -> Vec<HalfEdgeId> {
        self.face_loop(face_id, |edge| edge.id)
    }

    /// Each step must point back to its predecessor. A loop that enters a
    /// different cycle will fail that check on its first repeated edge.
    /// Never return the prefix of a broken ring as a smaller polygon.
    fn face_loop<T>(&self, id: FaceId, item: impl Fn(&HalfEdge) -> T) -> Vec<T> {
        let Some(face) = self.face(id) else {
            return Vec::new();
        };
        let start = face.half_edge;
        let Some(first) = self.half_edge(start) else {
            return Vec::new();
        };
        // Edge collapse leaves an orphan as the marker for a removed face.
        if first.face.is_none() {
            return Vec::new();
        }
        let mut items = Vec::new();
        let mut current = start;
        let mut previous = first.prev;
        while let Some(edge) = self.half_edge(current) {
            if edge.id != current
                || edge.face != Some(id)
                || edge.prev != previous
                || self.vertex(edge.origin).is_none()
            {
                break;
            }
            items.push(item(edge));
            previous = current;
            current = edge.next;
            if current == start {
                if previous == first.prev && items.len() >= 3 {
                    return items;
                }
                break;
            }
        }
        tracing::warn!("Face {id:?} has a broken boundary at {current:?}");
        Vec::new()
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
