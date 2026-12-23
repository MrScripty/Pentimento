//! Validation derives incidence from every live face, independently of ring walks.

use std::collections::{HashMap, HashSet};

use super::HalfEdgeMesh;
use super::types::{FaceId, HalfEdgeError, HalfEdgeId, VertexId};

impl HalfEdgeMesh {
    /// Inspect all live face cycles without modifying the mesh. Tombstones left
    /// by a collapse are admitted; malformed live geometry is never discarded.
    pub(crate) fn live_face_cycles(&self) -> Result<Vec<(FaceId, Vec<HalfEdgeId>)>, HalfEdgeError> {
        let invalid = |reason: &str| HalfEdgeError::InvalidTopology(reason.into());
        let mut cycles = Vec::new();
        let mut visited = HashSet::new();
        let mut directed = HashSet::new();
        let mut facets = HashSet::new();
        for (i, face) in self.faces.iter().enumerate() {
            if face.id != FaceId(i as u32) {
                return Err(invalid("Face ID/index mismatch"));
            }
            let first = self
                .half_edge(face.half_edge)
                .ok_or_else(|| invalid("Invalid face start"))?;
            if first.face.is_none() {
                continue;
            }
            let mut edges = Vec::new();
            let mut vertices = HashSet::new();
            let mut current = face.half_edge;
            loop {
                let edge = self
                    .half_edge(current)
                    .ok_or_else(|| invalid("Invalid face half-edge"))?;
                if edge.id != current || edge.face != Some(face.id) || !visited.insert(current) {
                    return Err(invalid("Inconsistent or repeated face half-edge"));
                }
                if self.vertex(edge.origin).is_none_or(|v| v.id != edge.origin)
                    || !vertices.insert(edge.origin)
                {
                    return Err(invalid("Invalid or repeated face vertex"));
                }
                let next = self
                    .half_edge(edge.next)
                    .ok_or_else(|| invalid("Invalid next edge"))?;
                let prev = self
                    .half_edge(edge.prev)
                    .ok_or_else(|| invalid("Invalid previous edge"))?;
                if next.prev != current || prev.next != current {
                    return Err(invalid("Broken next/previous cycle"));
                }
                if !directed.insert((edge.origin, next.origin)) {
                    return Err(HalfEdgeError::NonManifoldEdge);
                }
                edges.push(current);
                current = edge.next;
                if current == face.half_edge {
                    break;
                }
            }
            if edges.len() < 3 {
                return Err(invalid("Face has fewer than three vertices"));
            }
            // Editable faces are unique facets, not overlapping copies of the
            // same facet with opposite winding. Such a two-cell surface has
            // parallel link incidences and cannot be represented after a split.
            let mut facet: Vec<_> = vertices.into_iter().collect();
            facet.sort_by_key(|id| id.0);
            if !facets.insert(facet) {
                return Err(invalid(
                    "Duplicate face vertices (including reversed winding)",
                ));
            }
            cycles.push((face.id, edges));
        }
        for (i, edge) in self.half_edges.iter().enumerate() {
            if edge.id != HalfEdgeId(i as u32) {
                return Err(invalid("Half-edge ID/index mismatch"));
            }
            if edge.face.is_some() && !visited.contains(&edge.id) {
                return Err(invalid("Live half-edge is not reachable from its face"));
            }
        }
        Ok(cycles)
    }

