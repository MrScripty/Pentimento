//! Immutable triangle surface used for picking and for painting on 3D models.
//!
//! Render meshes duplicate vertices at UV seams and hard edges. Those copies are
//! the same place on the object, so vertices are welded by position here. Every
//! query is in mesh-local space; callers supply the object's linear transform
//! where a real-world distance matters.

use glam::{Mat3, Vec2, Vec3};
use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};

/// Marks an edge without a neighbouring triangle.
pub const NO_FACE: u32 = u32::MAX;
const LEAF_TRIANGLES: usize = 4;
/// Vertices closer than this fraction of the mesh extent are one vertex.
/// Generated primitives do not close their seams bit-exactly.
const WELD_FRACTION: f32 = 1.0e-5;

/// Which triangle sides a query accepts, matching the material's culling.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FaceSides {
    #[default]
    Both,
    /// Counter-clockwise triangles as seen from the ray origin.
    Front,
    Back,
}

/// A point on the surface.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SurfacePoint {
    pub face: u32,
    /// Weights of the triangle's three corners.
    pub barycentric: Vec3,
    /// Mesh-local position.
    pub position: Vec3,
}

/// A ray hit. `t` is measured in units of the supplied ray direction.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SurfaceHit {
    pub t: f32,
    pub point: SurfacePoint,
}

#[derive(Clone, Copy, Debug)]
struct Node {
    min: Vec3,
    /// First primitive for a leaf, otherwise the right child (left is adjacent).
    start: u32,
    max: Vec3,
    /// Zero for an inner node.
    count: u32,
}

/// Why a mesh cannot be used as a surface.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum SurfaceMeshError {
    #[error("The mesh has no triangles")]
    Empty,
    #[error("The mesh has more triangles than can be indexed")]
    TooLarge,
    #[error("The mesh index list is malformed")]
    Indices,
    #[error("The mesh has non-finite positions")]
    Position,
    #[error("The mesh UV list does not match its vertices")]
    Uvs,
}

/// Welded triangle mesh with adjacency and a bounding volume hierarchy.
#[derive(Clone, Debug)]
pub struct SurfaceMesh {
    positions: Vec<Vec3>,
    triangles: Vec<[u32; 3]>,
    /// Original render-mesh indices, for reading other vertex attributes.
    corners: Vec<[u32; 3]>,
    uvs: Vec<[Vec2; 3]>,
    /// `neighbors[f][e]` shares the edge from corner `e` to corner `e + 1`.
    neighbors: Vec<[u32; 3]>,
    vertex_start: Vec<u32>,
    vertex_faces: Vec<u32>,
    boundary_vertex: Vec<bool>,
    nodes: Vec<Node>,
    order: Vec<u32>,
}

impl SurfaceMesh {
    /// Build from triangle-list attributes. `uvs` may be empty for picking only.
    pub fn new(
        positions: &[[f32; 3]],
        uvs: &[[f32; 2]],
        indices: impl ExactSizeIterator<Item = u32>,
    ) -> Result<Self, SurfaceMeshError> {
        if indices.len() == 0 || positions.is_empty() {
            return Err(SurfaceMeshError::Empty);
        }
        if indices.len() / 3 >= NO_FACE as usize || positions.len() >= NO_FACE as usize {
            return Err(SurfaceMeshError::TooLarge);
        }
        if !indices.len().is_multiple_of(3) {
            return Err(SurfaceMeshError::Indices);
        }
        if !uvs.is_empty() && uvs.len() != positions.len() {
            return Err(SurfaceMeshError::Uvs);
        }
        let mut corners = Vec::with_capacity(indices.len() / 3);
        let mut corner = [0u32; 3];
        for (i, index) in indices.enumerate() {
            if index as usize >= positions.len() {
                return Err(SurfaceMeshError::Indices);
            }
            corner[i % 3] = index;
            if i % 3 == 2 {
                corners.push(corner);
            }
        }
        if positions.iter().flatten().any(|v| !v.is_finite()) {
            return Err(SurfaceMeshError::Position);
        }

        let (positions, remap) = weld(positions);
        let triangles: Vec<[u32; 3]> = corners
            .iter()
            .map(|c| c.map(|i| remap[i as usize]))
            .collect();
        let uvs = if uvs.is_empty() {
            Vec::new()
        } else {
            corners
                .iter()
                .map(|c| c.map(|i| Vec2::from(uvs[i as usize])))
                .collect()
        };
        Ok(Self::connect(positions, triangles, corners, uvs))
    }

    /// Build from a surface whose vertices are joined already, with texture
    /// coordinates by triangle corner.
    pub fn from_joined(
        positions: Vec<Vec3>,
        triangles: Vec<[u32; 3]>,
        uvs: Vec<[Vec2; 3]>,
    ) -> Result<Self, SurfaceMeshError> {
        if triangles.is_empty() || positions.is_empty() {
            return Err(SurfaceMeshError::Empty);
        }
        if triangles.len() >= NO_FACE as usize || positions.len() >= NO_FACE as usize {
            return Err(SurfaceMeshError::TooLarge);
        }
        if !uvs.is_empty() && uvs.len() != triangles.len() {
            return Err(SurfaceMeshError::Uvs);
        }
        let count = positions.len() as u32;
        if triangles.as_flattened().iter().any(|v| *v >= count) {
            return Err(SurfaceMeshError::Indices);
        }
        if positions.iter().any(|p| !p.is_finite()) {
            return Err(SurfaceMeshError::Position);
        }
        let corners = triangles.clone();
        Ok(Self::connect(positions, triangles, corners, uvs))
    }

