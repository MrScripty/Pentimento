//! Which faces meet at an edge or a vertex.

use super::{Corner, PolyMesh};
use glam::Vec3;

/// Edges of a mesh and the neighbourhood of its elements. It depends only on the
/// faces, so it stays valid while vertices move.
#[derive(Clone, Debug, Default)]
pub struct Links {
    /// Ends of every edge, the lower vertex first, in ascending order.
    edges: Vec<[u32; 2]>,
    corner_edge: Vec<u32>,
    corner_face: Vec<u32>,
    edge_corners: Lists,
    vertex_corners: Lists,
    vertex_edges: Lists,
}

/// Many short lists in one allocation.
#[derive(Clone, Debug, Default)]
struct Lists {
    starts: Vec<u32>,
    items: Vec<u32>,
}

impl Lists {
    /// Sort the numbers of `owners` into one list for each owner.
    fn new(count: usize, owners: impl Iterator<Item = u32> + Clone) -> Self {
        let mut starts = vec![0u32; count + 1];
        for owner in owners.clone() {
            starts[owner as usize + 1] += 1;
        }
        for i in 1..starts.len() {
            starts[i] += starts[i - 1];
        }
        let mut items = vec![0; starts[count] as usize];
        let mut next = starts.clone();
        for (item, owner) in owners.enumerate() {
            let place = &mut next[owner as usize];
            items[*place as usize] = item as u32;
            *place += 1;
        }
        Self { starts, items }
    }
    fn get(&self, i: u32) -> &[u32] {
        let i = i as usize;
        &self.items[self.starts[i] as usize..self.starts[i + 1] as usize]
    }
}

impl Links {
    pub fn new(mesh: &PolyMesh) -> Self {
        let corners = mesh.corners();
        let mut corner_face = vec![0; corners.len()];
        let mut ends = vec![[0u32; 2]; corners.len()];
        for face in 0..mesh.face_count() as u32 {
            let range = mesh.face_range(face);
            for corner in range.clone() {
                corner_face[corner as usize] = face;
                let next = if corner + 1 == range.end {
                    range.start
                } else {
                    corner + 1
                };
                let (a, b) = (
                    corners[corner as usize].vertex,
                    corners[next as usize].vertex,
                );
                ends[corner as usize] = [a.min(b), a.max(b)];
            }
        }
        let by_lower = Lists::new(mesh.vertex_count(), ends.iter().map(|e| e[0]));
        let mut edges = Vec::with_capacity(corners.len() / 2 + 1);
        let mut corner_edge = vec![0; corners.len()];
        let mut around: Vec<(u32, u32)> = Vec::new();
        for vertex in 0..mesh.vertex_count() as u32 {
            around.clear();
            around.extend(
                by_lower
                    .get(vertex)
                    .iter()
                    .map(|&c| (ends[c as usize][1], c)),
            );
            around.sort_unstable();
            for &(other, corner) in &around {
                if edges.last() != Some(&[vertex, other]) {
                    edges.push([vertex, other]);
                }
                corner_edge[corner as usize] = edges.len() as u32 - 1;
            }
        }
        let edge_corners = Lists::new(edges.len(), corner_edge.iter().copied());
        let vertex_corners = Lists::new(mesh.vertex_count(), corners.iter().map(|c| c.vertex));
        let mut vertex_edges =
            Lists::new(mesh.vertex_count(), edges.as_flattened().iter().copied());
        for item in &mut vertex_edges.items {
            *item /= 2;
        }
        Self {
            edges,
            corner_edge,
            corner_face,
            edge_corners,
            vertex_corners,
            vertex_edges,
        }
    }
    pub fn edges(&self) -> &[[u32; 2]] {
        &self.edges
    }
}

/// A mesh together with its links.
#[derive(Clone, Copy)]
pub struct Topology<'a> {
    pub mesh: &'a PolyMesh,
    pub links: &'a Links,
}

/// Corners around a vertex, counter-clockwise as seen from outside.
pub(crate) struct Fan {
    pub corners: Vec<u32>,
    /// The faces surround the vertex completely.
    pub closed: bool,
}

