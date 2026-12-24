//! Selections of vertices, edges or faces, and what follows from them.

use super::links::Topology;
use super::patch::Picked;
use glam::Vec3;
use std::collections::{BinaryHeap, HashSet};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Element {
    #[default]
    Vertex,
    Edge,
    Face,
}

/// Selected elements of one kind. The others follow: an edge between selected
/// vertices, a face with only selected edges, the vertices of a selected face.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Selection {
    kind: Element,
    picked: Vec<bool>,
    count: usize,
    /// Elements in the order they were clicked.
    clicked: Vec<u32>,
}

fn count_of(topology: Topology, kind: Element) -> usize {
    match kind {
        Element::Vertex => topology.mesh.vertex_count(),
        Element::Edge => topology.edge_count(),
        Element::Face => topology.mesh.face_count(),
    }
}

impl Selection {
    pub fn none(topology: Topology, kind: Element) -> Self {
        Self {
            kind,
            picked: vec![false; count_of(topology, kind)],
            count: 0,
            clicked: Vec::new(),
        }
    }
    pub fn all(topology: Topology, kind: Element) -> Self {
        Self::from_flags(kind, vec![true; count_of(topology, kind)])
    }
    fn from_flags(kind: Element, picked: Vec<bool>) -> Self {
        Self {
            kind,
            count: picked.iter().filter(|p| **p).count(),
            picked,
            clicked: Vec::new(),
        }
    }
    pub fn of(topology: Topology, kind: Element, items: impl IntoIterator<Item = u32>) -> Self {
        let mut selection = Self::none(topology, kind);
        for item in items {
            selection.set(item, true);
        }
        selection
    }
    pub fn kind(&self) -> Element {
        self.kind
    }
    pub fn count(&self) -> usize {
        self.count
    }
    pub fn is_empty(&self) -> bool {
        self.count == 0
    }
    pub fn has(&self, item: u32) -> bool {
        self.picked[item as usize]
    }
    pub fn items(&self) -> impl Iterator<Item = u32> + '_ {
        let picked = self.picked.iter().enumerate();
        picked.filter(|(_, p)| **p).map(|(i, _)| i as u32)
    }
    pub fn set(&mut self, item: u32, on: bool) {
        let place = &mut self.picked[item as usize];
        if *place != on {
            *place = on;
            self.count = if on { self.count + 1 } else { self.count - 1 };
        }
        self.clicked.retain(|c| *c != item);
    }
    /// Select or release an element and remember that it was clicked last.
    pub fn click(&mut self, item: u32, on: bool) {
        self.set(item, on);
        if on {
            self.clicked.push(item);
        }
    }
    /// The elements clicked first and last that are still selected.
    pub fn first(&self) -> Option<u32> {
        self.clicked.first().copied()
    }
    pub fn last(&self) -> Option<u32> {
        self.clicked.last().copied()
    }
    pub fn invert(&self) -> Self {
        Self::from_flags(self.kind, self.picked.iter().map(|p| !p).collect())
    }

    pub fn vertices(&self, topology: Topology) -> Vec<bool> {
        let mesh = topology.mesh;
        let mut out = vec![false; mesh.vertex_count()];
        match self.kind {
            Element::Vertex => return self.picked.clone(),
            Element::Edge => {
                for edge in self.items() {
                    for vertex in topology.ends(edge) {
                        out[vertex as usize] = true;
                    }
                }
            }
            Element::Face => {
                for face in self.items() {
                    for corner in mesh.face(face) {
                        out[corner.vertex as usize] = true;
                    }
                }
            }
        }
        out
    }
    pub fn edges(&self, topology: Topology) -> Vec<bool> {
        match self.kind {
            Element::Vertex => (0..topology.edge_count() as u32)
                .map(|e| topology.ends(e).iter().all(|v| self.has(*v)))
                .collect(),
            Element::Edge => self.picked.clone(),
            Element::Face => {
                let mut out = vec![false; topology.edge_count()];
                for face in self.items() {
                    for edge in topology.face_edges(face) {
                        out[edge as usize] = true;
                    }
                }
                out
            }
        }
    }
    pub fn faces(&self, topology: Topology) -> Vec<bool> {
        let mesh = topology.mesh;
        let faces = 0..mesh.face_count() as u32;
        match self.kind {
            Element::Vertex => faces
                .map(|f| mesh.face(f).iter().all(|c| self.has(c.vertex)))
                .collect(),
            Element::Edge => faces
                .map(|f| topology.face_edges(f).all(|e| self.has(e)))
                .collect(),
            Element::Face => self.picked.clone(),
        }
    }
    /// The same selection as elements of another kind.
    pub fn converted(&self, topology: Topology, kind: Element) -> Self {
        if kind == self.kind {
            return self.clone();
        }
        let flags = match kind {
            Element::Vertex => self.vertices(topology),
            Element::Edge => self.edges(topology),
            Element::Face => self.faces(topology),
        };
        Self::from_flags(kind, flags)
    }
    /// What a tool left selected, as elements of this kind.
    pub fn from_picked(topology: Topology, kind: Element, picked: &Picked) -> Self {
        let own = match picked {
            Picked::Vertices(v) => Self::of(topology, Element::Vertex, v.iter().copied()),
            Picked::Edges(e) => {
                let edges = e.iter().filter_map(|[a, b]| topology.edge_between(*a, *b));
                Self::of(topology, Element::Edge, edges)
            }
            Picked::Faces(f) => Self::of(topology, Element::Face, f.iter().copied()),
        };
        own.converted(topology, kind)
    }

    /// Add every element that touches the selection.
    pub fn grown(&self, topology: Topology) -> Self {
        let vertices = self.vertices(topology);
        let on = |v: u32| vertices[v as usize];
        let flags = match self.kind {
            Element::Vertex => (0..vertices.len() as u32)
                .map(|v| {
                    on(v)
                        || topology
                            .vertex_edges(v)
                            .iter()
                            .any(|&e| on(topology.across(e, v)))
                })
                .collect(),
            Element::Edge => (0..topology.edge_count() as u32)
                .map(|e| topology.ends(e).into_iter().any(on))
                .collect(),
            Element::Face => (0..topology.mesh.face_count() as u32)
                .map(|f| topology.mesh.face(f).iter().any(|c| on(c.vertex)))
                .collect(),
        };
        Self::from_flags(self.kind, flags)
    }
    /// Release every element that touches something not selected.
    pub fn shrunk(&self, topology: Topology) -> Self {
        self.invert().grown(topology).invert()
    }
    /// Everything joined to the selection.
    pub fn linked(&self, topology: Topology) -> Self {
        let mut reached = self.vertices(topology);
        let mut open: Vec<u32> = (0..reached.len() as u32)
            .filter(|v| reached[*v as usize])
            .collect();
        while let Some(vertex) = open.pop() {
            for &edge in topology.vertex_edges(vertex) {
                let next = topology.across(edge, vertex);
                if !std::mem::replace(&mut reached[next as usize], true) {
                    open.push(next);
                }
            }
        }
        Self::from_flags(Element::Vertex, reached).converted(topology, self.kind)
    }
}