    fn connect(
        positions: Vec<Vec3>,
        triangles: Vec<[u32; 3]>,
        corners: Vec<[u32; 3]>,
        uvs: Vec<[Vec2; 3]>,
    ) -> Self {
        let neighbors = adjacency(&triangles);

        let mut vertex_start = vec![0u32; positions.len() + 1];
        for t in &triangles {
            for &v in t {
                vertex_start[v as usize + 1] += 1;
            }
        }
        for i in 1..vertex_start.len() {
            vertex_start[i] += vertex_start[i - 1];
        }
        let mut cursor = vertex_start.clone();
        let mut vertex_faces = vec![0u32; triangles.len() * 3];
        let mut boundary_vertex = vec![false; positions.len()];
        for (f, t) in triangles.iter().enumerate() {
            for e in 0..3 {
                let slot = &mut cursor[t[e] as usize];
                vertex_faces[*slot as usize] = f as u32;
                *slot += 1;
                if neighbors[f][e] == NO_FACE {
                    boundary_vertex[t[e] as usize] = true;
                    boundary_vertex[t[(e + 1) % 3] as usize] = true;
                }
            }
        }

        let (nodes, order) = build_bvh(&positions, &triangles);
        Self {
            positions,
            triangles,
            corners,
            uvs,
            neighbors,
            vertex_start,
            vertex_faces,
            boundary_vertex,
            nodes,
            order,
        }
    }

    pub fn face_count(&self) -> usize {
        self.triangles.len()
    }
    pub fn vertex_count(&self) -> usize {
        self.positions.len()
    }
    pub fn has_uvs(&self) -> bool {
        !self.uvs.is_empty()
    }
    /// Welded vertex ids of a triangle.
    pub fn triangle(&self, face: u32) -> [u32; 3] {
        self.triangles[face as usize]
    }
    /// Original render-mesh vertex indices of a triangle.
    pub fn render_corners(&self, face: u32) -> [u32; 3] {
        self.corners[face as usize]
    }
    pub fn face_uvs(&self, face: u32) -> Option<[Vec2; 3]> {
        self.uvs.get(face as usize).copied()
    }
    pub fn neighbors(&self, face: u32) -> [u32; 3] {
        self.neighbors[face as usize]
    }
    pub fn position(&self, vertex: u32) -> Vec3 {
        self.positions[vertex as usize]
    }
    pub fn face_positions(&self, face: u32) -> [Vec3; 3] {
        self.triangles[face as usize].map(|v| self.positions[v as usize])
    }
    pub(crate) fn is_boundary_vertex(&self, vertex: u32) -> bool {
        self.boundary_vertex[vertex as usize]
    }
    pub(crate) fn vertex_faces(&self, vertex: u32) -> &[u32] {
        let start = self.vertex_start[vertex as usize] as usize;
        let end = self.vertex_start[vertex as usize + 1] as usize;
        &self.vertex_faces[start..end]
    }
    /// How the surface curves around a corner of a triangle under a linear map:
    /// the mean unit normal, and the sine of the widest angle between it and a
    /// triangle there. Triangles beyond a hard edge do not count.
    pub fn corner_bend(&self, face: u32, corner: usize, linear: Mat3) -> (Vec3, f32) {
        const HARD_ANGLE_COS: f32 = 0.766; // 40 degrees
        let normal = |face| {
            let [a, b, c] = self.face_positions(face).map(|p| linear * p);
            (b - a).cross(c - a).normalize_or_zero()
        };
        let own = normal(face);
        let fan = || {
            self.vertex_faces(self.triangle(face)[corner])
                .iter()
                .map(|&f| normal(f))
                .filter(|n| n.dot(own) >= HARD_ANGLE_COS)
        };
        let mean = fan().fold(Vec3::ZERO, |sum, n| sum + n).normalize_or(own);
        let sine = fan().fold(0.0f32, |widest, n| widest.max(mean.cross(n).length()));
        (mean, sine)
    }
    pub fn bounds(&self) -> (Vec3, Vec3) {
        (self.nodes[0].min, self.nodes[0].max)
    }
    /// UV at a surface point, using that triangle's own corners.
    pub fn uv(&self, point: &SurfacePoint) -> Option<Vec2> {
        let uv = self.uvs.get(point.face as usize)?;
        let b = point.barycentric;
        Some(uv[0] * b.x + uv[1] * b.y + uv[2] * b.z)
    }

