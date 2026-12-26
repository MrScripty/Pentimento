//! Four-sided faces from triangles, and making them regular.

use super::extract::Coarse;
use super::field::Place;
use super::lines::Lines;
use super::prepare::Ground;
use crate::trimesh::{NONE, TriMesh};
use glam::Vec3;
use rayon::prelude::*;

/// A triangle, whose last corner is [`NONE`], or a four-sided face.
pub(super) type Face = [u32; 4];
pub(super) const DEAD: Face = [NONE; 4];
/// Longest way over which two triangles are brought together, in faces.
const REACH: usize = 20;

pub(super) fn corners(face: &Face) -> &[u32] {
    if face[3] == NONE { &face[..3] } else { face }
}

pub(super) fn face(corners: &[u32]) -> Face {
    let mut face = [NONE; 4];
    face[..corners.len()].copy_from_slice(corners);
    face
}

/// The corner after a vertex.
pub(super) fn after(face: &Face, vertex: u32) -> u32 {
    let corners = corners(face);
    let at = corners.iter().position(|v| *v == vertex);
    corners[(at.expect("corner of the face") + 1) % corners.len()]
}

fn before(face: &Face, vertex: u32) -> u32 {
    let corners = corners(face);
    let at = corners.iter().position(|v| *v == vertex);
    corners[(at.expect("corner of the face") + corners.len() - 1) % corners.len()]
}

/// By how much two faces get worse, with what they become.
type Divided = (f32, [(u32, Face); 2]);

#[derive(Clone)]
pub(super) struct Polygons {
    pub positions: Vec<Vec3>,
    pub places: Vec<Place>,
    pub lines: Lines,
    pub faces: Vec<Face>,
    /// Faces at each vertex.
    pub around: Vec<Vec<u32>>,
    /// The number of faces that makes each vertex regular.
    regular: Vec<u8>,
    /// Vertices that relaxing leaves where they are. Empty if all may move.
    pub still: Vec<bool>,
    /// Vertices whose faces changed.
    touched: Vec<bool>,
}

/// Keep the values of vertices that have a new number.
pub(super) fn retain<T>(values: &mut Vec<T>, new: &[u32]) {
    let mut kept = new.iter().map(|new| *new != NONE);
    values.retain(|_| kept.next() == Some(true));
}

/// How far the angles of a face are from those of a square or an even triangle. More
/// than 10 if the face is folded or bent sharply at a corner.
fn unevenness(at: &[Vec3], normal: Vec3) -> f32 {
    let count = at.len();
    let wanted = if count == 3 { 0.5 } else { 0.0 };
    let mut sum = 0.0;
    for i in 0..count {
        let (previous, next) = (
            at[(i + count - 1) % count] - at[i],
            at[(i + 1) % count] - at[i],
        );
        let lengths = previous.length() * next.length();
        if lengths.is_nan() || lengths <= 1e-12 {
            return 100.0;
        }
        let cos = previous.dot(next) / lengths;
        let sin = next.cross(previous).dot(normal) / lengths;
        if sin < 0.1 {
            sum += 10.0 + (0.1 - sin) * 10.0;
        }
        sum += (cos - wanted) * (cos - wanted);
    }
    // A long face is uneven too.
    let side = |i: usize| at[i].distance(at[(i + 1) % count]);
    let (mut least, mut most) = (f32::MAX, 0.0f32);
    for i in 0..count {
        least = least.min(side(i));
        most = most.max(side(i));
    }
    sum + 0.25 * (most / least.max(1e-6)).ln().powi(2)
}

/// An edge between two triangles that could be one face, with the edge the other way, and
/// how uneven the face would be.
pub(super) type Pair = (f32, u32, u32);

/// All pairs of triangles that a test admits.
pub(super) fn pairs(
    mesh: &TriMesh,
    normals: &[Vec3],
    test: impl Fn(&Face) -> bool + Sync,
) -> Vec<Pair> {
    (0..mesh.face_count() as u32 * 3)
        .into_par_iter()
        .filter_map(|edge| {
            let twin = mesh.twin(edge).filter(|twin| edge < *twin)?;
            let quad = quad_at(mesh, edge, twin);
            if !test(&quad) {
                return None;
            }
            let at = quad.map(|v| mesh.positions[v as usize]);
            let normal: Vec3 = quad.iter().map(|&v| normals[v as usize]).sum();
            let cost = unevenness(&at, normal.normalize_or_zero());
            (cost < 6.0).then_some((cost, edge, twin))
        })
        .collect()
}

/// The best pairs first.
pub(super) fn sort(pairs: &mut [Pair]) {
    pairs.par_sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
}

