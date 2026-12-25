//! Finding the faces near a ray or in a part of the view without looking at all.
//!
//! Faces are sorted along a curve through space and grouped into leaves, with a tree
//! of bounds above them. The order stays when the mesh changes: only the bounds of
//! leaves with changed faces are found again, and new faces form leaves of their own.

use super::links::{Links, Topology};
use super::{Difference, PolyMesh};
use crate::threads;
use glam::{BVec3, Vec3};
use std::cmp::Ordering;
use std::collections::BinaryHeap;
use std::sync::Arc;

/// Faces of a leaf.
const LEAF: usize = 32;
/// Work of one thread at a time.
const PART: usize = 1 << 13;

/// The box around some points. Empty if `low` is above `high`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bounds {
    pub low: Vec3,
    pub high: Vec3,
}

impl Bounds {
    const NONE: Self = Self {
        low: Vec3::INFINITY,
        high: Vec3::NEG_INFINITY,
    };
    /// The box around some faces.
    pub fn of(mesh: &PolyMesh, faces: impl Iterator<Item = u32>) -> Self {
        let points = faces.flat_map(|face| mesh.points(face));
        points.fold(Self::NONE, |all, p| all.with(Self { low: p, high: p }))
    }
    fn with(self, other: Self) -> Self {
        Self {
            low: self.low.min(other.low),
            high: self.high.max(other.high),
        }
    }
    pub fn is_empty(&self) -> bool {
        self.low.cmpgt(self.high) != BVec3::FALSE
    }
}

/// Faces in an order that keeps near ones side by side. Faces that are added later
/// follow in the order of their numbers. Consecutive faces form groups of any size.
pub struct Order {
    faces: Vec<u32>,
    /// Where each face is in `faces`.
    place: Vec<u32>,
}

impl Order {
    pub fn new(mesh: &PolyMesh) -> Self {
        let slots = mesh.face_slots();
        let (low, high) = mesh.bounds();
        let scale = Vec3::splat(1023.0) / (high - low).max(Vec3::splat(f32::MIN_POSITIVE));
        let threads = threads::for_work(slots, PART);
        let mut keys = threads::in_order(threads, slots.div_ceil(PART), |part| {
            let faces = part * PART..slots.min((part + 1) * PART);
            let mut last = 0;
            let key = |face: usize| {
                // A number without a face can get one by undoing; its neighbours are
                // the best guess where.
                if mesh.has_face(face as u32) {
                    let at = (mesh.face_center(face as u32) - low) * scale;
                    let [x, y, z] = at.min(Vec3::splat(1023.0)).to_array().map(spread);
                    last = x | y << 1 | z << 2;
                }
                u64::from(last) << 32 | face as u64
            };
            faces.map(key).collect::<Vec<_>>()
        })
        .concat();
        keys = threads::sort(keys);
        let faces = threads::each(slots, |i| keys[i as usize] as u32);
        drop(keys);
        let mut place = vec![0; slots];
        for (i, face) in faces.iter().enumerate() {
            place[*face as usize] = i as u32;
        }
        Self { faces, place }
    }
    /// Faces that were there from the beginning, with or without a number of their own.
    fn known(&self) -> usize {
        self.faces.len()
    }
    /// Faces of `mesh` that were added since.
    pub fn added(&self, mesh: &PolyMesh) -> usize {
        mesh.face_slots().saturating_sub(self.known())
    }
    pub fn group_count(&self, size: usize, mesh: &PolyMesh) -> usize {
        self.known().div_ceil(size) + self.added(mesh).div_ceil(size)
    }
    pub fn group_of(&self, face: u32, size: usize) -> usize {
        match self.place.get(face as usize) {
            Some(place) => *place as usize / size,
            None => self.known().div_ceil(size) + (face as usize - self.known()) / size,
        }
    }
    /// The faces of a group that exist.
    pub fn group<'a>(
        &'a self,
        group: usize,
        size: usize,
        mesh: &'a PolyMesh,
    ) -> impl Iterator<Item = u32> + Clone + 'a {
        let added = group.checked_sub(self.known().div_ceil(size));
        let (first, end) = match added {
            None => (group * size, self.known()),
            Some(added) => (self.known() + added * size, mesh.face_slots()),
        };
        let numbers = first.min(end)..(first + size).min(end);
        let faces = numbers.map(move |i| match added {
            None => self.faces[i],
            Some(_) => i as u32,
        });
        faces.filter(|f| (*f as usize) < mesh.face_slots() && mesh.has_face(*f))
    }
}