    /// Nearest hit along a ray. The direction does not need to be normalized,
    /// so a world ray transformed into local space keeps its world parameter.
    pub fn raycast(
        &self,
        origin: Vec3,
        direction: Vec3,
        max_t: f32,
        sides: FaceSides,
    ) -> Option<SurfaceHit> {
        if !origin.is_finite() || !direction.is_finite() || direction == Vec3::ZERO {
            return None;
        }
        let inverse = direction.recip();
        let mut best: Option<SurfaceHit> = None;
        let mut limit = max_t;
        let mut stack = [0u32; 64];
        let mut len = 1;
        let enter = |index: u32, limit: f32| {
            let node = &self.nodes[index as usize];
            ray_box(node.min, node.max, origin, inverse, limit)
        };
        enter(0, limit)?;
        while len > 0 {
            len -= 1;
            let index = stack[len];
            let node = &self.nodes[index as usize];
            if node.count > 0 {
                let range = node.start as usize..(node.start + node.count) as usize;
                for &face in &self.order[range] {
                    if let Some((t, barycentric)) =
                        ray_triangle(origin, direction, self.face_positions(face), sides)
                        && t < limit
                    {
                        limit = t;
                        best = Some(SurfaceHit {
                            t,
                            point: self.point(face, barycentric),
                        });
                    }
                }
                continue;
            }
            let (left, right) = (index + 1, node.start);
            let a = enter(left, limit);
            let b = enter(right, limit);
            // Visit the nearer child first so the farther one is usually culled.
            let (near, far) = match (a, b) {
                (Some(a), Some(b)) if a <= b => (Some(left), Some(right)),
                (Some(_), Some(_)) => (Some(right), Some(left)),
                (Some(_), None) => (Some(left), None),
                (None, Some(_)) => (Some(right), None),
                (None, None) => (None, None),
            };
            for child in [far, near].into_iter().flatten() {
                if len < stack.len() {
                    stack[len] = child;
                    len += 1;
                }
            }
        }
        best
    }

    /// The boxes that rays pass through and the corners of the triangles in them, as
    /// [`Tree`](crate::procedural::measure::Tree) describes them.
    pub(crate) fn tree(&self) -> (Vec<[u32; 8]>, Vec<[f32; 4]>) {
        let boxes = self.nodes.iter().map(|n| {
            let ([a, b, c], [d, e, f]) = (n.min.to_array(), n.max.to_array());
            let bits = f32::to_bits;
            let (start, count) = (n.start, n.count);
            [
                bits(a),
                bits(b),
                bits(c),
                start,
                bits(d),
                bits(e),
                bits(f),
                count,
            ]
        });
        let corners = self.order.iter().flat_map(|face| {
            let corners = self.face_positions(*face);
            corners.map(|p| p.extend(0.0).to_array())
        });
        (boxes.collect(), corners.collect())
    }

    /// Whether anything blocks the ray before `max_t`.
    pub fn occluded(&self, origin: Vec3, direction: Vec3, max_t: f32, sides: FaceSides) -> bool {
        self.raycast(origin, direction, max_t, sides).is_some()
    }

    /// Closest point on the surface, measured after applying `linear`.
    pub fn closest_point(
        &self,
        target: Vec3,
        linear: Mat3,
        max_distance: f32,
    ) -> Option<SurfacePoint> {
        if !target.is_finite() {
            return None;
        }
        // A conservative scale turns local box distances into world lower bounds.
        let scale = smallest_scale(linear);
        let mut limit = max_distance * max_distance;
        let mut best = None;
        let mut stack = vec![0u32];
        while let Some(index) = stack.pop() {
            let node = &self.nodes[index as usize];
            if box_distance_squared(node, target) * scale * scale > limit {
                continue;
            }
            if node.count == 0 {
                let (left, right) = (index + 1, node.start);
                let a = box_distance_squared(&self.nodes[left as usize], target);
                let b = box_distance_squared(&self.nodes[right as usize], target);
                if a <= b {
                    stack.extend([right, left]);
                } else {
                    stack.extend([left, right]);
                }
                continue;
            }
            for &face in &self.order[node.start as usize..(node.start + node.count) as usize] {
                let corners = self.face_positions(face).map(|p| linear * (p - target));
                let barycentric = closest_to_origin(corners);
                let p = corners[0] * barycentric.x
                    + corners[1] * barycentric.y
                    + corners[2] * barycentric.z;
                let distance = p.length_squared();
                if distance <= limit {
                    limit = distance;
                    best = Some(self.point(face, barycentric));
                }
            }
        }
        best
    }

    /// Triangles whose bounds touch a sphere measured after applying `linear`.
    pub(crate) fn faces_near(&self, center: Vec3, linear: Mat3, radius: f32, out: &mut Vec<u32>) {
        let scale = smallest_scale(linear);
        let limit = if scale > 0.0 {
            (radius / scale).powi(2)
        } else {
            f32::INFINITY
        };
        let mut stack = vec![0u32];
        while let Some(index) = stack.pop() {
            let node = &self.nodes[index as usize];
            if box_distance_squared(node, center) > limit {
                continue;
            }
            if node.count == 0 {
                stack.extend([index + 1, node.start]);
            } else {
                out.extend_from_slice(
                    &self.order[node.start as usize..(node.start + node.count) as usize],
                );
            }
        }
    }

    pub(crate) fn point(&self, face: u32, barycentric: Vec3) -> SurfacePoint {
        let p = self.face_positions(face);
        SurfacePoint {
            face,
            barycentric,
            position: p[0] * barycentric.x + p[1] * barycentric.y + p[2] * barycentric.z,
        }
    }
}

fn smallest_scale(m: Mat3) -> f32 {
    // sigma_min >= |det| / sigma_max^2, and the Frobenius norm bounds sigma_max.
    let frobenius =
        m.x_axis.length_squared() + m.y_axis.length_squared() + m.z_axis.length_squared();
    if frobenius <= 0.0 {
        return 0.0;
    }
    // Uniform scale is by far the common case and has an exact answer.
    let (x, y, z) = (m.x_axis.length(), m.y_axis.length(), m.z_axis.length());
    let orthogonal = m.x_axis.dot(m.y_axis).abs() <= 1e-4 * x * y
        && m.x_axis.dot(m.z_axis).abs() <= 1e-4 * x * z
        && m.y_axis.dot(m.z_axis).abs() <= 1e-4 * y * z;
    if orthogonal {
        x.min(y).min(z) * 0.999
    } else {
        m.determinant().abs() / frobenius
    }
}

