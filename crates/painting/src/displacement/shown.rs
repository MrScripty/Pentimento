//! The displaced surface as it is shown: pieces that can be replaced one by one.

use super::finer::{in_part, in_whole, split};
use super::offset::{Side, offset, settle};
use super::{HeightMap, Vertices};
use crate::relief::Rectangle;
use crate::surface_mesh::{FaceSides, SurfaceMesh, SurfacePoint, ray_box, ray_triangle};
use crate::threads;
use glam::{Vec2, Vec3};
use std::collections::BTreeSet;
use std::sync::Arc;

/// Triangles of one piece. Its vertices can always be numbered with 16 bits.
const PIECE: usize = 1 << 14;
/// Triangles that share a box in the search for what a ray hits.
const BLOCK: usize = 64;
/// Texels along the side of a cell. A piece is moved again when the height changes in
/// a cell that it reads.
const CELL: u32 = 32;

type Bounds = (Vec3, Vec3);
const NOWHERE: Bounds = (Vec3::INFINITY, Vec3::NEG_INFINITY);

/// A part of the surface with everything a renderer needs.
#[derive(Clone)]
pub struct Piece {
    /// Places on the surface as it is.
    pub(super) rest: Vec<Vec3>,
    /// Places on the displaced surface.
    pub positions: Vec<Vec3>,
    pub normals: Vec<Vec3>,
    pub tangents: Vec<[f32; 4]>,
    pub uvs: Vec<Vec2>,
    pub uv1: Vec<Vec2>,
    /// Empty for a mesh without colours.
    pub colors: Vec<[f32; 4]>,
    pub indices: Vec<u16>,
    /// The split triangle behind each triangle.
    faces: Vec<u32>,
    /// Vertices with several sides, and where these end in `sides`.
    several: Vec<(u16, u32)>,
    sides: Vec<Side>,
    /// Cells of the height map that it reads, sorted.
    cells: Vec<u32>,
    bounds: Bounds,
    blocks: Vec<Bounds>,
}

/// What a ray hits on the displaced surface.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShownHit {
    /// In units of the ray's direction.
    pub t: f32,
    /// Where it is seen, and the direction of the triangle there, of any length.
    pub position: Vec3,
    pub normal: Vec3,
    /// The same point on the surface as it is.
    pub point: SurfacePoint,
}

/// A surface moved by its painted height, ready to be drawn and picked.
///
/// The surface itself does not change. The pieces keep the normals and tangents that
/// it has, because a normal map of the painted height goes on top of those. A copy
/// shares every piece until one of the two is moved.
#[derive(Clone)]
pub struct ShownSurface {
    pieces: Vec<Arc<Piece>>,
    /// Where each triangle went, by piece and place in it.
    places: Arc<Vec<u32>>,
    splits: u32,
}

impl ShownSurface {
    /// Cut up a surface. `vertices` belong to the render mesh that `mesh` was made
    /// from, whose triangles are split in four `splits` times.
    pub fn new(
        mesh: &SurfaceMesh,
        mut vertices: Vertices,
        splits: u32,
        map: &HeightMap,
        amount: f32,
    ) -> Self {
        let mut triangles: Vec<_> = (0..mesh.face_count() as u32)
            .map(|face| mesh.render_corners(face))
            .collect();
        for _ in 0..splits {
            triangles = split(&mut vertices, &triangles);
        }
        let order = along_curve(&vertices.positions, &triangles, mesh.bounds());
        let mut places = vec![0; triangles.len()];
        for (place, face) in (0u32..).zip(&order) {
            places[*face as usize] = place;
        }
        let copies = Copies::new(&vertices);
        let jobs = order.len().div_ceil(PIECE);
        let pieces = threads::in_order(threads::for_work(order.len(), PIECE), jobs, |job| {
            let faces = &order[job * PIECE..order.len().min((job + 1) * PIECE)];
            let piece = Piece::new(&vertices, &triangles, &copies, faces, map, amount);
            Arc::new(piece)
        });
        Self {
            pieces,
            places: Arc::new(places),
            splits,
        }
    }

    pub fn pieces(&self) -> &[Arc<Piece>] {
        &self.pieces
    }
    pub fn face_count(&self) -> usize {
        self.places.len()
    }
    pub(super) fn splits(&self) -> u32 {
        self.splits
    }
    /// The piece that shows a part of a triangle, and the vertices of the part in it.
    pub(super) fn corners_of(&self, face: u32, part: u32) -> (usize, [usize; 3]) {
        let place = self.places[((face << (2 * self.splits)) + part) as usize] as usize;
        let (at, face) = (place / PIECE, place % PIECE);
        let indices = &self.pieces[at].indices;
        (at, [0, 1, 2].map(|i| usize::from(indices[face * 3 + i])))
    }

    /// Move everything, for another amount.
    pub fn update_all(&mut self, map: &HeightMap, amount: f32) {
        let all = (0..self.pieces.len()).collect();
        self.move_pieces(all, map, amount);
    }