impl Polygons {
    /// Pair triangles to four-sided faces, the best pairs first.
    pub fn pair(coarse: Coarse) -> Self {
        let Coarse {
            mesh,
            lines,
            closing,
            places,
            directions,
        } = coarse;
        let mut pairs = pairs(&mesh, &mesh.normals, |quad| {
            !quad.iter().any(|&v| closing[v as usize]) && lines.joined(quad[0], quad[2]).is_none()
        });
        pairs.par_iter_mut().for_each(|(cost, edge, twin)| {
            let quad = quad_at(&mesh, *edge, *twin);
            let at = quad.map(|v| mesh.positions[v as usize]);
            *cost += astray(&quad, &at, &directions, &places);
        });
        sort(&mut pairs);
        let mut used: Vec<bool> = mesh
            .triangles
            .par_iter()
            .map(|corners| corners.iter().any(|&v| closing[v as usize]))
            .collect();
        let mut faces = Vec::with_capacity(mesh.face_count() / 2);
        for (_, edge, twin) in pairs {
            let [a, b] = [edge, twin].map(|edge| edge as usize / 3);
            if !used[a] && !used[b] {
                (used[a], used[b]) = (true, true);
                faces.push(quad_at(&mesh, edge, twin));
            }
        }
        for (corners, used) in mesh.triangles.iter().zip(used) {
            if !used {
                faces.push(face(corners));
            }
        }
        Self::new(mesh.positions, places, lines, faces)
    }

    pub fn new(positions: Vec<Vec3>, places: Vec<Place>, lines: Lines, faces: Vec<Face>) -> Self {
        let mut around = vec![Vec::new(); positions.len()];
        for (index, face) in faces.iter().enumerate() {
            for &v in corners(face) {
                around[v as usize].push(index as u32);
            }
        }
        let mut polygons = Self {
            positions,
            places,
            lines,
            faces,
            around,
            regular: Vec::new(),
            still: Vec::new(),
            touched: Vec::new(),
        };
        polygons.regular = (0..polygons.positions.len() as u32)
            .map(|v| polygons.regular_count(v))
            .collect();
        polygons
    }

    /// Forget faces and vertices that are gone. Tells the new number of each vertex, or
    /// [`NONE`].
    pub fn compact(&mut self) -> Vec<u32> {
        let mut new = vec![NONE; self.positions.len()];
        let mut count = 0;
        for (v, new) in new.iter_mut().enumerate() {
            if !self.around[v].is_empty() {
                *new = count;
                count += 1;
            }
        }
        self.faces.retain(|face| face[0] != NONE);
        for v in self.faces.iter_mut().flatten().filter(|v| **v != NONE) {
            *v = new[*v as usize];
        }
        retain(&mut self.positions, &new);
        retain(&mut self.places, &new);
        retain(&mut self.regular, &new);
        retain(&mut self.still, &new);
        self.lines.renumber(&new);
        self.around.clear();
        self.around.resize(count as usize, Vec::new());
        for (index, face) in (0..).zip(&self.faces) {
            for &v in corners(face) {
                self.around[v as usize].push(index);
            }
        }
        new
    }

    pub fn is_border(&self, vertex: u32) -> bool {
        let mut links = self.lines.around(vertex).iter();
        links.any(|(_, kind)| *kind == super::lines::Kind::Border)
    }

    fn regular_count(&self, vertex: u32) -> u8 {
        if self.lines.is_corner(vertex) {
            // Whatever fits the angles between its lines.
            return self.around[vertex as usize].len().max(1) as u8;
        }
        if self.is_border(vertex) { 2 } else { 4 }
    }

    pub fn vertex_count(&self) -> usize {
        self.positions.len()
    }

    /// About how many faces will be left when all triangles have been joined.
    pub fn expected_count(&self) -> f32 {
        let count = |face: &Face| if face[3] == NONE { 0.5 } else { 1.0 };
        self.alive().map(count).sum()
    }

    /// Share of the faces and vertices that are not regular, from 0 to 1.
    pub fn irregular(&self) -> f32 {
        let used = (0..self.vertex_count() as u32).filter(|v| !self.around[*v as usize].is_empty());
        let (vertices, wrong) = used.fold((0, 0), |(all, wrong), v| {
            (all + 1, wrong + usize::from(self.excess(v, 0) > 0.0))
        });
        let (faces, triangles) = self.alive().fold((0, 0), |(all, wrong), face| {
            (all + 1, wrong + usize::from(face[3] == NONE))
        });
        let share = |wrong: usize, all: usize| wrong as f32 / all.max(1) as f32;
        (share(wrong, vertices) + share(triangles, faces)) * 0.5
    }

    /// Faces that are left.
    pub fn alive(&self) -> impl Iterator<Item = &Face> {
        self.faces.iter().filter(|face| face[0] != NONE)
    }

    pub fn at(&self, vertex: u32) -> Vec3 {
        self.positions[vertex as usize]
    }

