//! Render meshes of a sculpted surface.
//!
//! While sculpting, every chunk is shown by a mesh of its own, so a change uploads
//! only the chunks it touched. A chunk's normals include the faces of neighboring
//! chunks, so shading continues across their seams. [`ChunkedMesh::to_bevy_mesh`]
//! joins all chunks into one mesh.
//!
//! Vertices are shared between faces and duplicated only where a UV seam gives one
//! vertex several texture coordinates, or a hard edge several normals.

use crate::chunking::{ChunkId, ChunkedMesh, MeshChunk};
use crate::displaced::{Displacement, Sides, around};
use crate::trimesh::{NONE, TriMesh, shading_normal};
use bevy::asset::RenderAssetUsages;
use bevy::mesh::{Indices, Mesh, PrimitiveTopology};
use glam::{Vec2, Vec3};
use painting::displacement::Side;
use rayon::prelude::*;
use std::collections::{BTreeMap, BTreeSet};

/// How much a fully masked surface is darkened.
const MASK_SHADE: f32 = 0.65;

/// The corners of a chunk at hard vertices as (vertex, edge), by vertex.
type HardCorners = BTreeMap<ChunkId, Vec<(u32, u32)>>;

/// The vertices of one chunk as they are shown.
#[derive(Clone)]
pub(crate) struct Shown {
    /// The chunk vertex behind each render vertex. The first ones follow the
    /// chunk's own numbering; copies with other attributes come after them.
    pub sources: Vec<u32>,
    normals: Vec<Vec3>,
    uvs: Vec<Vec2>,
    corners: Vec<[u32; 3]>,
}

/// Some chunks and those whose faces take part in the normals at their hard vertices.
fn with_hard_peers(mesh: &ChunkedMesh, chunks: &BTreeSet<ChunkId>) -> BTreeSet<ChunkId> {
    let mut around = chunks.clone();
    for id in chunks {
        let chunk = &mesh.chunks[id];
        let seams = chunk.seams().iter();
        let hard = seams.filter(|seam| chunk.mesh.is_hard(seam.vertex));
        around.extend(hard.map(|seam| seam.chunk));
    }
    around
}

fn hard_corners<'a>(chunks: impl Iterator<Item = &'a MeshChunk>) -> HardCorners {
    let chunks: Vec<_> = chunks.collect();
    chunks
        .into_par_iter()
        .map(|chunk| {
            let mesh = &chunk.mesh;
            let mut corners = Vec::new();
            if mesh.has_hard() {
                let edges = 0..chunk.face_count() as u32 * 3;
                corners.extend(edges.filter_map(|edge| {
                    let vertex = mesh.origin(edge);
                    mesh.is_hard(vertex).then_some((vertex, edge))
                }));
                corners.sort_unstable();
            }
            (chunk.id, corners)
        })
        .collect()
}

/// Normal of every corner of a chunk at a hard vertex, by edge.
fn hard_normals(mesh: &ChunkedMesh, chunk: &MeshChunk, hard: &HardCorners) -> Vec<(u32, Vec3)> {
    let fan = |chunk: ChunkId, vertex: u32| {
        let corners = &hard[&chunk];
        let start = corners.partition_point(|corner| corner.0 < vertex);
        let corners = corners[start..].iter();
        corners.take_while(move |corner| corner.0 == vertex)
    };
    let mut normals = Vec::new();
    let mut around: Vec<Vec3> = Vec::new();
    for own in hard[&chunk.id].chunk_by(|a, b| a.0 == b.0) {
        let vertex = own[0].0;
        around.clear();
        around.extend(own.iter().map(|&(_, edge)| chunk.mesh.corner_normal(edge)));
        for seam in chunk.peers(vertex) {
            let peer = &mesh.chunks[&seam.chunk].mesh;
            around.extend(fan(seam.chunk, seam.peer).map(|&(_, edge)| peer.corner_normal(edge)));
        }
        normals.extend(own.iter().map(|&(_, edge)| {
            let face = chunk.mesh.face_normal(edge / 3);
            (edge, shading_normal(face, around.iter().copied()))
        }));
    }
    normals.sort_unstable_by_key(|(edge, _)| *edge);
    normals
}

