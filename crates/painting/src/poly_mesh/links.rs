//! Which faces meet at an edge or a vertex.

use super::patch::NewFace;
use super::store::{ListWriter, Lists, Paged};
use super::{Corner, PolyMesh};
use crate::threads;
use glam::Vec3;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

/// Edges of a mesh and the neighbourhood of its elements. It depends only on the
/// faces, so it stays valid while vertices move. Copies share what did not change.
#[derive(Clone, Debug, Default)]
pub struct Links {
    /// Ends of every edge, the lower vertex first. [`GONE`] twice if a number has no
    /// edge. In ascending order if the links were made for the whole mesh at once.
    edges: Paged<[u32; 2]>,
    edge_count: usize,
    corner_edge: Paged<u32>,
    corner_face: Paged<u32>,
    /// Corners by edge and by vertex, and edges by vertex, each ascending.
    edge_corners: Lists,
    vertex_corners: Lists,
    vertex_edges: Lists,
}

pub(crate) const GONE: u32 = u32::MAX;
/// Elements that are worth a thread.
const SHARE: usize = 1 << 16;

/// Even parts of a range of numbers, one for each thread.
pub(super) fn parts(count: usize, threads: usize) -> Vec<Range<u32>> {
    let size = count.div_ceil(threads).max(1);
    let parts = (0..count.div_ceil(size)).map(|i| i * size..count.min((i + 1) * size));
    parts.map(|r| r.start as u32..r.end as u32).collect()
}

/// Numbers that are looked at or passed over together.
const RUN: usize = 1 << 10;

/// Numbers that belong to others, such as corners to vertices.
pub(super) struct Owned<F> {
    count: usize,
    owner: F,
    /// The lowest owner in every run of numbers, and one more than the highest. Near
    /// numbers mostly have near owners, so whoever wants some owners can leave out most.
    runs: Vec<(u32, u32)>,
}

impl<F: Fn(u32) -> u32 + Sync> Owned<F> {
    /// The numbers below `count`. Those of the owner [`GONE`] belong to nobody.
    pub fn new(count: usize, owner: F) -> Self {
        let ends = |run: usize| {
            let numbers = (run * RUN) as u32..((run + 1) * RUN).min(count) as u32;
            numbers.map(&owner).fold((GONE, 0), |(low, high), own| {
                (low.min(own), high.max(own.wrapping_add(1)))
            })
        };
        let share = SHARE / RUN;
        let runs = threads::parts(count.div_ceil(RUN), share, |runs| {
            runs.map(|run| ends(run as usize)).collect::<Vec<_>>()
        });
        Self {
            count,
            runs: runs.concat(),
            owner,
        }
    }
    /// Where the list of each of these owners begins, and the lists, ascending.
    pub fn of(&self, owners: Range<u32>) -> (Vec<u32>, Vec<u32>) {
        let numbers = || {
            let runs = self.runs.iter().enumerate();
            let near = runs.filter(|(_, (low, high))| *low < owners.end && *high > owners.start);
            near.flat_map(|(run, _)| (run * RUN) as u32..((run + 1) * RUN).min(self.count) as u32)
        };
        let own = |i: u32| {
            let own = (self.owner)(i).wrapping_sub(owners.start) as usize;
            (own < owners.len()).then_some(own)
        };
        let mut starts = vec![0u32; owners.len() + 1];
        for own in numbers().filter_map(own) {
            starts[own + 1] += 1;
        }
        for i in 1..starts.len() {
            starts[i] += starts[i - 1];
        }
        let mut next = starts.clone();
        let mut items = vec![0; starts[owners.len()] as usize];
        for i in numbers() {
            if let Some(own) = own(i) {
                items[next[own] as usize] = i;
                next[own] += 1;
            }
        }
        (starts, items)
    }
}

/// The vertex and the face of each corner, and the vertex at the other end of its edge.
struct Ends {
    vertex: Vec<u32>,
    next: Vec<u32>,
    face: Vec<u32>,
}