    /// The direction a face should have. Vertices on sharp edges have none of their own,
    /// so they only count if there are no others.
    pub fn normal_of(&self, corners: &[u32]) -> Vec3 {
        let places = corners.iter().map(|&v| &self.places[v as usize]);
        let inner = places.clone().filter(|place| !place.ridge);
        let sum: Vec3 = inner.map(|place| place.normal).sum();
        let all = || {
            places
                .map(|place| place.normal)
                .sum::<Vec3>()
                .try_normalize()
        };
        sum.try_normalize().or_else(all).unwrap_or_else(|| {
            let at = |i: usize| self.at(corners[i]);
            let last = at(corners.len() - 1);
            (at(1) - at(0)).cross(last - at(0)).normalize_or_zero()
        })
    }

    pub fn cost(&self, corners: &[u32]) -> f32 {
        let mut at = [Vec3::ZERO; 4];
        for (at, &v) in at.iter_mut().zip(corners) {
            *at = self.at(v);
        }
        self.cost_at(corners, &at[..corners.len()])
    }

    /// How uneven a face is with its corners at other places.
    pub fn cost_at(&self, corners: &[u32], at: &[Vec3]) -> f32 {
        unevenness(at, self.normal_of(corners))
    }

    pub fn excess(&self, vertex: u32, change: i32) -> f32 {
        let regular = i32::from(self.regular[vertex as usize]);
        let count = self.around[vertex as usize].len() as i32 + change;
        let off = (count - regular) as f32;
        // Two faces around a vertex inside the surface lie on each other.
        off * off + if count < 3 && regular > 2 { 20.0 } else { 0.0 }
    }

    /// How much worse the numbers of faces get if they change like this.
    pub fn penalty(&self, changes: &[(u32, i32)]) -> f32 {
        let change = |&(v, change): &(u32, i32)| self.excess(v, change) - self.excess(v, 0);
        changes.iter().map(change).sum::<f32>()
    }

    /// The face that has an edge from `a` to `b`.
    pub fn face_at(&self, a: u32, b: u32) -> Option<u32> {
        let faces = self.around[a as usize].iter();
        faces
            .copied()
            .find(|&f| after(&self.faces[f as usize], a) == b)
    }

    pub fn connected(&self, a: u32, b: u32) -> bool {
        self.face_at(a, b).is_some() || self.face_at(b, a).is_some()
    }

    pub fn set(&mut self, index: u32, new: Face) {
        let old = std::mem::replace(&mut self.faces[index as usize], new);
        if !self.touched.is_empty() {
            let known = old.iter().chain(&new).filter(|v| **v != NONE);
            known.for_each(|v| self.touched[*v as usize] = true);
        }
        if old[0] != NONE {
            for &v in corners(&old) {
                self.around[v as usize].retain(|f| *f != index);
            }
        }
        if new[0] != NONE {
            for &v in corners(&new) {
                self.around[v as usize].push(index);
            }
        }
    }

    /// The outline of two faces that share the edge from `a` to `b`, starting at `a`.
    pub fn outline(&self, left: u32, right: u32, a: u32, b: u32) -> Vec<u32> {
        let mut outline = Vec::with_capacity(6);
        let mut walk = |face: &Face, from: u32, to: u32| {
            let mut at = from;
            while at != to {
                outline.push(at);
                at = after(face, at);
            }
        };
        walk(&self.faces[right as usize], a, b);
        walk(&self.faces[left as usize], b, a);
        outline
    }

    /// Divide the outline of two faces in the best way. A triangle beside a
    /// four-sided face must touch `beside` afterward, if given. Returns whether that
    /// changed anything, and by how much it got worse.
    pub fn redivide(&mut self, a: u32, b: u32, beside: Option<(u32, u32)>) -> Option<f32> {
        let (worse, faces) = self.division(a, b, beside)?;
        for (index, new) in faces {
            self.set(index, new);
        }
        Some(worse)
    }