impl Shown {
    /// Some chunks as they are shown.
    pub fn of(mesh: &ChunkedMesh, chunks: &BTreeSet<ChunkId>) -> BTreeMap<ChunkId, Self> {
        let hard = hard_corners(
            with_hard_peers(mesh, chunks)
                .iter()
                .map(|id| &*mesh.chunks[id]),
        );
        chunks
            .par_iter()
            .map(|id| (*id, Self::new(mesh, &mesh.chunks[id], &hard)))
            .collect()
    }

    /// What the surface looks like at a render vertex.
    pub fn side(&self, index: usize) -> Side {
        Side {
            normal: self.normals[index],
            uv: self.uvs[index],
        }
    }

    fn new(mesh: &ChunkedMesh, chunk: &MeshChunk, hard: &HardCorners) -> Self {
        let surface = &chunk.mesh;
        let count = chunk.vertex_count();
        let mut shown = Self {
            sources: (0..count as u32).collect(),
            normals: surface.normals().to_vec(),
            uvs: vec![Vec2::ZERO; count],
            corners: surface.triangles().to_vec(),
        };
        let hard = hard_normals(mesh, chunk, hard);
        if hard.is_empty() && surface.uvs().is_none() {
            return shown;
        }
        let mut hard = hard.into_iter().peekable();
        let mut used = vec![false; count];
        // The next render vertex with the same source.
        let mut variants = vec![NONE; count];
        for (edge, corner) in shown.corners.as_flattened_mut().iter_mut().enumerate() {
            let vertex = *corner as usize;
            let uv = surface.uv(edge as u32).unwrap_or(Vec2::ZERO);
            let normal = hard
                .next_if(|(at, _)| *at == edge as u32)
                .map_or(surface.normals()[vertex], |(_, normal)| normal);
            if !std::mem::replace(&mut used[vertex], true) {
                (shown.uvs[vertex], shown.normals[vertex]) = (uv, normal);
                continue;
            }
            let mut index = vertex;
            while shown.uvs[index] != uv || shown.normals[index] != normal {
                if variants[index] == NONE {
                    variants[index] = shown.sources.len() as u32;
                    variants.push(NONE);
                    shown.sources.push(vertex as u32);
                    shown.uvs.push(uv);
                    shown.normals.push(normal);
                }
                index = variants[index] as usize;
            }
            *corner = index as u32;
        }
        shown
    }
}

/// Give every fan of faces that only touches others in a vertex a vertex of its own.
///
/// Around a divided vertex, equal corners need not be neighbors: attributes may
/// alternate from face to face. Joining them would pinch the mesh to a point there,
/// which mesh editing cannot represent. The same happens to a neighbor when the edges
/// between its faces lead to different copies. Returns the vertices to copy, in the
/// order of the new indices.
fn separate_fans(indices: &mut [u32], divided: &[bool]) -> Vec<usize> {
    let around: Vec<[u32; 3]> = indices
        .par_chunks(3)
        .filter(|face| face.iter().any(|&vertex| divided[vertex as usize]))
        .map(|face| [face[0], face[1], face[2]])
        .collect();
    let mut affected = vec![false; divided.len()];
    for &vertex in around.as_flattened() {
        affected[vertex as usize] = true;
    }
    let mut corners: Vec<(u32, u32)> = indices
        .par_iter()
        .enumerate()
        .filter(|(_, vertex)| affected[**vertex as usize])
        .map(|(corner, &vertex)| (vertex, corner as u32))
        .collect();
    corners.par_sort_unstable();
    let mut copies = Vec::new();
    let mut fan = Vec::new();
    for around in corners.chunk_by(|a, b| a.0 == b.0) {
        let mut rest: Vec<_> = around
            .iter()
            .map(|&(_, corner)| {
                let next = indices[crate::trimesh::next(corner) as usize];
                let previous = indices[crate::trimesh::prev(corner) as usize];
                (corner, next, previous)
            })
            .collect();
        // The first fan keeps the vertex.
        let mut first = true;
        while let Some(corner) = rest.pop() {
            fan.clear();
            fan.push(corner);
            let mut at = 0;
            while let Some(&(_, next, previous)) = fan.get(at) {
                at += 1;
                let mut other = 0;
                while other < rest.len() {
                    if rest[other].2 == next || rest[other].1 == previous {
                        fan.push(rest.swap_remove(other));
                    } else {
                        other += 1;
                    }
                }
            }
            if !std::mem::replace(&mut first, false) {
                let copy = (divided.len() + copies.len()) as u32;
                for &(corner, ..) in &fan {
                    indices[corner as usize] = copy;
                }
                copies.push(around[0].0 as usize);
            }
        }
    }
    copies
}

