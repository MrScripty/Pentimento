//! The displaced surface as one ordinary mesh, for programs that know no painted height.
//!
//! On screen the normal map gives all of the shading. Elsewhere the triangles are lit by
//! their own normals, so the slopes that they show have to leave the map.

use super::ShownSurface;
use super::finer::in_part;
use crate::relief::{Rectangle, Relief, tangents};
use crate::weld::weld;
use glam::{Mat3, Vec3};

/// Vertices at one place belong to one smooth surface if their normals are this close.
/// The two sides of a texture seam often differ in the last bits.
const SMOOTH: f32 = 1.0e-3;
/// Bytes that joining takes for each vertex of a piece, with its search for copies.
const PER_VERTEX: u64 = 200;

/// All pieces joined, with normals and tangents of the surface that they show.
pub struct Whole {
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub tangents: Vec<[f32; 4]>,
    pub uvs: Vec<[f32; 2]>,
    pub uv1: Vec<[f32; 2]>,
    pub colors: Vec<[f32; 4]>,
    pub indices: Vec<u32>,
    /// Where the vertices of each piece begin in `numbers`.
    starts: Vec<usize>,
    /// The joined vertex for each vertex of the pieces.
    numbers: Vec<u32>,
}

/// Which way the triangles around a vertex face, before and after they moved.
#[derive(Clone, Copy, Default)]
struct Facing {
    rest: Vec3,
    moved: Vec3,
}

impl Facing {
    fn add(&mut self, rest: Vec3, moved: Vec3) {
        self.rest += rest;
        self.moved += moved;
    }
    /// The normal of before, turned as much as the triangles were. Where nothing moved
    /// it stays, also where it is smoother than the triangles are.
    fn turn(&self, normal: Vec3) -> Vec3 {
        let ways = (self.rest.try_normalize(), self.moved.try_normalize());
        match ways {
            (Some(rest), Some(moved)) => (normal + moved - rest).normalize_or(moved),
            _ => normal,
        }
    }
}

/// The normal of a triangle for each corner, by the angle there.
fn corner_normals(p: [Vec3; 3]) -> [Vec3; 3] {
    let normal = (p[1] - p[0]).cross(p[2] - p[0]).normalize_or_zero();
    [0, 1, 2].map(|i| {
        let a = (p[(i + 1) % 3] - p[i]).normalize_or_zero();
        let b = (p[(i + 2) % 3] - p[i]).normalize_or_zero();
        normal * a.dot(b).clamp(-1.0, 1.0).acos()
    })
}

/// The axes that a normal map is read in.
pub(super) fn frame(normals: [Vec3; 3], tangents: [[f32; 4]; 3], w: Vec3) -> Mat3 {
    let mix = |v: [Vec3; 3]| v[0] * w.x + v[1] * w.y + v[2] * w.z;
    let (up, along) = (
        mix(normals),
        mix(tangents.map(|t| Vec3::new(t[0], t[1], t[2]))),
    );
    Mat3::from_cols(along, up.cross(along) * tangents[0][3], up)
}

impl ShownSurface {
    /// Memory that [`Self::whole`] needs, roughly, with what it returns.
    pub fn whole_bytes(&self) -> u64 {
        let vertices: usize = self.pieces().iter().map(|p| p.positions.len()).sum();
        let mut per_vertex = PER_VERTEX;
        if let Some(first) = self.pieces().first() {
            if !first.colors.is_empty() {
                per_vertex += 32;
            }
            if !first.uv1.is_empty() {
                per_vertex += 16;
            }
        }
        vertices as u64 * per_vertex + self.face_count() as u64 * 12
    }

