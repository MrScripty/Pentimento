//! Shared median-split hierarchy for picking, rendering and light transport.
//! A plain ray mesh retains vertex indices. Only painting needs to weld seams,
//! find neighbours and build vertex fans.
use super::*;

/// A bounded-depth index over world boxes or the triangles of one object.
/// The order used for construction is also the order of user indices.
#[derive(Clone, Debug)]
pub struct RayIndex {
    pub(super) nodes: Vec<Node>,
    pub(super) order: Vec<u32>,
}

#[derive(Clone, Copy)]
enum Bounds<'a> {
    Boxes(&'a [(Vec3, Vec3)]),
    Mesh(&'a [Vec3], &'a [[u32; 3]]),
}

impl Bounds<'_> {
    fn at(self, i: usize) -> (Vec3, Vec3) {
        match self {
            Self::Boxes(boxes) => boxes[i],
            Self::Mesh(positions, triangles) => {
                let [a, b, c] = triangles[i].map(|j| positions[j as usize]);
                (a.min(b).min(c), a.max(b).max(c))
            }
        }
    }
}

impl RayIndex {
    /// Visit bounds and original primitive IDs in depth-first order for
    /// acceleration structure uploads. An empty slice marks a branch, which
    /// is followed by its two subtrees. An empty index yields no nodes.
    pub fn preorder(&self) -> impl ExactSizeIterator<Item = (Vec3, Vec3, &[u32])> {
        self.nodes.iter().map(|node| {
            let start = node.start as usize;
            let items = if node.count == 0 {
                &[]
            } else {
                &self.order[start..start + node.count as usize]
            };
            (node.min, node.max, items)
        })
    }

    /// Build a hierarchy over independent objects. Empty scenes are valid.
    pub fn new(boxes: &[(Vec3, Vec3)]) -> Result<Self, SurfaceMeshError> {
        if boxes.len() >= NO_FACE as usize {
            return Err(SurfaceMeshError::TooLarge);
        }
        if boxes
            .iter()
            .any(|(lo, hi)| !lo.is_finite() || !hi.is_finite() || lo.cmpgt(*hi).any())
        {
            return Err(SurfaceMeshError::Position);
        }
        Ok(Self::build(Bounds::Boxes(boxes), boxes.len(), 3))
    }

    pub(super) fn mesh(positions: &[Vec3], triangles: &[[u32; 3]]) -> Self {
        Self::build(Bounds::Mesh(positions, triangles), triangles.len(), 3)
    }

    #[cfg(test)]
    pub(super) fn serial(positions: &[Vec3], triangles: &[[u32; 3]]) -> Self {
        assert!(triangles.len() > PARALLEL_TRIANGLES);
        Self::build(Bounds::Mesh(positions, triangles), triangles.len(), 0)
    }

    fn build(bounds: Bounds, count: usize, splits: u32) -> Self {
        let centers: Vec<Vec3> = (0..count)
            .map(|i| {
                let (min, max) = bounds.at(i);
                min * 0.5 + max * 0.5
            })
            .collect();
        let mut order: Vec<u32> = (0..count as u32).collect();
        let mut nodes = Vec::with_capacity(count);
        if count != 0 {
            build_node((bounds, &centers), &mut order, 0, &mut nodes, splits);
        }
        nodes.shrink_to_fit();
        Self { nodes, order }
    }

