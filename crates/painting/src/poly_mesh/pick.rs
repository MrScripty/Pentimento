//! Finding elements under the pointer.

use super::PolyMesh;
use super::links::Topology;
use super::search::{Bounds, Finder};
use super::select::Element;
use super::tools::Sight;
use super::triangulate::triangulate;
use crate::threads;
use glam::{BVec3, Mat4, Vec2, Vec3, Vec4Swizzles};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hit {
    pub face: u32,
    pub place: Vec3,
    pub distance: f32,
}

/// Distance along a ray to a box around faces, or nothing if it misses. A little
/// too near rather than too far, as faces reach beyond their borders by rounding.
fn entry(origin: Vec3, direction: Vec3, bounds: &Bounds) -> Option<f32> {
    let reach = bounds.low.abs().max(bounds.high.abs()).max(origin.abs());
    let room = (reach.max_element() + (bounds.high - bounds.low).max_element()) * 4.0e-6;
    let (low, high) = (bounds.low - room - origin, bounds.high + room - origin);
    let (mut from, mut to) = (0.0f32, f32::INFINITY);
    for axis in 0..3 {
        let (low, high, along) = (low[axis], high[axis], direction[axis]);
        if along == 0.0 {
            if low > 0.0 || high < 0.0 {
                return None;
            }
            continue;
        }
        let (a, b) = (low / along, high / along);
        from = from.max(a.min(b));
        to = to.min(a.max(b));
    }
    (from <= to * (1.0 + 1.0e-5) + room).then_some((from * (1.0 - 1.0e-5) - room).max(0.0))
}

/// The nearest face on a ray, if `wanted` accepts it. `direction` has length one.
fn cast(
    finder: &Finder,
    origin: Vec3,
    direction: Vec3,
    reach: f32,
    wanted: impl Fn(u32) -> bool,
) -> Option<Hit> {
    let mesh = finder.topology().mesh;
    let mut best: Option<Hit> = None;
    let mut outline = Outline::default();
    let distance = |bounds: &Bounds| entry(origin, direction, bounds);
    finder.nearest_first(reach, distance, |face, limit| {
        let distance = outline.meet(mesh, face, origin, direction, &wanted);
        if let Some(distance) = distance
            && best.is_none_or(|hit| (distance, face) < (hit.distance, hit.face))
        {
            *limit = limit.min(distance);
            best = Some(Hit {
                face,
                place: origin + direction * distance,
                distance,
            });
        }
    });
    best
}

/// Room for the points and triangles of a face, used again for the next one.
#[derive(Default)]
pub(super) struct Outline {
    points: Vec<Vec3>,
    triangles: Vec<[u32; 3]>,
}

impl Outline {
    /// Distance at which a ray meets a face that `wanted` accepts.
    pub fn meet(
        &mut self,
        mesh: &PolyMesh,
        face: u32,
        origin: Vec3,
        direction: Vec3,
        wanted: impl Fn(u32) -> bool,
    ) -> Option<f32> {
        // Leave out faces that stay away from the ray without cutting them up.
        let corners = mesh.face(face);
        let first = mesh.position(corners[0].vertex);
        let reach = corners[1..]
            .iter()
            .map(|c| mesh.position(c.vertex).distance_squared(first))
            .fold(0.0, f32::max);
        if (first - origin).cross(direction).length_squared() > reach * 1.0001 || !wanted(face) {
            return None;
        }
        self.points.clear();
        self.triangles.clear();
        self.points.extend(mesh.points(face));
        triangulate(&self.points, &mut self.triangles);
        let triangles = self.triangles.iter();
        triangles
            .filter_map(|t| meet(origin, direction, t.map(|i| self.points[i as usize])))
            .min_by(f32::total_cmp)
    }
}

/// Distance at which a ray meets a triangle from either side.
fn meet(origin: Vec3, direction: Vec3, [a, b, c]: [Vec3; 3]) -> Option<f32> {
    let (e1, e2) = (b - a, c - a);
    let p = direction.cross(e2);
    let det = e1.dot(p);
    if det.abs() < f32::MIN_POSITIVE {
        return None;
    }
    let t = origin - a;
    let u = t.dot(p) / det;
    let q = t.cross(e1);
    let v = direction.dot(q) / det;
    // A little beyond the border, so no ray slips between two faces.
    const EDGE: f32 = -1.0e-6;
    let distance = e2.dot(q) / det;
    (u >= EDGE && v >= EDGE && u + v <= 1.0 - EDGE && distance > 0.0).then_some(distance)
}