/// A search structure for the faces of a mesh. It keeps the state of the mesh that it
/// belongs to, which shares its memory with the mesh itself.
#[derive(Clone)]
pub struct Finder {
    mesh: PolyMesh,
    links: Links,
    /// Consecutive faces form the leaves.
    order: Arc<Order>,
    /// Leaves of the faces that were there from the beginning.
    leaves: usize,
    /// The same rounded up to a power of two.
    width: usize,
    /// The two parts of node `i` are nodes `2 i` and `2 i + 1`, and the leaves begin at
    /// `width`.
    tree: Vec<Bounds>,
    /// Leaves for the faces that were added since, by their number.
    added: Vec<Bounds>,
}

/// The part of a [`Finder`] that needs no links, so it can be made at the same time.
pub struct Tree {
    order: Arc<Order>,
    leaves: usize,
    nodes: Vec<Bounds>,
}

impl Tree {
    pub fn new(mesh: &PolyMesh) -> Self {
        let order = Order::new(mesh);
        let leaves = order.known().div_ceil(LEAF);
        let width = leaves.next_power_of_two();
        let mut nodes = vec![Bounds::NONE; 2 * width];
        let found = threads::parts(leaves, PART / LEAF, |leaves| {
            let bounds = |leaf| Bounds::of(mesh, order.group(leaf as usize, LEAF, mesh));
            leaves.map(bounds).collect::<Vec<_>>()
        });
        for (i, bounds) in found.into_iter().flatten().enumerate() {
            nodes[width + i] = bounds;
        }
        for node in (1..width).rev() {
            nodes[node] = nodes[2 * node].with(nodes[2 * node + 1]);
        }
        Self {
            order: Arc::new(order),
            leaves,
            nodes,
        }
    }
}

/// Something to look at, nearest first.
struct Open {
    distance: f32,
    node: usize,
}
impl PartialEq for Open {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}
impl Eq for Open {}
impl Ord for Open {
    fn cmp(&self, other: &Self) -> Ordering {
        let distance = other.distance.total_cmp(&self.distance);
        distance.then_with(|| self.node.cmp(&other.node))
    }
}
impl PartialOrd for Open {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Spread the lower ten bits so that two others fit between them.
fn spread(value: f32) -> u32 {
    let mut v = value as u32 & 0x3ff;
    v = (v | v << 16) & 0x030000ff;
    v = (v | v << 8) & 0x0300f00f;
    v = (v | v << 4) & 0x030c30c3;
    (v | v << 2) & 0x09249249
}

impl Finder {
    pub fn new(topology: Topology) -> Self {
        Self::with(topology, Tree::new(topology.mesh))
    }
    /// `tree` was made for the same mesh.
    pub fn with(topology: Topology, tree: Tree) -> Self {
        Self {
            mesh: topology.mesh.clone(),
            links: topology.links.clone(),
            leaves: tree.leaves,
            width: tree.nodes.len() / 2,
            order: tree.order,
            tree: tree.nodes,
            added: Vec::new(),
        }
    }

    /// The order in which the faces lie near each other.
    pub fn order(&self) -> &Arc<Order> {
        &self.order
    }
    pub fn topology(&self) -> Topology<'_> {
        Topology::new(&self.mesh, &self.links)
    }
    /// The box around the whole mesh.
    pub(crate) fn bounds(&self) -> Bounds {
        self.added.iter().fold(self.tree[1], |a, b| a.with(*b))
    }

    /// Whether this is the present state of the mesh.
    pub fn is_current(&self, topology: Topology) -> bool {
        topology.mesh.is_same_as(&self.mesh)
    }
    /// Whether the mesh changed so much that a new tree is faster to make and to use.
    pub fn is_outdated(&self, topology: Topology) -> bool {
        let added = self.order.added(topology.mesh);
        added > self.order.known() / 4 + LEAF || topology.mesh.is_far_from(&self.mesh)
    }