/// Triangles in the order in which a wireframe of four-sided faces expects them: every
/// two that follow each other are one face. An empty triangle stands beside one that is
/// alone, so that it keeps all its edges.
fn in_quads(mesh: &TriMesh, corners: &[[u32; 3]]) -> Vec<[u32; 3]> {
    let mut ordered = Vec::with_capacity(corners.len() + corners.len() / 8);
    for (face, own) in corners.iter().enumerate() {
        match mesh.other_half(face as u32) {
            Some(half) if half as usize > face => ordered.extend([*own, corners[half as usize]]),
            Some(_) => {}
            None => ordered.extend([*own, [own[0]; 3]]),
        }
    }
    ordered
}

fn triangle_mesh(
    usage: RenderAssetUsages,
    positions: Vec<Vec3>,
    normals: Vec<Vec3>,
    uvs: Vec<Vec2>,
    indices: Indices,
) -> Mesh {
    let points = |values| bytemuck::allocation::cast_vec::<Vec3, [f32; 3]>(values);
    let mut mesh = Mesh::new(PrimitiveTopology::TriangleList, usage);
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, points(positions));
    mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, points(normals));
    let uvs = bytemuck::allocation::cast_vec::<Vec2, [f32; 2]>(uvs);
    mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, uvs);
    mesh.insert_indices(indices);
    mesh
}

impl ChunkedMesh {
    /// Render meshes of all chunks that changed since the last call. Masked areas
    /// are darkened through vertex colors.
    pub fn take_changed_meshes(&mut self) -> Vec<(ChunkId, Mesh)> {
        self.take_changed_meshes_moved(None)
    }

    /// The same with the surface where painted height moves it, if any. The normals
    /// stay those of the sculpted surface: the shading of the height is up to the
    /// material, which knows more of it than the vertices.
    pub fn take_changed_meshes_moved(
        &mut self,
        displacement: Option<&Displacement>,
    ) -> Vec<(ChunkId, Mesh)> {
        let changed: BTreeSet<ChunkId> = self.dirty_chunks().into_iter().collect();
        let meshes = match displacement {
            None => {
                let shown: Vec<_> = Shown::of(self, &changed).into_iter().collect();
                let meshes = shown.into_par_iter().map(|(id, shown)| {
                    let chunk = &self.chunks[&id];
                    (id, Self::chunk_mesh(chunk, shown, chunk.mesh.positions()))
                });
                meshes.collect()
            }
            Some(displacement) => {
                let shown = Shown::of(self, &around(self, changed.iter().copied()));
                let sides = Sides::of(self, &shown);
                let meshes = changed.par_iter().map(|id| {
                    let (chunk, shown) = (&self.chunks[id], &shown[id]);
                    let places = sides.places(chunk, shown, displacement);
                    (*id, Self::chunk_mesh(chunk, shown.clone(), &places))
                });
                meshes.collect()
            }
        };
        for chunk in self.chunks.values_mut() {
            chunk.clear_dirty();
        }
        meshes
    }

