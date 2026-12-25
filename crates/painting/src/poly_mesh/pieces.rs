//! Cutting faces into pieces while keeping their neighbours joined to them.

use super::triangulate::{flatten, triangulate};
use super::{Corner, NewFace, Patch, Picked, Topology};
use glam::{DVec2, Vec2, Vec3};
use std::collections::BTreeMap;

/// Texture coordinates of a point on a face, or near it.
pub(crate) fn uv_at(topology: Topology, face: u32, point: Vec3) -> Vec2 {
    let corners = topology.mesh.face(face);
    let mut points: Vec<Vec3> = topology.mesh.points(face).collect();
    let mut triangles = Vec::with_capacity(points.len());
    triangulate(&points, &mut triangles);
    points.push(point);
    let flat = flatten_with(&points);
    let at = flat[corners.len()];
    let mut best = (f64::NEG_INFINITY, corners[0].uv);
    for t in triangles {
        let [a, b, c] = t.map(|i| flat[i as usize]);
        let area = (b - a).perp_dot(c - a);
        if area.abs() < 1.0e-20 {
            continue;
        }
        let v = (at - a).perp_dot(c - a) / area;
        let w = (b - a).perp_dot(at - a) / area;
        let u = 1.0 - v - w;
        let inside = u.min(v).min(w);
        if inside > best.0 {
            let [p, q, r] = t.map(|i| corners[i as usize].uv.as_dvec2());
            best = (inside, (p * u + q * v + r * w).as_vec2());
        }
    }
    best.1
}

/// The points of a polygon followed by others, in the plane of the polygon.
fn flatten_with(points: &[Vec3]) -> Vec<DVec2> {
    // The last point is not part of the outline.
    let (extra, outline) = points.split_last().expect("a point");
    let mut flat = flatten(outline);
    let normal = super::area_normal(outline.iter().copied());
    let axis = normal.try_normalize().unwrap_or(Vec3::Z);
    let (x, y) = axis.any_orthonormal_pair();
    let (x, y) = if x.cross(y).dot(axis) < 0.0 {
        (y, x)
    } else {
        (x, y)
    };
    let p = (*extra - outline[0]).as_dvec3();
    flat.push(DVec2::new(p.dot(x.as_dvec3()), p.dot(y.as_dvec3())));
    flat
}

/// Collects cuts of a mesh into a patch.
pub(crate) struct Pieces<'a> {
    pub topology: Topology<'a>,
    pub vertices: Vec<Vec3>,
    faces: BTreeMap<u32, Vec<NewFace>>,
    /// Vertices on cut edges by their place from the lower end.
    cuts: BTreeMap<u32, Vec<(f32, u32)>>,
}