    /// The best way to divide the outline of two faces, see [`Self::redivide`].
    fn division(&self, a: u32, b: u32, beside: Option<(u32, u32)>) -> Option<Divided> {
        if self.lines.joined(a, b).is_some() {
            return None;
        }
        let (left, right) = (self.face_at(a, b)?, self.face_at(b, a)?);
        let outline = self.outline(left, right, a, b);
        let count = outline.len();
        let mut distinct = outline.clone();
        distinct.sort_unstable();
        distinct.dedup();
        if distinct.len() < count || count < 5 {
            return None;
        }
        let part = |start: usize, length: usize| -> Vec<u32> {
            (0..length).map(|i| outline[(start + i) % count]).collect()
        };
        // Two faces of four corners, or first a triangle and then one of four.
        let first_size = if count == 6 { 4 } else { 3 };
        let parts = |start: usize| {
            let first = part(start, first_size);
            (first, part(start + first_size - 1, count + 2 - first_size))
        };
        let starts = if count == 6 { 3 } else { 5 };
        let current: f32 = [left, right]
            .iter()
            .map(|&f| self.cost(corners(&self.faces[f as usize])))
            .sum();
        let mut best: Option<(f32, Vec<u32>, Vec<u32>)> = None;
        for start in 0..starts {
            let (first, second) = parts(start);
            let [from, to] = [first[0], first[first_size - 1]];
            let same = [from, to].contains(&a) && [from, to].contains(&b);
            if same || self.connected(from, to) {
                continue;
            }
            if let Some((x, y)) = beside {
                let touches = first.contains(&x) && first.contains(&y);
                if first_size != 3 || !touches {
                    continue;
                }
            }
            let mut changes = vec![(a, -1), (b, -1)];
            for v in [from, to] {
                match changes.iter_mut().find(|(known, _)| *known == v) {
                    Some((_, change)) => *change += 1,
                    None => changes.push((v, 1)),
                }
            }
            let worse = self.penalty(&changes) + self.cost(&first) + self.cost(&second) - current;
            if best.as_ref().is_none_or(|(least, ..)| worse < *least) {
                best = Some((worse, first, second));
            }
        }
        let (worse, first, second) = best?;
        if beside.is_none() && worse > -0.2 {
            return None;
        }
        Some((worse, [(left, face(&first)), (right, face(&second))]))
    }

    /// Make one face of two triangles.
    pub fn join_triangles(&mut self, a: u32, b: u32) -> bool {
        let Some(faces) = self.joined(a, b) else {
            return false;
        };
        for (index, new) in faces {
            self.set(index, new);
        }
        true
    }

    /// The face that two triangles make, and what is left of the other.
    fn joined(&self, a: u32, b: u32) -> Option<[(u32, Face); 2]> {
        if self.lines.joined(a, b).is_some() {
            return None;
        }
        let (left, right) = (self.face_at(a, b)?, self.face_at(b, a)?);
        let outline = self.outline(left, right, a, b);
        if outline.len() != 4 || outline[1] == outline[3] || self.cost(&outline) > 6.0 {
            return None;
        }
        Some([(left, face(&outline)), (right, DEAD)])
    }

    /// Whether joining or dividing a face and one beside it anew would make them better.
    pub fn can_improve(&self, index: u32) -> bool {
        let own = self.faces[index as usize];
        own[0] != NONE
            && corners(&own).iter().any(|&a| {
                let b = after(&own, a);
                a < b && (self.joined(a, b).is_some() || self.division(a, b, None).is_some())
            })
    }

    /// The way around two faces without a vertex that only they have.
    pub fn outline_without(&self, vertex: u32, faces: [u32; 2]) -> Vec<u32> {
        let mut outline: Vec<u32> = Vec::with_capacity(4);
        for face in faces.map(|f| &self.faces[f as usize]) {
            let mut at = after(face, vertex);
            let end = before(face, vertex);
            while at != end {
                outline.push(at);
                at = after(face, at);
            }
        }
        outline
    }

    /// Remove a vertex between two faces only.
    pub fn drop_vertex(&mut self, vertex: u32) -> bool {
        let around = &self.around[vertex as usize];
        if around.len() != 2 || self.lines.contains(vertex) || self.lines.is_corner(vertex) {
            return false;
        }
        let (first, second) = (around[0], around[1]);
        let outline = self.outline_without(vertex, [first, second]);
        let mut distinct = outline.clone();
        distinct.sort_unstable();
        distinct.dedup();
        if distinct.len() != outline.len() || !(3..=4).contains(&outline.len()) {
            return false;
        }
        if outline.len() == 3 && self.exists(&outline, [first, second]) {
            return false;
        }
        self.set(first, face(&outline));
        self.set(second, DEAD);
        true
    }

    /// Whether another face has the same corners.
    fn exists(&self, outline: &[u32], except: [u32; 2]) -> bool {
        self.around[outline[0] as usize].iter().any(|f| {
            let known = corners(&self.faces[*f as usize]);
            !except.contains(f) && outline.iter().all(|v| known.contains(v))
        })
    }

    /// Close a four-sided face by joining two opposite corners, if the vertices then
    /// have better numbers of faces.
    fn close_face(&mut self, index: u32) -> bool {
        for turn in 0..2 {
            let Some((keep, gone, at)) = self.closing(index, turn) else {
                continue;
            };
            let [b, d] = [1, 3].map(|i| self.faces[index as usize][(turn + i) % 4]);
            // Both numbers without the face that closes.
            let joined = self.around[gone as usize].len() as i32 - 2;
            let mut worse = self.penalty(&[(keep, joined), (b, -1), (d, -1)]);
            worse -= self.excess(gone, 0);
            if worse > -0.5 {
                continue;
            }
            let faces = self.beside(index, keep, gone);
            let sum = |polygons: &Self| -> f32 {
                let costs = faces.iter();
                costs
                    .map(|f| polygons.cost(corners(&polygons.faces[*f as usize])))
                    .sum()
            };
            let old = sum(self);
            worse += self.with_moved([keep, gone], at, sum) - old;
            if worse <= -0.2 {
                self.close(index, keep, gone, at);
                return true;
            }
        }
        false
    }