    fn chunk_mesh(chunk: &MeshChunk, mut shown: Shown, positions: &[Vec3]) -> Mesh {
        let quads = chunk.mesh.has_quads();
        if quads {
            shown.corners = in_quads(&chunk.mesh, &shown.corners);
        }
        let count = shown.sources.len();
        let indices = match u16::try_from(count) {
            // The wireframe of four-sided faces reads indices of 32 bits only.
            Ok(_) if !quads => {
                let corners = shown.corners.as_flattened().iter();
                Indices::U16(corners.map(|&index| index as u16).collect())
            }
            _ => Indices::U32(shown.corners.into_flattened()),
        };
        let mut mesh = triangle_mesh(
            RenderAssetUsages::RENDER_WORLD,
            shown
                .sources
                .iter()
                .map(|&v| positions[v as usize])
                .collect(),
            shown.normals,
            shown.uvs,
            indices,
        );
        if chunk.mesh.masks().is_some() {
            let shade = |&vertex: &u32| {
                let light = 1.0 - MASK_SHADE * chunk.mesh.mask(vertex);
                [light, light, light, 1.0]
            };
            let colors: Vec<[f32; 4]> = shown.sources.iter().map(shade).collect();
            mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, colors);
        }
        mesh
    }

    /// Estimate the space to join chunks into a render mesh. Account for the
    /// copies at hard edges and UV splits without building the display arrays.
    pub fn render_workspace(&self) -> painting::memory::Workspace {
        use painting::memory::Workspace;
        let parts = self.chunks.par_iter().map(|(_, chunk)| {
            let mesh = &chunk.mesh;
            let count = mesh.vertex_count();
            let hard = mesh.has_hard();
            let mut hard_corners = 0;
            let mut splits = 0;
            if hard || mesh.uvs().is_some() {
                for (corner, &vertex) in mesh.triangles().as_flattened().iter().enumerate() {
                    let first = mesh.outgoing[vertex as usize];
                    let crease = hard && mesh.is_hard(vertex);
                    hard_corners += usize::from(crease);
                    if first != corner as u32
                        && (crease || mesh.uv(first) != mesh.uv(corner as u32))
                    {
                        splits += 1;
                    }
                }
            }
            let mut output = Workspace::default();
            let mut scratch = Workspace::default();
            let copies = count.saturating_add(splits);
            output.keep::<(Vec3, Vec3, Vec2)>(copies);
            output.keep::<[u32; 3]>(mesh.face_count());
            // One Shown per chunk, vertex numbering and flags, and the
            // sorted corner and normal tables for creases.
            scratch.keep::<(u32, Vec3, Vec2)>(copies);
            scratch.keep::<[u32; 3]>(mesh.face_count());
            scratch.keep::<(u32, u8)>(copies);
            scratch.keep::<((u32, u32), (u32, Vec3))>(hard_corners);
            output.temporary = scratch.bytes();
            output
        });
        // Shown values from all chunks overlap until the join begins.
        parts.reduce(Workspace::default, |a, b| Workspace {
            retained: a.retained.saturating_add(b.retained),
            temporary: a.temporary.saturating_add(b.temporary),
        })
    }

    /// The complete surface as one mesh. It looks exactly like the chunks, except
    /// that masked areas are not darkened.
    pub fn to_bevy_mesh(&self) -> Mesh {
        let hard = hard_corners(self.chunks.values().map(|chunk| &**chunk));
        let shown: Vec<_> = self
            .chunks
            .par_iter()
            .map(|(_, chunk)| Shown::new(self, chunk, &hard))
            .collect();
        drop(hard);
        let surface = self.numbering();
        let chunks: Vec<_> = self
            .chunks
            .values()
            .zip(shown)
            .zip(surface.numbers)
            .collect();
        let total = surface.total as usize;
        // Vertices that several corners with different attributes come from.
        // Count variants already found inside chunks. Shared vertices cover
        // differences between chunks, so one seam cannot double every array.
        let capacity = chunks
            .iter()
            .map(|((_, shown), _)| shown.sources.len())
            .sum();
        let mut divided = Vec::with_capacity(capacity);
        let mut positions = Vec::with_capacity(capacity);
        let mut normals = Vec::with_capacity(capacity);
        let mut uvs = Vec::with_capacity(capacity);
        divided.resize(total, false);
        positions.resize(total, Vec3::ZERO);
        normals.resize(total, Vec3::ZERO);
        uvs.resize(total, Vec2::ZERO);
        for ((chunk, shown), numbers) in &chunks {
            for (vertex, &number) in numbers.iter().enumerate() {
                if chunk.owns(vertex as u32) {
                    positions[number as usize] = chunk.mesh.positions()[vertex];
                    normals[number as usize] = shown.normals[vertex];
                    uvs[number as usize] = shown.uvs[vertex];
                }
            }
        }
        // Copies with other attributes than the owner shows follow at the end.
        let mut indices = Vec::with_capacity(self.total_face_count() * 3);
        for ((chunk, shown), numbers) in chunks {
            let place: Vec<u32> = shown
                .sources
                .iter()
                .enumerate()
                .map(|(index, &vertex)| {
                    let (normal, uv) = (shown.normals[index], shown.uvs[index]);
                    let number = numbers[vertex as usize];
                    let same = normals[number as usize] == normal && uvs[number as usize] == uv;
                    if index < chunk.vertex_count() && same {
                        return number;
                    }
                    divided[number as usize] = true;
                    divided.push(true);
                    positions.push(chunk.mesh.positions()[vertex as usize]);
                    normals.push(normal);
                    uvs.push(uv);
                    positions.len() as u32 - 1
                })
                .collect();
            let corners = shown.corners.as_flattened().iter();
            indices.extend(corners.map(|&index| place[index as usize]));
        }
        if positions.len() != total {
            let copies = separate_fans(&mut indices, &divided);
            positions.reserve_exact(copies.len());
            normals.reserve_exact(copies.len());
            uvs.reserve_exact(copies.len());
            for vertex in copies {
                positions.push(positions[vertex]);
                normals.push(normals[vertex]);
                uvs.push(uvs[vertex]);
            }
        }
        triangle_mesh(
            RenderAssetUsages::default(),
            positions,
            normals,
            uvs,
            Indices::U32(indices),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        BrushInput, BrushPreset, PipelineConfig, SculptingPipeline, TessellationConfig,
        TessellationMode, test_mesh,
    };
    use bevy::mesh::VertexAttributeValues;
    use bevy::prelude::{Cuboid, Meshable, Sphere};

    type Corner = [u32; 8];

    /// Every triangle with its positions, normals and UVs, in canonical order.
    fn shown<'a>(meshes: impl IntoIterator<Item = &'a Mesh>) -> Vec<[Corner; 3]> {
        let mut triangles: Vec<[Corner; 3]> = Vec::new();
        for mesh in meshes {
            let read = |attribute| match mesh.attribute(attribute) {
                Some(VertexAttributeValues::Float32x3(values)) => values,
                _ => panic!("missing attribute"),
            };
            let (positions, normals) =
                (read(Mesh::ATTRIBUTE_POSITION), read(Mesh::ATTRIBUTE_NORMAL));
            let Some(VertexAttributeValues::Float32x2(uvs)) = mesh.attribute(Mesh::ATTRIBUTE_UV_0)
            else {
                panic!("missing UVs")
            };
            let indices: Vec<_> = mesh.indices().unwrap().iter().collect();
            triangles.extend(indices.as_chunks::<3>().0.iter().map(|corners| {
                let mut triangle: [Corner; 3] = std::array::from_fn(|c| {
                    let i = corners[c];
                    let (p, n, uv) = (positions[i], normals[i], uvs[i]);
                    [p[0], p[1], p[2], n[0], n[1], n[2], uv[0], uv[1]].map(f32::to_bits)
                });
                let first = (0..3).min_by_key(|&c| triangle[c]).unwrap();
                triangle.rotate_left(first);
                triangle
            }));
        }
        triangles.sort_unstable();
        triangles
    }

    /// Meshes by chunk, updated like the entities of the application.
    fn follow(live: &mut BTreeMap<ChunkId, Mesh>, mesh: &mut ChunkedMesh) -> usize {
        let changed = mesh.take_changed_meshes();
        let count = changed.len();
        live.extend(changed);
        live.retain(|id, _| mesh.chunks.contains_key(id));
        assert_eq!(live.len(), mesh.chunk_count());
        assert!(mesh.dirty_chunks().is_empty());
        count
    }

    #[test]
    fn incremental_updates_show_exactly_the_live_surface() {
        // A UV sphere has seams and poles with several UVs per vertex.
        let mut mesh = test_mesh(&Sphere::new(1.0).mesh().uv(48, 24), 300);
        let mut live = BTreeMap::new();
        assert_eq!(follow(&mut live, &mut mesh), mesh.chunk_count());
        assert_eq!(shown(live.values()), shown([&mesh.to_bevy_mesh()]));

        let mut pipeline = SculptingPipeline::with_config(
            BrushPreset {
                radius: 0.3,
                ..BrushPreset::push()
            },
            PipelineConfig {
                tessellation_enabled: false,
                tessellation_config: TessellationConfig {
                    mode: TessellationMode::BudgetCurvature,
                    curvature_split_threshold: 0.01,
                    ..Default::default()
                },
                ..Default::default()
            },
        );
        for step in 0..24 {
            pipeline.config.tessellation_enabled = step % 3 == 2;
            let angle = step as f32 * 0.4;
            let position = Vec3::new(angle.cos(), 0.3 * angle.sin(), angle.sin()).normalize();
            let input = BrushInput {
                position,
                normal: position,
                pressure: 1.0,
                timestamp_ms: step,
            };
            pipeline.begin_stroke(1, input);
            assert!(pipeline.process_input(input, &mut mesh).vertices_modified > 0);
            follow(&mut live, &mut mesh);
            if step % 5 == 4 {
                pipeline.cancel_stroke(&mut mesh);
            } else {
                assert!(pipeline.end_stroke(&mut mesh).rejected.is_none());
            }
            follow(&mut live, &mut mesh);
            assert_eq!(shown(live.values()), shown([&mesh.to_bevy_mesh()]));
            if step % 7 == 6 {
                pipeline.restore_history(&mut mesh, false).unwrap();
                follow(&mut live, &mut mesh);
                assert_eq!(shown(live.values()), shown([&mesh.to_bevy_mesh()]));
            }
        }
        assert_eq!(follow(&mut live, &mut mesh), 0);
    }

    #[test]
    fn a_joined_mesh_shares_its_vertices_and_reads_back_the_same() {
        let source = Sphere::new(1.0).mesh().uv(48, 24);
        let joined = test_mesh(&source, 300).to_bevy_mesh();
        assert!(joined.count_vertices() <= source.count_vertices() + 100);
        let again = test_mesh(&joined, 200).to_bevy_mesh();
        assert_eq!(shown([&joined]), shown([&again]));
    }

    #[test]
    fn hard_edges_stay_hard_outside_the_stroke_and_flat_sides_stay_flat() {
        let source = Mesh::from(Cuboid::new(1.0, 1.0, 1.0));
        for max_faces in [3000, 3] {
            let mut mesh = test_mesh(&source, max_faces);
            let mut live = BTreeMap::new();
            follow(&mut live, &mut mesh);
            // Entering sculpt mode does not change how the cube looks.
            assert_eq!(shown(live.values()), shown([&source]));
            let mut pipeline = SculptingPipeline::new(BrushPreset {
                radius: 0.15,
                ..BrushPreset::pull()
            });
            for stroke in 0..3 {
                let input = |step: u64| BrushInput {
                    position: Vec3::new(-0.1 + 0.05 * step as f32, 0.4 - 0.05 * stroke as f32, 0.5),
                    normal: Vec3::Z,
                    pressure: 1.0,
                    timestamp_ms: step,
                };
                pipeline.begin_stroke(stroke + 1, input(0));
                for step in 0..5 {
                    pipeline.process_input(input(step), &mut mesh);
                    follow(&mut live, &mut mesh);
                }
                assert!(pipeline.end_stroke(&mut mesh).rejected.is_none());
                follow(&mut live, &mut mesh);
                assert_eq!(shown(live.values()), shown([&mesh.to_bevy_mesh()]));
            }
            // The brush reached the front and the top near it. The rest of the cube
            // still has flat sides that are lit as such.
            let mut untouched = 0;
            for corners in shown(live.values()) {
                let read = |c: &Corner, i: usize| {
                    Vec3::from_array([c[i], c[i + 1], c[i + 2]].map(f32::from_bits))
                };
                let [a, b, c] = [0, 1, 2].map(|i| read(&corners[i], 0));
                let area = (b - a).cross(c - a);
                if area.length() < 1e-3 * (b - a).length_squared().max((c - a).length_squared()) {
                    continue; // Too thin to have a direction of its own.
                }
                let face = area.normalize();
                if a.max(b).max(c).z < 0.3 {
                    untouched += 1;
                    for corner in &corners {
                        let normal = read(corner, 3);
                        assert!(normal.dot(face) > 0.999, "{face} is lit as {normal}");
                    }
                }
            }
            assert!(untouched >= 8);
        }
    }

    #[test]
    fn alternating_texture_corners_do_not_pinch_the_joined_mesh() {
        // Four faces around a center whose texture coordinate alternates.
        let ring = [Vec3::X, Vec3::Y, Vec3::NEG_X, Vec3::NEG_Y];
        let (mut positions, mut uvs) = (Vec::new(), Vec::new());
        for side in 0..4 {
            for (at, uv) in [
                (Vec3::ZERO, Vec2::splat((side % 2) as f32)),
                (ring[side], ring[side].truncate()),
                (ring[(side + 1) % 4], ring[(side + 1) % 4].truncate()),
            ] {
                positions.push(at.to_array());
                uvs.push(uv.to_array());
            }
        }
        let mut source = Mesh::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::default(),
        );
        source.insert_attribute(Mesh::ATTRIBUTE_NORMAL, vec![[0.0, 0.0, 1.0]; 12]);
        source.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
        source.insert_attribute(Mesh::ATTRIBUTE_UV_0, uvs);
        source.insert_indices(Indices::U32((0..12).collect()));
        let mesh = test_mesh(&source, 100);
        assert_eq!(mesh.total_vertex_count(), 5);
        let joined = mesh.to_bevy_mesh();
        assert_eq!(shown([&joined]), shown([&source]));
        // Without a shared edge, the faces share no vertex either.
        assert_eq!(joined.count_vertices(), 12);
        painting::half_edge::HalfEdgeMesh::from_bevy_mesh(&joined).unwrap();
    }

    #[test]
    fn a_small_dab_updates_only_nearby_chunks() {
        let mut mesh = test_mesh(&Sphere::new(1.0).mesh().uv(96, 48), 500);
        mesh.take_changed_meshes();
        let mut pipeline = SculptingPipeline::with_config(
            BrushPreset {
                radius: 0.1,
                ..BrushPreset::push()
            },
            PipelineConfig {
                tessellation_enabled: false,
                ..Default::default()
            },
        );
        let input = BrushInput {
            position: Vec3::X,
            normal: Vec3::X,
            pressure: 1.0,
            timestamp_ms: 0,
        };
        pipeline.begin_stroke(1, input);
        pipeline.process_input(input, &mut mesh);
        let changed = mesh.take_changed_meshes().len();
        assert!((1..=6).contains(&changed), "{changed}");
        assert!(mesh.chunk_count() > 20);
    }

    #[test]
    fn a_mask_darkens_only_the_chunks_that_have_one() {
        let mut mesh = test_mesh(&Sphere::new(1.0).mesh().uv(48, 24), 300);
        let id = *mesh.chunks.keys().next().unwrap();
        mesh.chunks.get_mut(&id).unwrap().mesh.set_mask(3, 1.0);
        for (chunk, mesh) in mesh.take_changed_meshes() {
            let colors = mesh.attribute(Mesh::ATTRIBUTE_COLOR);
            assert_eq!(colors.is_some(), chunk == id);
            if let Some(VertexAttributeValues::Float32x4(colors)) = colors {
                assert!(colors[3][0] < 0.5 && colors[4][0] == 1.0);
            }
        }
    }

    #[test]
    fn four_sided_faces_are_shown_as_their_wireframe_reads_them() {
        let sphere = ChunkedMesh::from_bevy_mesh(&Sphere::new(1.0).mesh().uv(32, 16)).unwrap();
        let settings = crate::FlowSettings {
            faces: 200,
            ..Default::default()
        };
        let mut quads = crate::flow(&sphere, &settings, &[]).unwrap();
        for (_, mesh) in quads.take_changed_meshes() {
            let Some(Indices::U32(indices)) = mesh.indices() else {
                panic!("the shader cannot read other indices")
            };
            assert_eq!(indices.len() % 6, 0);
        }
    }
}
