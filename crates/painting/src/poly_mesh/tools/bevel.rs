//! Replacing edges by flat or rounded strips.
//!
//! Around each vertex the bevelled edges divide the faces into sectors. Every sector
//! gets one new point; the strips run between the points beside their edge, and a
//! patch closes the gap where three or more strips meet.

use super::radial;
use super::{MAX_ADDED, NO_EDGES, TOO_MANY, faces_at, flagged, mitre, travel_limit};
use crate::poly_mesh::links::Topology;
use crate::poly_mesh::pieces::uv_at;
use crate::poly_mesh::{Corner, NewFace, Patch, Picked, Refusal, Selection};
use glam::{Vec2, Vec3};
use std::collections::HashMap;
use std::f32::consts::FRAC_PI_2;

/// Sector of corners that stay where they are when a strip ends beside them.
const KEEPS: u32 = 2;

/// What becomes of one vertex.
struct Joint {
    vertex: u32,
    /// Corners around the vertex, counter-clockwise.
    corners: Vec<u32>,
    /// Bevelled edges in the same order, by the corner to their left.
    strips: Vec<u32>,
    /// Speed at which the point of each corner leaves the vertex.
    speeds: Vec<Vec3>,
    /// Sector of each corner. The first follows the first bevelled edge.
    sectors: Vec<u32>,
    end: End,
}

#[derive(PartialEq)]
enum End {
    /// Two or more strips meet here.
    Open,
    /// The strip ends in the only other face, whose corner (by place in the fan)
    /// takes its outline.
    IntoFace(usize),
    /// The strip ends in a small face that keeps the vertex.
    Capped,
    /// The strip ends at the border of the surface.
    AtBorder,
}

impl Joint {
    fn new(topology: Topology, vertex: u32, bevelled: &[bool]) -> Result<Self, Refusal> {
        const TANGLED: Refusal = Refusal::new(
            "The faces around one of these edges are not joined properly, so it cannot be bevelled.",
        );
        let fan = topology.fan(vertex).ok_or(TANGLED)?;
        let mut corners = fan.corners;
        let on = |corner: u32| bevelled[topology.edge_of(corner) as usize];
        let count = corners.iter().filter(|c| on(**c)).count();
        if fan.closed {
            // Begin at a bevelled edge.
            let first = corners.iter().position(|c| on(*c)).ok_or(TANGLED)?;
            corners.rotate_left(first);
        } else if count > 1 {
            return Err(Refusal::new(
                "Edges that meet at the open border of a surface cannot be bevelled together.",
            ));
        }
        let strips: Vec<u32> = corners.iter().copied().filter(|c| on(*c)).collect();
        let n = corners.len();
        let end = match (strips.len(), fan.closed) {
            (1, true) if n < 3 => {
                return Err(Refusal::new(
                    "A bevel cannot end at a corner with only two edges. Select the next edge too, or dissolve the corner first.",
                ));
            }
            (1, true) if n == 3 => End::IntoFace(1),
            (1, true) => End::Capped,
            (1, false) if n == 2 => End::AtBorder,
            (1, false) => End::Capped,
            _ => End::Open,
        };
        let mut joint = Self {
            vertex,
            corners,
            strips,
            speeds: Vec::new(),
            sectors: Vec::new(),
            end,
        };
        if joint.end == End::Open {
            joint.meet(topology, &on);
        } else {
            joint.finish_strip(topology, &on);
        }
        Ok(joint)
    }

    /// Direction from the vertex along the edge of a corner, or the edge before it.
    fn along(topology: Topology, corner: u32, before: bool) -> Vec3 {
        let other = if before {
            topology.previous(corner)
        } else {
            topology.next(corner)
        };
        (topology.point(other) - topology.point(corner)).normalize_or_zero()
    }