    /// Join the ends of an edge if that leaves fewer broken faces around it.
    fn join_ends(&mut self, a: u32, b: u32) -> bool {
        let (keep, gone) = match [self.lines.contains(a), self.lines.contains(b)] {
            [true, true] => return false,
            [false, true] => (b, a),
            _ => (a, b),
        };
        let mut faces: Vec<u32> = self.around[a as usize].clone();
        faces.extend(&self.around[b as usize]);
        faces.sort_unstable();
        faces.dedup();
        let (Some(left), Some(right)) = (self.face_at(a, b), self.face_at(b, a)) else {
            return false;
        };
        let both = |f: &&u32| {
            let own = corners(&self.faces[**f as usize]);
            own.contains(&a) && own.contains(&b)
        };
        if faces.iter().filter(both).count() != 2 {
            return false;
        }
        // Only the tips of triangles on the edge may be next to both ends.
        let sides = [left, right].into_iter();
        let tips = sides.filter(|f| self.is_triangle(*f)).count();
        let near = self.neighbors(keep);
        let mut shared = self.neighbors(gone);
        shared.retain(|v| near.contains(v));
        if shared.len() != tips || shared.iter().any(|v| self.around[*v as usize].len() < 4) {
            return false;
        }
        let count = |polygons: &Self| faces.iter().filter(|f| polygons.is_broken(**f)).count();
        let before = count(self);
        let old: Vec<Face> = faces.iter().map(|&f| self.faces[f as usize]).collect();
        let place = self.at(keep);
        if !self.lines.contains(keep) {
            self.positions[keep as usize] = (place + self.at(gone)) * 0.5;
        }
        for (&f, old) in faces.iter().zip(&old) {
            let mut left: Vec<u32> = Vec::with_capacity(4);
            for &v in corners(old) {
                let v = if v == gone { keep } else { v };
                if !left.contains(&v) {
                    left.push(v);
                }
            }
            self.set(f, if left.len() < 3 { DEAD } else { face(&left) });
        }
        if count(self) < before {
            return true;
        }
        self.positions[keep as usize] = place;
        for (&f, old) in faces.iter().zip(&old) {
            self.set(f, *old);
        }
        false
    }

    /// The opposite corners of a four-sided face that could become one, and where.
    /// `None` if that would tear or pinch the surface or move a line.
    fn closing(&self, index: u32, turn: usize) -> Option<(u32, u32, Vec3)> {
        let quad = self.faces[index as usize];
        if quad[3] == NONE {
            return None;
        }
        let [a, b, c, d] = [0, 1, 2, 3].map(|i| quad[(turn + i) % 4]);
        // A line must not run into the vertex that disappears.
        let (keep, gone) = match [self.lines.contains(a), self.lines.contains(c)] {
            [true, true] => return None,
            [false, true] => (c, a),
            _ => (a, c),
        };
        if self.connected(a, c) {
            return None;
        }
        // Other vertices next to both would end up between two copies of an edge.
        let near = self.neighbors(keep);
        let mut shared = self.neighbors(gone).into_iter();
        if shared.any(|v| near.contains(&v) && v != b && v != d) {
            return None;
        }
        let at = match self.lines.contains(keep) {
            true => self.at(keep),
            false => (self.at(keep) + self.at(gone)) * 0.5,
        };
        Some((keep, gone, at))
    }

    /// The faces at two vertices except one.
    fn beside(&self, index: u32, a: u32, b: u32) -> Vec<u32> {
        let [a, b] = [a, b].map(|v| self.around[v as usize].iter());
        a.chain(b).copied().filter(|f| *f != index).collect()
    }

    /// What `measure` says while the vertices are at another place.
    fn with_moved<T, const N: usize>(
        &mut self,
        vertices: [u32; N],
        at: Vec3,
        measure: impl Fn(&Self) -> T,
    ) -> T {
        let old = vertices.map(|v| std::mem::replace(&mut self.positions[v as usize], at));
        let result = measure(self);
        for (v, old) in vertices.into_iter().zip(old).rev() {
            self.positions[v as usize] = old;
        }
        result
    }

    fn close(&mut self, index: u32, keep: u32, gone: u32, at: Vec3) {
        self.positions[keep as usize] = at;
        self.set(index, DEAD);
        for f in self.around[gone as usize].clone() {
            let renamed = self.faces[f as usize].map(|v| if v == gone { keep } else { v });
            self.set(f, renamed);
        }
    }