/// Hashing for grid cells. Their coordinates come from the mesh, not from outside
/// the program, and the standard hasher would take most of the time.
#[derive(Default)]
struct CellHasher(u64);

impl Hasher for CellHasher {
    fn finish(&self) -> u64 {
        self.0 ^ (self.0 >> 29)
    }
    fn write(&mut self, bytes: &[u8]) {
        for byte in bytes {
            self.write_i64(i64::from(*byte));
        }
    }
    fn write_i64(&mut self, value: i64) {
        self.0 = (self.0.rotate_left(23) ^ value as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    }
}

pub(crate) fn weld(input: &[[f32; 3]]) -> (Vec<Vec3>, Vec<u32>) {
    let mut min = Vec3::splat(f32::INFINITY);
    let mut max = Vec3::splat(f32::NEG_INFINITY);
    for p in input {
        min = min.min(Vec3::from(*p));
        max = max.max(Vec3::from(*p));
    }
    let tolerance = ((max - min).max_element() * WELD_FRACTION).max(f32::MIN_POSITIVE);
    let cell = tolerance * 4.0;
    let key = |p: Vec3| ((p - min) / cell).floor().as_i64vec3();
    // The first point of every cell, and for every point the next one in its cell.
    let mut cells: HashMap<glam::I64Vec3, u32, BuildHasherDefault<CellHasher>> =
        HashMap::with_capacity_and_hasher(input.len() / 2, BuildHasherDefault::default());
    let mut next: Vec<u32> = Vec::with_capacity(input.len() / 2);
    let mut positions: Vec<Vec3> = Vec::with_capacity(input.len());
    let mut remap = Vec::with_capacity(input.len());
    for p in input {
        let p = Vec3::from(*p);
        let (low, high) = (
            key(p - Vec3::splat(tolerance)),
            key(p + Vec3::splat(tolerance)),
        );
        let mut found = None;
        'search: for x in low.x..=high.x {
            for y in low.y..=high.y {
                for z in low.z..=high.z {
                    let mut id = cells.get(&glam::I64Vec3::new(x, y, z)).copied();
                    while let Some(i) = id {
                        if positions[i as usize].distance_squared(p) <= tolerance * tolerance {
                            found = id;
                            break;
                        }
                        id = Some(next[i as usize]).filter(|&i| i != NO_FACE);
                    }
                    if found.is_some() {
                        break 'search;
                    }
                }
            }
        }
        remap.push(found.unwrap_or_else(|| {
            let id = positions.len() as u32;
            positions.push(p);
            next.push(NO_FACE);
            let mut last = *cells.entry(key(p)).or_insert(id);
            while last != id {
                match next[last as usize] {
                    NO_FACE => next[last as usize] = id,
                    other => last = other,
                }
            }
            id
        }));
    }
    (positions, remap)
}

fn adjacency(triangles: &[[u32; 3]]) -> Vec<[u32; 3]> {
    // All edges by their lower vertex.
    let edges = || {
        let faces = triangles.iter().enumerate();
        faces.flat_map(|(f, t)| {
            (0..3).filter_map(move |e| {
                let (a, b) = (t[e], t[(e + 1) % 3]);
                (a != b).then_some((a.min(b), (a.max(b), f as u32, e as u8, a < b)))
            })
        })
    };
    let vertices = triangles.as_flattened().iter().max().map_or(0, |v| v + 1);
    let mut starts = vec![0u32; vertices as usize + 1];
    for (low, _) in edges() {
        starts[low as usize + 1] += 1;
    }
    for i in 1..starts.len() {
        starts[i] += starts[i - 1];
    }
    let mut sorted = vec![(0u32, 0u32, 0u8, false); starts[starts.len() - 1] as usize];
    let mut fill = starts.clone();
    for (low, edge) in edges() {
        let slot = &mut fill[low as usize];
        sorted[*slot as usize] = edge;
        *slot += 1;
    }
    let mut neighbors = vec![[NO_FACE; 3]; triangles.len()];
    for bounds in starts.windows(2) {
        let edges = &mut sorted[bounds[0] as usize..bounds[1] as usize];
        edges.sort_unstable();
        for group in edges.chunk_by(|a, b| a.0 == b.0) {
            // Pair opposite windings. An edge shared by more than two triangles has
            // no unique continuation, so each consistent pair is linked once.
            let mut forward = group.iter().filter(|e| e.3);
            let mut backward = group.iter().filter(|e| !e.3);
            let mut linked = false;
            let mut link = |a: &(u32, u32, u8, bool), b: &(u32, u32, u8, bool)| {
                neighbors[a.1 as usize][a.2 as usize] = b.1;
                neighbors[b.1 as usize][b.2 as usize] = a.1;
            };
            while let (Some(a), Some(b)) = (forward.next(), backward.next()) {
                link(a, b);
                linked = true;
            }
            // Inconsistently wound imports still form one surface across the edge.
            if !linked && group.len() == 2 {
                link(&group[0], &group[1]);
            }
        }
    }
    neighbors
}