    /// Move what reads heights in the changed rectangles. Returns the pieces that did,
    /// in their order.
    pub fn update(&mut self, changed: &[Rectangle], map: &HeightMap, amount: f32) -> Vec<usize> {
        let across = map.size().0.div_ceil(CELL);
        let changed: BTreeSet<u32> = changed.iter().flat_map(|r| cells(*r, across)).collect();
        let touched: Vec<usize> = (0..self.pieces.len())
            .filter(|&i| {
                let mut cells = self.pieces[i].cells.iter();
                cells.any(|cell| changed.contains(cell))
            })
            .collect();
        self.move_pieces(touched.clone(), map, amount);
        touched
    }

    fn move_pieces(&mut self, which: Vec<usize>, map: &HeightMap, amount: f32) {
        let moved = threads::in_order(which.len().min(8), which.len(), |i| {
            self.pieces[which[i]].place(map, amount)
        });
        for (index, (positions, bounds, blocks)) in which.into_iter().zip(moved) {
            let piece = Arc::make_mut(&mut self.pieces[index]);
            (piece.positions, piece.bounds, piece.blocks) = (positions, bounds, blocks);
        }
    }

    /// Nearest hit on the displaced surface. `mesh` is the surface as it is.
    pub fn raycast(
        &self,
        mesh: &SurfaceMesh,
        origin: Vec3,
        direction: Vec3,
        max_t: f32,
        sides: FaceSides,
    ) -> Option<ShownHit> {
        if !origin.is_finite() || !direction.is_finite() || direction == Vec3::ZERO {
            return None;
        }
        let inverse = direction.recip();
        let mut near: Vec<_> = self
            .pieces
            .iter()
            .filter_map(|piece| {
                let (low, high) = piece.bounds;
                Some((ray_box(low, high, origin, inverse, max_t)?, piece))
            })
            .collect();
        near.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut limit = max_t;
        let mut best = None;
        for (at, piece) in near {
            if at > limit {
                break;
            }
            for (block, (low, high)) in piece.blocks.iter().enumerate() {
                if ray_box(*low, *high, origin, inverse, limit).is_none() {
                    continue;
                }
                let end = piece.faces.len().min((block + 1) * BLOCK);
                for face in block * BLOCK..end {
                    let corners = piece.corners(face);
                    if let Some((t, weights)) = ray_triangle(origin, direction, corners, sides)
                        && t < limit
                    {
                        limit = t;
                        best = Some((piece.faces[face], weights, corners));
                    }
                }
            }
        }
        let (part, weights, corners) = best?;
        let whole = in_whole(part, self.splits, weights);
        Some(ShownHit {
            t: limit,
            position: mix(corners, weights),
            normal: (corners[1] - corners[0]).cross(corners[2] - corners[0]),
            point: mesh.point(part >> (2 * self.splits), whole),
        })
    }

    /// The displaced surface as one of its own, with the same texture layout, for tools
    /// that need all of it. `None` if there is nothing to pick.
    pub fn surface(&self) -> Option<SurfaceMesh> {
        let count = self.pieces.iter().map(|p| p.positions.len()).sum();
        let mut positions = Vec::with_capacity(count);
        let mut uvs = Vec::with_capacity(count);
        let mut indices = Vec::with_capacity(self.places.len() * 3);
        for piece in &self.pieces {
            let first = positions.len() as u32;
            indices.extend(piece.indices.iter().map(|i| first + u32::from(*i)));
            positions.extend(piece.positions.iter().map(|p| p.to_array()));
            uvs.extend(piece.uvs.iter().map(|uv| uv.to_array()));
        }
        SurfaceMesh::new(&positions, &uvs, indices.into_iter()).ok()
    }

    /// Where a point of the surface is seen.
    pub fn position(&self, point: &SurfacePoint) -> Vec3 {
        let (part, weights) = in_part(self.splits, point.barycentric);
        let place = self.places[((point.face << (2 * self.splits)) + part) as usize] as usize;
        mix(self.pieces[place / PIECE].corners(place % PIECE), weights)
    }
}

fn mix(corners: [Vec3; 3], w: Vec3) -> Vec3 {
    corners[0] * w.x + corners[1] * w.y + corners[2] * w.z
}

fn cells((x, y, width, height): Rectangle, across: u32) -> impl Iterator<Item = u32> {
    let columns = x / CELL..(x + width).div_ceil(CELL);
    (y / CELL..(y + height).div_ceil(CELL))
        .flat_map(move |row| columns.clone().map(move |column| row * across + column))
}

/// Vertices at the same place.
struct Copies {
    start: Vec<u32>,
    vertices: Vec<u32>,
}
impl Copies {
    fn new(of: &Vertices) -> Self {
        let mut start = vec![0u32; of.places as usize + 1];
        for place in &of.welds {
            start[*place as usize + 1] += 1;
        }
        for i in 1..start.len() {
            start[i] += start[i - 1];
        }
        let mut next = start.clone();
        let mut vertices = vec![0; of.welds.len()];
        for (vertex, place) in (0u32..).zip(&of.welds) {
            let slot = &mut next[*place as usize];
            vertices[*slot as usize] = vertex;
            *slot += 1;
        }
        Self { start, vertices }
    }
    fn at(&self, place: u32) -> &[u32] {
        let range = self.start[place as usize]..self.start[place as usize + 1];
        &self.vertices[range.start as usize..range.end as usize]
    }
}