    /// Whether a face is folded or has no area, however it is divided.
    pub fn is_broken(&self, index: u32) -> bool {
        let face = &self.faces[index as usize];
        if face[0] == NONE {
            return false;
        }
        let own = corners(face);
        let normal = self.normal_of(own);
        let sizes = own.iter().map(|&v| self.places[v as usize].size);
        let least = 1e-3 * sizes.fold(f32::MAX, f32::min).powi(2);
        let good = |a: usize, b: usize, c: usize| {
            let [a, b, c] = [a, b, c].map(|i| self.at(own[i]));
            (b - a).cross(c - a).dot(normal) > least
        };
        match own.len() {
            3 => !good(0, 1, 2),
            _ => !(good(0, 1, 2) && good(0, 2, 3) || good(0, 1, 3) && good(1, 2, 3)),
        }
    }

    fn broken(&self) -> Vec<u32> {
        let all = 0..self.faces.len() as u32;
        all.into_par_iter().filter(|f| self.is_broken(*f)).collect()
    }

    /// Unfold broken faces by moving or joining their vertices.
    pub fn mend(&mut self, ground: &Ground) {
        for _ in 0..10 {
            let broken = self.broken();
            let mut mended = 0;
            for &index in &broken {
                let still = self.is_broken(index);
                mended += usize::from(!still || self.mend_face(ground, index));
            }
            if mended == 0 {
                return;
            }
        }
    }

    fn mend_face(&mut self, ground: &Ground, index: u32) -> bool {
        let count = |faces: Vec<u32>| {
            move |polygons: &Self| faces.iter().filter(|f| polygons.is_broken(**f)).count()
        };
        let face = self.faces[index as usize];
        for &v in corners(&face) {
            let near = self.neighbors(v);
            let middle = near.iter().map(|&v| self.at(v)).sum::<Vec3>() / near.len() as f32;
            let measure = count(self.around[v as usize].clone());
            let before = measure(self);
            for share in [1.0, 0.5] {
                let wanted = self.at(v).lerp(middle, share);
                let (at, normal) = self.placed(ground, v, wanted);
                if self.with_moved([v], at, &measure) < before {
                    self.positions[v as usize] = at;
                    self.places[v as usize].normal = normal;
                    return true;
                }
            }
        }
        for turn in 0..2 {
            let Some((keep, gone, at)) = self.closing(index, turn) else {
                continue;
            };
            let sides = [1, 3].map(|i| face[(turn + i) % 4]);
            if sides.iter().any(|&v| self.around[v as usize].len() < 3) {
                continue;
            }
            let measure = count(self.beside(index, keep, gone));
            if self.with_moved([keep, gone], at, &measure) <= measure(self) {
                self.close(index, keep, gone, at);
                return true;
            }
        }
        let own = corners(&face);
        own.iter().any(|&a| self.join_ends(a, after(&face, a)))
    }

    pub fn neighbors(&self, vertex: u32) -> Vec<u32> {
        let mut neighbors = Vec::with_capacity(8);
        for &f in &self.around[vertex as usize] {
            let face = &self.faces[f as usize];
            for v in [after(face, vertex), before(face, vertex)] {
                if !neighbors.contains(&v) {
                    neighbors.push(v);
                }
            }
        }
        neighbors
    }

    pub fn is_triangle(&self, index: u32) -> bool {
        let face = &self.faces[index as usize];
        face[0] != NONE && face[3] == NONE
    }

    /// Bring a triangle to the nearest other one and make one face of both. What got
    /// worse on the way is undone.
    pub fn gather(&mut self, start: u32) -> bool {
        // Faces reached, each with the edge to it from the face before.
        let mut reached: Vec<(u32, usize, (u32, u32))> = vec![(start, 0, (NONE, NONE))];
        let mut from = 0;
        let mut end = None;
        let mut depth = vec![0];
        while let Some(&(index, ..)) = reached.get(from) {
            if depth[from] >= REACH || reached.len() > 400 {
                break;
            }
            let face = self.faces[index as usize];
            for &a in corners(&face) {
                let b = after(&face, a);
                if self.lines.joined(a, b).is_some() {
                    continue;
                }
                let Some(next) = self.face_at(b, a) else {
                    continue;
                };
                if reached.iter().any(|(known, ..)| *known == next) {
                    continue;
                }
                reached.push((next, from, (a, b)));
                depth.push(depth[from] + 1);
                if self.is_triangle(next) {
                    end = Some(reached.len() - 1);
                    break;
                }
            }
            if end.is_some() {
                break;
            }
            from += 1;
        }
        let Some(mut at) = end else {
            return false;
        };
        let mut path = Vec::new();
        while at != 0 {
            path.push(reached[at].2);
            at = reached[at].1;
        }
        path.reverse();
        let mut journal: Vec<(u32, Face)> = Vec::new();
        let mut worse = 0.0;
        let mut done = true;
        for pair in path.windows(2) {
            let [(a, b), (c, d)] = [pair[0], pair[1]];
            let (Some(left), Some(right)) = (self.face_at(a, b), self.face_at(b, a)) else {
                done = false;
                break;
            };
            journal.extend([left, right].map(|f| (f, self.faces[f as usize])));
            match self.redivide(a, b, Some((c, d))) {
                Some(change) => worse += change,
                None => done = false,
            }
            if !done {
                break;
            }
        }
        if done && worse < 3.0 + path.len() as f32 {
            let (a, b) = path[path.len() - 1];
            if let (Some(left), Some(right)) = (self.face_at(a, b), self.face_at(b, a)) {
                journal.extend([left, right].map(|f| (f, self.faces[f as usize])));
                if self.join_triangles(a, b) {
                    return true;
                }
            }
        }
        for (index, old) in journal.into_iter().rev() {
            self.set(index, old);
        }
        false
    }

