//! Local changes of the triangulation: split, flip and collapse an edge.

use super::{NO_DIAGONAL, NONE, TriMesh, VertexFlags, area_normal, next, prev};
use glam::{Vec2, Vec3};

/// What to do with an edge that is too short.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CollapseCheck {
    /// Merge its ends at this position.
    Safe(Vec3),
    /// Merging would join faces that must stay apart; flipping improves the
    /// triangulation instead.
    Flip,
    Rejected,
}

impl TriMesh {
    fn link(&mut self, edge: u32, twin: u32) {
        self.set_twin(edge, twin);
        if twin != NONE {
            self.set_twin(twin, edge);
        }
    }

    /// Edge numbers of the triangle of `edge`, starting there, with the vertices
    /// they leave.
    fn around(&self, edge: u32) -> ([u32; 3], [u32; 3]) {
        let edges = [edge, next(edge), prev(edge)];
        (edges, edges.map(|e| self.origin(e)))
    }

    /// Insert a vertex into an edge and divide the triangles on both sides.
    ///
    /// Returns the vertex, or `None` if both sides are the same two triangles back
    /// to back. The vertex interpolates mask, layer and texture coordinates.
    pub fn split_edge(&mut self, edge: u32, position: Vec3, normal: Vec3) -> Option<u32> {
        let ([_, bc, _], [a, b, c]) = self.around(edge);
        let twin = self.twin(edge);
        if twin.is_some_and(|twin| self.origin(prev(twin)) == c) {
            return None;
        }
        let m = self.positions.len() as u32;
        self.positions.push(position);
        self.normals.push(normal);
        self.flags.push(VertexFlags::default());
        for values in [&mut self.mask, &mut self.layer] {
            if !values.is_empty() {
                values.push((values[a as usize] + values[b as usize]) * 0.5);
            }
        }
        // The edge m -> c after this side is divided.
        self.outgoing.push(bc);
        let near = self.divide(edge, m, [a, b, c]);
        if let Some(twin) = twin {
            let (_, corners) = self.around(twin);
            // Here the first corner becomes the new vertex.
            let far = self.divide_twin(twin, m, corners);
            self.link(near, far);
        }
        Some(m)
    }

    /// Turn (a, b, c) at `ab` into (a, m, c) and a new (m, b, c), whose first edge
    /// m -> b is returned unpaired.
    fn divide(&mut self, ab: u32, m: u32, [_, b, c]: [u32; 3]) -> u32 {
        let (bc, ca) = (next(ab), prev(ab));
        let uvs = [self.uv(ab), self.uv(bc), self.uv(ca)];
        let mid = middle(uvs[0], uvs[1]);
        let new = self.triangles.len() as u32 * 3;
        self.triangles.push([m, b, c]);
        self.twins.push([NONE; 3]);
        self.divide_face(ab / 3);
        if let [_, Some(b), Some(c)] = uvs {
            self.uvs.push([mid.unwrap_or(b), b, c]);
        }
        self.triangles[bc as usize / 3][bc as usize % 3] = m;
        self.set_uv(bc, mid);
        let outer = self.twin(bc).unwrap_or(NONE);
        self.link(new + 1, outer);
        self.link(bc, new + 2);
        if self.outgoing[b as usize] == bc {
            self.outgoing[b as usize] = new + 1;
        }
        new
    }

    /// Turn (b, a, d) at `ba` into (m, a, d) and a new (b, m, d), whose first edge
    /// b -> m is returned unpaired.
    fn divide_twin(&mut self, ba: u32, m: u32, [b, _, d]: [u32; 3]) -> u32 {
        let (ad, db) = (next(ba), prev(ba));
        let uvs = [self.uv(ba), self.uv(ad), self.uv(db)];
        let mid = middle(uvs[0], uvs[1]);
        let new = self.triangles.len() as u32 * 3;
        self.triangles.push([b, m, d]);
        self.twins.push([NONE; 3]);
        self.divide_face(ba / 3);
        if let [Some(b), _, Some(d)] = uvs {
            self.uvs.push([b, mid.unwrap_or(b), d]);
        }
        self.triangles[ba as usize / 3][ba as usize % 3] = m;
        self.set_uv(ba, mid);
        let outer = self.twin(db).unwrap_or(NONE);
        self.link(new + 2, outer);
        self.link(db, new + 1);
        if self.outgoing[b as usize] == ba {
            self.outgoing[b as usize] = new;
        }
        new
    }

    /// Both parts of a divided triangle are plain triangles.
    fn divide_face(&mut self, face: u32) {
        self.dissolve(face);
        if !self.diagonals.is_empty() {
            self.diagonals.push(NO_DIAGONAL);
        }
    }