    /// Intersect only potentially nearer objects. The callback receives the
    /// original index and current distance bound, returning a distance and value.
    pub fn nearest<T>(
        &self,
        origin: Vec3,
        direction: Vec3,
        max_t: f32,
        mut test: impl FnMut(u32, f32) -> Option<(f32, T)>,
    ) -> Option<T> {
        if !origin.is_finite() || !direction.is_finite() || direction == Vec3::ZERO {
            return None;
        }
        let inverse = direction.recip();
        let mut best = None;
        let mut limit = max_t;
        let mut stack = [0u32; 64];
        let mut len = 1;
        let enter = |index: u32, limit: f32| {
            let node = &self.nodes[index as usize];
            ray_box(node.min, node.max, origin, inverse, limit)
        };
        if self.nodes.is_empty() {
            return None;
        }
        enter(0, limit)?;
        while len > 0 {
            len -= 1;
            let index = stack[len];
            let node = &self.nodes[index as usize];
            if node.count > 0 {
                let range = node.start as usize..(node.start + node.count) as usize;
                for &face in &self.order[range] {
                    if let Some((t, hit)) = test(face, limit)
                        && t >= 0.
                        && t < limit
                    {
                        limit = t;
                        best = Some(hit);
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

    pub(super) fn triangles(
        &self,
        origin: Vec3,
        direction: Vec3,
        max_t: f32,
        sides: FaceSides,
        corners: impl Fn(u32) -> [Vec3; 3],
    ) -> Option<SurfaceHit> {
        self.nearest(origin, direction, max_t, |face, _| {
            let p = corners(face);
            let (t, barycentric) = ray_triangle(origin, direction, p, sides)?;
            let position = p[0] * barycentric.x + p[1] * barycentric.y + p[2] * barycentric.z;
            Some((
                t,
                SurfaceHit {
                    t,
                    point: SurfacePoint {
                        face,
                        barycentric,
                        position,
                    },
                },
            ))
        })
    }
}

/// An indexed triangle mesh for nearest-hit rays. Optional UVs are per vertex.
#[derive(Clone, Debug)]
pub struct RayMesh {
    positions: Vec<Vec3>,
    triangles: Vec<[u32; 3]>,
    uvs: Vec<[f32; 2]>,
    index: RayIndex,
}

impl RayMesh {
    /// The same hierarchy used by [Self::raycast], indexed by face ID.
    pub fn index(&self) -> &RayIndex {
        &self.index
    }

    /// Number of faces addressable by [Self::face_positions].
    pub fn face_count(&self) -> usize {
        self.triangles.len()
    }

    pub fn new(
        positions: Vec<Vec3>,
        triangles: Vec<[u32; 3]>,
        uvs: Vec<[f32; 2]>,
    ) -> Result<Self, SurfaceMeshError> {
        if positions.is_empty() || triangles.is_empty() {
            return Err(SurfaceMeshError::Empty);
        }
        if positions.len() >= NO_FACE as usize || triangles.len() >= NO_FACE as usize {
            return Err(SurfaceMeshError::TooLarge);
        }
        if triangles
            .as_flattened()
            .iter()
            .any(|i| *i as usize >= positions.len())
        {
            return Err(SurfaceMeshError::Indices);
        }
        if positions.iter().any(|p| !p.is_finite()) {
            return Err(SurfaceMeshError::Position);
        }
        if (!uvs.is_empty() && uvs.len() != positions.len())
            || uvs.iter().flatten().any(|v| !v.is_finite())
        {
            return Err(SurfaceMeshError::Uvs);
        }
        let index = RayIndex::mesh(&positions, &triangles);
        Ok(Self {
            positions,
            triangles,
            uvs,
            index,
        })
    }

    pub fn bounds(&self) -> (Vec3, Vec3) {
        let root = self.index.nodes[0];
        (root.min, root.max)
    }

    pub fn render_corners(&self, face: u32) -> [u32; 3] {
        self.triangles[face as usize]
    }

    pub fn face_positions(&self, face: u32) -> [Vec3; 3] {
        self.render_corners(face)
            .map(|i| self.positions[i as usize])
    }

    /// Coordinates of all vertices, or none.
    pub fn uvs(&self) -> &[[f32; 2]] {
        &self.uvs
    }

    pub fn face_uvs(&self, face: u32) -> Option<[Vec2; 3]> {
        (!self.uvs.is_empty()).then(|| {
            self.render_corners(face)
                .map(|i| Vec2::from(self.uvs[i as usize]))
        })
    }

    pub fn uv(&self, point: &SurfacePoint) -> Option<Vec2> {
        let [a, b, c] = self.face_uvs(point.face)?;
        let w = point.barycentric;
        Some(a * w.x + b * w.y + c * w.z)
    }

    pub fn raycast(
        &self,
        origin: Vec3,
        direction: Vec3,
        max_t: f32,
        sides: FaceSides,
    ) -> Option<SurfaceHit> {
        self.index
            .triangles(origin, direction, max_t, sides, |face| {
                self.face_positions(face)
            })
    }
}

const PARALLEL_TRIANGLES: usize = 1 << 15;

type Shape<'a> = (Bounds<'a>, &'a [Vec3]);

fn build_node(shape: Shape, order: &mut [u32], offset: usize, nodes: &mut Vec<Node>, splits: u32) {
    let (bounds, centers) = shape;
    let mut min = Vec3::splat(f32::INFINITY);
    let mut max = Vec3::splat(f32::NEG_INFINITY);
    let mut center_min = min;
    let mut center_max = max;
    for &f in order.iter() {
        let (low, high) = bounds.at(f as usize);
        min = min.min(low);
        max = max.max(high);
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
    if cfg!(target_arch = "wasm32") || splits == 0 || order_len < PARALLEL_TRIANGLES {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lean_and_connected_indices_agree_across_seams_and_face_sides() {
        let positions = vec![
            Vec3::ZERO,
            Vec3::X,
            Vec3::Y,
            Vec3::Y,
            Vec3::X,
            Vec3::X + Vec3::Y,
        ];
        let uv = vec![
            [0., 0.],
            [0.5, 0.],
            [0., 0.5],
            [0.5, 1.],
            [1., 0.5],
            [1., 1.],
        ];
        let triangles = vec![[0, 1, 2], [3, 4, 5]];
        let raw: Vec<_> = positions.iter().map(|p| p.to_array()).collect();
        let paint = SurfaceMesh::new(&raw, &uv, triangles.as_flattened().iter().copied()).unwrap();
        let lean = RayMesh::new(positions, triangles, uv).unwrap();
        assert_eq!(paint.bounds(), lean.bounds());
        for sides in [FaceSides::Both, FaceSides::Front, FaceSides::Back] {
            for i in 0..11 {
                for j in 0..11 {
                    let origin = Vec3::new(i as f32 / 10., j as f32 / 10., 1.);
                    let actual = lean.raycast(origin, -Vec3::Z, 2., sides);
                    let expected = paint.raycast(origin, -Vec3::Z, 2., sides);
                    assert_eq!(actual, expected);
                    if let Some(hit) = actual {
                        assert_eq!(lean.uv(&hit.point), paint.uv(&hit.point));
                    }
                }
            }
        }
    }

    #[test]
    fn a_scene_ray_skips_distant_objects_and_returns_the_nearest_hit() {
        let boxes: Vec<_> = (0..8192)
            .map(|x| {
                let start = Vec3::X * x as f32 * 2.;
                (start, start + Vec3::ONE)
            })
            .collect();
        let index = RayIndex::new(&boxes).unwrap();
        let mut tested = 0;
        let nearest = index.nearest(
            Vec3::new(513. * 2. + 0.5, 0.25, -1.),
            Vec3::Z,
            10.,
            |i, _| {
                tested += 1;
                (i == 513).then_some((1., i))
            },
        );
        assert_eq!(nearest, Some(513));
        assert!(tested <= 4, "{tested}");
        let empty = RayIndex::new(&[]).unwrap();
        assert!(
            empty
                .nearest::<()>(Vec3::ZERO, Vec3::X, 10., |_, _| panic!())
                .is_none()
        );
    }
}