    /// Vertices with only good four-sided faces around them, all of whose corners are
    /// regular. No change makes such faces better.
    fn quiet(&self) -> Vec<bool> {
        let faces = self.faces.par_iter();
        let good = |face: &Face| {
            face[3] != NONE
                && face.iter().all(|&v| self.excess(v, 0) == 0.0)
                && self.cost(face) < 1.0
        };
        let good: Vec<bool> = faces.map(good).collect();
        let around = self.around.par_iter();
        around
            .map(|faces| faces.iter().all(|f| good[*f as usize]))
            .collect()
    }

    /// Change the connections where that makes the faces more regular. Returns how
    /// often that was possible. Only faces beside earlier changes are tested again.
    fn regularize(&mut self) -> usize {
        let count = self.positions.len();
        let quiet = self.quiet();
        // Small surfaces take no time.
        let tests_all = self.touched.is_empty() || self.faces.len() < 10_000;
        let near = std::mem::replace(&mut self.touched, vec![false; count]);
        let mut changes = 0;
        for v in 0..count as u32 {
            changes += usize::from(self.drop_vertex(v));
        }
        for index in 0..self.faces.len() as u32 {
            let own = self.faces[index as usize];
            let is_near = |v: &u32| near[*v as usize] || self.touched[*v as usize];
            let is_quiet = |v: &u32| quiet[*v as usize] && !self.touched[*v as usize];
            if own[0] == NONE
                || corners(&own).iter().all(is_quiet)
                || !tests_all && !corners(&own).iter().any(is_near)
            {
                continue;
            }
            if self.close_face(index) {
                changes += 1;
                continue;
            }
            let own = self.faces[index as usize];
            for &a in corners(&own) {
                let b = after(&own, a);
                if a < b && (self.join_triangles(a, b) || self.redivide(a, b, None).is_some()) {
                    changes += 1;
                    break;
                }
            }
        }
        for index in 0..self.faces.len() as u32 {
            if self.is_triangle(index) && self.gather(index) {
                changes += 1;
            }
        }
        changes
    }

    /// Alternate between better connections and better places for the vertices.
    pub fn improve(&mut self, ground: &Ground) {
        self.relax(ground, 4);
        for _ in 0..8 {
            if ground.cancel.is_cancelled() {
                return;
            }
            let changes = self.regularize();
            self.relax(ground, 3);
            if changes * 1000 < self.faces.len().max(1000) {
                break;
            }
        }
        self.touched = Vec::new();
        self.relax(ground, 12);
        self.mend(ground);
        self.relax(ground, 2);
    }

    /// Less than [`Self::improve`] in much less time.
    pub fn sketch(&mut self, ground: &Ground) {
        self.relax(ground, 2);
        self.regularize();
        self.relax(ground, 3);
        self.mend(ground);
    }

    /// Move vertices along the surface and along their lines so that every face comes
    /// close to a square of the wanted size.
    pub fn relax(&mut self, ground: &Ground, rounds: usize) {
        for _ in 0..rounds {
            let targets: Vec<[Vec3; 4]> = self
                .faces
                .par_iter()
                .map(|face| self.square(face))
                .collect();
            let moved: Vec<(Vec3, Vec3)> = (0..self.positions.len())
                .into_par_iter()
                .map(|v| self.settled(ground, v as u32, &targets))
                .collect();
            let broken = self.broken();
            let mut old: Vec<(Vec3, Vec3)> = Vec::with_capacity(moved.len());
            for (v, (position, normal)) in moved.into_iter().enumerate() {
                old.push((self.positions[v], self.places[v].normal));
                self.positions[v] = position;
                self.places[v].normal = normal;
            }
            self.take_back(&broken, &old);
        }
    }