impl Ends {
    fn new(mesh: &PolyMesh, threads: usize) -> Self {
        let count = mesh.corner_slots();
        let mut out = Self {
            vertex: vec![GONE; count],
            next: vec![GONE; count],
            face: vec![GONE; count],
        };
        // Later faces have later corners, so every thread writes to a part of its own.
        let mut jobs = Vec::new();
        let (mut vertex, mut other) = (&mut out.vertex[..], &mut out.next[..]);
        let mut face = &mut out.face[..];
        let mut done = 0;
        for faces in parts(mesh.face_slots(), threads) {
            let mut next = faces.end..mesh.face_slots() as u32;
            let next = next.find(|face| mesh.has_face(*face));
            let end = next.map_or(count, |face| mesh.face_range(face).start as usize);
            let (a, b, c);
            (a, vertex) = vertex.split_at_mut(end - done);
            (b, other) = other.split_at_mut(end - done);
            (c, face) = face.split_at_mut(end - done);
            jobs.push((faces, done, a, b, c));
            done = end;
        }
        std::thread::scope(|scope| {
            for (faces, shift, vertex, other, own) in jobs {
                let work = move || {
                    for face in faces.filter(|f| mesh.has_face(*f)) {
                        let corners = mesh.face(face);
                        let first = mesh.face_range(face).start as usize - shift;
                        for (i, corner) in corners.iter().enumerate() {
                            let next = corners.get(i + 1).unwrap_or(&corners[0]);
                            vertex[first + i] = corner.vertex;
                            other[first + i] = next.vertex;
                            own[first + i] = face;
                        }
                    }
                };
                if threads == 1 {
                    work();
                } else {
                    scope.spawn(work);
                }
            }
        });
        out
    }
    fn low(&self, corner: u32) -> u32 {
        self.vertex[corner as usize].min(self.next[corner as usize])
    }
    fn high(&self, corner: u32) -> u32 {
        self.vertex[corner as usize].max(self.next[corner as usize])
    }
}

impl Links {
    pub fn new(mesh: &PolyMesh) -> Self {
        let threads = threads::for_work(mesh.corner_slots(), SHARE);
        Self::with_threads(mesh, threads)
    }

    pub(super) fn with_threads(mesh: &PolyMesh, threads: usize) -> Self {
        let (vertices, corners) = (mesh.vertex_slots(), mesh.corner_slots());
        let ends = Ends::new(mesh, threads);
        let split = parts(vertices, threads);
        // The edges of each lower vertex follow each other, ordered by the upper one.
        struct Part {
            edges: Vec<[u32; 2]>,
            /// Edges before those of each vertex of the part.
            before: Vec<u32>,
            corners: ListWriter,
        }
        // The edge of each corner, counted from the first one of its part.
        let edge_of: Vec<AtomicU32> = (0..corners).map(|_| AtomicU32::new(GONE)).collect();
        let by_low = Owned::new(corners, |corner| ends.low(corner));
        let made = threads::in_order(threads, split.len(), |part| {
            let own = split[part].clone();
            let (starts, items) = by_low.of(own.clone());
            let mut part = Part {
                edges: Vec::with_capacity(items.len() / 2 + 1),
                before: Vec::with_capacity(own.len()),
                corners: ListWriter::new(items.len() / 2 + 1),
            };
            let mut around: Vec<(u32, u32)> = Vec::new();
            let mut list = Vec::new();
            for (i, vertex) in own.enumerate() {
                part.before.push(part.edges.len() as u32);
                around.clear();
                let corners = &items[starts[i] as usize..starts[i + 1] as usize];
                around.extend(corners.iter().map(|&c| (ends.high(c), c)));
                around.sort_unstable();
                for edge in around.chunk_by(|a, b| a.0 == b.0) {
                    let number = part.edges.len() as u32;
                    part.edges.push([vertex, edge[0].0]);
                    list.clear();
                    for (_, corner) in edge {
                        list.push(*corner);
                        edge_of[*corner as usize].store(number, Relaxed);
                    }
                    part.corners.list(&list);
                }
            }
            part
        });
        let mut edges = Vec::with_capacity(made.iter().map(|part| part.edges.len()).sum());
        let mut before = Vec::with_capacity(vertices + 1);
        let mut edge_corners = Vec::with_capacity(made.len());
        for part in made {
            let shift = edges.len() as u32;
            before.extend(part.before.iter().map(|n| n + shift));
            edges.extend(part.edges);
            edge_corners.push(part.corners);
        }
        before.push(edges.len() as u32);
        let size = split.first().map_or(1, |part| part.len());
        let corner_edge = Paged::build(corners, |range, out| {
            out.extend(range.map(|corner| {
                let edge = edge_of[corner].load(Relaxed);
                if edge == GONE {
                    return GONE;
                }
                let part = ends.low(corner as u32) as usize / size;
                before[part * size] + edge
            }));
        });
        drop(edge_of);
        let corner_face = Paged::from_slice(&ends.face);
        let by_vertex = Owned::new(corners, |corner| ends.vertex[corner as usize]);
        let vertex_corners = threads::in_order(threads, split.len(), |part| {
            let (starts, items) = by_vertex.of(split[part].clone());
            let mut out = ListWriter::new(starts.len());
            for bounds in starts.windows(2) {
                out.list(&items[bounds[0] as usize..bounds[1] as usize]);
            }
            out
        });
        let by_high = Owned::new(edges.len(), |edge| edges[edge as usize][1]);
        let vertex_edges = threads::in_order(threads, split.len(), |part| {
            let own = split[part].clone();
            let (starts, items) = by_high.of(own.clone());
            let mut out = ListWriter::new(starts.len());
            let mut list = Vec::new();
            for (vertex, bounds) in own.zip(starts.windows(2)) {
                // Edges to lower vertices come before those that begin here.
                list.clear();
                list.extend(&items[bounds[0] as usize..bounds[1] as usize]);
                list.extend(before[vertex as usize]..before[vertex as usize + 1]);
                out.list(&list);
            }
            out
        });
        Self {
            edge_count: edges.len(),
            edges: Paged::from_slice(&edges),
            corner_edge,
            corner_face,
            edge_corners: Lists::from_parts(edge_corners),
            vertex_corners: Lists::from_parts(vertex_corners),
            vertex_edges: Lists::from_parts(vertex_edges),
        }
    }