/// The edges that continue an edge in both directions: straight on where four edges
/// meet, and along the border of an open surface.
pub fn edge_loop(topology: Topology, edge: u32) -> Vec<u32> {
    let border = topology.is_border(edge);
    let step = |edge: u32, vertex: u32| -> Option<u32> {
        let around = topology.vertex_edges(vertex);
        if border {
            let mut borders = around.iter().filter(|e| topology.is_border(**e));
            let (a, b) = (*borders.next()?, *borders.next()?);
            return (borders.next().is_none()).then_some(if a == edge { b } else { a });
        }
        if around.len() != 4 {
            return None;
        }
        let near: HashSet<u32> = topology.edge_faces(edge).collect();
        let mut opposite = around
            .iter()
            .copied()
            .filter(|&e| topology.edge_faces(e).all(|f| !near.contains(&f)));
        let found = opposite.next()?;
        (opposite.next().is_none() && !topology.is_border(found)).then_some(found)
    };
    let mut seen = HashSet::from([edge]);
    let mut found = vec![edge];
    for start in topology.ends(edge) {
        let (mut edge, mut vertex) = (edge, start);
        while let Some(next) = step(edge, vertex) {
            if !seen.insert(next) {
                break;
            }
            found.push(next);
            vertex = topology.across(next, vertex);
            edge = next;
        }
    }
    found
}