    /// Points for sectors between bevelled edges.
    fn meet(&mut self, topology: Topology, on: &impl Fn(u32) -> bool) {
        let n = self.corners.len();
        self.speeds = vec![Vec3::ZERO; n];
        self.sectors = vec![0; n];
        let starts: Vec<usize> = (0..n).filter(|i| on(self.corners[*i])).collect();
        for (sector, &start) in starts.iter().enumerate() {
            let end = starts.get(sector + 1).copied().unwrap_or(n);
            let (first, last) = (self.corners[start], self.corners[end - 1]);
            let speed = if end - start == 1 {
                let normal = topology.mesh.area_normal(topology.face_of(first));
                let normal = normal.normalize_or_zero();
                let right = normal.cross(Self::along(topology, first, false));
                let left = Self::along(topology, last, true).cross(normal);
                mitre(right.normalize_or_zero(), left.normalize_or_zero())
            } else {
                // Slide along the edge in the middle, so the faces stay flat.
                let middle = Self::along(topology, self.corners[start + (end - start) / 2], false);
                let sides = [
                    Self::along(topology, first, false),
                    Self::along(topology, last, true),
                ];
                let sine = sides
                    .map(|side| side.cross(middle).length())
                    .iter()
                    .sum::<f32>()
                    / 2.0;
                middle / sine.max(0.1)
            };
            for i in start..end {
                self.speeds[i] = speed;
                self.sectors[i] = sector as u32;
            }
        }
    }

    /// Points for the only strip at this vertex: they slide along the edges beside it.
    fn finish_strip(&mut self, topology: Topology, on: &impl Fn(u32) -> bool) {
        let n = self.corners.len();
        let at = (0..n).find(|i| on(self.corners[*i])).expect("a strip");
        let right = (at + n - 1) % n;
        let strip = Self::along(topology, self.corners[at], false);
        let slide = |edge: Vec3| edge / strip.cross(edge).length().max(0.1);
        self.speeds = vec![Vec3::ZERO; n];
        self.speeds[at] = slide(Self::along(topology, self.corners[at], true));
        self.speeds[right] = slide(Self::along(topology, self.corners[right], false));
        self.sectors = vec![KEEPS; n];
        self.sectors[at] = 0;
        self.sectors[right] = 1;
    }

    /// The corner at a place of the fan is replaced by a point of its own. This may lie
    /// where the vertex was, in faces without area.
    fn gets_point(&self, slot: usize) -> bool {
        self.end == End::Open || self.sectors[slot] != KEEPS
    }

    fn slot(&self, corner: u32) -> usize {
        let place = self.corners.iter().position(|c| *c == corner);
        place.expect("corner of the joint")
    }
}

/// Points across the end of a strip, from one side to the other.
struct Arc {
    points: Vec<Vec3>,
    vertices: Vec<u32>,
}

/// Bow from `a` to `b` that leaves both faces smoothly. `middle` is the place on the
/// old edge between them.
fn bow(a: Vec3, b: Vec3, middle: Vec3, t: f32) -> Vec3 {
    let (sin, cos) = (t * FRAC_PI_2).sin_cos();
    middle + (a - middle) * (1.0 - sin) + (b - middle) * (1.0 - cos)
}

struct Bevel<'a> {
    topology: Topology<'a>,
    segments: usize,
    width: f32,
    vertices: Vec<Vec3>,
    /// New point for each sector of a vertex.
    points: HashMap<(u32, u32), u32>,
    joints: HashMap<u32, Joint>,
}

impl Bevel<'_> {
    fn add(&mut self, point: Vec3) -> u32 {
        self.vertices.push(point);
        (self.topology.mesh.vertex_count() + self.vertices.len() - 1) as u32
    }
    fn position(&self, vertex: u32) -> Vec3 {
        self.vertices[vertex as usize - self.topology.mesh.vertex_count()]
    }
    /// The bevelled point that replaces a corner.
    fn point(&self, corner: u32) -> u32 {
        let joint = &self.joints[&self.topology.vertex(corner)];
        self.points[&(joint.vertex, joint.sectors[joint.slot(corner)])]
    }
    /// Points at the start of the edge of `left`, from the face to its left to the
    /// face to its right.
    fn arc(&mut self, left: u32) -> Arc {
        let topology = self.topology;
        let right = topology
            .right_of(left)
            .expect("bevelled edges have two faces");
        let (from, to) = (self.point(left), self.point(right));
        let (a, b) = (self.position(from), self.position(to));
        let at = topology.point(left);
        let joint = &self.joints[&topology.vertex(left)];
        let middle = if joint.strips.len() == 2 {
            at
        } else {
            let along = Joint::along(topology, left, false);
            at + along * ((a + b) * 0.5 - at).dot(along)
        };
        let points: Vec<Vec3> = (0..=self.segments)
            .map(|i| match i {
                0 => a,
                i if i == self.segments => b,
                i => bow(a, b, middle, i as f32 / self.segments as f32),
            })
            .collect();
        let last = self.segments;
        let vertices = (0..=last)
            .map(|i| match i {
                0 => from,
                i if i == last => to,
                i => self.add(points[i]),
            })
            .collect();
        Arc { points, vertices }
    }
}