    /// Validate live connectivity in every build, including outgoing references,
    /// edge ownership, complete twin pairing and face next/previous cycles.
    ///
    /// The edge map already indexes every directed edge, so proving that map
    /// exact costs one lookup per edge and no per-face allocation.
    pub fn validate(&self) -> Result<(), HalfEdgeError> {
        let invalid = |reason: &str| HalfEdgeError::InvalidTopology(reason.into());
        let live = |id: HalfEdgeId| self.half_edge(id).filter(|edge| edge.face.is_some());
        let mut live_edges = 0;
        for (i, face) in self.faces.iter().enumerate() {
            if face.id != FaceId(i as u32) {
                return Err(invalid("Face ID/index mismatch"));
            }
            let first = self
                .half_edge(face.half_edge)
                .ok_or_else(|| invalid("Invalid face start"))?;
            if first.face.is_none() {
                continue; // Collapse tombstone.
            }
            let mut length = 0;
            // The face across every edge so far, while it is one and the same.
            let mut across = None;
            let mut current = face.half_edge;
            loop {
                let edge = self
                    .half_edge(current)
                    .ok_or_else(|| invalid("Invalid face half-edge"))?;
                if edge.id != current
                    || edge.face != Some(face.id)
                    || length > self.half_edges.len()
                {
                    return Err(invalid("Inconsistent or repeated face half-edge"));
                }
                if self.vertex(edge.origin).is_none_or(|v| v.id != edge.origin) {
                    return Err(invalid("Invalid or repeated face vertex"));
                }
                let next = self
                    .half_edge(edge.next)
                    .ok_or_else(|| invalid("Invalid next edge"))?;
                let prev = self
                    .half_edge(edge.prev)
                    .ok_or_else(|| invalid("Invalid previous edge"))?;
                if next.prev != current || prev.next != current {
                    return Err(invalid("Broken next/previous cycle"));
                }
                // Repeated corners are found by walking the rest of the cycle.
                let mut other = edge.next;
                for _ in 0..self.half_edges.len() {
                    if other == current {
                        break;
                    }
                    let Some(corner) = self.half_edge(other) else {
                        break; // Reported when the outer walk arrives here.
                    };
                    if corner.origin == edge.origin {
                        return Err(invalid("Invalid or repeated face vertex"));
                    }
                    other = corner.next;
                }
                match self.edge_map.get(&(edge.origin, next.origin)) {
                    Some(&owner) if owner == current => {}
                    Some(&owner)
                        if live(owner).is_some_and(|o| {
                            o.origin == edge.origin
                                && self.get_half_edge_dest(owner) == Some(next.origin)
                        }) =>
                    {
                        return Err(HalfEdgeError::NonManifoldEdge);
                    }
                    _ => return Err(invalid("Edge map does not match live faces")),
                }
                let twin = edge.twin.and_then(live);
                match (edge.twin, twin) {
                    (None, _) => {
                        if self.edge_map.contains_key(&(next.origin, edge.origin)) {
                            return Err(invalid("Twin pairing does not match live incidence"));
                        }
                    }
                    (Some(id), Some(twin))
                        if twin.origin == next.origin
                            && twin.twin == Some(current)
                            && self.get_half_edge_dest(id) == Some(edge.origin) => {}
                    _ => return Err(invalid("Twin pairing does not match live incidence")),
                }
                let opposite = twin.and_then(|twin| twin.face);
                if length == 0 {
                    across = opposite;
                } else if across != opposite {
                    across = None;
                }
                length += 1;
                current = edge.next;
                if current == face.half_edge {
                    break;
                }
            }
            if length < 3 {
                return Err(invalid("Face has fewer than three vertices"));
            }
            // Editable faces are unique facets, not overlapping copies of the
            // same facet with opposite winding. Such a two-cell surface has
            // parallel link incidences and cannot be represented after a split.
            // Unique directed edges leave full adjacency as the only such case.
            if let Some(opposite) = across
                && self.get_face_vertices(opposite).len() == length
            {
                return Err(invalid(
                    "Duplicate face vertices (including reversed winding)",
                ));
            }
            live_edges += length;
        }
        let mut incident = vec![false; self.vertices.len()];
        let mut owned = 0;
        for (i, edge) in self.half_edges.iter().enumerate() {
            if edge.id != HalfEdgeId(i as u32) {
                return Err(invalid("Half-edge ID/index mismatch"));
            }
            if edge.face.is_some() {
                owned += 1;
                *incident
                    .get_mut(edge.origin.0 as usize)
                    .ok_or_else(|| invalid("Invalid or repeated face vertex"))? = true;
            }
        }
        if owned != live_edges {
            return Err(invalid("Live half-edge is not reachable from its face"));
        }
        if self.edge_map.len() != live_edges {
            return Err(invalid("Edge map does not match live faces"));
        }
        for (i, vertex) in self.vertices.iter().enumerate() {
            if vertex.id != VertexId(i as u32) {
                return Err(invalid("Vertex ID/index mismatch"));
            }
            let valid_outgoing = vertex
                .outgoing_half_edge
                .and_then(live)
                .is_some_and(|edge| edge.origin == vertex.id);
            if incident[i] != valid_outgoing
                || (!incident[i] && vertex.outgoing_half_edge.is_some())
            {
                return Err(invalid("Invalid outgoing half-edge"));
            }
        }
        Ok(())
    }