    /// Join the pieces. Triangles stay in the order of the pieces.
    pub fn whole(&self) -> Whole {
        let mut starts = Vec::with_capacity(self.pieces().len());
        let (mut rest, mut moved) = (Vec::new(), Vec::new());
        let (mut normals, mut uvs, mut sides) = (Vec::new(), Vec::new(), Vec::new());
        let (mut colors, mut uv1) = (Vec::new(), Vec::new());
        for piece in self.pieces() {
            starts.push(rest.len());
            rest.extend(piece.rest.iter().map(|p| p.to_array()));
            moved.extend_from_slice(&piece.positions);
            normals.extend_from_slice(&piece.normals);
            uvs.extend(piece.uvs.iter().map(|uv| uv.to_array()));
            colors.extend_from_slice(&piece.colors);
            uv1.extend(piece.uv1.iter().map(|v| v.to_array()));
            sides.extend(piece.tangents.iter().map(|t| t[3]));
        }
        let (_, places) = weld(&rest);
        let mut order: Vec<u32> = (0..rest.len() as u32).collect();
        order.sort_unstable_by_key(|v| (places[*v as usize], *v));

        // Copies that look the same become one vertex. `first` is one of them, and
        // `smooth` the surface that it shares its normal with.
        let mut numbers = vec![0; rest.len()];
        let (mut first, mut smooth) = (Vec::new(), Vec::<u32>::new());
        let mut surfaces = 0;
        let look = |v: usize| {
            let bits = |v: f32| v.to_bits();
            (
                normals[v].to_array().map(bits),
                uvs[v].map(bits),
                bits(sides[v]),
                colors.get(v).map(|c| c.map(bits)),
                uv1.get(v).map(|uv| uv.map(bits)),
            )
        };
        for copies in order.chunk_by(|a, b| places[*a as usize] == places[*b as usize]) {
            let here = first.len();
            for vertex in copies.iter().map(|v| *v as usize) {
                let same = (here..first.len()).find(|n| look(first[*n]) == look(vertex));
                numbers[vertex] = same.unwrap_or_else(|| {
                    let near = |n: &usize| normals[first[*n]].distance(normals[vertex]) < SMOOTH;
                    let joined = (here..first.len()).find(near).map(|n| smooth[n]);
                    smooth.push(joined.unwrap_or_else(|| {
                        surfaces += 1;
                        surfaces - 1
                    }));
                    first.push(vertex);
                    first.len() - 1
                }) as u32;
            }
        }

        let mut facing = vec![Facing::default(); surfaces as usize];
        let mut indices = Vec::with_capacity(self.face_count() * 3);
        for (piece, start) in self.pieces().iter().zip(&starts) {
            for corners in piece.indices.as_chunks::<3>().0 {
                let corners = corners.map(|v| start + usize::from(v));
                let before = corner_normals(corners.map(|v| rest[v].into()));
                let after = corner_normals(corners.map(|v| moved[v]));
                for (corner, vertex) in corners.into_iter().enumerate() {
                    let number = numbers[vertex];
                    let surface = smooth[number as usize] as usize;
                    facing[surface].add(before[corner], after[corner]);
                    indices.push(number);
                }
            }
        }
        let turned = |(vertex, surface): (&usize, &u32)| {
            let normal = normals[*vertex].normalize_or_zero();
            facing[*surface as usize].turn(normal).to_array()
        };
        let normals: Vec<_> = first.iter().zip(&smooth).map(turned).collect();
        let positions: Vec<_> = first.iter().map(|v| moved[*v].to_array()).collect();
        let uvs: Vec<_> = first.iter().map(|v| uvs[*v]).collect();
        let colors = first
            .iter()
            .filter_map(|v| colors.get(*v).copied())
            .collect();
        let uv1 = first.iter().filter_map(|v| uv1.get(*v).copied()).collect();
        let triangles = indices.as_chunks::<3>().0.iter().copied();
        let tangents = tangents(&positions, &normals, &uvs, triangles);
        Whole {
            positions,
            normals,
            tangents,
            uvs,
            uv1,
            colors,
            indices,
            starts,
            numbers,
        }
    }
}

impl Whole {
    /// The place here of a vertex of a piece.
    pub(super) fn vertex(&self, piece: usize, vertex: usize) -> usize {
        self.numbers[self.starts[piece] + vertex] as usize
    }

    /// What the normal map still has to show for a rectangle of texels, so that the
    /// surface looks as it did. `normals` is the map that is shown on the pieces of
    /// `shown`, from which this was joined.
    pub fn remaining(
        &self,
        shown: &ShownSurface,
        relief: &Relief,
        region: Rectangle,
        normals: &[Vec3],
    ) -> Vec<Vec3> {
        let mut out = Vec::with_capacity(normals.len());
        relief.places(region, |place| {
            let normal = normals[out.len()];
            out.push(place.map_or(Vec3::Z, |(face, weights)| {
                self.normal(shown, face, weights, normal)
            }));
        });
        out
    }

    fn normal(&self, shown: &ShownSurface, face: u32, weights: Vec3, normal: Vec3) -> Vec3 {
        let (part, weights) = in_part(shown.splits(), weights);
        let (at, corners) = shown.corners_of(face, part);
        let piece = &shown.pieces()[at];
        let before = frame(
            corners.map(|v| piece.normals[v]),
            corners.map(|v| piece.tangents[v]),
            weights,
        );
        let numbers = corners.map(|v| self.vertex(at, v));
        let after = frame(
            numbers.map(|v| self.normals[v].into()),
            numbers.map(|v| self.tangents[v]),
            weights,
        );
        let seen = before * normal;
        if after.determinant().abs() < 1.0e-12 || !seen.is_finite() {
            return Vec3::Z;
        }
        let local = (after.inverse() * seen).normalize_or(Vec3::Z);
        // A map cannot show a side that faces away.
        Vec3::new(local.x, local.y, local.z.max(1.0e-3)).normalize()
    }
}