    /// Ends of all edges.
    pub fn edges(&self) -> Vec<[u32; 2]> {
        let edges = self.edges.iter().copied();
        edges.filter(|edge| edge[0] != GONE).collect()
    }

    /// The links after faces were taken away and others added at the end of the list.
    /// Looks only at the neighbourhood of these faces.
    ///
    /// `mesh` is the one before the change, `added` the new faces and `first` the
    /// number of the first corner of each. Returns also the vertices that no face uses
    /// any more.
    pub(super) fn changed(
        &self,
        mesh: &PolyMesh,
        [vertices, corners]: [usize; 2],
        removed: &[u32],
        added: &[NewFace],
        first: &[u32],
    ) -> (Self, Vec<u32>) {
        let mut new = self.clone();
        new.corner_edge.resize(corners);
        new.corner_face.resize(corners);
        new.vertex_corners.resize(vertices);
        new.vertex_edges.resize(vertices);
        // New corners by vertex and by edge, in ascending order.
        let mut at_vertex: HashMap<u32, Vec<u32>> = HashMap::new();
        let mut at_edge: HashMap<u32, Vec<u32>> = HashMap::new();
        let mut gone: HashSet<u32> = HashSet::new();
        for &face in removed {
            for corner in mesh.face_range(face) {
                gone.insert(corner);
                at_vertex.entry(mesh.corner(corner).vertex).or_default();
                at_edge.entry(self.corner_edge[corner]).or_default();
            }
        }
        let old = mesh.vertex_slots() as u32;
        let mut made: HashMap<[u32; 2], u32> = HashMap::new();
        let mut edges_at: HashMap<u32, Vec<u32>> = HashMap::new();
        for ((i, face), first) in added.iter().enumerate().zip(first) {
            let number = (mesh.face_slots() + i) as u32;
            for (k, corner) in face.corners.iter().enumerate() {
                let place = first + k as u32;
                let next = face.corners[(k + 1) % face.corners.len()].vertex;
                let ends = [corner.vertex.min(next), corner.vertex.max(next)];
                let known = made.get(&ends).copied().or_else(|| {
                    let known = ends[1] < old;
                    known.then(|| self.edge_between(ends[0], ends[1])).flatten()
                });
                let edge = known.unwrap_or_else(|| {
                    let edge = new.edges.len() as u32;
                    new.edges.extend([ends]);
                    made.insert(ends, edge);
                    for vertex in ends {
                        edges_at.entry(vertex).or_default().push(edge);
                    }
                    edge
                });
                new.corner_face.set(place, number);
                new.corner_edge.set(place, edge);
                at_vertex.entry(corner.vertex).or_default().push(place);
                at_edge.entry(edge).or_default().push(place);
            }
        }
        new.edge_corners.resize(new.edges.len());
        new.edge_count += made.len();
        let mut list = Vec::new();
        let mut lost: HashSet<u32> = HashSet::new();
        // In a fixed order, so the same change always gives the same memory.
        for (edge, corners) in in_order(at_edge) {
            list.clear();
            list.extend(
                new.edge_corners
                    .get(edge)
                    .iter()
                    .filter(|c| !gone.contains(c)),
            );
            list.extend(corners);
            if list.is_empty() {
                lost.insert(edge);
                for vertex in self.edges[edge] {
                    edges_at.entry(vertex).or_default();
                }
                new.edges.set(edge, [GONE; 2]);
                new.edge_count -= 1;
            }
            new.edge_corners.set(edge, &list);
        }
        for (vertex, edges) in in_order(edges_at) {
            list.clear();
            list.extend(
                new.vertex_edges
                    .get(vertex)
                    .iter()
                    .filter(|e| !lost.contains(e)),
            );
            list.extend(edges);
            new.vertex_edges.set(vertex, &list);
        }
        let mut unused = Vec::new();
        for (vertex, corners) in in_order(at_vertex) {
            list.clear();
            list.extend(
                new.vertex_corners
                    .get(vertex)
                    .iter()
                    .filter(|c| !gone.contains(c)),
            );
            list.extend(corners);
            if list.is_empty() {
                unused.push(vertex);
            }
            new.vertex_corners.set(vertex, &list);
        }
        (new, unused)
    }