impl<'a> Pieces<'a> {
    pub fn new(topology: Topology<'a>) -> Self {
        Self {
            topology,
            vertices: Vec::new(),
            faces: BTreeMap::new(),
            cuts: BTreeMap::new(),
        }
    }
    pub fn add_vertex(&mut self, position: Vec3) -> u32 {
        self.vertices.push(position);
        (self.topology.mesh.vertex_slots() + self.vertices.len() - 1) as u32
    }
    pub fn position(&self, vertex: u32) -> Vec3 {
        let count = self.topology.mesh.vertex_slots();
        match (vertex as usize).checked_sub(count) {
            Some(new) => self.vertices[new],
            None => self.topology.mesh.position(vertex),
        }
    }
    /// The pieces of a face so far.
    pub fn pieces(&mut self, face: u32) -> &mut Vec<NewFace> {
        let mesh = self.topology.mesh;
        self.faces.entry(face).or_insert_with(|| {
            vec![NewFace {
                corners: mesh.face(face).to_vec(),
                smooth: mesh.smooth(face),
            }]
        })
    }
    /// Replace a face by others.
    pub fn replace(&mut self, face: u32, pieces: Vec<NewFace>) {
        self.faces.insert(face, pieces);
    }
    /// Put a vertex on an edge, at a share of the way from its lower end.
    pub fn split_edge(&mut self, edge: u32, at: f32) -> u32 {
        let [low, high] = self.topology.ends(edge);
        let cuts = self.cuts.entry(edge).or_default();
        if let Some(&(_, vertex)) = cuts.iter().find(|(t, _)| *t == at) {
            return vertex;
        }
        let place = cuts.partition_point(|(t, _)| *t < at);
        let before = place.checked_sub(1).map_or((0.0, low), |i| cuts[i]);
        let after = cuts.get(place).copied().unwrap_or((1.0, high));
        let [a, b] = self.topology.edge_points(edge);
        let vertex = self.add_vertex(a.lerp(b, at));
        self.cuts
            .get_mut(&edge)
            .expect("just used")
            .insert(place, (at, vertex));
        let share = (at - before.0) / (after.0 - before.0);
        for face in self.topology.edge_faces(edge) {
            for piece in self.pieces(face) {
                insert_between(&mut piece.corners, before.1, after.1, vertex, share);
            }
        }
        vertex
    }
    /// Cut a face from one vertex on its outline to another, by way of `chain`.
    /// Returns whether a piece with both vertices was cut.
    pub fn split_face(&mut self, face: u32, from: u32, to: u32, chain: &[u32]) -> bool {
        if from == to {
            return false;
        }
        let topology = self.topology;
        let inner: Vec<Corner> = chain
            .iter()
            .map(|&vertex| Corner {
                vertex,
                uv: uv_at(topology, face, self.position(vertex)),
                hard: false,
            })
            .collect();
        let middle = match chain.get(chain.len() / 2) {
            Some(&vertex) => self.position(vertex),
            None => (self.position(from) + self.position(to)) * 0.5,
        };
        let places: Vec<Vec<Vec3>> = {
            let pieces = self.pieces(face).clone();
            pieces
                .iter()
                .map(|p| p.corners.iter().map(|c| self.position(c.vertex)).collect())
                .collect()
        };
        let pieces = self.pieces(face);
        let holds = |piece: &NewFace| {
            let place = |v: u32| piece.corners.iter().position(|c| c.vertex == v);
            Some((place(from)?, place(to)?))
        };
        // Two pieces can share both vertices; the cut runs through one of them.
        let found = pieces
            .iter()
            .enumerate()
            .filter_map(|(i, piece)| Some((i, holds(piece)?)))
            .filter(|&(i, (a, b))| {
                let n = pieces[i].corners.len();
                !chain.is_empty() || ((a + 1) % n != b && (b + 1) % n != a)
            })
            .max_by(|a, b| inside(&places[a.0], middle).total_cmp(&inside(&places[b.0], middle)));
        let Some((index, (a, b))) = found else {
            return false;
        };
        let piece = &pieces[index];
        let walk = |from: usize, to: usize| {
            let n = piece.corners.len();
            (0..=(to + n - from) % n)
                .map(|i| piece.corners[(from + i) % n])
                .collect::<Vec<_>>()
        };
        let mut one = walk(a, b);
        one.last_mut().expect("corners").hard = false;
        one.extend(inner.iter().rev());
        let mut two = walk(b, a);
        two.last_mut().expect("corners").hard = false;
        two.extend(&inner);
        let smooth = piece.smooth;
        let new = [one, two].map(|corners| NewFace { corners, smooth });
        pieces.splice(index..=index, new);
        true
    }
    pub fn finish(self, picked: Picked) -> Patch {
        let mut patch = Patch {
            vertices: self.vertices,
            picked,
            ..Patch::default()
        };
        for (face, pieces) in self.faces {
            patch.removed.push(face);
            patch.faces.extend(pieces);
        }
        patch
    }
    /// Finish and leave the pieces of some faces selected. `faces` is ascending.
    pub fn finish_with_faces(self, faces: &[u32]) -> Patch {
        let mut number = self.topology.mesh.face_slots() as u32;
        let mut picked = Vec::new();
        for (face, pieces) in &self.faces {
            let next = number + pieces.len() as u32;
            if faces.binary_search(face).is_ok() {
                picked.extend(number..next);
            }
            number = next;
        }
        self.finish(Picked::Faces(picked))
    }
}

/// Put a vertex between two neighbours of an outline, whichever way they follow.
fn insert_between(corners: &mut Vec<Corner>, a: u32, b: u32, vertex: u32, share: f32) {
    let n = corners.len();
    for i in 0..n {
        let (from, to) = (corners[i], corners[(i + 1) % n]);
        let share = if (from.vertex, to.vertex) == (a, b) {
            share
        } else if (from.vertex, to.vertex) == (b, a) {
            1.0 - share
        } else {
            continue;
        };
        let new = Corner {
            vertex,
            uv: from.uv.lerp(to.uv, share),
            hard: from.hard,
        };
        corners.insert(i + 1, new);
        return;
    }
}

/// How far a point lies inside a polygon; negative outside.
pub(crate) fn inside(outline: &[Vec3], point: Vec3) -> f64 {
    let mut all = outline.to_vec();
    all.push(point);
    let flat = flatten_with(&all);
    let (at, outline) = flat.split_last().expect("a point");
    let mut within = false;
    let mut nearest = f64::INFINITY;
    for (i, a) in outline.iter().enumerate() {
        let b = outline[(i + 1) % outline.len()];
        if (a.y > at.y) != (b.y > at.y) && at.x < (b.x - a.x) * (at.y - a.y) / (b.y - a.y) + a.x {
            within = !within;
        }
        let along = b - *a;
        let t = ((*at - *a).dot(along) / along.length_squared().max(1.0e-30)).clamp(0.0, 1.0);
        nearest = nearest.min(at.distance(*a + along * t));
    }
    if within { nearest } else { -nearest }
}