/// Smallest part of the tree worth a thread of its own.
const PARALLEL_TRIANGLES: usize = 1 << 15;

fn build_bvh(positions: &[Vec3], triangles: &[[u32; 3]]) -> (Vec<Node>, Vec<u32>) {
    let centers: Vec<Vec3> = triangles
        .iter()
        .map(|t| {
            let p = t.map(|v| positions[v as usize]);
            (p[0].min(p[1]).min(p[2]) + p[0].max(p[1]).max(p[2])) * 0.5
        })
        .collect();
    let mut order: Vec<u32> = (0..triangles.len() as u32).collect();
    let mut nodes = Vec::with_capacity(triangles.len());
    // Up to eight threads.
    let shape = (positions, triangles, &centers[..]);
    build_node(shape, &mut order, 0, &mut nodes, 3);
    (nodes, order)
}

/// Corners, triangles and the centers of their boxes.
type Shape<'a> = (&'a [Vec3], &'a [[u32; 3]], &'a [Vec3]);

fn build_node(shape: Shape, order: &mut [u32], offset: usize, nodes: &mut Vec<Node>, splits: u32) {
    let (positions, triangles, centers) = shape;
    let mut min = Vec3::splat(f32::INFINITY);
    let mut max = Vec3::splat(f32::NEG_INFINITY);
    let mut center_min = min;
    let mut center_max = max;
    for &f in order.iter() {
        for v in triangles[f as usize] {
            min = min.min(positions[v as usize]);
            max = max.max(positions[v as usize]);
        }
        center_min = center_min.min(centers[f as usize]);
        center_max = center_max.max(centers[f as usize]);
    }
    let index = nodes.len();
    nodes.push(Node {
        min,
        max,
        start: offset as u32,
        count: order.len() as u32,
    });
    if order.len() <= LEAF_TRIANGLES {
        return;
    }
    // Median splits bound the depth at log2(n), so traversal stacks are fixed.
    let extent = center_max - center_min;
    let axis = if extent.x >= extent.y && extent.x >= extent.z {
        0
    } else if extent.y >= extent.z {
        1
    } else {
        2
    };
    let middle = order.len() / 2;
    order.select_nth_unstable_by(middle, |&a, &b| {
        centers[a as usize][axis].total_cmp(&centers[b as usize][axis])
    });
    let order_len = order.len();
    let (left, right) = order.split_at_mut(middle);
    nodes[index].count = 0;
    if splits == 0 || order_len < PARALLEL_TRIANGLES {
        build_node(shape, left, offset, nodes, 0);
        nodes[index].start = nodes.len() as u32;
        build_node(shape, right, offset + middle, nodes, 0);
        return;
    }
    let half = |order, offset| {
        let mut nodes = Vec::new();
        build_node(shape, order, offset, &mut nodes, splits - 1);
        nodes
    };
    let (left, right) = std::thread::scope(|scope| {
        let left = scope.spawn(|| half(left, offset));
        let right = half(right, offset + middle);
        (left.join().expect("tree worker panicked"), right)
    });
    for (part, side) in [left, right].into_iter().enumerate() {
        let base = nodes.len() as u32;
        if part == 1 {
            nodes[index].start = base;
        }
        // Inner nodes name their second child by its place in the list.
        nodes.extend(side.into_iter().map(|mut node| {
            node.start += if node.count == 0 { base } else { 0 };
            node
        }));
    }
}

/// Where a ray enters a box, if it does before `max_t`.
pub(crate) fn ray_box(
    low: Vec3,
    high: Vec3,
    origin: Vec3,
    inverse: Vec3,
    max_t: f32,
) -> Option<f32> {
    let a = (low - origin) * inverse;
    let b = (high - origin) * inverse;
    let mut near = 0.0f32;
    let mut far = max_t;
    for axis in 0..3 {
        // A ray lying exactly in the plane of a side yields 0 * inf, which is no number.
        // It touches the box along this axis everywhere.
        if a[axis].is_nan() || b[axis].is_nan() {
            continue;
        }
        near = near.max(a[axis].min(b[axis]));
        far = far.min(a[axis].max(b[axis]));
    }
    // Rounding must not cull a triangle lying on the box surface.
    (near <= far * (1.0 + 4.0 * f32::EPSILON) + f32::MIN_POSITIVE).then_some(near)
}

fn box_distance_squared(node: &Node, p: Vec3) -> f32 {
    (node.min - p)
        .max(p - node.max)
        .max(Vec3::ZERO)
        .length_squared()
}