/// The face under a ray.
pub fn face_at(finder: &Finder, origin: Vec3, direction: Vec3) -> Option<Hit> {
    let direction = direction.try_normalize()?;
    cast(finder, origin, direction, f32::INFINITY, |_| true)
}

/// How the mesh appears on the screen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    /// From the space of the mesh to clip space, where nearer points have a greater
    /// depth.
    pub clip_from_mesh: Mat4,
    pub sight: Sight,
    /// Size of the view in pixels.
    pub size: Vec2,
    /// Hidden elements can be picked, too.
    pub see_through: bool,
}

impl View {
    /// Pixel and depth of a point in front of the camera.
    pub fn project(&self, point: Vec3) -> Option<(Vec2, f32)> {
        let clip = self.clip_from_mesh * point.extend(1.0);
        if clip.w <= 0.0 {
            return None;
        }
        let ndc = clip.xyz() / clip.w;
        let unit = Vec2::new(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
        Some((unit * self.size, ndc.z))
    }
    /// The part of the view that a box covers, `None` if it lies behind the camera. A
    /// box around the camera covers everything.
    pub fn cover(&self, bounds: &Bounds) -> Option<[Vec2; 2]> {
        let mut low = Vec2::INFINITY;
        let mut high = Vec2::NEG_INFINITY;
        let mut behind = 0;
        for i in 0..8 {
            let pick = BVec3::new(i & 1 > 0, i & 2 > 0, i & 4 > 0);
            match self.project(Vec3::select(pick, bounds.high, bounds.low)) {
                Some((pixel, _)) => {
                    low = low.min(pixel);
                    high = high.max(pixel);
                }
                None => behind += 1,
            }
        }
        match behind {
            8 => None,
            // Rounding of the corners must not hide what lies at the border.
            0 => {
                let room = (high.abs().max(low.abs()).max_element() * 1.0e-5).max(0.01);
                Some([low - room, high + room])
            }
            _ => Some([Vec2::NEG_INFINITY, Vec2::INFINITY]),
        }
    }
    fn is_hidden(&self, finder: &Finder, point: Vec3, own: &[u32]) -> bool {
        if self.see_through {
            return false;
        }
        let back = -self.sight.toward(point);
        let limit = match self.sight {
            Sight::From(_) => back.length(),
            Sight::Along(_) => f32::INFINITY,
        };
        let Some(back) = back.try_normalize() else {
            return false;
        };
        let hit = cast(finder, point, back, limit, |face| !own.contains(&face));
        // What touches the point from behind does not cover it.
        hit.is_some_and(|hit| hit.distance > limit.min(1.0e6) * 1.0e-6 && hit.distance < limit)
    }
}

/// Elements that compete for one pixel. More are a mesh far away.
const RIVALS: usize = 24;

/// The vertex or edge closest to a pixel, at most `reach` pixels away. For edges
/// also the share of the way from the lower end.
pub fn nearest(
    finder: &Finder,
    view: &View,
    kind: Element,
    pointer: Vec2,
    reach: f32,
) -> Option<(u32, f32)> {
    let topology = finder.topology();
    let mesh = topology.mesh;
    let distance = |bounds: &Bounds| {
        let [low, high] = view.cover(bounds)?;
        Some(pointer.distance(pointer.clamp(low, high)))
    };
    // Sorted by distance, then by number.
    let mut found: Vec<(f32, u32, f32)> = Vec::with_capacity(RIVALS + 1);
    let mut add = |distance: f32, item: u32, share: f32, limit: &mut f32| {
        if found.iter().any(|(_, known, _)| *known == item) {
            return;
        }
        let place = found.partition_point(|(d, other, _)| (*d, *other) < (distance, item));
        found.insert(place, (distance, item, share));
        found.truncate(RIVALS);
        if let Some((distance, ..)) = found.get(RIVALS - 1) {
            *limit = limit.min(*distance);
        }
    };
    match kind {
        Element::Face => return None,
        Element::Vertex => finder.nearest_first(reach, distance, |face, limit| {
            for corner in mesh.face(face) {
                if let Some((pixel, _)) = view.project(mesh.position(corner.vertex)) {
                    let distance = pixel.distance(pointer);
                    if distance <= *limit {
                        add(distance, corner.vertex, 0.0, limit);
                    }
                }
            }
        }),
        Element::Edge => finder.nearest_first(reach, distance, |face, limit| {
            for edge in topology.face_edges(face) {
                let [a, b] = topology.edge_points(edge);
                let (Some((a2, _)), Some((b2, _))) = (view.project(a), view.project(b)) else {
                    continue;
                };
                let along = b2 - a2;
                let share = (pointer - a2).dot(along) / along.length_squared().max(1.0e-12);
                let share = share.clamp(0.0, 1.0);
                let distance = pointer.distance(a2 + along * share);
                if distance <= *limit {
                    add(distance, edge, unshorten(view, a, b, share), limit);
                }
            }
        }),
    }
    found
        .into_iter()
        .find(|&(_, item, share)| {
            let (point, own) = match kind {
                Element::Vertex => {
                    let corners = topology.vertex_corners(item).iter();
                    let faces = corners.map(|c| topology.face_of(*c)).collect();
                    (mesh.position(item), faces)
                }
                _ => {
                    let [a, b] = topology.edge_points(item);
                    let faces: Vec<u32> = topology.edge_faces(item).collect();
                    (a.lerp(b, share), faces)
                }
            };
            !view.is_hidden(finder, point, &own)
        })
        .map(|(_, item, share)| (item, share))
}

/// Share of an edge at a share of its picture, which perspective shortens unevenly.
fn unshorten(view: &View, a: Vec3, b: Vec3, share: f32) -> f32 {
    let w = |p: Vec3| (view.clip_from_mesh * p.extend(1.0)).w;
    let (a, b) = (w(a), w(b));
    let at = share * a / (share * a + (1.0 - share) * b);
    if at.is_finite() { at } else { share }
}

/// Elements inside a rectangle of the view, ascending. Edges need both ends inside and
/// faces their centre.
pub fn in_box(finder: &Finder, view: &View, kind: Element, low: Vec2, high: Vec2) -> Vec<u32> {
    let topology = finder.topology();
    let mesh = topology.mesh;
    let touches = |bounds: &Bounds| {
        let cover = view.cover(bounds);
        cover.is_some_and(|[a, b]| a.cmple(high).all() && b.cmpge(low).all())
    };
    let groups = finder.groups(touches);
    let depth = (!view.see_through).then(|| Depth::new(topology, view, &groups, low, high));
    let bounds = finder.bounds();
    let size = bounds.low.distance(bounds.high);
    let inside = |point: Vec3| {
        let (pixel, _) = view.project(point)?;
        (pixel.cmpge(low).all() && pixel.cmple(high).all()).then_some(pixel)
    };
    let seen = |point: Vec3| {
        let Some(depth) = &depth else {
            return true;
        };
        let toward = view.sight.toward(point).normalize_or_zero();
        // Slightly nearer than the surface that the point lies on.
        let raised = point - toward * size * 1.0e-3;
        let Some((pixel, z)) = view.project(raised) else {
            return false;
        };
        z >= depth.behind(pixel)
    };
    let shown = |point: Vec3| inside(point).is_some() && seen(point);
    // The first of the corners at a vertex or edge speaks for it.
    let is_first = |corners: &[u32], corner: u32| corners.first() == Some(&corner);
    let found = over(&groups, |faces| {
        let mut out = Vec::new();
        for &face in faces {
            match kind {
                Element::Vertex => out.extend(
                    mesh.face_range(face)
                        .map(|corner| (corner, topology.vertex(corner)))
                        .filter(|(corner, v)| is_first(topology.vertex_corners(*v), *corner))
                        .map(|(_, vertex)| vertex)
                        .filter(|vertex| shown(mesh.position(*vertex))),
                ),
                Element::Edge => out.extend(
                    mesh.face_range(face)
                        .map(|corner| (corner, topology.edge_of(corner)))
                        .filter(|(corner, e)| is_first(topology.edge_corners(*e), *corner))
                        .map(|(_, edge)| edge)
                        .filter(|edge| {
                            let [a, b] = topology.edge_points(*edge);
                            inside(a).is_some() && inside(b).is_some() && seen(a.midpoint(b))
                        }),
                ),
                Element::Face if shown(mesh.face_center(face)) => out.push(face),
                Element::Face => {}
            }
        }
        out
    });
    let mut found = found.concat();
    found.sort_unstable();
    found
}

/// Look at groups of faces and gather what each returns.
fn over<T: Send>(groups: &[Vec<u32>], work: impl Fn(&[u32]) -> T + Sync) -> Vec<T> {
    threads::in_order(threads::for_work(groups.len(), 2), groups.len(), |i| {
        work(&groups[i])
    })
}

/// Depth of the nearest surface for a part of the view.
struct Depth {
    low: Vec2,
    scale: Vec2,
    columns: usize,
    rows: usize,
    nearest: Vec<f32>,
}

impl Depth {
    fn new(topology: Topology, view: &View, groups: &[Vec<u32>], low: Vec2, high: Vec2) -> Self {
        // Each thread draws a picture of its own.
        const THREADS: usize = 8;
        let share = groups.len().div_ceil(THREADS).max(1);
        let parts: Vec<&[Vec<u32>]> = groups.chunks(share).collect();
        let pictures = threads::in_order(parts.len(), parts.len(), |i| {
            let mut out = Self::empty(low, high);
            out.draw_faces(topology, view, parts[i].iter().flatten().copied(), high);
            out
        });
        let mut pictures = pictures.into_iter();
        let mut all = pictures.next().unwrap_or_else(|| Self::empty(low, high));
        for picture in pictures {
            for (cell, other) in all.nearest.iter_mut().zip(picture.nearest) {
                *cell = cell.max(other);
            }
        }
        all
    }
    fn empty(low: Vec2, high: Vec2) -> Self {
        const MOST: f32 = 1024.0;
        let size = (high - low).max(Vec2::ONE);
        let cells = size.ceil().min(Vec2::splat(MOST));
        Self {
            low,
            scale: cells / size,
            columns: cells.x as usize,
            rows: cells.y as usize,
            nearest: vec![f32::NEG_INFINITY; cells.x as usize * cells.y as usize],
        }
    }
    fn draw_faces(
        &mut self,
        topology: Topology,
        view: &View,
        faces: impl Iterator<Item = u32>,
        high: Vec2,
    ) {
        let low = self.low;
        let mesh = topology.mesh;
        let (mut points, mut triangles) = (Vec::new(), Vec::new());
        for face in faces {
            points.clear();
            triangles.clear();
            points.extend(mesh.points(face));
            let seen: Option<Vec<(Vec2, f32)>> = points.iter().map(|p| view.project(*p)).collect();
            let Some(seen) = seen else {
                continue;
            };
            let outside = |test: &dyn Fn(Vec2) -> bool| seen.iter().all(|(p, _)| test(*p));
            if outside(&|p| p.x < low.x)
                || outside(&|p| p.x > high.x)
                || outside(&|p| p.y < low.y)
                || outside(&|p| p.y > high.y)
            {
                continue;
            }
            triangulate(&points, &mut triangles);
            for triangle in &triangles {
                self.draw(triangle.map(|i| seen[i as usize]));
            }
        }
    }
    fn draw(&mut self, corners: [(Vec2, f32); 3]) {
        let [a, b, c] = corners.map(|(p, _)| (p - self.low) * self.scale);
        let z = corners.map(|(_, z)| z);
        let area = (b - a).perp_dot(c - a);
        if area.abs() < 1.0e-9 {
            return;
        }
        let limit = Vec2::new(self.columns as f32, self.rows as f32) - 1.0;
        let from = (a.min(b).min(c) - 0.5).ceil().max(Vec2::ZERO);
        let to = (a.max(b).max(c) - 0.5).floor().min(limit);
        if from.x > to.x || from.y > to.y {
            return;
        }
        for y in from.y as usize..=to.y as usize {
            for x in from.x as usize..=to.x as usize {
                let p = Vec2::new(x as f32 + 0.5, y as f32 + 0.5);
                let v = (p - a).perp_dot(c - a) / area;
                let w = (b - a).perp_dot(p - a) / area;
                let u = 1.0 - v - w;
                if u >= 0.0 && v >= 0.0 && w >= 0.0 {
                    let depth = z[0] * u + z[1] * v + z[2] * w;
                    let cell = &mut self.nearest[y * self.columns + x];
                    *cell = cell.max(depth);
                }
            }
        }
    }
    /// The farthest surface in the cells around a pixel, so a slope does not hide the
    /// points on it.
    fn behind(&self, pixel: Vec2) -> f32 {
        let cell = ((pixel - self.low) * self.scale).floor();
        let (x, y) = (cell.x as i32, cell.y as i32);
        let mut out = f32::INFINITY;
        for y in y - 1..=y + 1 {
            for x in x - 1..=x + 1 {
                if (0..self.columns as i32).contains(&x) && (0..self.rows as i32).contains(&y) {
                    out = out.min(self.nearest[y as usize * self.columns + x as usize]);
                }
            }
        }
        out
    }
}