impl Piece {
    fn new(
        all: &Vertices,
        triangles: &[[u32; 3]],
        copies: &Copies,
        faces: &[u32],
        map: &HeightMap,
        amount: f32,
    ) -> Self {
        let mut numbers: std::collections::HashMap<u32, u16> = Default::default();
        let mut vertices = Vec::new();
        let indices = faces
            .iter()
            .flat_map(|face| triangles[*face as usize])
            .map(|vertex| {
                *numbers.entry(vertex).or_insert_with(|| {
                    vertices.push(vertex as usize);
                    vertices.len() as u16 - 1
                })
            })
            .collect();
        let (mut several, mut sides, mut around) = (Vec::new(), Vec::new(), Vec::new());
        let mut read = BTreeSet::new();
        let across = map.size().0.div_ceil(CELL);
        for (number, &vertex) in vertices.iter().enumerate() {
            let side = |vertex: usize| Side {
                normal: all.normals[vertex],
                uv: all.uvs[vertex],
            };
            around.clear();
            around.extend(
                copies
                    .at(all.welds[vertex])
                    .iter()
                    .map(|&v| side(v as usize)),
            );
            settle(&mut around);
            for side in &around {
                read.extend(cells(map.footprint(side.uv), across));
            }
            if around.len() > 1 {
                sides.extend_from_slice(&around);
                several.push((number as u16, sides.len() as u32));
            }
        }
        let mut piece = Self {
            rest: vertices.iter().map(|&v| all.positions[v]).collect(),
            positions: Vec::new(),
            normals: vertices.iter().map(|&v| all.normals[v]).collect(),
            tangents: vertices.iter().map(|&v| all.tangents[v]).collect(),
            uvs: vertices.iter().map(|&v| all.uvs[v]).collect(),
            uv1: vertices
                .iter()
                .filter_map(|&v| all.uv1.get(v).copied())
                .collect(),
            colors: vertices
                .iter()
                .filter_map(|&v| all.colors.get(v).copied())
                .collect(),
            indices,
            faces: faces.to_vec(),
            several,
            sides,
            cells: read.into_iter().collect(),
            bounds: NOWHERE,
            blocks: Vec::new(),
        };
        (piece.positions, piece.bounds, piece.blocks) = piece.place(map, amount);
        piece
    }

    /// Displaced positions and the boxes around them.
    fn place(&self, map: &HeightMap, amount: f32) -> (Vec<Vec3>, Bounds, Vec<Bounds>) {
        let mut several = self.several.iter().peekable();
        let mut start = 0;
        let positions: Vec<Vec3> = (0..self.rest.len())
            .map(|vertex| {
                let own = Side {
                    normal: self.normals[vertex],
                    uv: self.uvs[vertex],
                };
                let moved = match several.next_if(|(v, _)| usize::from(*v) == vertex) {
                    Some((_, end)) => {
                        let sides = &self.sides[start..*end as usize];
                        start = *end as usize;
                        offset(sides, map, amount)
                    }
                    None => offset(&[own], map, amount),
                };
                self.rest[vertex] + moved
            })
            .collect();
        let blocks: Vec<Bounds> = self
            .indices
            .chunks(BLOCK * 3)
            .map(|corners| {
                let points = corners.iter().map(|i| positions[usize::from(*i)]);
                points.fold(NOWHERE, |(low, high), p| (low.min(p), high.max(p)))
            })
            .collect();
        let bounds = blocks
            .iter()
            .fold(NOWHERE, |a, b| (a.0.min(b.0), a.1.max(b.1)));
        (positions, bounds, blocks)
    }

    fn corners(&self, face: usize) -> [Vec3; 3] {
        [0, 1, 2].map(|i| self.positions[usize::from(self.indices[face * 3 + i])])
    }
}

/// Triangles in an order that keeps neighbours together, so that pieces and blocks are
/// compact and a brush touches few of them.
fn along_curve(positions: &[Vec3], triangles: &[[u32; 3]], (low, high): Bounds) -> Vec<u32> {
    let scale = 1023.0 / (high - low).max_element().max(f32::MIN_POSITIVE);
    let spread = |v: f32| {
        // Two empty bits after each of ten.
        let mut v = v as u32;
        v = (v | v << 16) & 0x0300_00ff;
        v = (v | v << 8) & 0x0300_f00f;
        v = (v | v << 4) & 0x030c_30c3;
        (v | v << 2) & 0x0924_9249
    };
    let mut order: Vec<(u32, u32)> = (0u32..)
        .zip(triangles)
        .map(|(face, corners)| {
            let sum: Vec3 = corners.iter().map(|v| positions[*v as usize]).sum();
            let at = (sum / 3.0 - low) * scale;
            (spread(at.x) | spread(at.y) << 1 | spread(at.z) << 2, face)
        })
        .collect();
    order.sort_unstable();
    order.into_iter().map(|(_, face)| face).collect()
}