/// Scale-independent ray/triangle test returning `t` and corner weights.
pub(crate) fn ray_triangle(
    origin: Vec3,
    direction: Vec3,
    p: [Vec3; 3],
    sides: FaceSides,
) -> Option<(f32, Vec3)> {
    // Work relative to the ray in f64: millimetre triangles seen from metres
    // away lose their area entirely in an absolute f32 determinant test.
    let d = direction.as_dvec3();
    let a = p[0].as_dvec3() - origin.as_dvec3();
    let e1 = p[1].as_dvec3() - p[0].as_dvec3();
    let e2 = p[2].as_dvec3() - p[0].as_dvec3();
    let normal = e1.cross(e2);
    let determinant = -d.dot(normal);
    match sides {
        FaceSides::Front if determinant <= 0.0 => return None,
        FaceSides::Back if determinant >= 0.0 => return None,
        _ => {}
    }
    if determinant.abs() <= 1e-12 * d.length() * normal.length() || determinant == 0.0 {
        return None;
    }
    let inverse = determinant.recip();
    let t = -a.dot(normal) * inverse;
    if !(t > 0.0) {
        return None;
    }
    let c = d.cross(a);
    let u = e2.dot(c) * inverse;
    let v = -e1.dot(c) * inverse;
    const EDGE: f64 = -1e-7;
    if u < EDGE || v < EDGE || u + v > 1.0 - EDGE {
        return None;
    }
    let (u, v) = (u.clamp(0.0, 1.0), v.clamp(0.0, 1.0));
    Some((
        t as f32,
        glam::DVec3::new((1.0 - u - v).max(0.0), u, v).as_vec3(),
    ))
}