    /// Replace the edge between two triangles by the other diagonal, if that keeps
    /// their orientation and texture and does not duplicate an edge.
    pub fn flip_edge(&mut self, edge: u32) -> bool {
        let Some(twin) = self.twin(edge) else {
            return false;
        };
        let ([ab, bc, ca], [a, b, c]) = self.around(edge);
        let ([_, ad, db], [_, _, d]) = self.around(twin);
        if c == d
            // The other diagonal could already exist in another chunk.
            || self.is_seam(c) && self.is_seam(d)
            || self.find_edge(c, d).is_some()
            || self.find_edge(d, c).is_some()
            || self.is_uv_seam_edge(edge)
        {
            return false;
        }
        let [pa, pb, pc, pd] = [a, b, c, d].map(|v| self.positions[v as usize]);
        let before = [area_normal([pa, pb, pc]), area_normal([pb, pa, pd])];
        let after = [area_normal([pa, pd, pc]), area_normal([pb, pc, pd])];
        if before
            .into_iter()
            .zip(after)
            .any(|(old, new)| !old.is_finite() || !new.is_finite() || old.dot(new) <= 0.0)
        {
            return false;
        }
        let outer = [ad, ca, bc, db].map(|e| self.twin(e).unwrap_or(NONE));
        let (first, second) = (ab / 3, twin / 3);
        if !self.uvs.is_empty() {
            let [ua, ub, uc, ud] = [ab, bc, ca, db].map(|e| self.uv(e).unwrap_or(Vec2::ZERO));
            self.uvs[first as usize] = [ua, ud, uc];
            self.uvs[second as usize] = [ub, uc, ud];
        }
        self.triangles[first as usize] = [a, d, c];
        self.triangles[second as usize] = [b, c, d];
        self.dissolve(first);
        self.dissolve(second);
        let (first, second) = (first * 3, second * 3);
        self.link(first, outer[0]);
        self.link(first + 2, outer[1]);
        self.link(second, outer[2]);
        self.link(second + 2, outer[3]);
        self.link(first + 1, second + 1);
        for (vertex, edge) in [(a, first), (d, first + 1), (c, first + 2), (b, second)] {
            self.outgoing[vertex as usize] = edge;
        }
        true
    }

    /// Whether an edge can be merged into one vertex without joining separate
    /// parts, folding a face or moving a border or texture seam.
    pub fn check_collapse(&self, edge: u32) -> CollapseCheck {
        let (a, b) = (self.origin(edge), self.dest(edge));
        if [a, b]
            .iter()
            .any(|&v| self.is_seam(v) || self.is_open(v) || self.is_uv_seam_vertex(v))
        {
            return CollapseCheck::Rejected;
        }
        let around = [self.neighbors(a), self.neighbors(b)];
        let common: Vec<_> = around[0].iter().filter(|v| around[1].contains(v)).collect();
        if common.len() >= 3 {
            return CollapseCheck::Flip;
        }
        // Vertices of a closed surface may merge if they share exactly the two
        // vertices opposite their edge. A tetrahedron would lose its inside.
        if common.len() != 2 || around.iter().all(|ring| ring.len() == 3) {
            return CollapseCheck::Rejected;
        }
        let position = self.collapse_position(a, b, &around);
        match self.would_fold(a, b, position) {
            true => CollapseCheck::Rejected,
            false => CollapseCheck::Safe(position),
        }
    }

    /// The middle of an edge, moved within the surface toward the vertices around
    /// it so the triangles stay even.
    fn collapse_position(&self, a: u32, b: u32, around: &[Vec<u32>; 2]) -> Vec3 {
        const BLEND: f32 = 0.3;
        let at = |v: u32| self.positions[v as usize];
        let middle = at(a) * 0.5 + at(b) * 0.5;
        let normal = self.normals[a as usize] + self.normals[b as usize];
        let Some(normal) = normal.try_normalize() else {
            return middle;
        };
        let ring = around[0]
            .iter()
            .chain(around[1].iter().filter(|v| !around[0].contains(v)))
            .filter(|&&v| v != a && v != b);
        let (sum, count) = ring.fold((Vec3::ZERO, 0.0), |(sum, n), &v| (sum + at(v), n + 1.0));
        if count == 0.0 {
            return middle;
        }
        let offset = (sum / count - middle) * BLEND;
        middle + offset - normal * offset.dot(normal)
    }