/// Opposite edges across four-sided faces, with the faces between them.
pub struct EdgeRing {
    /// Ends of the edges; the first ends lie on one side of the ring.
    pub rails: Vec<[u32; 2]>,
    /// `faces[i]` lies between rails `i` and `i + 1`, or the first for the last face
    /// of a closed ring. A corner of the face is at the first end of rail `i`.
    pub corners: Vec<u32>,
    pub closed: bool,
}

pub fn edge_ring(topology: Topology, edge: u32) -> EdgeRing {
    let quad = |corner: u32| topology.mesh.face(topology.face_of(corner)).len() == 4;
    let mut seen = HashSet::new();
    // Go on from a corner whose edge is a rail; the face of the corner comes next.
    let mut walk = |start: Option<u32>| {
        let mut found = Vec::new();
        let mut at = start;
        while let Some(corner) = at.filter(|c| quad(*c) && seen.insert(topology.face_of(*c))) {
            found.push(corner);
            at = topology.twin(topology.next(topology.next(corner)));
            if at == start {
                return (found, true);
            }
        }
        (found, false)
    };
    let corners = topology.edge_corners(edge);
    let first = corners[0];
    let ends = |corner: u32| {
        [
            topology.vertex(corner),
            topology.vertex(topology.next(corner)),
        ]
    };
    let far = |corner: u32| {
        let opposite = topology.next(topology.next(corner));
        [
            topology.vertex(topology.next(opposite)),
            topology.vertex(opposite),
        ]
    };
    let (ahead, closed) = walk(Some(first));
    if closed {
        return EdgeRing {
            rails: ahead.iter().map(|c| ends(*c)).collect(),
            corners: ahead,
            closed,
        };
    }
    let (back, _) = walk(topology.twin(first));
    // Seen from the other side the rails run the other way.
    let mut rails: Vec<[u32; 2]> = back
        .iter()
        .rev()
        .map(|c| {
            let [a, b] = far(*c);
            [b, a]
        })
        .collect();
    let mut order: Vec<u32> = back
        .iter()
        .rev()
        .map(|c| topology.next(topology.next(*c)))
        .collect();
    rails.push(ends(first));
    rails.extend(ahead.iter().map(|c| far(*c)));
    order.extend(ahead);
    EdgeRing {
        rails,
        corners: order,
        closed: false,
    }
}

/// How much of a movement reaches each vertex: all for selected ones, and less with
/// the distance along the surface up to `radius`.
pub fn soft_weights(topology: Topology, selected: &[bool], radius: f32) -> Vec<(u32, f32)> {
    #[derive(PartialEq)]
    struct Reach(f32, u32, u32);
    impl Eq for Reach {}
    impl Ord for Reach {
        fn cmp(&self, other: &Self) -> std::cmp::Ordering {
            (other.0.total_cmp(&self.0)).then(other.1.cmp(&self.1))
        }
    }
    impl PartialOrd for Reach {
        fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
            Some(self.cmp(other))
        }
    }
    let picked = (0..selected.len() as u32).filter(|v| selected[*v as usize]);
    if radius.is_nan() || radius <= 0.0 {
        return picked.map(|v| (v, 1.0)).collect();
    }
    let mesh = topology.mesh;
    let mut open: BinaryHeap<Reach> = picked.map(|v| Reach(0.0, v, v)).collect();
    let mut done = vec![false; selected.len()];
    let mut out = Vec::with_capacity(open.len());
    while let Some(Reach(distance, vertex, source)) = open.pop() {
        if std::mem::replace(&mut done[vertex as usize], true) {
            continue;
        }
        let near = 1.0 - distance / radius;
        out.push((vertex, near * near * (3.0 - 2.0 * near)));
        for &edge in topology.vertex_edges(vertex) {
            let next = topology.across(edge, vertex);
            if !done[next as usize] {
                // Straight to the selected vertex, not along the edges in between.
                let distance: f32 = Vec3::distance(mesh.position(next), mesh.position(source));
                if distance < radius {
                    open.push(Reach(distance, next, source));
                }
            }
        }
    }
    out
}
