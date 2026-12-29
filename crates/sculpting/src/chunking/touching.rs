//! Parting a surface where it touches itself.
//!
//! Scans and surfaces drawn around a volume often have edges with four faces: two
//! sheets, or two parts of a body, that touch along them. Others touch at single points.
//! Sculpting needs edges with at most two faces, and one fan of faces around a vertex.
//! Here the sheets get vertices of their own at such places. They stay where they are, so
//! the shape does not change.

use super::SurfaceMesh;
use crate::trimesh::next;
use glam::Vec3;
use rayon::prelude::*;
use std::collections::{BTreeMap, BTreeSet};

/// How often edges are divided whose faces are still connected at both ends. A face can
/// have three such edges, and only one is divided at a time.
const MOST_ROUNDS: usize = 8;

/// A side of a triangle, by its vertices in ascending order. Sides are numbered as
/// `face * 3 + corner` and lead from their corner to the next.
type Side = ([u32; 2], u32);

impl SurfaceMesh {
    /// Give sheets that touch along an edge or at a point vertices of their own.
    ///
    /// Faces around such an edge stay together in pairs that have the inside of the body
    /// between them. A face without a partner gets a border. Two faces that disagree
    /// about their front side are left as they are.
    pub(super) fn part_touching_sheets(&mut self) {
        for _ in 0..MOST_ROUNDS {
            let sides = self.sorted_sides();
            let crowded: BTreeMap<[u32; 2], Vec<[u32; 2]>> = sides
                .par_chunk_by(|a, b| a.0 == b.0)
                .filter(|sides| sides.len() > 2)
                .map(|sides| (sides[0].0, self.pairs(sides)))
                .collect();
            self.part_vertices(&sides, &crowded);
            if !self.divide_connected(&crowded) {
                return;
            }
        }
    }

    fn corner(&self, side: u32) -> u32 {
        self.triangles[side as usize / 3][side as usize % 3]
    }

    fn sorted_sides(&self) -> Vec<Side> {
        let mut sides: Vec<Side> = (0..self.triangles.len() as u32 * 3)
            .into_par_iter()
            .map(|side| {
                let ends = [self.corner(side), self.corner(next(side))];
                ([ends[0].min(ends[1]), ends[0].max(ends[1])], side)
            })
            .collect();
        sides.par_sort_unstable();
        sides
    }

    /// The sides of one edge that belong together.
    fn pairs(&self, sides: &[Side]) -> Vec<[u32; 2]> {
        let [from, to] = sides[0].0;
        let start = self.positions[from as usize];
        let axis = (self.positions[to as usize] - start).normalize_or_zero();
        let across = axis.any_orthonormal_vector();
        let up = axis.cross(across);
        let mut around: Vec<(f32, u32, bool)> = sides
            .iter()
            .map(|&(_, side)| {
                let far = self.positions[self.corner(next(next(side))) as usize] - start;
                let angle = far.dot(up).atan2(far.dot(across));
                (angle, side, self.corner(side) == from)
            })
            .collect();
        around.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        // Seen along the edge, a face that runs against it has the inside after it, and
        // one that runs with it has the inside before it.
        let following = around.iter().cycle().skip(1);
        around
            .iter()
            .zip(following)
            .filter(|((.., with), (.., next_with))| !with && *next_with)
            .map(|((_, a, _), (_, b, _))| [*a, *b])
            .collect()
    }