    /// Whether merging two vertices at `position` turns a remaining face over.
    pub fn would_fold(&self, a: u32, b: u32, position: Vec3) -> bool {
        if !position.is_finite() {
            return true;
        }
        let mut folds = false;
        for vertex in [a, b] {
            self.for_each_outgoing(vertex, |edge| {
                let corners = self.triangles[edge as usize / 3];
                if corners.contains(&a) && corners.contains(&b) {
                    return; // This face disappears.
                }
                let old = corners.map(|v| self.positions[v as usize]);
                let mut new = old;
                for (corner, position_of) in corners.iter().zip(&mut new) {
                    if *corner == vertex {
                        *position_of = position;
                    }
                }
                let (old, new) = (area_normal(old), area_normal(new));
                folds |= !old.is_finite() || !new.is_finite() || old.dot(new) <= 0.0;
            });
        }
        folds
    }

    /// Merge the end of an edge into its origin at `position`. The edge must have
    /// passed [`Self::check_collapse`].
    ///
    /// The merged vertex and the two faces stay in storage as holes, so all other
    /// numbers remain valid until [`Self::remove_dead`].
    pub fn collapse_edge(&mut self, edge: u32, position: Vec3) {
        let twin = self.twin(edge).expect("checked closed fan");
        let ([ab, bc, ca], [a, b, c]) = self.around(edge);
        let ([_, ad, db], [_, _, d]) = self.around(twin);
        let uv = middle(self.uv(ab), self.uv(bc));
        let mut moved = Vec::with_capacity(16);
        self.for_each_outgoing(b, |edge| moved.push(edge));
        self.for_each_outgoing(a, |edge| moved.push(edge));
        for &edge in &moved {
            self.triangles[edge as usize / 3][edge as usize % 3] = a;
            self.set_uv(edge, uv);
        }
        let outer = [bc, ca, ad, db].map(|e| self.twin(e).expect("checked closed fan"));
        self.link(outer[0], outer[1]);
        self.link(outer[2], outer[3]);
        self.outgoing[a as usize] = outer[1];
        self.outgoing[c as usize] = outer[0];
        self.outgoing[d as usize] = outer[2];
        self.outgoing[b as usize] = NONE;
        for face in [edge / 3, twin / 3] {
            self.triangles[face as usize] = [NONE; 3];
            self.twins[face as usize] = [NONE; 3];
        }
        let (a, b) = (a as usize, b as usize);
        self.positions[a] = position;
        self.normals[a] = (self.normals[a] + self.normals[b])
            .try_normalize()
            .unwrap_or(self.normals[a]);
        for values in [&mut self.mask, &mut self.layer] {
            if !values.is_empty() {
                values[a] = (values[a] + values[b]) * 0.5;
            }
        }
    }

    /// Remove the vertices and faces left as holes by collapses, moving the last
    /// ones into their places. Returns the new number of every vertex, or [`NONE`].
    pub fn remove_dead(&mut self) -> Vec<u32> {
        let counts = [self.positions.len(), self.triangles.len()];
        let mut vertex_at: Vec<u32> = (0..self.positions.len() as u32).collect();
        for hole in (0..self.positions.len()).rev() {
            if self.outgoing[hole] != NONE {
                continue;
            }
            vertex_at.swap_remove(hole);
            self.positions.swap_remove(hole);
            self.normals.swap_remove(hole);
            self.flags.swap_remove(hole);
            self.outgoing.swap_remove(hole);
            for values in [&mut self.mask, &mut self.layer] {
                if !values.is_empty() {
                    values.swap_remove(hole);
                }
            }
        }
        let mut face_at: Vec<u32> = (0..self.triangles.len() as u32).collect();
        for hole in (0..self.triangles.len()).rev() {
            if self.triangles[hole][0] != NONE {
                continue;
            }
            face_at.swap_remove(hole);
            self.triangles.swap_remove(hole);
            self.twins.swap_remove(hole);
            if !self.uvs.is_empty() {
                self.uvs.swap_remove(hole);
            }
            if !self.diagonals.is_empty() {
                self.diagonals.swap_remove(hole);
            }
        }
        let invert = |at: &[u32], count: usize| {
            let mut place = vec![NONE; count];
            for (new, &old) in at.iter().enumerate() {
                place[old as usize] = new as u32;
            }
            place
        };
        let vertices = invert(&vertex_at, counts[0]);
        let faces = invert(&face_at, counts[1]);
        let edge = |edge: &mut u32| {
            if *edge != NONE {
                *edge = faces[*edge as usize / 3] * 3 + *edge % 3;
            }
        };
        self.twins.as_flattened_mut().iter_mut().for_each(edge);
        self.outgoing.iter_mut().for_each(edge);
        for vertex in self.triangles.as_flattened_mut() {
            *vertex = vertices[*vertex as usize];
        }
        vertices
    }
}

fn middle(a: Option<Vec2>, b: Option<Vec2>) -> Option<Vec2> {
    Some((a? + b?) * 0.5)
}