/// Corner weights of the triangle point closest to the origin.
fn closest_to_origin([a, b, c]: [Vec3; 3]) -> Vec3 {
    // Ericson, Real-Time Collision Detection, 5.1.5, with the query at zero.
    let (ab, ac) = (b - a, c - a);
    let (d1, d2) = (-ab.dot(a), -ac.dot(a));
    if d1 <= 0.0 && d2 <= 0.0 {
        return Vec3::X;
    }
    let (d3, d4) = (-ab.dot(b), -ac.dot(b));
    if d3 >= 0.0 && d4 <= d3 {
        return Vec3::Y;
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        let v = d1 / (d1 - d3).max(f32::MIN_POSITIVE);
        return Vec3::new(1.0 - v, v, 0.0);
    }
    let (d5, d6) = (-ab.dot(c), -ac.dot(c));
    if d6 >= 0.0 && d5 <= d6 {
        return Vec3::Z;
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        let w = d2 / (d2 - d6).max(f32::MIN_POSITIVE);
        return Vec3::new(1.0 - w, 0.0, w);
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && d4 - d3 >= 0.0 && d5 - d6 >= 0.0 {
        let w = (d4 - d3) / ((d4 - d3) + (d5 - d6)).max(f32::MIN_POSITIVE);
        return Vec3::new(0.0, 1.0 - w, w);
    }
    let sum = va + vb + vc;
    if sum <= 0.0 {
        return Vec3::X;
    }
    Vec3::new(va, vb, vc) / sum
}

#[cfg(test)]
pub(crate) mod fixtures {
    use super::*;

    /// Latitude/longitude sphere with a UV seam and duplicated pole vertices.
    pub fn sphere(radius: f32, sectors: u32, stacks: u32) -> SurfaceMesh {
        use std::f32::consts::PI;
        let (mut positions, mut uvs, mut indices) = (Vec::new(), Vec::new(), Vec::new());
        for i in 0..=stacks {
            let polar = PI * i as f32 / stacks as f32;
            for j in 0..=sectors {
                let angle = 2.0 * PI * j as f32 / sectors as f32;
                positions.push([
                    radius * polar.sin() * angle.cos(),
                    radius * polar.cos(),
                    -radius * polar.sin() * angle.sin(),
                ]);
                uvs.push([j as f32 / sectors as f32, i as f32 / stacks as f32]);
            }
        }
        for i in 0..stacks {
            for j in 0..sectors {
                let a = i * (sectors + 1) + j;
                let b = a + sectors + 1;
                if i > 0 {
                    indices.extend([a, b, a + 1]);
                }
                if i + 1 < stacks {
                    indices.extend([a + 1, b, b + 1]);
                }
            }
        }
        SurfaceMesh::new(&positions, &uvs, indices.into_iter()).unwrap()
    }

    /// Unit cube with separate charts for each side in a 3x2 atlas.
    pub fn cube() -> SurfaceMesh {
        let sides = [
            (Vec3::X, Vec3::NEG_Z),
            (Vec3::NEG_X, Vec3::Z),
            (Vec3::Y, Vec3::X),
            (Vec3::NEG_Y, Vec3::X),
            (Vec3::Z, Vec3::X),
            (Vec3::NEG_Z, Vec3::NEG_X),
        ];
        let (mut positions, mut uvs, mut indices) = (Vec::new(), Vec::new(), Vec::new());
        for (n, (normal, right)) in sides.into_iter().enumerate() {
            let up = normal.cross(right);
            let base = positions.len() as u32;
            let corner = Vec2::new((n % 3) as f32 / 3.0, (n / 3) as f32 / 2.0);
            for (x, y) in [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)] {
                let p = normal * 0.5 + right * (x - 0.5) + up * (y - 0.5);
                positions.push(p.to_array());
                let uv = corner + Vec2::new(0.02 + x * 0.28, 0.02 + (1.0 - y) * 0.28 * 1.5);
                uvs.push(uv.to_array());
            }
            indices.extend([0, 1, 2, 0, 2, 3].map(|i| base + i));
        }
        SurfaceMesh::new(&positions, &uvs, indices.into_iter()).unwrap()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_ray_in_the_plane_of_a_side_meets_the_box() {
        let origin = Vec3::new(4.0, 0.0, 0.5);
        for (low, high) in [(0.0, 1.0), (-1.0, 0.0)] {
            let (low, high) = (Vec3::new(-1.0, low, 0.0), Vec3::new(1.0, high, 1.0));
            for zero in [0.0, -0.0] {
                let inverse = Vec3::new(-1.0, zero, zero).recip();
                assert_eq!(ray_box(low, high, origin, inverse, 9.0), Some(3.0));
                let above = origin + Vec3::Y * 1.5;
                assert_eq!(ray_box(low, high, above, inverse, 9.0), None);
            }
        }
    }

    #[test]
    fn welding_closes_seams_and_hard_edges() {
        let cube = fixtures::cube();
        assert_eq!(cube.vertex_count(), 8);
        for f in 0..12 {
            assert!(cube.neighbors(f).iter().all(|n| *n != NO_FACE));
        }
        let sphere = fixtures::sphere(0.5, 32, 18);
        assert_eq!(sphere.vertex_count(), 32 * 17 + 2);
        for f in 0..sphere.face_count() as u32 {
            for (e, n) in sphere.neighbors(f).into_iter().enumerate() {
                assert_ne!(n, NO_FACE);
                let t = sphere.triangle(f);
                let other = sphere.triangle(n);
                assert!(other.contains(&t[e]) && other.contains(&t[(e + 1) % 3]));
            }
        }
    }

    #[test]
    fn raycast_matches_an_exhaustive_search() {
        let mesh = fixtures::sphere(0.5, 48, 24);
        let mut seed = 7u32;
        let mut random = || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) as f32 / (1 << 24) as f32 * 2.0 - 1.0
        };
        let mut hits = 0;
        for _ in 0..2000 {
            let origin = Vec3::new(random(), random(), random()).normalize_or(Vec3::X) * 3.0;
            let target = Vec3::new(random(), random(), random()) * 0.6;
            let direction = target - origin;
            for sides in [FaceSides::Both, FaceSides::Front, FaceSides::Back] {
                let expected = (0..mesh.face_count() as u32)
                    .filter_map(|f| ray_triangle(origin, direction, mesh.face_positions(f), sides))
                    .map(|h| h.0)
                    .min_by(f32::total_cmp);
                let actual = mesh.raycast(origin, direction, f32::INFINITY, sides);
                assert_eq!(actual.map(|h| h.t), expected);
                hits += usize::from(actual.is_some());
            }
        }
        assert!(hits > 1000);
    }

    #[test]
    fn raycast_finds_tiny_triangles_and_axis_aligned_rays() {
        let s = 1.0e-4;
        let mesh = SurfaceMesh::new(
            &[[0., 0., 0.], [s, 0., 0.], [0., s, 0.]],
            &[],
            [0u32, 1, 2].into_iter(),
        )
        .unwrap();
        let hit = mesh
            .raycast(
                Vec3::new(s * 0.25, s * 0.25, 10.0),
                Vec3::NEG_Z,
                f32::INFINITY,
                FaceSides::Front,
            )
            .unwrap();
        assert!((hit.t - 10.0).abs() < 1e-4);
        assert!((hit.point.barycentric - Vec3::new(0.5, 0.25, 0.25)).length() < 1e-2);
        assert!(
            mesh.raycast(
                Vec3::new(s * 0.25, s * 0.25, 10.0),
                Vec3::NEG_Z,
                f32::INFINITY,
                FaceSides::Back
            )
            .is_none()
        );
    }

    #[test]
    fn closest_point_respects_nonuniform_scale() {
        let mesh = fixtures::sphere(0.5, 48, 24);
        for linear in [
            Mat3::IDENTITY,
            Mat3::from_diagonal(Vec3::new(3.0, 1.0, 0.25)),
        ] {
            for target in [
                Vec3::new(0.7, 0.2, 0.1),
                Vec3::new(-0.1, 0.1, 0.0),
                Vec3::new(0.0, -2.0, 0.4),
            ] {
                let distance = |p: Vec3| (linear * (p - target)).length();
                let expected = (0..mesh.face_count() as u32)
                    .map(|f| {
                        let c = mesh.face_positions(f).map(|p| linear * (p - target));
                        let b = closest_to_origin(c);
                        (c[0] * b.x + c[1] * b.y + c[2] * b.z).length()
                    })
                    .min_by(f32::total_cmp)
                    .unwrap();
                let point = mesh.closest_point(target, linear, f32::INFINITY).unwrap();
                assert!((distance(point.position) - expected).abs() < 1e-5);
            }
        }
    }

    #[test]
    fn malformed_meshes_are_refused() {
        let p = [[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]];
        let new = |p: &[[f32; 3]], uv: &[[f32; 2]], i: Vec<u32>| {
            SurfaceMesh::new(p, uv, i.into_iter()).err()
        };
        assert_eq!(new(&p, &[], vec![]), Some(SurfaceMeshError::Empty));
        assert_eq!(new(&p, &[], vec![0, 1]), Some(SurfaceMeshError::Indices));
        assert_eq!(new(&p, &[], vec![0, 1, 3]), Some(SurfaceMeshError::Indices));
        assert_eq!(
            new(&p, &[[0., 0.]], vec![0, 1, 2]),
            Some(SurfaceMeshError::Uvs)
        );
        assert_eq!(
            new(
                &[[0., 0., 0.], [1., f32::NAN, 0.], [0., 1., 0.]],
                &[],
                vec![0, 1, 2]
            ),
            Some(SurfaceMeshError::Position)
        );
    }

    /// The plain versions that the fast ones must agree with.
    fn weld_reference(input: &[[f32; 3]]) -> (Vec<Vec3>, Vec<u32>) {
        let mut min = Vec3::splat(f32::INFINITY);
        let mut max = Vec3::splat(f32::NEG_INFINITY);
        for p in input {
            min = min.min(Vec3::from(*p));
            max = max.max(Vec3::from(*p));
        }
        let tolerance = ((max - min).max_element() * WELD_FRACTION).max(f32::MIN_POSITIVE);
        let cell = tolerance * 4.0;
        let key = |p: Vec3| ((p - min) / cell).floor().as_i64vec3();
        let mut cells: HashMap<glam::I64Vec3, Vec<u32>> = HashMap::with_capacity(input.len());
        let mut positions: Vec<Vec3> = Vec::with_capacity(input.len());
        let mut remap = Vec::with_capacity(input.len());
        for p in input {
            let p = Vec3::from(*p);
            let (low, high) = (
                key(p - Vec3::splat(tolerance)),
                key(p + Vec3::splat(tolerance)),
            );
            let mut found = None;
            'search: for x in low.x..=high.x {
                for y in low.y..=high.y {
                    for z in low.z..=high.z {
                        let Some(ids) = cells.get(&glam::I64Vec3::new(x, y, z)) else {
                            continue;
                        };
                        found = ids.iter().copied().find(|&i| {
                            positions[i as usize].distance_squared(p) <= tolerance * tolerance
                        });
                        if found.is_some() {
                            break 'search;
                        }
                    }
                }
            }
            remap.push(found.unwrap_or_else(|| {
                let id = positions.len() as u32;
                positions.push(p);
                cells.entry(key(p)).or_default().push(id);
                id
            }));
        }
        (positions, remap)
    }

    fn adjacency_reference(triangles: &[[u32; 3]]) -> Vec<[u32; 3]> {
        let mut edges = Vec::with_capacity(triangles.len() * 3);
        for (f, t) in triangles.iter().enumerate() {
            for e in 0..3 {
                let (a, b) = (t[e], t[(e + 1) % 3]);
                if a != b {
                    edges.push((a.min(b), a.max(b), f as u32, e as u8, a < b));
                }
            }
        }
        edges.sort_unstable();
        let mut neighbors = vec![[NO_FACE; 3]; triangles.len()];
        let mut i = 0;
        while i < edges.len() {
            let mut end = i + 1;
            while end < edges.len() && edges[end].0 == edges[i].0 && edges[end].1 == edges[i].1 {
                end += 1;
            }
            let group = &edges[i..end];
            // Pair opposite windings. An edge shared by more than two triangles has
            // no unique continuation, so each consistent pair is linked once.
            let mut forward = group.iter().filter(|e| e.4);
            let mut backward = group.iter().filter(|e| !e.4);
            let mut linked = false;
            while let (Some(a), Some(b)) = (forward.next(), backward.next()) {
                neighbors[a.2 as usize][a.3 as usize] = b.2;
                neighbors[b.2 as usize][b.3 as usize] = a.2;
                linked = true;
            }
            // Inconsistently wound imports still form one surface across the edge.
            if !linked && group.len() == 2 {
                let (a, b) = (group[0], group[1]);
                neighbors[a.2 as usize][a.3 as usize] = b.2;
                neighbors[b.2 as usize][b.3 as usize] = a.2;
            }
            i = end;
        }
        neighbors
    }

    #[test]
    fn preparing_a_mesh_fast_gives_the_same_result() {
        let source = crate::surface_mesh::fixtures::sphere(1.0, 220, 150);
        // Separate corners, some within the welding distance, one face doubled and
        // one turned over.
        let mut input = Vec::new();
        for face in 0..source.face_count() as u32 {
            let mut corners = source.face_positions(face);
            if face % 97 == 0 {
                corners.swap(0, 1);
            }
            let shift = Vec3::splat((face % 5) as f32 * 1.0e-8);
            input.extend(corners.map(|p| (p + shift).to_array()));
            if face % 101 == 0 {
                input.extend(corners.map(|p| p.to_array()));
            }
        }
        let (positions, remap) = weld(&input);
        assert!((positions.clone(), remap.clone()) == weld_reference(&input));
        assert!(positions.len() < input.len() / 4);
        let triangles: Vec<[u32; 3]> = remap.as_chunks::<3>().0.to_vec();
        assert_eq!(adjacency(&triangles), adjacency_reference(&triangles));

        assert!(triangles.len() > PARALLEL_TRIANGLES);
        let (nodes, order) = build_bvh(&positions, &triangles);
        let centers: Vec<Vec3> = triangles
            .iter()
            .map(|t| {
                let p = t.map(|v| positions[v as usize]);
                (p[0].min(p[1]).min(p[2]) + p[0].max(p[1]).max(p[2])) * 0.5
            })
            .collect();
        let (mut single, mut single_order) =
            (Vec::new(), (0..triangles.len() as u32).collect::<Vec<_>>());
        build_node(
            (&positions, &triangles, &centers),
            &mut single_order,
            0,
            &mut single,
            0,
        );
        assert_eq!(order, single_order);
        let plain = |nodes: &[Node]| -> Vec<_> {
            nodes
                .iter()
                .map(|n| (n.min, n.max, n.start, n.count))
                .collect()
        };
        assert_eq!(plain(&nodes), plain(&single));
    }
}