    /// Give every fan of faces around a vertex a vertex of its own.
    fn part_vertices(&mut self, sides: &[Side], crowded: &BTreeMap<[u32; 2], Vec<[u32; 2]>>) {
        let mut fans: Vec<u32> = (0..self.triangles.len() as u32 * 3).collect();
        let mut join = |a: u32, b: u32| {
            let (a, b) = (root(&mut fans, a), root(&mut fans, b));
            fans[a.max(b) as usize] = a.min(b);
        };
        for sides in sides.chunk_by(|a, b| a.0 == b.0) {
            match *sides {
                [(_, a), (_, b)] if self.corner(a) == self.corner(b) => {
                    join(a, b);
                    join(next(a), next(b));
                }
                // Two sides that belong together run in opposite directions.
                [(_, a), (_, b)] => {
                    join(a, next(b));
                    join(next(a), b);
                }
                [_] => {}
                _ => {
                    for &[a, b] in crowded.get(&sides[0].0).into_iter().flatten() {
                        join(a, next(b));
                        join(next(a), b);
                    }
                }
            }
        }
        // The first corner of a fan is its root, so its vertex is known before the others.
        let mut used = vec![false; self.positions.len()];
        for corner in 0..fans.len() as u32 {
            let first = root(&mut fans, corner);
            let vertex = if first != corner {
                self.corner(first)
            } else {
                let vertex = self.corner(corner);
                match std::mem::replace(&mut used[vertex as usize], true) {
                    true => self.copy_vertex(vertex),
                    false => vertex,
                }
            };
            self.triangles[corner as usize / 3][corner as usize % 3] = vertex;
        }
    }

    /// Divide edges that still have several pairs of faces, because the sheets are
    /// connected at both of their ends. The first pair keeps the edge, every other one
    /// gets a vertex in the middle of it. Returns whether there were such edges.
    fn divide_connected(&mut self, crowded: &BTreeMap<[u32; 2], Vec<[u32; 2]>>) -> bool {
        let mut taken = BTreeSet::new();
        let mut touched = BTreeSet::new();
        let mut any = false;
        for pair in crowded.values().flatten() {
            let ends = [self.corner(pair[0]), self.corner(next(pair[0]))];
            let key = [ends[0].min(ends[1]), ends[0].max(ends[1])];
            if taken.insert(key) {
                continue;
            }
            any = true;
            let faces = pair.map(|side| side / 3);
            if faces.iter().any(|face| touched.contains(face)) {
                continue;
            }
            touched.extend(faces);
            let middle = self.copy_vertex(ends[0]);
            let [a, b] = ends.map(|v| v as usize);
            let normal = (self.normals[a] + self.normals[b]).try_normalize();
            self.positions[middle as usize] = (self.positions[a] + self.positions[b]) / 2.0;
            self.normals[middle as usize] = normal.unwrap_or(self.normals[a]);
            if !self.mask.is_empty() {
                self.mask[middle as usize] = (self.mask[a] + self.mask[b]) / 2.0;
            }
            pair.iter().for_each(|side| self.divide_face(*side, middle));
        }
        any
    }

    /// Divide a face from the middle of one of its sides to the corner across.
    fn divide_face(&mut self, side: u32, middle: u32) {
        let (face, corner) = (side as usize / 3, side as usize % 3);
        let end = (corner + 1) % 3;
        let mut second = self.triangles[face];
        second[corner] = middle;
        self.triangles[face][end] = middle;
        self.triangles.push(second);
        if !self.uvs.is_empty() {
            let mut second = self.uvs[face];
            second[corner] = (second[corner] + second[end]) / 2.0;
            self.uvs[face][end] = second[corner];
            self.uvs.push(second);
        }
    }

    fn copy_vertex(&mut self, vertex: u32) -> u32 {
        let vertex = vertex as usize;
        let copy = |values: &mut Vec<Vec3>| values.push(values[vertex]);
        copy(&mut self.positions);
        copy(&mut self.normals);
        if !self.hard.is_empty() {
            self.hard.push(self.hard[vertex]);
        }
        if !self.mask.is_empty() {
            self.mask.push(self.mask[vertex]);
        }
        self.positions.len() as u32 - 1
    }
}

