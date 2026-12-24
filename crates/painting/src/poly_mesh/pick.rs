//! Finding elements under the pointer.

use super::links::Topology;
use super::select::Element;
use super::tools::Sight;
use super::triangulate::triangulate;
use crate::threads;
use glam::{Mat4, Vec2, Vec3, Vec4Swizzles};

/// Faces handled by one thread at a time.
const PART: usize = 1 << 13;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hit {
    pub face: u32,
    pub place: Vec3,
    pub distance: f32,
}

/// Run over all faces in parts and gather what each part returns.
fn over<T: Send>(count: usize, work: impl Fn(std::ops::Range<u32>) -> T + Sync) -> Vec<T> {
    threads::in_order(
        threads::for_work(count, PART),
        count.div_ceil(PART),
        |part| work((part * PART) as u32..(count.min((part + 1) * PART)) as u32),
    )
}

/// The nearest face on a ray, if `wanted` accepts it. `direction` has length one.
fn cast(
    topology: Topology,
    origin: Vec3,
    direction: Vec3,
    wanted: impl Fn(u32) -> bool + Sync,
) -> Option<Hit> {
    let mesh = topology.mesh;
    let part = |faces: std::ops::Range<u32>| {
        let mut best: Option<Hit> = None;
        let (mut points, mut triangles) = (Vec::new(), Vec::new());
        for face in faces {
            // Leave out faces that stay away from the ray without cutting them up.
            let corners = mesh.face(face);
            let first = mesh.position(corners[0].vertex);
            let reach = corners[1..]
                .iter()
                .map(|c| mesh.position(c.vertex).distance_squared(first))
                .fold(0.0, f32::max);
            if (first - origin).cross(direction).length_squared() > reach * 1.0001 || !wanted(face)
            {
                continue;
            }
            points.clear();
            triangles.clear();
            points.extend(mesh.points(face));
            triangulate(&points, &mut triangles);
            for triangle in &triangles {
                let distance = meet(origin, direction, triangle.map(|i| points[i as usize]));
                if let Some(distance) = distance
                    && best.is_none_or(|hit| distance < hit.distance)
                {
                    best = Some(Hit {
                        face,
                        place: origin + direction * distance,
                        distance,
                    });
                }
            }
        }
        best
    };
    let hits = over(mesh.face_count(), part);
    let hits = hits.into_iter().flatten();
    hits.min_by(|a, b| a.distance.total_cmp(&b.distance))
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
pub fn face_at(topology: Topology, origin: Vec3, direction: Vec3) -> Option<Hit> {
    cast(topology, origin, direction.try_normalize()?, |_| true)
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
    fn is_hidden(&self, topology: Topology, point: Vec3, own: &[u32]) -> bool {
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
        let hit = cast(topology, point, back, |face| !own.contains(&face));
        // What touches the point from behind does not cover it.
        hit.is_some_and(|hit| hit.distance > limit.min(1.0e6) * 1.0e-6 && hit.distance < limit)
    }
}

/// The vertex or edge closest to a pixel, at most `reach` pixels away. For edges
/// also the share of the way from the lower end.
pub fn nearest(
    topology: Topology,
    view: &View,
    kind: Element,
    pointer: Vec2,
    reach: f32,
) -> Option<(u32, f32)> {
    let mesh = topology.mesh;
    let mut found: Vec<(f32, u32, f32)> = match kind {
        Element::Vertex => over(mesh.vertex_count(), |part| {
            let close = |vertex: u32| {
                let (pixel, _) = view.project(mesh.position(vertex))?;
                let distance = pixel.distance(pointer);
                (distance <= reach).then_some((distance, vertex, 0.0))
            };
            part.filter_map(close).collect::<Vec<_>>()
        })
        .concat(),
        Element::Edge => over(topology.edge_count(), |part| {
            let close = |edge: u32| {
                let [a, b] = topology.edge_points(edge);
                let ((a2, _), (b2, _)) = (view.project(a)?, view.project(b)?);
                let along = b2 - a2;
                let share = (pointer - a2).dot(along) / along.length_squared().max(1.0e-12);
                let share = share.clamp(0.0, 1.0);
                let distance = pointer.distance(a2 + along * share);
                (distance <= reach).then(|| (distance, edge, unshorten(view, a, b, share)))
            };
            part.filter_map(close).collect::<Vec<_>>()
        })
        .concat(),
        Element::Face => return None,
    };
    found.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    // Only a few can compete for one pixel; more are a mesh far away.
    found
        .into_iter()
        .take(24)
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
            !view.is_hidden(topology, point, &own)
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

/// Elements inside a rectangle of the view. Edges need both ends inside and faces
/// their centre.
pub fn in_box(topology: Topology, view: &View, kind: Element, low: Vec2, high: Vec2) -> Vec<u32> {
    let mesh = topology.mesh;
    let depth = (!view.see_through).then(|| Depth::new(topology, view, low, high));
    let size = {
        let (low, high) = mesh.bounds();
        low.distance(high)
    };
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
    let count = match kind {
        Element::Vertex => mesh.vertex_count(),
        Element::Edge => topology.edge_count(),
        Element::Face => mesh.face_count(),
    };
    over(count, |part| {
        part.filter(|&item| match kind {
            Element::Vertex => shown(mesh.position(item)),
            Element::Edge => {
                let [a, b] = topology.edge_points(item);
                inside(a).is_some() && inside(b).is_some() && seen(a.midpoint(b))
            }
            Element::Face => shown(mesh.face_center(item)),
        })
        .collect::<Vec<_>>()
    })
    .concat()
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
    fn new(topology: Topology, view: &View, low: Vec2, high: Vec2) -> Self {
        const MOST: f32 = 1024.0;
        let size = (high - low).max(Vec2::ONE);
        let cells = size.ceil().min(Vec2::splat(MOST));
        let mut out = Self {
            low,
            scale: cells / size,
            columns: cells.x as usize,
            rows: cells.y as usize,
            nearest: vec![f32::NEG_INFINITY; cells.x as usize * cells.y as usize],
        };
        let mesh = topology.mesh;
        let (mut points, mut triangles) = (Vec::new(), Vec::new());
        for face in 0..mesh.face_count() as u32 {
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
                out.draw(triangle.map(|i| seen[i as usize]));
            }
        }
        out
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
