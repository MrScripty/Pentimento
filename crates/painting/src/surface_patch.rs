//! Flattening of the surface around a brush centre.
//!
//! A brush lying on a curved object covers every point within its radius
//! *measured along the surface*. This module finds those points and gives each
//! one a position on the flat brush: its direction and surface distance from the
//! centre (the geodesic, or "exponential map", parameterisation). That mapping
//! never compresses the brush along a path leaving its centre, so there is no
//! viewing-direction streak, and hidden or facing-away geometry is only reached
//! by actually following the surface.
//!
//! Two solvers share one result type:
//! - Coarse areas unfold triangles exactly, tracking every straight path across
//!   them. Low-polygon models have large triangles and sharp corners where any
//!   per-vertex interpolation would visibly bend the brush.
//! - Dense areas carry distance and direction from vertex to vertex, which costs
//!   a small constant per vertex and is accurate when triangles are much smaller
//!   than the brush.

use glam::{DVec2, DVec3, Mat3, Vec3};
use std::cmp::Ordering;
use std::collections::BinaryHeap;
use std::f64::consts::PI;

use crate::surface_mesh::{NO_FACE, SurfaceMesh, SurfacePoint};
use crate::threads;

/// Above this many nearby triangles the per-vertex solver is accurate and faster.
const UNFOLD_FACES: usize = 400;
/// Unfolding work bound; heavily folded geometry falls back to the dense solver.
const UNFOLD_WINDOWS: usize = 12_000;
/// Triangles flattened by one thread at a time.
const FACE_SHARE: usize = 4_000;
const NONE: u32 = u32::MAX;