    pub fn validate_connectivity(&self) -> Result<(), String> {
        self.validate().map_err(|error| error.to_string())
    }

    /// A manifold vertex has one connected link: a cycle in the interior or a
    /// path on the boundary. Self-intersection is a separate geometric property.
    pub fn check_manifold(&self) -> Result<(), ManifoldError> {
        self.validate()
            .map_err(|error| ManifoldError::InvalidTopology(error.to_string()))?;
        let cycles = self
            .live_face_cycles()
            .map_err(|error| ManifoldError::InvalidTopology(error.to_string()))?;
        // Each face contributes an undirected edge (previous, next) to the link
        // of each corner. Build from all faces, never from an arbitrary fan seed.
        let mut links: HashMap<VertexId, HashMap<VertexId, Vec<VertexId>>> = HashMap::new();
        let mut face_counts: HashMap<VertexId, usize> = HashMap::new();
        for (_, edges) in cycles {
            for id in edges {
                let edge = &self.half_edges[id.0 as usize];
                let prev = self.half_edges[edge.prev.0 as usize].origin;
                let next = self.half_edges[edge.next.0 as usize].origin;
                let link = links.entry(edge.origin).or_default();
                link.entry(prev).or_default().push(next);
                link.entry(next).or_default().push(prev);
                *face_counts.entry(edge.origin).or_default() += 1;
            }
        }
        for (vertex, link) in links {
            let ends = link
                .values()
                .filter(|neighbors| neighbors.len() == 1)
                .count();
            let is_boundary = ends != 0;
            let mut visited = HashSet::new();
            let mut stack = vec![*link.keys().next().unwrap()];
            while let Some(neighbor) = stack.pop() {
                if visited.insert(neighbor) {
                    stack.extend(link[&neighbor].iter().copied());
                }
            }
            if visited.len() != link.len()
                || (ends != 0 && ends != 2)
                || link
                    .values()
                    .any(|neighbors| neighbors.is_empty() || neighbors.len() > 2)
            {
                return Err(ManifoldError::NonManifoldVertex {
                    vertex_id: vertex,
                    ring_vertices: link.len(),
                    ring_faces: face_counts[&vertex],
                    is_boundary,
                });
            }
        }
        Ok(())
    }

    /// Compatibility predicate. This now checks complete incidence; sampling two
    /// traversals of the same fan cannot establish manifoldness.
    pub fn is_likely_manifold(&self) -> bool {
        self.check_manifold().is_ok()
    }
}

/// Error types for manifold validation.
#[derive(Debug, Clone, PartialEq)]
pub enum ManifoldError {
    /// Live face connectivity is malformed.
    InvalidTopology(String),
    /// An edge is shared by more than 2 faces
    NonManifoldEdge {
        edge_id: super::types::HalfEdgeId,
        reason: String,
    },
    /// A vertex has a broken ring structure
    NonManifoldVertex {
        vertex_id: super::types::VertexId,
        ring_vertices: usize,
        ring_faces: usize,
        is_boundary: bool,
    },
    /// A vertex has valence less than 3
    InvalidValence {
        vertex_id: super::types::VertexId,
        valence: usize,
    },
}

impl std::fmt::Display for ManifoldError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidTopology(reason) => write!(f, "Invalid topology: {reason}"),
            Self::NonManifoldEdge { edge_id, reason } => {
                write!(f, "Non-manifold edge {:?}: {}", edge_id, reason)
            }
            Self::NonManifoldVertex {
                vertex_id,
                ring_vertices,
                ring_faces,
                is_boundary,
            } => {
                write!(
                    f,
                    "Non-manifold vertex {:?}: {} ring vertices, {} ring faces (boundary={})",
                    vertex_id, ring_vertices, ring_faces, is_boundary
                )
            }
            Self::InvalidValence { vertex_id, valence } => {
                write!(
                    f,
                    "Invalid valence at vertex {:?}: {} < 3",
                    vertex_id, valence
                )
            }
        }
    }
}

impl std::error::Error for ManifoldError {}