/// The first member of a group, shortening the way to it.
fn root(parents: &mut [u32], mut of: u32) -> u32 {
    while parents[of as usize] != of {
        parents[of as usize] = parents[parents[of as usize] as usize];
        of = parents[of as usize];
    }
    of
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chunking::ChunkedMesh;
    use bevy::prelude::{Cuboid, Mesh};

    /// Cubes of size 1 with their lowest corners at the given places, joined.
    fn cubes(places: &[[f32; 3]]) -> Mesh {
        let cubes = places
            .iter()
            .map(|place| Mesh::from(Cuboid::new(1.0, 1.0, 1.0)).translated_by(Vec3::from(*place)));
        cubes
            .reduce(|mut all, cube| {
                all.merge(&cube).unwrap();
                all
            })
            .unwrap()
    }

    /// The surface without any borders, and its volume.
    fn parted(mesh: &Mesh) -> (SurfaceMesh, f32) {
        let mut surface = SurfaceMesh::from_bevy_mesh(mesh, true).unwrap();
        surface.part_touching_sheets();
        let sides = surface.sorted_sides();
        for sides in sides.chunk_by(|a, b| a.0 == b.0) {
            let [(_, a), (_, b)] = *sides else {
                panic!("an edge has {} faces", sides.len());
            };
            assert_ne!(surface.corner(a), surface.corner(b));
        }
        let volume = surface.triangles.iter().map(|corners| {
            let [a, b, c] = corners.map(|v| surface.positions[v as usize]);
            a.dot(b.cross(c)) / 6.0
        });
        let volume = volume.sum();
        (surface, volume)
    }

    #[test]
    fn bodies_that_touch_along_an_edge_or_at_a_point_are_parted() {
        for second in [[1.0, 1.0, 0.0], [1.0, 1.0, 1.0]] {
            let mesh = cubes(&[[0.0; 3], second]);
            let (surface, volume) = parted(&mesh);
            let used: BTreeSet<_> = surface.triangles.as_flattened().iter().collect();
            assert_eq!(used.len(), 16);
            assert!((volume - 2.0).abs() < 1e-5);
            let mesh = ChunkedMesh::from_bevy_mesh(&mesh).unwrap();
            assert_eq!(
                (mesh.total_vertex_count(), mesh.total_face_count()),
                (16, 24)
            );
        }
    }

    #[test]
    fn an_edge_between_connected_sheets_is_divided() {
        // A ring of cubes in which the first and the last touch along one edge, whose two
        // ends lie on cubes that connect both.
        let ring = [
            [0.0, 0.0, 0.0],
            [1.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
            [1.0, 0.0, 1.0],
            [1.0, 1.0, 1.0],
            [0.0, 0.0, -1.0],
            [1.0, 0.0, -1.0],
            [1.0, 1.0, -1.0],
        ];
        // Faces between two cubes would be inside: keep those that occur once.
        let whole = cubes(&ring);
        let mut surface = SurfaceMesh::from_bevy_mesh(&whole, true).unwrap();
        let center = |t: &[u32; 3]| {
            let [a, b, c] = t.map(|v| surface.positions[v as usize]);
            let normal = (b - a).cross(c - a).abs();
            // The middle of the square is on its longest side, whichever diagonal it has.
            let sides = [(a, b), (b, c), (c, a)];
            let longest = sides
                .into_iter()
                .max_by(|x, y| x.0.distance(x.1).total_cmp(&y.0.distance(y.1)));
            let (a, b) = longest.unwrap();
            ((a + b) * 2.0 + normal * 100.0)
                .round()
                .as_ivec3()
                .to_array()
        };
        let mut count = BTreeMap::new();
        for t in &surface.triangles {
            *count.entry(center(t)).or_insert(0) += 1;
        }
        let kept: Vec<_> = (surface.triangles.iter().zip(&surface.uvs))
            .filter(|(t, _)| count[&center(t)] == 2)
            .map(|(t, uvs)| (*t, *uvs))
            .collect();
        (surface.triangles, surface.uvs) = kept.into_iter().unzip();
        let before = surface.triangles.len();
        surface.part_touching_sheets();
        assert!(surface.triangles.len() > before);
        assert_eq!(surface.triangles.len(), surface.uvs.len());
        let sides = surface.sorted_sides();
        assert!(
            sides
                .chunk_by(|a, b| a.0 == b.0)
                .all(|sides| sides.len() == 2)
        );
        let mesh = surface.into_chunks(crate::ChunkConfig::default()).unwrap();
        crate::validate_sculpt_surface(&mesh).unwrap();
    }
}