/// One flattened view of a triangle. A triangle can have several when more than
/// one route around the object reaches it; the shortest route wins per point.
#[derive(Clone, Copy, Debug)]
pub(crate) struct PatchFace {
    pub face: u32,
    next: u32,
    /// Brush-plane positions of the triangle's corners.
    pub corners: [DVec2; 3],
    pub map: PatchMap,
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum PatchMap {
    /// Exact unfolding, valid between two directions from its source.
    Unfolded {
        source: DVec2,
        offset: f64,
        low: DVec2,
        high: DVec2,
        /// The brush centre lies inside this triangle.
        whole: bool,
    },
    /// Interpolated distances; positions are unreliable across a cut locus.
    Interpolated { distances: [f64; 3], coherent: bool },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PatchSample {
    pub position: DVec2,
    pub distance: f64,
}

impl PatchFace {
    /// Texel bounds of the part of this view within `reach` of the centre.
    pub fn texel_bounds(&self, texels: &[DVec2; 3], reach: f64) -> (DVec2, DVec2) {
        let everything = (DVec2::NEG_INFINITY, DVec2::INFINITY);
        let PatchMap::Unfolded { source, offset, .. } = self.map else {
            return everything;
        };
        // Brush-plane to texel transform, applied to the disc around the source.
        let [a, b, c] = self.corners;
        let (e1, e2) = (b - a, c - a);
        let area = e1.perp_dot(e2);
        if area == 0.0 {
            return everything;
        }
        let (t1, t2) = (texels[1] - texels[0], texels[2] - texels[0]);
        let x = (t1 * e2.y - t2 * e1.y) / area;
        let y = (t2 * e1.x - t1 * e2.x) / area;
        let center = texels[0] + x * (source.x - a.x) + y * (source.y - a.y);
        let extent = DVec2::new(x.x.hypot(y.x), x.y.hypot(y.y)) * (reach - offset).max(0.0);
        (center - extent, center + extent)
    }
    fn sample(&self, weights: DVec3, tolerance: f64) -> Option<PatchSample> {
        let c = &self.corners;
        let p = c[0] * weights.x + c[1] * weights.y + c[2] * weights.z;
        match self.map {
            PatchMap::Unfolded {
                source,
                offset,
                low,
                high,
                whole,
            } => {
                let q = p - source;
                if !whole && (low.perp_dot(q) < -tolerance || q.perp_dot(high) < -tolerance) {
                    return None;
                }
                let distance = offset + q.length();
                let position = if offset > 0.0 {
                    p.normalize_or_zero() * distance
                } else {
                    p
                };
                Some(PatchSample { position, distance })
            }
            PatchMap::Interpolated {
                distances,
                coherent,
            } => {
                if coherent {
                    Some(PatchSample {
                        position: p,
                        distance: p.length(),
                    })
                } else {
                    let distance = DVec3::from_array(distances).dot(weights);
                    Some(PatchSample {
                        position: p.normalize_or(DVec2::X) * distance,
                        distance,
                    })
                }
            }
        }
    }
}

#[derive(Clone, Copy)]
struct Pending {
    distance: f64,
    index: u32,
}
impl PartialEq for Pending {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}
impl Eq for Pending {}
impl PartialOrd for Pending {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Pending {
    // Reversed: BinaryHeap pops the smallest distance first.
    fn cmp(&self, other: &Self) -> Ordering {
        other
            .distance
            .total_cmp(&self.distance)
            .then(other.index.cmp(&self.index))
    }
}

#[derive(Clone, Copy)]
struct Window {
    entry: u8,
    layout: PatchFace,
}

/// What is known of a vertex, kept together because it is used together. Everything
/// holds only for the epoch in which it was written.
#[derive(Clone, Copy, bytemuck::Zeroable)]
struct Reached {
    epoch: u32,
    /// The epoch of `place`.
    placed: u32,
    distance: f64,
    angle: f64,
    /// Position in the frame of the dab.
    place: [f64; 3],
}

/// Reusable solver. Per-mesh arrays are epoch-stamped so a dab never clears them.
#[derive(Default)]
pub(crate) struct PatchSolver {
    epoch: u32,
    vertices: Vec<Reached>,
    face_epoch: Vec<u32>,
    face_head: Vec<u32>,
    near: Vec<u32>,
    windows: Vec<Window>,
    heap: BinaryHeap<Pending>,
    shadows: Vec<(u32, Window)>,
    records: Vec<PatchFace>,
    faces: Vec<u32>,
    tolerance: f64,
}

/// World-space (rotated/scaled, not translated) geometry around the centre.
struct Frame<'a> {
    mesh: &'a SurfaceMesh,
    linear: Mat3,
    center: Vec3,
    radius: f64,
}
impl Frame<'_> {
    fn vertex(&self, v: u32) -> DVec3 {
        (self.linear * (self.mesh.position(v) - self.center)).as_dvec3()
    }
}

impl PatchSolver {
    /// Flatten the surface around `center`. `tangent` fixes the brush's x axis.
    pub fn solve(
        &mut self,
        mesh: &SurfaceMesh,
        linear: Mat3,
        center: &SurfacePoint,
        radius: f32,
        tangent: Vec3,
    ) {
        self.begin(mesh);
        if !(radius > 0.0) || !radius.is_finite() || center.face as usize >= mesh.face_count() {
            return;
        }
        // Exactly on an edge or corner, that edge spans a half turn or vanishes.
        // Moving a ten-thousandth of a triangle inward keeps every route open.
        const INSET: f32 = 1.0e-4;
        let weights = center.barycentric.max(Vec3::splat(INSET));
        let weights = weights / weights.element_sum();
        let p = mesh.face_positions(center.face);
        let position = p[0] * weights.x + p[1] * weights.y + p[2] * weights.z;
        let frame = Frame {
            mesh,
            linear,
            center: position,
            radius: radius as f64,
        };
        self.tolerance = radius as f64 * 1.0e-6;
        let Some(corners) = first_layout(&frame, center.face, tangent.as_dvec3()) else {
            return;
        };
        self.near.clear();
        mesh.faces_near(position, linear, radius, &mut self.near);
        if self.near.len() > UNFOLD_FACES || !self.unfold(&frame, center.face, corners) {
            self.interpolate(&frame, center.face, corners);
        }
    }

    /// Triangles reached, each once.
    pub fn faces(&self) -> &[u32] {
        &self.faces
    }
    /// Flattened views of one reached triangle.
    pub fn views(&self, face: u32) -> impl Iterator<Item = &PatchFace> {
        let mut next = if self.face_epoch.get(face as usize) == Some(&self.epoch) {
            self.face_head[face as usize]
        } else {
            NONE
        };
        std::iter::from_fn(move || {
            let record = self.records.get(next as usize)?;
            next = record.next;
            Some(record)
        })
    }
    /// Brush position of a point given by its corner weights in `face`.
    pub fn sample(&self, face: u32, weights: DVec3) -> Option<PatchSample> {
        self.views(face)
            .filter_map(|v| v.sample(weights, self.tolerance))
            .min_by(|a, b| a.distance.total_cmp(&b.distance))
    }

