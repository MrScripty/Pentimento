//! Connectivity of one level of a subdivided surface.
//!
//! All levels follow from the triangles of the lowest one. Subdividing keeps the
//! number of every vertex and appends one vertex for each edge; face `f` becomes the
//! faces `4 * f` to `4 * f + 3`. Saved levels rely on this numbering, on
//! [`Topology::starts`] and on [`super::step::Step`], so none of them may change.

use crate::normals::corner_share;
use crate::trimesh::{NO_DIAGONAL, NONE, NonManifold, TriMesh, next, prev};
use glam::{DVec3, Vec2, Vec3};
use rayon::prelude::*;

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Topology {
    pub vertices: usize,
    pub triangles: Vec<[u32; 3]>,
    /// The opposite edge of each edge, or [`NONE`] at a border.
    pub twins: Vec<[u32; 3]>,
    /// The edge at which the walk around each vertex begins: the one with nothing
    /// before it at a border, otherwise the edge with the lowest number.
    pub starts: Vec<u32>,
}

/// A neighbor met on the way around a vertex.
#[derive(Clone, Copy)]
pub(crate) struct Spoke {
    /// One direction of the edge to the neighbor.
    pub edge: u32,
    pub to: u32,
    /// Whether a triangle lies between this spoke and the next one. It is missing
    /// after the last spoke at a border only.
    pub filled: bool,
}

/// Edges of the finer level that halve an edge: from its origin, and to its end.
#[inline]
pub(super) fn halves(edge: u32) -> [u32; 2] {
    let face = edge / 3;
    [edge * 4, face * 12 + [3, 7, 2][edge as usize % 3]]
}

impl Topology {
    /// Connect the triangles of a surface in which every vertex has one fan.
    pub fn of(vertices: usize, triangles: Vec<[u32; 3]>) -> Result<Self, NonManifold> {
        let blank = vec![Vec3::ZERO; vertices];
        let mesh = TriMesh::new(blank.clone(), blank, triangles, Vec::new())?;
        let mut result = Self {
            vertices,
            triangles: mesh.triangles,
            twins: mesh.twins,
            starts: mesh.outgoing,
        };
        // The lowest edge leaving each vertex is known. At a border, go back from it.
        let first = |&start: &u32| {
            if start == NONE {
                return NONE;
            }
            let mut edge = start;
            while let Some(twin) = result.twin(edge) {
                edge = next(twin);
                if edge == start {
                    break;
                }
            }
            edge
        };
        let starts = result.starts.par_iter().map(first).collect();
        result.starts = starts;
        Ok(result)
    }

    /// Whether the walk around the vertices meets every corner of every triangle, so
    /// each vertex has exactly one fan.
    pub fn has_single_fans(&self) -> bool {
        let met = |vertex: usize| {
            let mut met = 0;
            if self.starts[vertex] == NONE {
                return None;
            }
            self.around(vertex as u32, |spoke| met += usize::from(spoke.filled));
            Some(met)
        };
        let met: Option<Vec<usize>> = (0..self.vertices).into_par_iter().map(met).collect();
        met.is_some_and(|met| met.into_iter().sum::<usize>() == self.triangles.len() * 3)
    }

    /// Edges, counting both directions once.
    pub fn edges(&self) -> usize {
        let open = self.twins.par_iter().flatten_iter();
        let open = open.filter(|twin| **twin == NONE).count();
        (self.triangles.len() * 3 + open) / 2
    }

    /// The face with these corners in this order.
    pub fn face(&self, [a, b, c]: [u32; 3]) -> Option<u32> {
        let mut found = None;
        self.around(a, |Spoke { edge, to, filled }| {
            if filled && to == b && self.origin(prev(edge)) == c && edge % 3 == 0 {
                found = Some(edge / 3);
            }
        });
        found
    }

    #[inline]
    pub fn origin(&self, edge: u32) -> u32 {
        self.triangles[edge as usize / 3][edge as usize % 3]
    }

    #[inline]
    pub fn dest(&self, edge: u32) -> u32 {
        self.origin(next(edge))
    }

    #[inline]
    pub fn twin(&self, edge: u32) -> Option<u32> {
        let twin = self.twins[edge as usize / 3][edge as usize % 3];
        (twin != NONE).then_some(twin)
    }

    /// Visit the neighbors of a vertex counterclockwise.
    #[inline]
    pub fn around(&self, vertex: u32, mut visit: impl FnMut(Spoke)) {
        let start = self.starts[vertex as usize];
        let mut edge = start;
        loop {
            visit(Spoke {
                edge,
                to: self.dest(edge),
                filled: true,
            });
            let back = prev(edge);
            match self.twin(back) {
                Some(twin) if twin == start => return,
                Some(twin) => edge = twin,
                None => {
                    return visit(Spoke {
                        edge: back,
                        to: self.origin(back),
                        filled: false,
                    });
                }
            }
        }
    }

    /// Unit normals of a shape, weighted like those of [`crate::normals`]. Where all
    /// faces are flat, the vertex gets the `fallback`.
    pub fn normals(&self, at: &[Vec3], fallback: impl Fn(usize) -> Vec3 + Sync) -> Vec<Vec3> {
        (0..self.vertices)
            .into_par_iter()
            .with_min_len(4096)
            .map(|vertex| {
                let mut sum = DVec3::ZERO;
                self.around(vertex as u32, |spoke| {
                    if spoke.filled {
                        let corners = self.triangles[spoke.edge as usize / 3];
                        let corners = corners.map(|v| at[v as usize]);
                        sum += corner_share(corners, spoke.edge as usize % 3).as_dvec3();
                    }
                });
                let normal = sum.try_normalize();
                normal.map_or_else(|| fallback(vertex), |normal| normal.as_vec3())
            })
            .collect()
    }
}

/// Texture coordinates of the finer level. They divide each triangle evenly, so
/// every point keeps its place in the texture.
pub(crate) fn refine_uvs(uvs: &[[Vec2; 3]]) -> Vec<[Vec2; 3]> {
    let mut fine = vec![[Vec2::ZERO; 3]; uvs.len() * 4];
    let children = fine.par_chunks_mut(4).with_min_len(1024);
    children.zip(uvs).for_each(|(children, &[a, b, c])| {
        let [ab, bc, ca] = [(a + b) * 0.5, (b + c) * 0.5, (c + a) * 0.5];
        children.copy_from_slice(&quarters([a, b, c], [ab, bc, ca]));
    });
    fine
}

/// The edges inside four-sided faces on the finer level, by triangle, or empty. The
/// parts of a four-sided face are four such faces again.
pub(crate) fn refine_diagonals(diagonals: &[u8]) -> Vec<u8> {
    let parts = |edge: &u8| match edge {
        0 => [0, 0, 0, 1],
        1 => [1, 1, 1, 2],
        2 => [2, 2, 2, 0],
        _ => [NO_DIAGONAL; 4],
    };
    diagonals.par_iter().flat_map_iter(parts).collect()
}

/// The four triangles between the corners of one and the middles of its edges.
pub(super) fn quarters<T: Copy>([a, b, c]: [T; 3], [ab, bc, ca]: [T; 3]) -> [[T; 3]; 4] {
    [[a, ab, ca], [ab, b, bc], [ca, bc, c], [ab, bc, ca]]
}