    fn edge_between(&self, a: u32, b: u32) -> Option<u32> {
        let ends = [a.min(b), a.max(b)];
        let [one, other] = [a, b].map(|v| self.vertex_edges.get(v));
        let shorter = if one.len() <= other.len() { one } else { other };
        shorter.iter().copied().find(|e| self.edges[*e] == ends)
    }

    /// The lists hold much more that was thrown away than what is in use.
    pub(super) fn are_worn(&self, corners: usize) -> bool {
        let lists = [&self.edge_corners, &self.vertex_corners, &self.vertex_edges];
        lists.iter().any(|list| list.item_count() > 4 * corners)
    }

    /// No face has this vertex.
    pub(super) fn is_unused(&self, vertex: u32) -> bool {
        self.vertex_corners.get(vertex).is_empty()
    }

    /// Memory that this copy does not share with `other`.
    pub fn bytes_beside(&self, other: Option<&Self>) -> usize {
        self.edges.bytes_beside(other.map(|o| &o.edges))
            + self.corner_edge.bytes_beside(other.map(|o| &o.corner_edge))
            + self.corner_face.bytes_beside(other.map(|o| &o.corner_face))
            + self
                .edge_corners
                .bytes_beside(other.map(|o| &o.edge_corners))
            + self
                .vertex_corners
                .bytes_beside(other.map(|o| &o.vertex_corners))
            + self
                .vertex_edges
                .bytes_beside(other.map(|o| &o.vertex_edges))
    }

    /// These were made anew instead of following a change, so that edges have other
    /// numbers, or the change was large.
    pub fn is_far_from(&self, other: &Self) -> bool {
        let pages = self.edges.page_count();
        self.edges.apart(&other.edges).count() * 3 > pages
    }