    fn begin(&mut self, mesh: &SurfaceMesh) {
        if self.vertices.len() != mesh.vertex_count()
            || self.face_epoch.len() != mesh.face_count()
            || self.epoch >= u32::MAX - 2
        {
            // Zeroed memory costs nothing before it is used, and a dab uses little of it.
            self.vertices = bytemuck::zeroed_vec(mesh.vertex_count());
            self.face_epoch = vec![0; mesh.face_count()];
            // Only read for triangles of the present epoch.
            self.face_head = vec![0; mesh.face_count()];
            self.epoch = 0;
        }
        self.restart();
    }
    fn restart(&mut self) {
        self.epoch += 1;
        self.records.clear();
        self.faces.clear();
        self.windows.clear();
        self.heap.clear();
        self.shadows.clear();
    }
    fn known(&self, v: u32) -> Option<f64> {
        let vertex = &self.vertices[v as usize];
        (vertex.epoch == self.epoch).then_some(vertex.distance)
    }
    fn improve(&mut self, v: u32, distance: f64) -> bool {
        if self
            .known(v)
            .is_some_and(|old| distance >= old - self.tolerance)
        {
            return false;
        }
        let vertex = &mut self.vertices[v as usize];
        (vertex.epoch, vertex.distance) = (self.epoch, distance);
        true
    }
    fn record(&mut self, mut view: PatchFace) {
        let f = view.face as usize;
        if self.face_epoch[f] != self.epoch {
            self.face_epoch[f] = self.epoch;
            self.face_head[f] = NONE;
            self.faces.push(view.face);
        }
        view.next = self.face_head[f];
        self.face_head[f] = self.records.len() as u32;
        self.records.push(view);
    }

    // --- Exact unfolding -------------------------------------------------

    fn unfold(&mut self, frame: &Frame, face: u32, corners: [DVec2; 3]) -> bool {
        let first = Window {
            entry: 3,
            layout: PatchFace {
                face,
                next: NONE,
                corners,
                map: PatchMap::Unfolded {
                    source: DVec2::ZERO,
                    offset: 0.0,
                    low: DVec2::X,
                    high: DVec2::X,
                    whole: true,
                },
            },
        };
        self.push_window(first, 0.0);
        for (v, p) in frame.mesh.triangle(face).into_iter().zip(corners) {
            self.reach(frame, v, p.length(), &first);
        }
        loop {
            while let Some((vertex, window)) = self.shadows.pop() {
                self.spread_from_vertex(frame, vertex, window);
            }
            let Some(next) = self.heap.pop() else {
                return true;
            };
            if self.windows.len() > UNFOLD_WINDOWS {
                self.restart();
                return false;
            }
            let window = self.windows[next.index as usize];
            self.cross_edges(frame, window);
        }
    }

    fn push_window(&mut self, window: Window, distance: f64) {
        self.record(window.layout);
        self.heap.push(Pending {
            distance,
            index: self.windows.len() as u32,
        });
        self.windows.push(window);
    }

    /// A straight path arrived at a vertex. Where the surface has more than a full
    /// turn around it, or ends there, paths must bend around the vertex to reach
    /// the area behind it.
    fn reach(&mut self, frame: &Frame, vertex: u32, distance: f64, window: &Window) {
        if !self.improve(vertex, distance) || distance >= frame.radius {
            return;
        }
        if frame.mesh.is_boundary_vertex(vertex) || turn_around(frame, vertex) > 2.0 * PI + 1.0e-4 {
            self.shadows.push((vertex, *window));
        }
    }

    fn cross_edges(&mut self, frame: &Frame, window: Window) {
        let PatchMap::Unfolded {
            source,
            offset,
            low,
            high,
            whole,
        } = window.layout.map
        else {
            return;
        };
        let ids = frame.mesh.triangle(window.layout.face);
        let p = window.layout.corners;
        let flipped = (p[1] - p[0]).perp_dot(p[2] - p[0]) < 0.0;
        for e in 0..3 {
            if e as u8 == window.entry {
                continue;
            }
            let (mut i, mut j) = (e, (e + 1) % 3);
            if flipped {
                (i, j) = (j, i);
            }
            let (a, b) = (p[i], p[j]);
            let (da, db) = (a - source, b - source);
            if da.perp_dot(db) <= 1.0e-13 * da.length() * db.length() {
                continue;
            }
            let (low, high) = if whole {
                (da.normalize(), db.normalize())
            } else {
                (
                    if low.perp_dot(da) > 0.0 {
                        da.normalize()
                    } else {
                        low
                    },
                    if db.perp_dot(high) > 0.0 {
                        db.normalize()
                    } else {
                        high
                    },
                )
            };
            if low.perp_dot(high) <= 1.0e-12 {
                continue;
            }
            let (Some(q0), Some(q1)) = (ray_line(source, low, a, b), ray_line(source, high, a, b))
            else {
                continue;
            };
            let nearest = offset + segment_distance(source, q0, q1);
            if nearest > frame.radius {
                continue;
            }
            // A route through an edge end that is already shorter everywhere on
            // this interval makes the interval useless.
            let worse = |vertex: u32, corner: DVec2, far: DVec2| {
                self.known(vertex).is_some_and(|d| {
                    d + corner.distance(far) < offset + source.distance(far) - self.tolerance
                })
            };
            if worse(ids[i], a, q1) || worse(ids[j], b, q0) {
                continue;
            }
            let neighbor = frame.mesh.neighbors(window.layout.face)[e];
            if neighbor == NO_FACE {
                continue;
            }
            let Some((entry, tip, corners)) =
                unfold_across(frame, neighbor, (ids[i], a), (ids[j], b))
            else {
                continue;
            };
            let next = Window {
                entry,
                layout: PatchFace {
                    face: neighbor,
                    next: NONE,
                    corners,
                    map: PatchMap::Unfolded {
                        source,
                        offset,
                        low,
                        high,
                        whole: false,
                    },
                },
            };
            self.push_window(next, nearest);
            let to_tip = corners[tip] - source;
            if low.perp_dot(to_tip) >= -self.tolerance && to_tip.perp_dot(high) >= -self.tolerance {
                let vertex = frame.mesh.triangle(neighbor)[tip];
                self.reach(frame, vertex, offset + to_tip.length(), &next);
            }
        }
    }

