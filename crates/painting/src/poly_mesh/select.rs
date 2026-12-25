//! Selections of vertices, edges or faces, and what follows from them.

use super::links::Topology;
use super::patch::Picked;
use super::store::{Marks, Seen};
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
    picked: Marks,
    count: usize,
    /// Elements in the order they were clicked.
    clicked: Vec<u32>,
}

/// All elements of a kind have lower numbers than this.
fn slots(topology: Topology, kind: Element) -> usize {
    match kind {
        Element::Vertex => topology.mesh.vertex_slots(),
        Element::Edge => topology.edge_slots(),
        Element::Face => topology.mesh.face_slots(),
    }
}

fn exists(topology: Topology, kind: Element, item: u32) -> bool {
    match kind {
        Element::Vertex => topology.mesh.has_vertex(item),
        Element::Edge => topology.has_edge(item),
        Element::Face => topology.mesh.has_face(item),
    }
}

/// The elements of a kind that `on` accepts.
fn every(topology: Topology, kind: Element, on: impl Fn(u32) -> bool + Sync) -> Marks {
    Marks::of(slots(topology, kind), |item| {
        on(item) && exists(topology, kind, item)
    })
}

impl Selection {
    pub fn none(topology: Topology, kind: Element) -> Self {
        Self::from_marks(kind, Marks::new(slots(topology, kind)))
    }
    pub fn all(topology: Topology, kind: Element) -> Self {
        Self::from_marks(kind, every(topology, kind, |_| true))
    }
    fn from_marks(kind: Element, picked: Marks) -> Self {
        Self {
            kind,
            count: picked.count(),
            picked,
            clicked: Vec::new(),
        }
    }
    pub fn of(topology: Topology, kind: Element, items: impl IntoIterator<Item = u32>) -> Self {
        let limit = slots(topology, kind);
        let mut picked = Seen::new(limit);
        for item in items {
            picked.insert(item);
        }
        Self::from_marks(kind, picked.into_marks(limit))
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
        self.picked.has(item)
    }
    pub fn marks(&self) -> &Marks {
        &self.picked
    }
    /// The selected elements in ascending order.
    pub fn items(&self) -> impl Iterator<Item = u32> + '_ {
        self.picked.iter()
    }
    pub fn set(&mut self, item: u32, on: bool) {
        if self.picked.set(item, on) {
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
    pub fn invert(&self, topology: Topology) -> Self {
        let kind = self.kind;
        Self::from_marks(kind, every(topology, kind, |item| !self.has(item)))
    }
    /// The same selection after faces changed, if no selected element is gone. New
    /// elements are not selected.
    pub fn kept(&self, topology: Topology) -> Option<Self> {
        let limit = slots(topology, self.kind);
        let fits = |item| (item as usize) < limit && exists(topology, self.kind, item);
        self.items().all(fits).then(|| Self {
            picked: self.picked.with_limit(limit),
            ..self.clone()
        })
    }

    pub fn vertices(&self, topology: Topology) -> Marks {
        let mesh = topology.mesh;
        let mut out = Seen::new(mesh.vertex_slots());
        match self.kind {
            Element::Vertex => return self.picked.clone(),
            Element::Edge => {
                for vertex in self.items().flat_map(|edge| topology.ends(edge)) {
                    out.insert(vertex);
                }
            }
            Element::Face => {
                for corner in self.items().flat_map(|face| mesh.face(face)) {
                    out.insert(corner.vertex);
                }
            }
        }
        out.into_marks(mesh.vertex_slots())
    }
    pub fn edges(&self, topology: Topology) -> Marks {
        let mut out = Seen::new(topology.edge_slots());
        match self.kind {
            Element::Vertex => {
                for vertex in self.items() {
                    for &edge in topology.vertex_edges(vertex) {
                        // Once for both of its ends.
                        let [low, high] = topology.ends(edge);
                        if low == vertex && self.has(high) {
                            out.insert(edge);
                        }
                    }
                }
            }
            Element::Edge => return self.picked.clone(),
            Element::Face => {
                for edge in self.items().flat_map(|face| topology.face_edges(face)) {
                    out.insert(edge);
                }
            }
        }
        out.into_marks(topology.edge_slots())
    }
    pub fn faces(&self, topology: Topology) -> Marks {
        let mesh = topology.mesh;
        let mut out = Seen::new(mesh.face_slots());
        // The first corner of a face speaks for all.
        let mut look = |corner: u32, whole: &dyn Fn(u32) -> bool| {
            let face = topology.face_of(corner);
            if mesh.face_range(face).start == corner && whole(face) {
                out.insert(face);
            }
        };
        match self.kind {
            Element::Vertex => {
                let whole = |face: u32| mesh.face(face).iter().all(|c| self.has(c.vertex));
                for vertex in self.items() {
                    for &corner in topology.vertex_corners(vertex) {
                        look(corner, &whole);
                    }
                }
            }
            Element::Edge => {
                let whole = |face: u32| topology.face_edges(face).all(|e| self.has(e));
                for edge in self.items() {
                    for &corner in topology.edge_corners(edge) {
                        look(corner, &whole);
                    }
                }
            }
            Element::Face => return self.picked.clone(),
        }
        out.into_marks(mesh.face_slots())
    }
    /// The same selection as elements of another kind.
    pub fn converted(&self, topology: Topology, kind: Element) -> Self {
        if kind == self.kind {
            return self.clone();
        }
        let marks = match kind {
            Element::Vertex => self.vertices(topology),
            Element::Edge => self.edges(topology),
            Element::Face => self.faces(topology),
        };
        Self::from_marks(kind, marks)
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
        let limit = slots(topology, self.kind);
        let mut out = Seen::new(limit);
        for vertex in vertices.iter() {
            match self.kind {
                Element::Vertex => {
                    out.insert(vertex);
                    for &edge in topology.vertex_edges(vertex) {
                        out.insert(topology.across(edge, vertex));
                    }
                }
                Element::Edge => {
                    for &edge in topology.vertex_edges(vertex) {
                        out.insert(edge);
                    }
                }
                Element::Face => {
                    for &corner in topology.vertex_corners(vertex) {
                        out.insert(topology.face_of(corner));
                    }
                }
            }
        }
        Self::from_marks(self.kind, out.into_marks(limit))
    }
    /// Release every element that touches something not selected.
    pub fn shrunk(&self, topology: Topology) -> Self {
        // An element touches another one by a vertex.
        let released = |vertex: u32| match self.kind {
            Element::Vertex => !self.has(vertex),
            Element::Edge => {
                let mut edges = topology.vertex_edges(vertex).iter();
                edges.any(|edge| !self.has(*edge))
            }
            Element::Face => {
                let mut corners = topology.vertex_corners(vertex).iter();
                corners.any(|corner| !self.has(topology.face_of(*corner)))
            }
        };
        let mut out = self.picked.clone();
        for item in self.items() {
            let touches = match self.kind {
                Element::Vertex => {
                    let mut edges = topology.vertex_edges(item).iter();
                    edges.any(|edge| released(topology.across(*edge, item)))
                }
                Element::Edge => topology.ends(item).into_iter().any(released),
                Element::Face => {
                    let mut corners = topology.mesh.face(item).iter();
                    corners.any(|corner| released(corner.vertex))
                }
            };
            if touches {
                out.set(item, false);
            }
        }
        Self::from_marks(self.kind, out)
    }
    /// Everything joined to the selection.
    pub fn linked(&self, topology: Topology) -> Self {
        let limit = topology.mesh.vertex_slots();
        let mut reached = Seen::new(limit);
        let mut open: Vec<u32> = self.vertices(topology).to_vec();
        for vertex in &open {
            reached.insert(*vertex);
        }
        while let Some(vertex) = open.pop() {
            for &edge in topology.vertex_edges(vertex) {
                let next = topology.across(edge, vertex);
                if reached.insert(next) {
                    open.push(next);
                }
            }
        }
        Self::from_marks(Element::Vertex, reached.into_marks(limit)).converted(topology, self.kind)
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
pub fn soft_weights(topology: Topology, selected: &Marks, radius: f32) -> Vec<(u32, f32)> {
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
    let picked = selected.iter();
    if radius.is_nan() || radius <= 0.0 {
        return picked.map(|v| (v, 1.0)).collect();
    }
    let mesh = topology.mesh;
    let mut open: BinaryHeap<Reach> = picked.map(|v| Reach(0.0, v, v)).collect();
    let mut done = Seen::new(selected.limit());
    let mut out = Vec::with_capacity(open.len());
    while let Some(Reach(distance, vertex, source)) = open.pop() {
        if !done.insert(vertex) {
            continue;
        }
        let near = 1.0 - distance / radius;
        out.push((vertex, near * near * (3.0 - 2.0 * near)));
        for &edge in topology.vertex_edges(vertex) {
            let next = topology.across(edge, vertex);
            if !done.has(next) {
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