    /// Whether these are the links of the mesh, whatever changes they went through.
    #[cfg(test)]
    pub(crate) fn belong_to(&self, mesh: &PolyMesh) -> Result<(), String> {
        let fresh = Self::new(mesh);
        let wrong = |what: &str, i: u32| Err(format!("{what} {i} differs"));
        if self.edge_count != fresh.edge_count {
            return Err(format!(
                "{} edges, not {}",
                self.edge_count, fresh.edge_count
            ));
        }
        // Edges may have other numbers.
        let mut same = HashMap::new();
        for (i, ends) in (0..).zip(self.edges.iter()).filter(|(_, e)| e[0] != GONE) {
            let Some(other) = fresh.edge_between(ends[0], ends[1]) else {
                return wrong("edge", i);
            };
            if self.edge_corners.get(i) != fresh.edge_corners.get(other) {
                return wrong("edge", i);
            }
            same.insert(i, other);
        }
        for corner in mesh.faces().flat_map(|f| mesh.face_range(f)) {
            let edge = same.get(&self.corner_edge[corner]);
            if edge != Some(&fresh.corner_edge[corner])
                || self.corner_face[corner] != fresh.corner_face[corner]
            {
                return wrong("corner", corner);
            }
        }
        for vertex in 0..mesh.vertex_slots() as u32 {
            let edges = self.vertex_edges.get(vertex).iter();
            let mut edges: Vec<u32> = edges.filter_map(|e| same.get(e).copied()).collect();
            edges.sort_unstable();
            if self.vertex_corners.get(vertex) != fresh.vertex_corners.get(vertex)
                || self.vertex_edges.get(vertex).len() != edges.len()
                || edges != fresh.vertex_edges.get(vertex)
            {
                return wrong("vertex", vertex);
            }
        }
        Ok(())
    }
}

fn in_order<T>(map: HashMap<u32, T>) -> Vec<(u32, T)> {
    let mut all: Vec<(u32, T)> = map.into_iter().collect();
    all.sort_unstable_by_key(|(key, _)| *key);
    all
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
        debug_assert_eq!(mesh.corner_slots(), links.corner_edge.len());
        Self { mesh, links }
    }
    pub fn edge_count(&self) -> usize {
        self.links.edge_count
    }
    /// All edges have lower numbers than this.
    pub fn edge_slots(&self) -> usize {
        self.links.edges.len()
    }
    pub fn has_edge(&self, edge: u32) -> bool {
        self.links.edges[edge][0] != GONE
    }
    /// The numbers of all edges, ascending.
    pub fn edges(&self) -> impl Iterator<Item = u32> + Clone + 'a {
        let links = self.links;
        (0..self.edge_slots() as u32).filter(move |e| links.edges[*e][0] != GONE)
    }
    pub fn ends(&self, edge: u32) -> [u32; 2] {
        self.links.edges[edge]
    }
    pub fn edge_points(&self, edge: u32) -> [Vec3; 2] {
        self.ends(edge).map(|v| self.mesh.position(v))
    }
    pub fn edge_between(&self, a: u32, b: u32) -> Option<u32> {
        self.links.edge_between(a, b)
    }
    /// The end of an edge that is not `vertex`.
    pub fn across(&self, edge: u32, vertex: u32) -> u32 {
        let [a, b] = self.ends(edge);
        if a == vertex { b } else { a }
    }
    pub fn face_of(&self, corner: u32) -> u32 {
        self.links.corner_face[corner]
    }
    /// The number belongs to a corner of a face that is still there.
    pub(super) fn is_used(&self, corner: u32) -> bool {
        let face = self.face_of(corner);
        face != GONE && self.mesh.face_range(face).contains(&corner)
    }
    /// The face of a number that need not belong to a corner any more.
    pub fn face_with(&self, corner: u32) -> Option<u32> {
        let known = (corner as usize) < self.mesh.corner_slots() && self.is_used(corner);
        known.then(|| self.face_of(corner))
    }
    /// The number belongs to a vertex, or may have done so.
    pub fn has_vertex_number(&self, vertex: u32) -> bool {
        (vertex as usize) < self.mesh.vertex_slots()
    }
    pub fn has_edge_number(&self, edge: u32) -> bool {
        (edge as usize) < self.edge_slots()
    }
    /// The edge from a corner to the next one of its face.
    pub fn edge_of(&self, corner: u32) -> u32 {
        self.links.corner_edge[corner]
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
            .map(move |c| links.corner_edge[c])
    }
    pub fn edge_faces(&self, edge: u32) -> impl Iterator<Item = u32> + Clone + 'a {
        let links = self.links;
        self.edge_corners(edge)
            .iter()
            .map(move |&c| links.corner_face[c])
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
