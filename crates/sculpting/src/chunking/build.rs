//! Conversion between one indexed surface and chunks.

use super::{Aabb, ChunkId, ChunkedMesh, MeshChunk, Seam};
use crate::ChunkConfig;
use crate::trimesh::{NO_DIAGONAL, NONE, NonManifold, TriMesh, VertexFlags};
use glam::{Vec2, Vec3};
use rayon::prelude::*;
use std::collections::BTreeMap;

/// A complete surface with every vertex once, for operations that need all of it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SurfaceMesh {
    pub positions: Vec<Vec3>,
    pub normals: Vec<Vec3>,
    /// Vertices whose faces are shaded separately. Empty if there are none.
    pub hard: Vec<bool>,
    /// Protection by vertex. Empty if nothing is masked.
    pub mask: Vec<f32>,
    pub triangles: Vec<[u32; 3]>,
    /// Texture coordinates by triangle corner. Empty if there are none.
    pub uvs: Vec<[Vec2; 3]>,
    /// The edge of each triangle, 0 to 2, that is only the diagonal of a four-sided
    /// face, or [`NO_DIAGONAL`]. Empty if there are none.
    pub diagonals: Vec<u8>,
}

/// The faces of a surface as they are meant: triangles and four-sided faces.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Polygons {
    /// Vertices counterclockwise. The last one of a triangle is [`NONE`].
    pub faces: Vec<[u32; 4]>,
    /// The face that each triangle of the surface is a part of.
    pub of_triangle: Vec<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum BuildError {
    #[error("the mesh has no triangles")]
    Empty,
    #[error("the mesh has invalid or inconsistent attributes")]
    Attributes,
    #[error("a triangle uses the same point twice or has no area")]
    Degenerate,
    #[error(transparent)]
    NonManifold(#[from] NonManifold),
}

impl SurfaceMesh {
    /// Divide the surface into chunks.
    ///
    /// Only edges within a chunk are checked here. Use
    /// [`crate::validate_sculpt_surface`] for the complete surface.
    pub fn into_chunks(self, config: ChunkConfig) -> Result<ChunkedMesh, BuildError> {
        self.into_placed_chunks(config).map(|(mesh, _)| mesh)
    }

    /// The chunks, and by chunk in ID order the vertex of this surface that each of
    /// their vertices is.
    pub(crate) fn into_placed_chunks(
        self,
        config: ChunkConfig,
    ) -> Result<(ChunkedMesh, Vec<Vec<u32>>), BuildError> {
        if self.triangles.is_empty() {
            return Err(BuildError::Empty);
        }
        // Both halves of a four-sided face go to the same chunk.
        let halves = self.other_halves();
        let half = |face: u32| halves.get(face as usize).copied().unwrap_or(NONE);
        let mut faces: Vec<(Vec3, u32)> = self
            .triangles
            .par_iter()
            .enumerate()
            .filter(|(face, _)| *face as u32 <= half(*face as u32))
            .map(|(face, corners)| {
                let [a, b, c] = corners.map(|v| self.positions[v as usize]);
                ((a + b + c) / 3.0, face as u32)
            })
            .collect();
        let mut sizes = Vec::new();
        let most = if halves.is_empty() { 1 } else { 2 };
        divide(&mut faces, (config.max_faces / most).max(1), &mut sizes);
        let mut rest = &faces[..];
        let parts: Vec<_> = sizes
            .into_iter()
            .map(|size| {
                let (part, tail) = rest.split_at(size);
                rest = tail;
                part
            })
            .collect();
        let built = parts
            .into_par_iter()
            .map(|part| {
                let faces = part.iter().map(|(_, face)| *face);
                let mut faces: Vec<_> = match halves.is_empty() {
                    true => faces.collect(),
                    false => faces
                        .flat_map(|face| [face, half(face)])
                        .filter(|face| *face != NONE)
                        .collect(),
                };
                faces.sort_unstable();
                self.extract(&faces)
            })
            .collect::<Result<Vec<_>, _>>()?;
        drop(faces);

        let mut uses = vec![0u8; self.positions.len()];
        for vertex in built.iter().flat_map(|(_, sources)| sources) {
            let count = &mut uses[*vertex as usize];
            *count = count.saturating_add(1);
        }
        // All copies of shared vertices, by vertex and then by chunk.
        let mut copies: Vec<(u32, u32, u32)> = built
            .par_iter()
            .enumerate()
            .flat_map_iter(|(chunk, (_, sources))| {
                let shared = sources.iter().enumerate();
                let shared = shared.filter(|(_, vertex)| uses[**vertex as usize] > 1);
                shared.map(move |(local, &vertex)| (vertex, chunk as u32, local as u32))
            })
            .collect();
        copies.par_sort_unstable();
        let mut seams: Vec<Vec<Seam>> = vec![Vec::new(); built.len()];
        for copies in copies.chunk_by(|a, b| a.0 == b.0) {
            for &(_, chunk, vertex) in copies {
                let others = copies.iter().filter(|(_, other, _)| *other != chunk);
                seams[chunk as usize].extend(others.map(|&(_, other, peer)| Seam {
                    vertex,
                    chunk: ChunkId(other),
                    peer,
                }));
            }
        }
        let mut result = ChunkedMesh::new(config);
        let mut places = Vec::with_capacity(built.len());
        for ((mesh, sources), mut seams) in built.into_iter().zip(seams) {
            seams.sort_unstable();
            let mut chunk = MeshChunk::new(mesh);
            for seam in &seams {
                chunk.mesh.flags[seam.vertex as usize].set(VertexFlags::SEAM, true);
            }
            chunk.seams = seams;
            result.add_chunk(chunk);
            places.push(sources);
        }
        Ok((result, places))
    }

    /// The other half of the four-sided face of each triangle, or [`NONE`]. Empty if
    /// there are only triangles.
    fn other_halves(&self) -> Vec<u32> {
        if self.diagonals.iter().all(|edge| *edge == NO_DIAGONAL) {
            return Vec::new();
        }
        let mut marked: Vec<([u32; 2], u32)> = self
            .triangles
            .par_iter()
            .zip(&self.diagonals)
            .enumerate()
            .filter(|(_, (_, edge))| **edge < NO_DIAGONAL)
            .map(|(face, (corners, edge))| {
                let ends = [*edge as usize, (*edge as usize + 1) % 3].map(|i| corners[i]);
                ([ends[0].min(ends[1]), ends[0].max(ends[1])], face as u32)
            })
            .collect();
        marked.par_sort_unstable();
        let mut halves = vec![NONE; self.triangles.len()];
        for same in marked.chunk_by(|a, b| a.0 == b.0) {
            if let [(_, a), (_, b)] = *same {
                (halves[a as usize], halves[b as usize]) = (b, a);
            }
        }
        halves
    }

    /// Whether some triangles are marked as halves of four-sided faces.
    pub fn has_quads(&self) -> bool {
        self.diagonals.iter().any(|edge| *edge != NO_DIAGONAL)
    }

    /// The faces as they are meant, for tools that work with polygons.
    pub fn polygons(&self) -> Polygons {
        const PART: usize = 1 << 15;
        let halves = self.other_halves();
        let half_of = |face: usize| halves.get(face).copied().unwrap_or(NONE);
        // The first half of a face gives it its number.
        let is_first = |face: usize| half_of(face) >= face as u32;
        let count = self.triangles.len();
        let mut next = 0;
        let starts: Vec<u32> = (0..count.div_ceil(PART))
            .into_par_iter()
            .map(|part| part * PART..count.min((part + 1) * PART))
            .map(|faces| faces.filter(|face| is_first(*face)).count() as u32)
            .collect::<Vec<_>>()
            .into_iter()
            .map(|faces| {
                next += faces;
                next - faces
            })
            .collect();
        let mut numbers = vec![0; count];
        let parts = numbers.par_chunks_mut(PART).enumerate();
        parts.zip(starts).for_each(|((part, numbers), start)| {
            let firsts = numbers.iter_mut().enumerate();
            let firsts = firsts.filter(|(i, _)| is_first(part * PART + i));
            for (number, (_, place)) in (start..).zip(firsts) {
                *place = number;
            }
        });
        let of_triangle = (0..count).into_par_iter().map(|face| match is_first(face) {
            true => numbers[face],
            false => numbers[half_of(face) as usize],
        });
        let faces = (0..count).into_par_iter().filter(|face| is_first(*face));
        let faces = faces.map(|face| {
            let [a, b, c] = self.triangles[face];
            let half = half_of(face);
            if half == NONE {
                return [a, b, c, NONE];
            }
            // Insert the corner of the other half into the edge between them.
            let edge = self.diagonals[face] as usize;
            let ends = [[a, b, c][edge], [a, b, c][(edge + 1) % 3]];
            let far = self.triangles[half as usize];
            let far = far.into_iter().find(|v| !ends.contains(v)).unwrap_or(NONE);
            match edge {
                0 => [a, far, b, c],
                1 => [a, b, far, c],
                _ => [a, b, c, far],
            }
        });
        Polygons {
            faces: faces.collect(),
            of_triangle: of_triangle.collect(),
        }
    }

    /// The surface of some faces, with the source of each of its vertices.
    fn extract(&self, faces: &[u32]) -> Result<(TriMesh, Vec<u32>), NonManifold> {
        // Sorting corners by vertex numbers the vertices without a table for the
        // complete surface.
        let mut corners: Vec<u64> = Vec::with_capacity(faces.len() * 3);
        for (index, &face) in faces.iter().enumerate() {
            for (i, &vertex) in self.triangles[face as usize].iter().enumerate() {
                corners.push(u64::from(vertex) << 32 | (index * 3 + i) as u64);
            }
        }
        corners.sort_unstable();
        let mut sources = Vec::with_capacity(faces.len() / 2 + 64);
        let mut triangles = vec![[0u32; 3]; faces.len()];
        for corner in corners {
            let (vertex, corner) = ((corner >> 32) as u32, corner as u32 as usize);
            if sources.last() != Some(&vertex) {
                sources.push(vertex);
            }
            triangles[corner / 3][corner % 3] = sources.len() as u32 - 1;
        }
        let take = |values: &[Vec3]| sources.iter().map(|&v| values[v as usize]).collect();
        let uvs = match self.uvs.is_empty() {
            true => Vec::new(),
            false => faces.iter().map(|&face| self.uvs[face as usize]).collect(),
        };
        let mut mesh = TriMesh::new(take(&self.positions), take(&self.normals), triangles, uvs)?;
        if !self.diagonals.is_empty() {
            let diagonals = faces.iter().map(|&face| self.diagonals[face as usize]);
            mesh.diagonals = diagonals.collect();
        }
        for (vertex, &source) in sources.iter().enumerate() {
            if self.hard.get(source as usize) == Some(&true) {
                mesh.flags[vertex].set(VertexFlags::HARD, true);
            }
            if let Some(&mask) = self.mask.get(source as usize) {
                mesh.set_mask(vertex as u32, mask);
            }
        }
        Ok((mesh, sources))
    }
}

/// Order faces so consecutive runs form compact parts of at most `limit` faces,
/// halving along the longest side, and append the length of each run.
fn divide(faces: &mut [(Vec3, u32)], limit: usize, sizes: &mut Vec<usize>) {
    if faces.len() <= limit {
        sizes.push(faces.len());
        return;
    }
    let bounds = faces
        .par_chunks(1 << 16)
        .map(|part| {
            part.iter().fold(Aabb::empty(), |mut bounds, (center, _)| {
                bounds.include_point(*center);
                bounds
            })
        })
        .reduce(Aabb::empty, |a, b| {
            Aabb::new(a.min.min(b.min), a.max.max(b.max))
        });
    let axis = bounds.longest_axis();
    let middle = faces.len() / 2;
    faces.select_nth_unstable_by(middle, |a, b| {
        a.0[axis].total_cmp(&b.0[axis]).then(a.1.cmp(&b.1))
    });
    let (left, right) = faces.split_at_mut(middle);
    let mut second = Vec::new();
    rayon::join(
        || divide(left, limit, sizes),
        || divide(right, limit, &mut second),
    );
    sizes.append(&mut second);
}

/// One number for every vertex of a surface, however many chunks hold it.
pub(crate) struct Numbering {
    pub total: u32,
    /// By chunk in ID order, and vertex.
    pub numbers: Vec<Vec<u32>>,
}

impl ChunkedMesh {
    pub(crate) fn numbering(&self) -> Numbering {
        let mut total = 0;
        let mut numbers: Vec<Vec<u32>> = Vec::with_capacity(self.chunks.len());
        let place: BTreeMap<_, _> = self.chunks.keys().zip(0usize..).collect();
        for chunk in self.chunks.values() {
            let mut own: Vec<u32> = (total..).take(chunk.vertex_count()).collect();
            // Chunks come in ID order, so the owner is already numbered.
            let mut foreign = chunk
                .seams()
                .chunk_by(|a, b| a.vertex == b.vertex)
                .map(|peers| peers[0])
                .filter(|first| first.chunk < chunk.id)
                .peekable();
            let mut skipped = 0;
            for (vertex, number) in own.iter_mut().enumerate() {
                match foreign.next_if(|first| first.vertex as usize == vertex) {
                    Some(first) => {
                        *number = numbers[place[&first.chunk]][first.peer as usize];
                        skipped += 1;
                    }
                    None => *number -= skipped,
                }
            }
            total += chunk.vertex_count() as u32 - skipped;
            numbers.push(own);
        }
        Numbering { total, numbers }
    }

    /// Join all chunks into one surface. Vertices follow the chunks in ID order.
    pub fn surface(&self) -> SurfaceMesh {
        let numbers = self.numbering().numbers;
        let chunks: Vec<_> = self.chunks.values().map(|chunk| &**chunk).collect();
        let any = |test: fn(&TriMesh) -> bool| chunks.iter().any(|chunk| test(&chunk.mesh));
        SurfaceMesh {
            positions: gather(&chunks, |mesh, v| mesh.positions[v as usize]),
            normals: gather(&chunks, |mesh, v| mesh.normals[v as usize]),
            hard: match any(TriMesh::has_hard) {
                true => gather(&chunks, TriMesh::is_hard),
                false => Vec::new(),
            },
            mask: match any(|mesh| mesh.masks().is_some()) {
                true => gather(&chunks, TriMesh::mask),
                false => Vec::new(),
            },
            triangles: concat(chunks.par_iter().zip(&numbers).map(|(chunk, numbers)| {
                let triangles = chunk.mesh.triangles.iter();
                triangles
                    .map(|corners| corners.map(|v| numbers[v as usize]))
                    .collect()
            })),
            uvs: concat(chunks.par_iter().map(|chunk| chunk.mesh.uvs.clone())),
            diagonals: match any(|mesh| !mesh.diagonals.is_empty()) {
                true => concat(chunks.par_iter().map(|chunk| {
                    let count = chunk.face_count();
                    let own = chunk.mesh.diagonals.iter().copied();
                    own.chain(std::iter::repeat(NO_DIAGONAL))
                        .take(count)
                        .collect()
                })),
                false => Vec::new(),
            },
        }
    }
}

/// One value for every vertex, in the order of [`ChunkedMesh::numbering`].
fn gather<T: Send + Copy>(chunks: &[&MeshChunk], value: fn(&TriMesh, u32) -> T) -> Vec<T> {
    concat(chunks.par_iter().map(|chunk| {
        let own = (0..chunk.vertex_count() as u32).filter(|&vertex| chunk.owns(vertex));
        own.map(|vertex| value(&chunk.mesh, vertex)).collect()
    }))
}

fn concat<T: Send + Copy>(parts: impl ParallelIterator<Item = Vec<T>>) -> Vec<T> {
    parts.collect::<Vec<_>>().concat()
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::validate_sculpt_surface;

    pub fn grid(size: u32) -> SurfaceMesh {
        let mut surface = SurfaceMesh::default();
        for y in 0..=size {
            for x in 0..=size {
                surface.positions.push(Vec3::new(x as f32, 0.0, y as f32));
                surface.normals.push(Vec3::Y);
                surface.mask.push((x % 3) as f32 * 0.5);
                surface.hard.push(y % 7 == 0);
            }
        }
        for y in 0..size {
            for x in 0..size {
                let a = y * (size + 1) + x;
                let (b, c, d) = (a + 1, a + size + 1, a + size + 2);
                surface.triangles.extend([[a, c, b], [b, c, d]]);
            }
        }
        let uv = |v: u32| surface.positions[v as usize];
        surface.uvs = surface
            .triangles
            .iter()
            .map(|t| t.map(|v| Vec2::new(uv(v).x, uv(v).z)))
            .collect();
        surface
    }

    /// Triangles as sorted corner values, independent of numbering.
    pub fn soup(surface: &SurfaceMesh) -> Vec<[[u32; 7]; 3]> {
        let mut soup: Vec<_> = surface
            .triangles
            .iter()
            .zip(&surface.uvs)
            .map(|(corners, uvs)| {
                let mut corner = 0;
                corners.map(|v| {
                    let v = v as usize;
                    let (p, uv) = (surface.positions[v], uvs[corner]);
                    corner += 1;
                    [
                        p.x,
                        p.y,
                        p.z,
                        uv.x,
                        uv.y,
                        surface.mask[v],
                        f32::from(surface.hard[v] as u8),
                    ]
                    .map(f32::to_bits)
                })
            })
            .collect();
        soup.sort_unstable();
        soup
    }

    #[test]
    fn dividing_and_joining_keeps_the_surface_and_its_attributes() {
        let source = grid(100);
        let config = ChunkConfig {
            min_faces: 100,
            target_faces: 800,
            max_faces: 1000,
        };
        let mesh = source.clone().into_chunks(config).unwrap();
        validate_sculpt_surface(&mesh).unwrap();
        assert!(mesh.chunk_count() >= 20);
        assert!(mesh.chunks.values().all(|c| c.face_count() <= 1000));
        assert_eq!(mesh.total_face_count(), source.triangles.len());
        assert_eq!(mesh.total_vertex_count(), source.positions.len());
        let joined = mesh.surface();
        assert_eq!(joined.positions.len(), source.positions.len());
        assert_eq!(soup(&joined), soup(&source));
    }

    #[test]
    fn four_sided_faces_stay_whole_in_chunks_and_can_be_listed() {
        let mut source = grid(30);
        // Every second pair of triangles is one face.
        source.diagonals = (0..source.triangles.len())
            .map(|face| match face % 4 {
                0 => 1,
                1 => 0,
                _ => NO_DIAGONAL,
            })
            .collect();
        for face in (1..source.triangles.len()).step_by(4) {
            let [b, c, d] = source.triangles[face];
            source.triangles[face] = [b, c, d];
        }
        let config = ChunkConfig {
            min_faces: 20,
            target_faces: 80,
            max_faces: 101,
        };
        let count = |surface: &SurfaceMesh| {
            let polygons = surface.polygons();
            let quads = polygons.faces.iter().filter(|face| face[3] != NONE);
            let used = polygons.of_triangle.iter().max().unwrap() + 1;
            assert_eq!(used as usize, polygons.faces.len());
            (quads.count(), polygons.faces.len())
        };
        assert_eq!(count(&source), (450, 1350));
        let mut mesh = source.clone().into_chunks(config).unwrap();
        assert!(mesh.chunks.values().all(|c| c.face_count() <= 101));
        assert_eq!(count(&mesh.surface()), (450, 1350));
        for max_faces in [50, 400] {
            mesh.config.max_faces = max_faces;
            mesh.config.min_faces = max_faces / 3;
            crate::rebalance_chunks(&mut mesh);
            assert_eq!(count(&mesh.surface()), (450, 1350));
        }
        // Changing one half leaves two triangles, the changed one and the other.
        let chunk = mesh.chunks.values_mut().next().unwrap();
        let faces = 0..chunk.face_count() as u32;
        let face = faces.clone().find(|f| chunk.mesh.other_half(*f).is_some());
        let edge = u32::from(chunk.mesh.diagonals[face.unwrap() as usize]);
        let edge = face.unwrap() * 3 + (edge + 1) % 3;
        let middle = Vec3::new(0.5, 0.5, 0.5);
        chunk.mesh.split_edge(edge, middle, Vec3::Y).unwrap();
        let quads = faces.filter(|f| chunk.mesh.other_half(*f).is_some());
        assert_eq!(quads.count() % 2, 0);
        assert!(count(&mesh.surface()).0 < 450);
    }

    #[test]
    fn a_small_surface_is_one_chunk() {
        let mesh = grid(10).into_chunks(ChunkConfig::default()).unwrap();
        assert_eq!(mesh.chunk_count(), 1);
        assert!(mesh.chunks[&ChunkId(0)].seams.is_empty());
    }
}