fn is_continuous(topology: Topology, corner: u32) -> bool {
    topology.twin(corner).is_some_and(|twin| {
        let same = |a: u32, b: u32| {
            let (a, b) = (topology.corner(a).uv, topology.corner(b).uv);
            a.distance_squared(b) < 1.0e-10
        };
        same(corner, topology.next(twin)) && same(topology.next(corner), twin)
    })
}

/// Cut off the selected edges at a distance and put `segments` faces there. A width
/// for which there is no room is cut down.
pub fn bevel(
    topology: Topology,
    selection: &Selection,
    width: f32,
    segments: u32,
) -> Result<Patch, Refusal> {
    let mesh = topology.mesh;
    let segments = segments.clamp(1, 64) as usize;
    let mut bevelled = selection.edges(topology);
    if !bevelled.iter().any(|on| *on) {
        return Err(NO_EDGES);
    }
    for (edge, on) in bevelled.iter_mut().enumerate() {
        *on &= topology
            .twin(topology.edge_corners(edge as u32)[0])
            .is_some();
    }
    let edges = flagged(&bevelled);
    if edges.is_empty() {
        return Err(Refusal::new(
            "Only edges between two faces can be bevelled.",
        ));
    }
    if edges
        .len()
        .saturating_mul(segments * 5 + segments * segments)
        > MAX_ADDED
    {
        return Err(TOO_MANY);
    }
    let mut touched: Vec<u32> = edges.iter().flat_map(|e| topology.ends(*e)).collect();
    touched.sort_unstable();
    touched.dedup();
    let mut joints = HashMap::with_capacity(touched.len());
    for &vertex in &touched {
        joints.insert(vertex, Joint::new(topology, vertex, &bevelled)?);
    }
    let removed = faces_at(topology, touched.iter().copied());
    let speed = |corner: u32| {
        joints
            .get(&topology.vertex(corner))
            .map_or(Vec3::ZERO, |joint| joint.speeds[joint.slot(corner)])
    };
    let mut limit = f32::INFINITY;
    for &face in &removed {
        let corners: Vec<(Vec3, Vec3)> = mesh
            .face_range(face)
            .map(|c| (topology.point(c), speed(c)))
            .collect();
        limit = limit.min(travel_limit(&corners, mesh.area_normal(face)));
    }
    let mut work = Bevel {
        topology,
        segments,
        width: width.max(0.0).min(limit * 0.999),
        vertices: Vec::new(),
        points: HashMap::new(),
        joints,
    };
    for &vertex in &touched {
        let joint = &work.joints[&vertex];
        let new: Vec<(u32, Vec3)> = (0..joint.corners.len())
            .filter(|&i| joint.gets_point(i))
            .map(|i| (joint.sectors[i], joint.speeds[i]))
            .collect();
        for (sector, speed) in new {
            if !work.points.contains_key(&(vertex, sector)) {
                let place = mesh.position(vertex) + speed * work.width;
                let point = work.add(place);
                work.points.insert((vertex, sector), point);
            }
        }
    }
    let count = mesh.face_count() as u32;
    let (strips, arcs) = work.strips(&edges);
    let mut faces = strips;
    for &vertex in &touched {
        work.close(vertex, &arcs, &mut faces);
    }
    let picked = Picked::Faces((count..count + faces.len() as u32).collect());
    for &face in &removed {
        faces.push(work.reshaped(face, &arcs));
    }
    Ok(Patch {
        removed,
        vertices: work.vertices,
        faces,
        picked,
        ..Patch::default()
    })
}