    /// Continue paths around `vertex` into the area no straight path can enter:
    /// the directions more than half a turn away from the arriving path.
    fn spread_from_vertex(&mut self, frame: &Frame, vertex: u32, window: Window) {
        let PatchMap::Unfolded { source, .. } = window.layout.map else {
            return;
        };
        let Some(distance) = self.known(vertex) else {
            return;
        };
        let boundary = frame.mesh.is_boundary_vertex(vertex);
        let end = if boundary {
            f64::INFINITY
        } else {
            turn_around(frame, vertex) - PI
        };
        // One sweep covers a closed fan; a border needs a sweep from each side.
        for side in if boundary {
            &[1.0, -1.0][..]
        } else {
            &[1.0][..]
        } {
            self.sweep(frame, vertex, &window.layout, source, distance, *side, end);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn sweep(
        &mut self,
        frame: &Frame,
        vertex: u32,
        start: &PatchFace,
        source: DVec2,
        distance: f64,
        side: f64,
        end: f64,
    ) {
        let ids = frame.mesh.triangle(start.face);
        let Some(c) = ids.iter().position(|v| *v == vertex) else {
            return;
        };
        let pivot = start.corners[c];
        let arriving = source - pivot;
        if arriving.length_squared() == 0.0 {
            return;
        }
        // Signed angle in the sweep direction.
        let angle = |a: DVec2, b: DVec2| (side * a.perp_dot(b)).atan2(a.dot(b));
        // Leave the first triangle through the edge ahead of the arriving path.
        let others = [(c + 1) % 3, (c + 2) % 3];
        let ahead = if angle(
            start.corners[others[0]] - pivot,
            start.corners[others[1]] - pivot,
        ) > 0.0
        {
            others[1]
        } else {
            others[0]
        };
        let mut face = start.face;
        let mut edge = (ids[ahead], start.corners[ahead]);
        let mut turned = angle(arriving, edge.1 - pivot).max(0.0);
        for _ in 0..frame.mesh.vertex_faces(vertex).len() {
            let ids = frame.mesh.triangle(face);
            let e = edge_between(ids, vertex, edge.0);
            let neighbor = e.map_or(NO_FACE, |e| frame.mesh.neighbors(face)[e]);
            if neighbor == NO_FACE || turned >= end {
                return;
            }
            // `unfold_across` places the new corner right of its first-to-second
            // edge; order the edge so that is the side being swept into.
            let pivot_end = (vertex, pivot);
            let (first, second) = if side > 0.0 {
                (edge, pivot_end)
            } else {
                (pivot_end, edge)
            };
            let Some((entry, tip, corners)) = unfold_across(frame, neighbor, first, second) else {
                return;
            };
            let far = corners[tip] - pivot;
            let next_turned = turned + angle(edge.1 - pivot, far).max(0.0);
            if next_turned > PI + 1.0e-9 {
                let from = if turned >= PI {
                    edge.1 - pivot
                } else {
                    -arriving
                };
                let to = if next_turned <= end {
                    far
                } else {
                    DVec2::from_angle(side * end).rotate(arriving)
                };
                let (low, high) = if side > 0.0 { (from, to) } else { (to, from) };
                let next = Window {
                    entry,
                    layout: PatchFace {
                        face: neighbor,
                        next: NONE,
                        corners,
                        map: PatchMap::Unfolded {
                            source: pivot,
                            offset: distance.max(f64::MIN_POSITIVE),
                            low: low.normalize_or_zero(),
                            high: high.normalize_or_zero(),
                            whole: false,
                        },
                    },
                };
                self.push_window(next, distance);
                if turned >= PI - 1.0e-9 {
                    self.reach(frame, edge.0, distance + (edge.1 - pivot).length(), &next);
                }
                if next_turned <= end + 1.0e-9 {
                    let tip_vertex = frame.mesh.triangle(neighbor)[tip];
                    self.reach(frame, tip_vertex, distance + far.length(), &next);
                }
            }
            turned = next_turned;
            face = neighbor;
            edge = (frame.mesh.triangle(neighbor)[tip], corners[tip]);
        }
    }

    // --- Dense meshes ----------------------------------------------------

    /// Geodesic polar coordinates carried across triangles (Melvær & Reimers).
    fn interpolate(&mut self, frame: &Frame, face: u32, corners: [DVec2; 3]) {
        self.restart();
        let domain = std::mem::take(&mut self.near);
        for &f in domain.iter().chain([&face]) {
            self.face_epoch[f as usize] = self.epoch;
            self.face_head[f as usize] = NONE;
        }
        for (v, p) in frame.mesh.triangle(face).into_iter().zip(corners) {
            self.set_polar(v, p.length(), p.y.atan2(p.x));
        }
        while let Some(next) = self.heap.pop() {
            let v = next.index;
            if self.known(v).is_none_or(|d| next.distance > d) {
                continue;
            }
            let faces = frame.mesh.vertex_faces(v);
            for &f in faces {
                if self.face_epoch[f as usize] != self.epoch {
                    continue;
                }
                let ids = frame.mesh.triangle(f);
                let Some(c) = ids.iter().position(|i| *i == v) else {
                    continue;
                };
                let (x, y) = (ids[(c + 1) % 3], ids[(c + 2) % 3]);
                if x == v || y == v || x == y {
                    continue;
                }
                if self.known(x).is_none() && self.known(y).is_none() {
                    continue;
                }
                let [pv, px, py] = [v, x, y].map(|v| self.place(frame, v));
                for ((other, po), (target, pt)) in [((x, px), (y, py)), ((y, py), (x, px))] {
                    let limit = self
                        .known(target)
                        .map_or(f64::INFINITY, |old| old - self.tolerance);
                    if self.known(other).is_some()
                        && let Some((d, angle)) = self.advance((v, pv), (other, po), pt, limit)
                    {
                        self.set_polar(target, d, angle);
                    }
                }
            }
        }
        let view = |f: u32| {
            let ids = frame.mesh.triangle(f);
            if ids.iter().any(|v| self.known(*v).is_none()) {
                return None;
            }
            let reached = ids.map(|v| &self.vertices[v as usize]);
            let distances = reached.map(|v| v.distance);
            let positions = reached.map(|v| DVec2::from_angle(v.angle) * v.distance);
            let world = ids.map(|v| frame.vertex(v));
            let coherent = f == face
                || (0..3).all(|e| {
                    let n = (e + 1) % 3;
                    positions[e].distance(positions[n])
                        <= 1.6 * world[e].distance(world[n]) + self.tolerance
                });
            Some(PatchFace {
                face: f,
                next: NONE,
                corners: if f == face { corners } else { positions },
                map: PatchMap::Interpolated {
                    distances,
                    coherent,
                },
            })
        };
        let shares: Vec<_> = domain.chunks(FACE_SHARE).collect();
        let threads = threads::for_work(domain.len(), FACE_SHARE);
        let mut found = threads::in_order(threads, shares.len(), |i| {
            shares[i].iter().filter_map(|f| view(*f)).collect()
        });
        found.push(Vec::from_iter(view(face)));
        for view in found.into_iter().flatten() {
            // `face` can appear twice; its head is set by the first record.
            let head = &mut self.face_head[view.face as usize];
            if *head == NONE {
                *head = self.records.len() as u32;
                self.faces.push(view.face);
                self.records.push(view);
            }
        }
        self.near = domain;
    }

    fn set_polar(&mut self, v: u32, distance: f64, angle: f64) {
        let vertex = &mut self.vertices[v as usize];
        (vertex.epoch, vertex.distance, vertex.angle) = (self.epoch, distance, angle);
        self.heap.push(Pending { distance, index: v });
    }

    /// Position of a vertex, worked out once for each dab.
    fn place(&mut self, frame: &Frame, v: u32) -> DVec3 {
        let vertex = &mut self.vertices[v as usize];
        if vertex.placed != self.epoch {
            (vertex.placed, vertex.place) = (self.epoch, frame.vertex(v).to_array());
        }
        vertex.place.into()
    }

    /// Polar coordinates of `c` from known `a` and `b` in the same triangle, by
    /// placing the brush centre in that triangle's plane. None unless `c` comes
    /// out nearer than `limit`, which is known before the costly angles are.
    fn advance(
        &self,
        (a, pa): (u32, DVec3),
        (b, pb): (u32, DVec3),
        pc: DVec3,
        limit: f64,
    ) -> Option<(f64, f64)> {
        let (a, b) = (&self.vertices[a as usize], &self.vertices[b as usize]);
        let (ra, rb) = (a.distance, b.distance);
        let (ta, tb) = (a.angle, b.angle);
        let ab = pb - pa;
        let e = ab.length();
        if e <= 0.0 {
            return None;
        }
        let ac = pc - pa;
        let cx = ac.dot(ab) / e;
        let cy = (ac.length_squared() - cx * cx).max(0.0).sqrt();
        let sx = (ra * ra - rb * rb + e * e) / (2.0 * e);
        let sy = (ra * ra - sx * sx).max(0.0).sqrt();
        let crossing = if sy + cy > 0.0 {
            sx + (cx - sx) * sy / (sy + cy)
        } else {
            sx
        };
        if crossing <= 0.0 {
            let d = ra + ac.length();
            return (d < limit).then_some((d, ta));
        }
        if crossing >= e {
            let d = rb + (pc - pb).length();
            return (d < limit).then_some((d, tb));
        }
        let source = DVec2::new(sx, -sy);
        let (va, vb, vc) = (
            -source,
            DVec2::new(e, 0.0) - source,
            DVec2::new(cx, cy) - source,
        );
        let distance = vc.length();
        if distance >= limit {
            return None;
        }
        let full = va.angle_to(vb).abs();
        let part = va.angle_to(vc).abs();
        let weight = if full > 1.0e-9 {
            (part / full).clamp(0.0, 1.0)
        } else {
            0.5
        };
        let mut delta = (tb - ta).rem_euclid(2.0 * PI);
        if delta > PI {
            delta -= 2.0 * PI;
        }
        Some((distance, ta + weight * delta))
    }
}

/// Place the first triangle in the brush plane with its centre at the origin.
fn first_layout(frame: &Frame, face: u32, tangent: DVec3) -> Option<[DVec2; 3]> {
    let p = frame.mesh.triangle(face).map(|v| frame.vertex(v));
    let normal = (p[1] - p[0]).cross(p[2] - p[0]).try_normalize()?;
    let x = (tangent - normal * tangent.dot(normal))
        .try_normalize()
        .unwrap_or_else(|| (p[1] - p[0]).normalize());
    let y = normal.cross(x);
    Some(p.map(|p| DVec2::new(p.dot(x), p.dot(y))))
}

/// Lay a neighbouring triangle flat beyond the edge `a`-`b`, on its right side.
/// Returns the crossed edge, the new corner, and all corner positions.
fn unfold_across(
    frame: &Frame,
    face: u32,
    a: (u32, DVec2),
    b: (u32, DVec2),
) -> Option<(u8, usize, [DVec2; 3])> {
    let ids = frame.mesh.triangle(face);
    let entry = edge_between(ids, a.0, b.0)?;
    let tip = (entry + 2) % 3;
    let (pa, pb, pt) = (frame.vertex(a.0), frame.vertex(b.0), frame.vertex(ids[tip]));
    let edge = pb - pa;
    let length = edge.length();
    let direction = (b.1 - a.1).try_normalize()?;
    if length <= 0.0 {
        return None;
    }
    let along = (pt - pa).dot(edge) / length;
    let height = ((pt - pa).length_squared() - along * along).max(0.0).sqrt();
    let right = DVec2::new(direction.y, -direction.x);
    let mut corners = [DVec2::ZERO; 3];
    for (slot, id) in corners.iter_mut().zip(ids) {
        *slot = if id == a.0 {
            a.1
        } else if id == b.0 {
            b.1
        } else {
            a.1 + direction * along + right * height
        };
    }
    Some((entry as u8, tip, corners))
}

fn edge_between(ids: [u32; 3], a: u32, b: u32) -> Option<usize> {
    (0..3).find(|&e| {
        let (x, y) = (ids[e], ids[(e + 1) % 3]);
        (x, y) == (a, b) || (y, x) == (a, b)
    })
}

/// Total surface angle around a vertex.
fn turn_around(frame: &Frame, vertex: u32) -> f64 {
    let p = frame.vertex(vertex);
    frame
        .mesh
        .vertex_faces(vertex)
        .iter()
        .map(|&f| {
            let ids = frame.mesh.triangle(f);
            let Some(c) = ids.iter().position(|v| *v == vertex) else {
                return 0.0;
            };
            let a = frame.vertex(ids[(c + 1) % 3]) - p;
            let b = frame.vertex(ids[(c + 2) % 3]) - p;
            a.cross(b).length().atan2(a.dot(b))
        })
        .sum()
}

/// Where a ray from `source` meets the line through `a` and `b`.
fn ray_line(source: DVec2, direction: DVec2, a: DVec2, b: DVec2) -> Option<DVec2> {
    let edge = b - a;
    let denominator = direction.perp_dot(edge);
    if denominator == 0.0 {
        return None;
    }
    let s = direction.perp_dot(source - a) / denominator;
    Some(a + edge * s.clamp(0.0, 1.0))
}

fn segment_distance(p: DVec2, a: DVec2, b: DVec2) -> f64 {
    let ab = b - a;
    let length = ab.length_squared();
    let t = if length > 0.0 {
        ((p - a).dot(ab) / length).clamp(0.0, 1.0)
    } else {
        0.0
    };
    p.distance(a + ab * t)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::surface_mesh::{FaceSides, fixtures};

    fn at(mesh: &SurfaceMesh, target: Vec3) -> SurfacePoint {
        mesh.closest_point(target, Mat3::IDENTITY, f32::INFINITY)
            .unwrap()
    }
    fn solve(mesh: &SurfaceMesh, center: &SurfacePoint, radius: f32) -> PatchSolver {
        let mut solver = PatchSolver::default();
        solver.solve(mesh, Mat3::IDENTITY, center, radius, Vec3::X);
        solver
    }
    fn distance(solver: &PatchSolver, p: &SurfacePoint) -> Option<f64> {
        solver
            .sample(p.face, p.barycentric.as_dvec3())
            .map(|s| s.distance)
    }

    #[test]
    fn distances_follow_the_sphere_not_the_chord() {
        // Coarse uses exact unfolding, dense uses the per-vertex solver.
        for (sectors, stacks, tolerance) in [(32, 18, 0.02), (192, 96, 0.004)] {
            let mesh = fixtures::sphere(0.5, sectors, stacks);
            for center in [
                Vec3::new(0.3, 0.2, 0.4),
                Vec3::new(0.5, 0.0, 0.0001),
                Vec3::new(0.01, 0.5, 0.0),
            ] {
                let start = at(&mesh, center);
                let normal = start.position.normalize();
                let side = normal.any_orthonormal_vector();
                let solver = solve(&mesh, &start, 0.45);
                let mut checked = 0;
                for i in 0..32 {
                    let turn = std::f32::consts::TAU * i as f32 / 32.0;
                    let direction = side * turn.cos() + normal.cross(side) * turn.sin();
                    for arc in [0.05f32, 0.2, 0.4] {
                        let angle = arc / 0.5;
                        let target = (normal * angle.cos() + direction * angle.sin()) * 0.5;
                        let d = distance(&solver, &at(&mesh, target)).unwrap();
                        assert!(
                            (d - arc as f64).abs() < tolerance,
                            "{sectors}x{stacks} {center} turn {turn} arc {arc}: {d}"
                        );
                        checked += 1;
                    }
                }
                assert_eq!(checked, 96);
            }
        }
    }

    #[test]
    fn brush_wraps_around_a_cube_edge_and_corner_without_stretch() {
        let mesh = fixtures::cube();
        let start = at(&mesh, Vec3::new(0.4, 0.5, 0.4));
        let solver = solve(&mesh, &start, 0.35);
        // Across one edge the two sides unfold flat.
        for (target, expected) in [
            (Vec3::new(0.5, 0.4, 0.4), 0.2f64),
            (Vec3::new(0.5, 0.3, 0.3), (0.3f64 * 0.3 + 0.1 * 0.1).sqrt()),
            (Vec3::new(0.2, 0.5, 0.2), 0.08f64.sqrt()),
            // Around the corner, by whichever side is shorter.
            (
                Vec3::new(0.45, 0.35, 0.5),
                (0.25f64 * 0.25 + 0.05 * 0.05).sqrt(),
            ),
        ] {
            let d = distance(&solver, &at(&mesh, target)).unwrap();
            assert!((d - expected).abs() < 1e-3, "{target}: {d} vs {expected}");
        }
        // Distance never jumps when crossing the edge between the two far sides.
        for h in 1..20 {
            let y = 0.5 - 0.01 * h as f32;
            let a = distance(&solver, &at(&mesh, Vec3::new(0.5, y, 0.4999)));
            let b = distance(&solver, &at(&mesh, Vec3::new(0.4999, y, 0.5)));
            let (a, b) = (a.unwrap(), b.unwrap());
            assert!((a - b).abs() < 2e-3, "height {y}: {a} vs {b}");
        }
    }

    #[test]
    fn paths_bend_around_a_concave_border_instead_of_leaving_a_gap() {
        // An L-shaped sheet: the far leg is hidden from the brush centre.
        let positions = [
            [0., 0., 0.],
            [1., 0., 0.],
            [2., 0., 0.],
            [0., 1., 0.],
            [1., 1., 0.],
            [2., 1., 0.],
            [0., 2., 0.],
            [1., 2., 0.],
        ];
        let indices = [0u32, 1, 4, 0, 4, 3, 1, 2, 5, 1, 5, 4, 3, 4, 7, 3, 7, 6];
        let mesh = SurfaceMesh::new(&positions, &[], indices.into_iter()).unwrap();
        let start = at(&mesh, Vec3::new(1.8, 0.9, 0.0));
        let solver = solve(&mesh, &start, 2.5);
        let inner = Vec3::new(1.0, 1.0, 0.0);
        for target in [
            Vec3::new(0.95, 1.8, 0.0),
            Vec3::new(0.9, 1.3, 0.0),
            Vec3::new(0.99, 1.99, 0.0),
        ] {
            let expected = start.position.distance(inner) + inner.distance(target);
            let d = distance(&solver, &at(&mesh, target)).unwrap();
            assert!((d - expected as f64).abs() < 1e-3, "{target}: {d}");
        }
    }

    #[test]
    fn a_thin_sheet_never_receives_paint_on_its_other_side() {
        // Two parallel sides 2 mm apart; the brush is far from their rim.
        let linear = Mat3::from_diagonal(Vec3::new(1.0, 1.0, 0.002));
        let mesh = fixtures::cube();
        let hit = mesh
            .raycast(
                Vec3::new(0.0, 0.0, 5.0),
                Vec3::NEG_Z,
                f32::INFINITY,
                FaceSides::Front,
            )
            .unwrap();
        let mut solver = PatchSolver::default();
        solver.solve(&mesh, linear, &hit.point, 0.2, Vec3::X);
        assert!(!solver.faces().is_empty());
        for &f in solver.faces() {
            assert!(
                mesh.face_positions(f).iter().all(|p| p.z > 0.0),
                "paint leaked through the sheet"
            );
        }
    }

    #[test]
    fn world_scale_is_respected() {
        let mesh = fixtures::cube();
        let linear = Mat3::from_diagonal(Vec3::new(4.0, 1.0, 1.0));
        let start = at(&mesh, Vec3::new(0.0, 0.5, 0.0));
        let mut solver = PatchSolver::default();
        solver.solve(&mesh, linear, &start, 1.0, Vec3::X);
        let d = |p: Vec3| distance(&solver, &at(&mesh, p)).unwrap();
        assert!((d(Vec3::new(0.1, 0.5, 0.0)) - 0.4).abs() < 1e-3);
        assert!((d(Vec3::new(0.0, 0.5, 0.1)) - 0.1).abs() < 1e-3);
    }

    #[test]
    fn brush_axes_are_isometric_near_the_centre() {
        for mesh in [
            fixtures::sphere(0.5, 32, 18),
            fixtures::sphere(0.5, 192, 96),
        ] {
            let start = at(&mesh, Vec3::new(0.2, 0.3, 0.35));
            let solver = solve(&mesh, &start, 0.2);
            let normal = start.position.normalize();
            let x = (Vec3::X - normal * normal.x).normalize();
            let y = normal.cross(x);
            for (dx, dy) in [(0.06, 0.0), (0.0, 0.06), (-0.04, 0.05)] {
                let p = at(&mesh, start.position + x * dx + y * dy);
                let s = solver.sample(p.face, p.barycentric.as_dvec3()).unwrap();
                assert!(
                    (s.position - DVec2::new(dx as f64, dy as f64)).length() < 0.008,
                    "({dx},{dy}) mapped to {}",
                    s.position
                );
            }
        }
    }

    #[test]
    fn a_brush_larger_than_the_object_terminates_and_covers_it() {
        for mesh in [
            fixtures::cube(),
            fixtures::sphere(0.5, 16, 8),
            fixtures::sphere(0.5, 64, 32),
        ] {
            let start = at(&mesh, Vec3::new(0.1, 0.2, 0.5));
            let solver = solve(&mesh, &start, 10.0);
            for f in 0..mesh.face_count() as u32 {
                let d = solver.sample(f, DVec3::splat(1.0 / 3.0));
                assert!(d.is_some_and(|s| s.distance < 3.0), "face {f}: {d:?}");
            }
        }
    }
}