    /// Take over the present state of the mesh. That takes about as long as the change
    /// is large.
    pub fn follow(&mut self, topology: Topology) {
        if self.is_current(topology) {
            return;
        }
        if self.is_outdated(topology) {
            *self = Self::new(topology);
            return;
        }
        let (mesh, links) = (topology.mesh, topology.links);
        let Difference {
            faces,
            corners,
            vertices,
        } = mesh.changes_since(&self.mesh);
        self.mesh = mesh.clone();
        self.links = links.clone();
        let leaves = self.order.group_count(LEAF, mesh);
        self.added.resize(leaves - self.leaves, Bounds::NONE);
        let topology = self.topology();
        let mut nodes = Vec::new();
        let mut touch = |face: u32| {
            let leaf = self.order.group_of(face, LEAF);
            if nodes.last() != Some(&leaf) {
                nodes.push(leaf);
            }
        };
        for face in faces {
            touch(face);
        }
        for corner in corners.into_iter().filter(|c| topology.is_used(*c)) {
            touch(topology.face_of(corner));
        }
        for vertex in vertices {
            for corner in topology.vertex_corners(vertex) {
                touch(topology.face_of(*corner));
            }
        }
        nodes.sort_unstable();
        nodes.dedup();
        nodes.retain(|leaf| *leaf < leaves);
        let split = nodes.partition_point(|leaf| *leaf < self.leaves);
        for leaf in nodes.split_off(split) {
            self.added[leaf - self.leaves] = self.bounds_of(leaf);
        }
        for node in &mut nodes {
            let bounds = self.bounds_of(*node);
            *node += self.width;
            self.tree[*node] = bounds;
        }
        // Then the nodes above them, level by level.
        while nodes.first().is_some_and(|node| *node > 1) {
            for node in &mut nodes {
                *node /= 2;
            }
            nodes.dedup();
            for node in &nodes {
                self.tree[*node] = self.tree[2 * node].with(self.tree[2 * node + 1]);
            }
        }
    }

    /// Faces of a node at the lowest level. Leaves of added faces are numbered after
    /// the tree.
    fn leaf(&self, node: usize) -> impl Iterator<Item = u32> + '_ {
        let leaf = match node.checked_sub(self.tree.len()) {
            Some(added) => self.leaves + added,
            None => node - self.width,
        };
        self.order.group(leaf, LEAF, &self.mesh)
    }
    fn bounds_of(&self, leaf: usize) -> Bounds {
        Bounds::of(&self.mesh, self.order.group(leaf, LEAF, &self.mesh))
    }
    fn bounds_at(&self, node: usize) -> Bounds {
        match node.checked_sub(self.tree.len()) {
            None => self.tree[node],
            Some(leaf) => self.added[leaf],
        }
    }
    fn beginnings(&self) -> impl Iterator<Item = usize> + use<> {
        std::iter::once(1).chain(self.tree.len()..self.tree.len() + self.added.len())
    }

    /// Look at the faces of leaves in the order of their distance, up to a limit that
    /// `look` can lower. `distance` tells how near anything in a box can be, or nothing
    /// if the box is out of the question.
    pub(crate) fn nearest_first(
        &self,
        mut limit: f32,
        distance: impl Fn(&Bounds) -> Option<f32>,
        mut look: impl FnMut(u32, &mut f32),
    ) {
        let mut open = BinaryHeap::new();
        let add = |node: usize, limit: f32, open: &mut BinaryHeap<Open>| {
            let bounds = self.bounds_at(node);
            if !bounds.is_empty()
                && let Some(distance) = distance(&bounds).filter(|d| *d <= limit)
            {
                open.push(Open { distance, node });
            }
        };
        for node in self.beginnings() {
            add(node, limit, &mut open);
        }
        while let Some(Open { distance, node }) = open.pop() {
            if distance > limit {
                break;
            }
            if node >= self.width {
                for face in self.leaf(node) {
                    look(face, &mut limit);
                }
            } else {
                add(2 * node, limit, &mut open);
                add(2 * node + 1, limit, &mut open);
            }
        }
    }

    /// Faces of all leaves whose box `touches` accepts, in groups for threads.
    pub(crate) fn groups(&self, touches: impl Fn(&Bounds) -> bool) -> Vec<Vec<u32>> {
        let mut open: Vec<usize> = self.beginnings().collect();
        let mut out = Vec::new();
        let mut group = Vec::new();
        while let Some(node) = open.pop() {
            let bounds = self.bounds_at(node);
            if bounds.is_empty() || !touches(&bounds) {
                continue;
            }
            if node >= self.width {
                group.extend(self.leaf(node));
                if group.len() >= PART {
                    out.push(std::mem::take(&mut group));
                }
            } else {
                open.extend([2 * node, 2 * node + 1]);
            }
        }
        out.push(group);
        out
    }
}