impl<'a> Topology<'a> {
    pub fn new(mesh: &'a PolyMesh, links: &'a Links) -> Self {
        debug_assert_eq!(mesh.corner_count(), links.corner_edge.len());
        Self { mesh, links }
    }
    pub fn edge_count(&self) -> usize {
        self.links.edges.len()
    }
    pub fn ends(&self, edge: u32) -> [u32; 2] {
        self.links.edges[edge as usize]
    }
    pub fn edge_points(&self, edge: u32) -> [Vec3; 2] {
        self.ends(edge).map(|v| self.mesh.position(v))
    }
    pub fn edge_between(&self, a: u32, b: u32) -> Option<u32> {
        self.links
            .edges
            .binary_search(&[a.min(b), a.max(b)])
            .ok()
            .map(|e| e as u32)
    }
    /// The end of an edge that is not `vertex`.
    pub fn across(&self, edge: u32, vertex: u32) -> u32 {
        let [a, b] = self.ends(edge);
        if a == vertex { b } else { a }
    }
    pub fn face_of(&self, corner: u32) -> u32 {
        self.links.corner_face[corner as usize]
    }
    /// The edge from a corner to the next one of its face.
    pub fn edge_of(&self, corner: u32) -> u32 {
        self.links.corner_edge[corner as usize]
    }
    pub fn corner(&self, corner: u32) -> &'a Corner {
        self.mesh.corner(corner)
    }
    pub fn vertex(&self, corner: u32) -> u32 {
        self.mesh.corner(corner).vertex
    }
    pub fn point(&self, corner: u32) -> Vec3 {
        self.mesh.position(self.vertex(corner))
    }
    pub fn next(&self, corner: u32) -> u32 {
        let range = self.mesh.face_range(self.face_of(corner));
        if corner + 1 == range.end {
            range.start
        } else {
            corner + 1
        }
    }
    pub fn previous(&self, corner: u32) -> u32 {
        let range = self.mesh.face_range(self.face_of(corner));
        if corner == range.start {
            range.end - 1
        } else {
            corner - 1
        }
    }
    /// Corners whose edge this is; one for each face at the edge.
    pub fn edge_corners(&self, edge: u32) -> &'a [u32] {
        self.links.edge_corners.get(edge)
    }
    pub fn vertex_corners(&self, vertex: u32) -> &'a [u32] {
        self.links.vertex_corners.get(vertex)
    }
    pub fn vertex_edges(&self, vertex: u32) -> &'a [u32] {
        self.links.vertex_edges.get(vertex)
    }
    pub fn face_edges(&self, face: u32) -> impl Iterator<Item = u32> + Clone + 'a {
        let links = self.links;
        self.mesh
            .face_range(face)
            .map(move |c| links.corner_edge[c as usize])
    }
    pub fn edge_faces(&self, edge: u32) -> impl Iterator<Item = u32> + Clone + 'a {
        let links = self.links;
        self.edge_corners(edge)
            .iter()
            .map(move |&c| links.corner_face[c as usize])
    }
    /// The same edge as seen from the face on its other side. `None` at the border
    /// and where the faces do not continue each other.
    pub fn twin(&self, corner: u32) -> Option<u32> {
        match self.edge_corners(self.edge_of(corner)) {
            &[a, b] if self.vertex(a) != self.vertex(b) => Some(if a == corner { b } else { a }),
            _ => None,
        }
    }
    pub fn is_border(&self, edge: u32) -> bool {
        self.edge_corners(edge).len() == 1
    }
    /// The edge shades as a crease because it is marked, or because nothing
    /// continues beyond it.
    pub fn is_crease(&self, edge: u32) -> bool {
        match self.edge_corners(edge) {
            &[a, b] => {
                self.vertex(a) == self.vertex(b)
                    || self.corner(a).hard
                    || self.corner(b).hard
                    || !self.mesh.smooth(self.face_of(a))
                    || !self.mesh.smooth(self.face_of(b))
            }
            _ => true,
        }
    }
    /// The corner at the same vertex, one face further counter-clockwise.
    pub(crate) fn left_of(&self, corner: u32) -> Option<u32> {
        self.twin(self.previous(corner))
    }
    /// The corner at the same vertex, one face further clockwise.
    pub(crate) fn right_of(&self, corner: u32) -> Option<u32> {
        self.twin(corner).map(|twin| self.next(twin))
    }
    /// All faces around a vertex in order, or `None` if they are not one fan.
    pub(crate) fn fan(&self, vertex: u32) -> Option<Fan> {
        let around = self.vertex_corners(vertex);
        let start = *around.first()?;
        let mut first = start;
        let mut closed = false;
        for _ in 0..around.len() {
            match self.right_of(first) {
                Some(right) if right == start => {
                    closed = true;
                    first = start;
                    break;
                }
                Some(right) => first = right,
                None => break,
            }
        }
        let mut corners = vec![first];
        while let Some(left) = self.left_of(*corners.last()?) {
            if left == first {
                break;
            }
            corners.push(left);
            if corners.len() > around.len() {
                return None;
            }
        }
        (corners.len() == around.len()).then_some(Fan { corners, closed })
    }
}

/// A number for some of many elements. Memory is touched only where it is used, so
/// a small edit of a large mesh stays cheap.
pub(crate) struct Slots(Vec<u32>);

impl Slots {
    pub fn new(count: usize) -> Self {
        Self(vec![0; count])
    }
    pub fn get(&self, i: u32) -> Option<u32> {
        self.0[i as usize].checked_sub(1)
    }
    pub fn set(&mut self, i: u32, value: u32) {
        self.0[i as usize] = value + 1;
    }
    pub fn has(&self, i: u32) -> bool {
        self.0[i as usize] != 0
    }
}