    /// Return the vertices of faces to their old places if those faces were not
    /// `broken` there but are now.
    fn take_back(&mut self, broken: &[u32], old: &[(Vec3, Vec3)]) {
        loop {
            let mut changed = false;
            for index in self.broken() {
                if broken.binary_search(&index).is_ok() {
                    continue;
                }
                let face = self.faces[index as usize];
                for &v in corners(&face) {
                    let v = v as usize;
                    let own = (self.positions[v], self.places[v].normal);
                    changed |= own != old[v];
                    (self.positions[v], self.places[v].normal) = old[v];
                }
            }
            // Every round returns a vertex, so this comes to an end.
            if !changed {
                return;
            }
        }
    }

    /// The corners of the square, or even triangle, nearest to a face.
    fn square(&self, face: &Face) -> [Vec3; 4] {
        if face[0] == NONE {
            return [Vec3::ZERO; 4];
        }
        let own = corners(face);
        let normal = self.normal_of(own);
        let size = own
            .iter()
            .map(|&v| self.places[v as usize].size)
            .sum::<f32>()
            / own.len() as f32;
        let center = own.iter().map(|&v| self.at(v)).sum::<Vec3>() / own.len() as f32;
        let turn = std::f32::consts::TAU / own.len() as f32;
        // The mean direction to the first corner, by turning all corners back to it.
        let mut first = Vec3::ZERO;
        for (i, &v) in own.iter().enumerate() {
            let arm = self.at(v) - center;
            let arm = arm - normal * arm.dot(normal);
            let (sin, cos) = (-turn * i as f32).sin_cos();
            first += arm * cos + normal.cross(arm) * sin;
        }
        let mean = first.length() / own.len() as f32;
        let radius = size * if own.len() == 4 { 0.707 } else { 0.577 };
        let first = first.normalize_or_zero() * (mean * 0.5 + radius * 0.5);
        let mut result = [center; 4];
        for (i, at) in result.iter_mut().enumerate().take(own.len()) {
            let (sin, cos) = (turn * i as f32).sin_cos();
            *at += first * cos + normal.cross(first) * sin;
        }
        result
    }

    fn settled(&self, ground: &Ground, vertex: u32, targets: &[[Vec3; 4]]) -> (Vec3, Vec3) {
        let v = vertex as usize;
        if self.around[v].is_empty() || self.still.get(v) == Some(&true) {
            return (self.positions[v], self.places[v].normal);
        }
        let mut sum = Vec3::ZERO;
        for &f in &self.around[v] {
            let own = corners(&self.faces[f as usize]);
            let at = own.iter().position(|c| *c == vertex).expect("a corner");
            sum += targets[f as usize][at];
        }
        let mean = sum / self.around[v].len() as f32;
        self.placed(ground, vertex, self.at(vertex).lerp(mean, 0.8))
    }

    /// Where a vertex comes to lie on the surface or on its line if it is wanted at a
    /// place, and its normal there.
    fn placed(&self, ground: &Ground, vertex: u32, wanted: Vec3) -> (Vec3, Vec3) {
        let v = vertex as usize;
        let (old, normal) = (self.positions[v], self.places[v].normal);
        if self.lines.is_corner(vertex) {
            return (old, normal);
        }
        if let Some((_, kind)) = self.lines.around(vertex).first() {
            // Another line of the kind may be nearer than its own.
            let size = self.places[v].size;
            let reach = 2.0 * wanted.distance(old) + 0.1 * size;
            let at = ground.on_line(wanted, *kind, 2.0 * size);
            let at = at.filter(|at| at.distance(old) < reach);
            return (at.unwrap_or(old), normal);
        }
        let reach = 2.0 * self.places[v].size;
        let found = ground.source.facing_near(wanted, old, normal, reach);
        let found = found.map(|found| (found.point, ground.source.normal(found.triangle)));
        match found {
            // Never onto the other side of something thin.
            Some((point, own)) if own.dot(normal) > 0.0 => {
                // Follow the surface, not the roughness of single triangles.
                (point, normal.lerp(own, 0.3).normalize_or(normal))
            }
            _ => (old, normal),
        }
    }
}

/// The four corners around the edge between two triangles, starting at the edge's
/// origin.
pub(super) fn quad_at(mesh: &TriMesh, edge: u32, twin: u32) -> Face {
    let apex = |edge| mesh.origin(crate::trimesh::prev(edge));
    [mesh.origin(edge), apex(twin), mesh.dest(edge), apex(edge)]
}

/// How far the sides of a face are from the directions of the field.
fn astray(quad: &Face, at: &[Vec3; 4], directions: &[Vec3], places: &[Place]) -> f32 {
    let mut sum = 0.0;
    for i in 0..4 {
        let v = quad[i] as usize;
        if places[v].undirected {
            continue;
        }
        let side = (at[(i + 1) % 4] - at[i]).normalize_or_zero();
        let along = side.dot(directions[v]);
        // Zero along both directions of the cross and one between them.
        sum += 4.0 * along * along * (1.0 - along * along);
    }
    sum * 0.5
}