impl Bevel<'_> {
    /// Texture coordinates of the point that replaces a corner in its face.
    fn uv(&self, corner: u32) -> Vec2 {
        if !self.topology.mesh.has_uvs() {
            return Vec2::ZERO;
        }
        let face = self.topology.face_of(corner);
        uv_at(self.topology, face, self.position(self.point(corner)))
    }

    /// The strips along all edges, and the arcs at their ends by the corner to the
    /// left of the edge, seen from the vertex.
    fn strips(&mut self, edges: &[u32]) -> (Vec<NewFace>, HashMap<u32, Arc>) {
        let topology = self.topology;
        let mut arcs: HashMap<u32, Arc> = HashMap::new();
        // Where two strips continue each other they share their arc.
        for &edge in edges {
            for &left in topology.edge_corners(edge) {
                if arcs.contains_key(&left) {
                    continue;
                }
                let arc = self.arc(left);
                let joint = &self.joints[&topology.vertex(left)];
                if let [a, b] = joint.strips[..] {
                    let other = if a == left { b } else { a };
                    arcs.insert(
                        other,
                        Arc {
                            points: arc.points.iter().rev().copied().collect(),
                            vertices: arc.vertices.iter().rev().copied().collect(),
                        },
                    );
                }
                arcs.insert(left, arc);
            }
        }
        let mut faces = Vec::with_capacity(edges.len() * self.segments);
        for &edge in edges {
            let &[a, b] = topology.edge_corners(edge) else {
                continue;
            };
            let (near, far) = (&arcs[&a].vertices, &arcs[&b].vertices);
            // `a` starts the edge in the left face, `b` ends it in the right one.
            let left = [a, topology.next(a)].map(|c| self.uv(c));
            let right = [topology.next(b), b].map(|c| self.uv(c));
            let joined = is_continuous(topology, a);
            let smooth = mesh_smooth(topology, a) && mesh_smooth(topology, b);
            let uv = |end: usize, i: usize| {
                if joined {
                    left[end].lerp(right[end], i as f32 / self.segments as f32)
                } else {
                    left[end]
                }
            };
            for i in 0..self.segments {
                let last = self.segments - i;
                let corner = |vertex, uv| Corner {
                    vertex,
                    uv,
                    hard: false,
                };
                faces.push(NewFace {
                    corners: vec![
                        corner(near[i], uv(0, i)),
                        corner(near[i + 1], uv(0, i + 1)),
                        corner(far[last - 1], uv(1, i + 1)),
                        corner(far[last], uv(1, i)),
                    ],
                    smooth,
                });
            }
        }
        (faces, arcs)
    }

    /// Close the gap at a vertex where strips meet or one ends.
    fn close(&mut self, vertex: u32, arcs: &HashMap<u32, Arc>, faces: &mut Vec<NewFace>) {
        let topology = self.topology;
        let joint = &self.joints[&vertex];
        let smooth = joint.corners.iter().all(|c| mesh_smooth(topology, *c));
        let joined = joint
            .corners
            .iter()
            .all(|c| topology.twin(*c).is_none() || is_continuous(topology, *c));
        if joint.end == End::Capped {
            let left = joint.strips[0];
            let own = topology.corner(left).uv;
            let right = topology.right_of(left).expect("two faces");
            let ends = [self.uv(right), self.uv(left)];
            let mut corners: Vec<Corner> = arcs[&left]
                .vertices
                .iter()
                .rev()
                .enumerate()
                .map(|(i, &vertex)| Corner {
                    vertex,
                    uv: if joined {
                        ends[0].lerp(ends[1], i as f32 / self.segments as f32)
                    } else {
                        own
                    },
                    hard: false,
                })
                .collect();
            corners.push(Corner {
                vertex,
                uv: own,
                hard: false,
            });
            faces.push(NewFace { corners, smooth });
            return;
        }
        if joint.end != End::Open || joint.strips.len() < 3 {
            return;
        }
        let strips = joint.strips.clone();
        let sides = strips.len();
        // Side `i` crosses the strip after the sector `i`.
        let side = |i: usize| &arcs[&strips[(i + 1) % sides]];
        let backwards = |i: usize| side(i).points.iter().rev().copied().collect::<Vec<_>>();
        let outline: Vec<Vec<Vec3>> = (0..sides).map(backwards).collect();
        let at = mesh_point(topology, vertex);
        let middles: Vec<Vec3> = (0..sides)
            .map(|i| {
                let along = Joint::along(topology, strips[(i + 1) % sides], false);
                let mean = (outline[i][0] + outline[i][self.segments]) * 0.5;
                at + along * (mean - at).dot(along)
            })
            .collect();
        // Every side is a quarter of an ellipse around its own centre. The mean of
        // the centres makes three square edges meet in a part of a sphere.
        let center = (0..sides)
            .map(|i| outline[i][0] + outline[i][self.segments] - middles[i])
            .sum::<Vec3>()
            / sides as f32;
        let arm = |i: usize| outline[i % sides][0] - center;
        let grids = radial::fill(
            &outline,
            |i, t| {
                let (a, b) = (outline[i][0], outline[i][self.segments]);
                bow(a, b, middles[i], t * 0.5)
            },
            |i, s, t| {
                let [s, t] = [s, t].map(|x| (x * FRAC_PI_2 * 0.5).tan());
                let sum = arm(i) + arm(i + 1) * s + arm(i + sides - 1) * t;
                center + sum / (1.0 + s * s + t * t).sqrt()
            },
        );
        let uvs: Vec<Vec2> = (0..sides).map(|i| self.uv(strips[i])).collect();
        let mean = uvs.iter().sum::<Vec2>() / sides as f32;
        let segments = self.segments;
        let uv = |(i, a, b): radial::Place| {
            if !joined {
                return uvs[0];
            }
            let [s, t] = [a, b].map(|x| 2.0 * x as f32 / segments as f32);
            let ahead = uvs[i].midpoint(uvs[(i + 1) % sides]);
            let back = uvs[i].midpoint(uvs[(i + sides - 1) % sides]);
            uvs[i].lerp(ahead, s).lerp(back.lerp(mean, s), t)
        };
        let vertices: Vec<Vec<u32>> = (0..sides)
            .map(|i| side(i).vertices.iter().rev().copied().collect())
            .collect();
        let mut inner: HashMap<radial::Place, u32> = HashMap::new();
        for outline in radial::faces(sides, segments) {
            let corners = outline
                .into_iter()
                .map(|place| {
                    let (i, a, b) = place;
                    let vertex = if b == 0 {
                        vertices[i][a]
                    } else if a == 0 {
                        vertices[(i + sides - 1) % sides][segments - b]
                    } else {
                        *inner
                            .entry(place)
                            .or_insert_with(|| self.add(grids[i][a][b]))
                    };
                    Corner {
                        vertex,
                        uv: uv(place),
                        hard: false,
                    }
                })
                .collect();
            faces.push(NewFace { corners, smooth });
        }
    }

    /// A face next to bevelled edges with its new corners.
    fn reshaped(&self, face: u32, arcs: &HashMap<u32, Arc>) -> NewFace {
        let topology = self.topology;
        let mesh = topology.mesh;
        let mut corners = Vec::with_capacity(mesh.face(face).len() + 2);
        for c in mesh.face_range(face) {
            let own = *topology.corner(c);
            let Some(joint) = self.joints.get(&own.vertex) else {
                corners.push(own);
                continue;
            };
            let slot = joint.slot(c);
            let placed = |vertex: u32, hard: bool| Corner {
                vertex,
                uv: if mesh.has_uvs() {
                    uv_at(topology, face, self.position(vertex))
                } else {
                    own.uv
                },
                hard,
            };
            if joint.gets_point(slot) {
                // The new border to a strip is no crease of its own.
                let hard = own.hard && !joint.strips.contains(&c);
                corners.push(placed(
                    self.points[&(joint.vertex, joint.sectors[slot])],
                    hard,
                ));
                continue;
            }
            let arc = &arcs[&joint.strips[0]].vertices;
            if joint.end == End::IntoFace(slot) {
                // This face lies ahead of the strip and goes round its end from the
                // right side to the left one.
                let (left, rest) = arc.split_first().expect("an arc");
                corners.extend(rest.iter().rev().map(|v| placed(*v, false)));
                corners.push(placed(*left, own.hard));
                continue;
            }
            // Beside the end of a strip an edge of this face carries a new point.
            let n = joint.corners.len();
            let at = joint.slot(joint.strips[0]);
            let closed = topology.left_of(joint.corners[n - 1]).is_some();
            let neighbour = |k: usize| closed || k < n;
            if slot == (at + 1) % n && neighbour(at + 1) {
                corners.push(own);
                corners.push(placed(arc[0], own.hard));
                continue;
            }
            if at >= 2 && slot == at - 2 || closed && slot == (at + n - 2) % n {
                corners.push(placed(arc[self.segments], joint_hard(topology, c)));
                corners.push(own);
                continue;
            }
            corners.push(own);
        }
        NewFace {
            corners,
            smooth: mesh.smooth(face),
        }
    }
}

fn joint_hard(topology: Topology, corner: u32) -> bool {
    topology.corner(topology.previous(corner)).hard
}
fn mesh_smooth(topology: Topology, corner: u32) -> bool {
    topology.mesh.smooth(topology.face_of(corner))
}
fn mesh_point(topology: Topology, vertex: u32) -> Vec3 {
    topology.mesh.position(vertex)
}
