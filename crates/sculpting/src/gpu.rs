//! The render mesh of a sculpted surface.
//!
//! One Bevy mesh shows every chunk, so materials, picking and selection keep
//! seeing a single object. Each chunk owns a segment of the vertex buffers with
//! room to grow. A dab that only moves vertices rewrites those vertices, and a
//! topology change rewrites the segments of the changed chunks.
//!
//! Vertices are shared between faces and duplicated only where a UV seam gives one
//! vertex several texture coordinates, or a hard edge several normals.

use crate::chunking::{ChunkId, ChunkedMesh, MeshChunk, SharedChunk};
use bevy::asset::RenderAssetUsages;
use bevy::mesh::{Indices, Mesh, PrimitiveTopology, VertexAttributeValues};
use glam::{Vec2, Vec3};
use painting::half_edge::{FaceId, VertexId, shading_normal};
use std::collections::{HashMap, HashSet};

/// What one [`RenderMesh::sync`] had to do.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct SyncResult {
    /// Chunks whose segment was rewritten.
    pub chunks_rebuilt: usize,
    /// Render vertices rewritten in chunks that kept their topology.
    pub vertices_patched: usize,
    /// Whether segments changed place, which copies the vertex buffers once.
    pub segments_moved: bool,
}

/// The place of one chunk in the render buffers.
#[derive(Debug, Clone, Default)]
struct Segment {
    start: u32,
    capacity: u32,
    /// The chunk vertex shown by each used render vertex. The first ones follow
    /// the chunk's own numbering; copies for further UVs come after them.
    sources: Vec<VertexId>,
    /// Render vertices of a chunk vertex beyond its first.
    extra: HashMap<VertexId, Vec<u32>>,
    /// Triangle corners, relative to `start`.
    corners: Vec<u32>,
    uvs: Vec<Vec2>,
    /// Normals of render vertices at hard edges, by render vertex.
    hard: HashMap<u32, Vec3>,
}

/// The faces around each hard vertex of one chunk, with the place of the corner
/// in the chunk's triangle list.
type Fans = HashMap<VertexId, Vec<(FaceId, u32)>>;

fn fans(chunk: &MeshChunk) -> Fans {
    let vertices = chunk.mesh.vertices();
    let mut fans = Fans::new();
    if !vertices.iter().any(|vertex| vertex.hard) {
        return fans;
    }
    let edges = chunk.mesh.half_edges();
    for (index, face) in chunk.mesh.faces().iter().enumerate() {
        let mut edge = &edges[face.half_edge.0 as usize];
        for corner in 0..3 {
            if vertices[edge.origin.0 as usize].hard {
                fans.entry(edge.origin)
                    .or_default()
                    .push((face.id, index as u32 * 3 + corner));
            }
            edge = &edges[edge.next.0 as usize];
        }
    }
    fans
}

/// Normal of every corner in `fan`, counting the faces of all chunks around it.
fn corner_normals(
    chunks: &ChunkedMesh,
    every: &HashMap<ChunkId, Fans>,
    chunk: &MeshChunk,
    vertex: VertexId,
    fan: &[(FaceId, u32)],
) -> Vec<Vec3> {
    let share = |chunk: &MeshChunk, face, vertex| chunk.mesh.corner_normal(face, vertex);
    let mut around: Vec<Vec3> = fan
        .iter()
        .filter_map(|&(face, _)| share(chunk, face, vertex))
        .collect();
    for peer in chunk.boundary_vertices.get(&vertex).into_iter().flatten() {
        let (Some(chunk), Some(fan)) = (
            chunks.chunks.get(&peer.chunk_id),
            every
                .get(&peer.chunk_id)
                .and_then(|fans| fans.get(&peer.vertex_id)),
        ) else {
            continue;
        };
        around.extend(
            fan.iter()
                .filter_map(|&(face, _)| share(chunk, face, peer.vertex_id)),
        );
    }
    fan.iter()
        .map(|&(face, _)| {
            let face = chunk.mesh.face(face).map_or(Vec3::Y, |face| face.normal);
            shading_normal(face, around.iter().copied())
        })
        .collect()
}

impl Segment {
    fn build(chunks: &ChunkedMesh, every: &HashMap<ChunkId, Fans>, id: ChunkId) -> Self {
        let chunk = &chunks.chunks[&id];
        let mut corner_normal = HashMap::new();
        for (&vertex, fan) in &every[&id] {
            let normals = corner_normals(chunks, every, chunk, vertex, fan);
            corner_normal.extend(fan.iter().map(|&(_, corner)| corner).zip(normals));
        }
        let vertices = chunk.mesh.vertices();
        let edges = chunk.mesh.half_edges();
        let mut segment = Self {
            sources: vertices.iter().map(|vertex| vertex.id).collect(),
            corners: Vec::with_capacity(chunk.face_count() * 3),
            uvs: vec![Vec2::ZERO; vertices.len()],
            ..Self::default()
        };
        let mut seen = vec![false; vertices.len()];
        for face in chunk.mesh.faces() {
            let mut edge = &edges[face.half_edge.0 as usize];
            for _ in 0..3 {
                let vertex = edge.origin;
                let uv = edge
                    .corner_uv
                    .or(vertices[vertex.0 as usize].uv)
                    .unwrap_or(Vec2::ZERO);
                let normal = corner_normal.get(&(segment.corners.len() as u32));
                let shows = |segment: &Segment, index: u32| {
                    segment.uvs[index as usize] == uv && segment.hard.get(&index) == normal
                };
                let index = if !std::mem::replace(&mut seen[vertex.0 as usize], true) {
                    segment.uvs[vertex.0 as usize] = uv;
                    vertex.0
                } else if shows(&segment, vertex.0) {
                    vertex.0
                } else {
                    let mut extra = segment.extra.remove(&vertex).unwrap_or_default();
                    let index = match extra.iter().find(|&&index| shows(&segment, index)) {
                        Some(&index) => index,
                        None => {
                            let index = segment.sources.len() as u32;
                            segment.sources.push(vertex);
                            segment.uvs.push(uv);
                            extra.push(index);
                            index
                        }
                    };
                    segment.extra.insert(vertex, extra);
                    index
                };
                if let Some(&normal) = normal {
                    segment.hard.insert(index, normal);
                }
                segment.corners.push(index);
                edge = &edges[edge.next.0 as usize];
            }
        }
        segment
    }

    /// Update the normals of a changed hard vertex, or refuse if its corners now
    /// share render vertices differently.
    fn update_hard(&mut self, fan: &[(FaceId, u32)], normals: &[Vec3]) -> bool {
        let shown: Vec<_> = fan
            .iter()
            .zip(normals)
            .map(|(&(_, corner), &normal)| (self.corners[corner as usize], normal))
            .collect();
        let uv = |index: u32| self.uvs[index as usize];
        for (i, &(a, normal)) in shown.iter().enumerate() {
            for &(b, other) in &shown[..i] {
                if (a == b) != (normal == other && uv(a) == uv(b)) {
                    return false;
                }
            }
        }
        self.hard.extend(shown);
        true
    }
}

/// Segment sizes are multiples of this, so small growth moves no other segment.
const SEGMENT_STEP: u32 = 256;

/// Keeps a Bevy mesh up to date with a [`ChunkedMesh`].
///
/// The buffers are a function of the current chunks alone, never of the edits that
/// led there: undoing a stroke restores the mesh asset bit for bit.
#[derive(Debug, Default)]
pub struct RenderMesh {
    segments: HashMap<ChunkId, Segment>,
    fans: HashMap<ChunkId, Fans>,
    /// Length of the vertex buffers, including room to grow.
    length: u32,
}

impl RenderMesh {
    /// Whether this object has laid out a mesh yet.
    pub fn is_empty(&self) -> bool {
        self.segments.is_empty()
    }

    /// Write the pending changes of `chunks` into `target` and clear their flags.
    /// A target this object did not write before is laid out completely.
    pub fn sync(&mut self, chunks: &mut ChunkedMesh, target: &mut Mesh) -> SyncResult {
        if self.is_empty()
            || target.count_vertices() != self.length as usize
            || !matches!(target.indices(), Some(Indices::U32(_)))
        {
            self.segments.clear();
            *target = Mesh::new(
                PrimitiveTopology::TriangleList,
                RenderAssetUsages::default(),
            );
            target.insert_attribute(Mesh::ATTRIBUTE_POSITION, Vec::<[f32; 3]>::new());
            target.insert_attribute(Mesh::ATTRIBUTE_NORMAL, Vec::<[f32; 3]>::new());
            target.insert_attribute(Mesh::ATTRIBUTE_UV_0, Vec::<[f32; 2]>::new());
        }

        let mut result = SyncResult::default();
        let mut rebuilt: HashSet<ChunkId> = chunks
            .chunks
            .iter()
            .filter(|(id, chunk)| chunk.topology_changed || !self.segments.contains_key(id))
            .map(|(&id, _)| id)
            .collect();
        self.fans.retain(|id, _| chunks.chunks.contains_key(id));
        for &id in &rebuilt {
            self.fans.insert(id, fans(&chunks.chunks[&id]));
        }
        for (&id, chunk) in &chunks.chunks {
            if !chunk.dirty || rebuilt.contains(&id) {
                continue;
            }
            let segment = self.segments.get_mut(&id).expect("laid out before");
            let own = &self.fans[&id];
            let mut update = |vertex: &VertexId| {
                own.get(vertex).is_none_or(|fan| {
                    let normals = corner_normals(chunks, &self.fans, chunk, *vertex, fan);
                    segment.update_hard(fan, &normals)
                })
            };
            let kept = own.is_empty()
                || match chunk.changed_vertices() {
                    Some(changed) => changed.iter().all(&mut update),
                    None => own.keys().all(&mut update),
                };
            if kept {
                result.vertices_patched += patch_segment(segment, chunk, target);
            } else {
                rebuilt.insert(id);
            }
        }
        if !rebuilt.is_empty() || self.segments.len() != chunks.chunk_count() {
            result.chunks_rebuilt = rebuilt.len();
            result.segments_moved = self.rebuild(chunks, &rebuilt, target);
        }
        for chunk in chunks.chunks.values_mut() {
            chunk.clear_dirty();
        }
        result
    }

    /// Replace the segments of `rebuilt` chunks, drop those of removed chunks and
    /// move the others if their place changed.
    fn rebuild(
        &mut self,
        chunks: &ChunkedMesh,
        rebuilt: &HashSet<ChunkId>,
        target: &mut Mesh,
    ) -> bool {
        let mut ids: Vec<_> = chunks.chunks.keys().copied().collect();
        ids.sort_unstable_by_key(|id| id.0);
        let mut old = std::mem::take(&mut self.segments);
        // Old ranges of the segments which stay valid, by new start.
        let mut kept = Vec::new();
        let old_length = std::mem::take(&mut self.length);
        for id in &ids {
            let (mut segment, place) = match old.remove(id) {
                Some(segment) if !rebuilt.contains(id) => {
                    let place = Some(segment.start);
                    (segment, place)
                }
                _ => (Segment::build(chunks, &self.fans, *id), None),
            };
            segment.start = self.length;
            segment.capacity = (segment.sources.len() as u32).next_multiple_of(SEGMENT_STEP);
            self.length += segment.capacity;
            if let Some(place) = place {
                kept.push((place, segment.start, segment.capacity));
            }
            self.segments.insert(*id, segment);
        }
        let moved = self.length != old_length || kept.iter().any(|&(from, to, _)| from != to);
        let length = self.length as usize;
        for attribute in [Mesh::ATTRIBUTE_POSITION, Mesh::ATTRIBUTE_NORMAL] {
            let normals = attribute.id == Mesh::ATTRIBUTE_NORMAL.id;
            if let Some(VertexAttributeValues::Float32x3(values)) = target.attribute_mut(attribute)
            {
                if moved {
                    *values = relocate(values, length, &kept);
                }
                for id in rebuilt {
                    let segment = &self.segments[id];
                    let vertices = chunks.chunks[id].mesh.vertices();
                    segment.write(values, |vertex, index| {
                        let vertex = &vertices[vertex.0 as usize];
                        if normals {
                            segment.normal(index, vertex.normal).to_array()
                        } else {
                            vertex.position.to_array()
                        }
                    });
                }
            }
        }
        if let Some(VertexAttributeValues::Float32x2(values)) =
            target.attribute_mut(Mesh::ATTRIBUTE_UV_0)
        {
            if moved {
                *values = relocate(values, length, &kept);
            }
            for id in rebuilt {
                let segment = &self.segments[id];
                segment.write(values, |_, index| segment.uvs[index].to_array());
            }
        }

        // The index buffer holds no gaps: consumers of the mesh see exactly the
        // faces of the surface. Copying it costs less than the upload that follows.
        let mut indices = match target.remove_indices() {
            Some(Indices::U32(indices)) => indices,
            _ => Vec::new(),
        };
        indices.clear();
        for id in &ids {
            let segment = &self.segments[id];
            indices.extend(segment.corners.iter().map(|corner| segment.start + corner));
        }
        target.insert_indices(Indices::U32(indices));
        moved
    }
}

impl Segment {
    /// The normal shown by a render vertex of a chunk vertex with normal `smooth`.
    fn normal(&self, index: usize, smooth: Vec3) -> Vec3 {
        if self.hard.is_empty() {
            return smooth;
        }
        *self.hard.get(&(index as u32)).unwrap_or(&smooth)
    }

    /// Fill this segment's range. Unused vertices repeat the first one, so they
    /// never enlarge the bounds of the mesh.
    fn write<T: Copy>(&self, values: &mut [T], value: impl Fn(VertexId, usize) -> T) {
        let start = self.start as usize;
        let slots = &mut values[start..start + self.capacity as usize];
        for (index, slot) in slots.iter_mut().enumerate() {
            let index = if index < self.sources.len() { index } else { 0 };
            *slot = value(self.sources[index], index);
        }
    }
}

/// Copy the kept `(from, to, length)` ranges into buffers of a new layout.
fn relocate<T: Copy + Default>(old: &[T], length: usize, kept: &[(u32, u32, u32)]) -> Vec<T> {
    let mut new = vec![T::default(); length];
    for &(from, to, count) in kept {
        let (from, to, count) = (from as usize, to as usize, count as usize);
        new[to..to + count].copy_from_slice(&old[from..from + count]);
    }
    new
}

/// Rewrite the moved vertices of a chunk which kept its topology.
fn patch_segment(segment: &Segment, chunk: &SharedChunk, target: &mut Mesh) -> usize {
    let every: Vec<VertexId>;
    let changed = match chunk.changed_vertices() {
        Some(changed) => changed,
        None => {
            every = chunk
                .mesh
                .vertices()
                .iter()
                .map(|vertex| vertex.id)
                .collect();
            &every
        }
    };
    let mut written = 0;
    for attribute in [Mesh::ATTRIBUTE_POSITION, Mesh::ATTRIBUTE_NORMAL] {
        let normals = attribute.id == Mesh::ATTRIBUTE_NORMAL.id;
        let Some(VertexAttributeValues::Float32x3(values)) = target.attribute_mut(attribute) else {
            continue;
        };
        let start = segment.start as usize;
        let slots = &mut values[start..start + segment.capacity as usize];
        written = 0;
        for &id in changed {
            let Some(vertex) = chunk.mesh.vertex(id) else {
                continue;
            };
            let value = |index: usize| {
                if normals {
                    segment.normal(index, vertex.normal).to_array()
                } else {
                    vertex.position.to_array()
                }
            };
            slots[id.0 as usize] = value(id.0 as usize);
            written += 1;
            for &index in segment.extra.get(&id).into_iter().flatten() {
                slots[index as usize] = value(index as usize);
                written += 1;
            }
            if id == segment.sources[0] {
                slots[segment.sources.len()..].fill(value(0));
            }
        }
    }
    written
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        BrushInput, BrushPreset, PartitionConfig, PipelineConfig, SculptingPipeline,
        TessellationConfig, TessellationMode, partition_mesh,
    };
    use bevy::prelude::{Meshable, Sphere};
    use glam::Vec3;
    use painting::half_edge::HalfEdgeMesh;

    type Corner = [u32; 8];

    /// Every triangle with its positions, normals and UVs, in canonical order.
    fn shown(mesh: &Mesh) -> Vec<[Corner; 3]> {
        let read = |attribute| match mesh.attribute(attribute) {
            Some(VertexAttributeValues::Float32x3(values)) => values.clone(),
            _ => panic!("missing attribute"),
        };
        let (positions, normals) = (read(Mesh::ATTRIBUTE_POSITION), read(Mesh::ATTRIBUTE_NORMAL));
        let Some(VertexAttributeValues::Float32x2(uvs)) = mesh.attribute(Mesh::ATTRIBUTE_UV_0)
        else {
            panic!("missing UVs")
        };
        let indices: Vec<_> = mesh.indices().unwrap().iter().collect();
        let mut triangles: Vec<_> = indices
            .chunks_exact(3)
            .map(|corners| {
                let mut triangle: [Corner; 3] = std::array::from_fn(|c| {
                    let i = corners[c];
                    let (p, n, uv) = (positions[i], normals[i], uvs[i]);
                    [p[0], p[1], p[2], n[0], n[1], n[2], uv[0], uv[1]].map(f32::to_bits)
                });
                let first = (0..3).min_by_key(|&c| triangle[c]).unwrap();
                triangle.rotate_left(first);
                triangle
            })
            .collect();
        triangles.sort_unstable();
        triangles
    }

    fn expected(chunks: &ChunkedMesh) -> Vec<[Corner; 3]> {
        let mut triangles = Vec::new();
        for chunk in chunks.chunks.values() {
            triangles.extend(shown(&chunk.mesh.to_bevy_mesh()));
        }
        triangles.sort_unstable();
        triangles
    }

    #[test]
    fn incremental_updates_show_exactly_the_live_surface() {
        // A UV sphere has seams and poles with several UVs per vertex.
        let source = Sphere::new(1.0).mesh().uv(48, 24);
        let mut mesh = partition_mesh(
            &HalfEdgeMesh::from_bevy_mesh_welded(&source).unwrap(),
            &PartitionConfig {
                target_faces: 150,
                min_faces: 50,
                max_faces: 300,
            },
        );
        let mut render = RenderMesh::default();
        let mut target = Mesh::from(Sphere::new(1.0));
        assert!(render.sync(&mut mesh, &mut target).segments_moved);
        assert_eq!(shown(&target), expected(&mesh));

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
                chunk_config: mesh.config.clone(),
                ..Default::default()
            },
        );
        let (mut patched, mut rebuilt) = (0, 0);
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
            for ending in [false, true] {
                if ending {
                    if step % 5 == 4 {
                        pipeline.cancel_stroke(&mut mesh);
                    } else {
                        assert!(pipeline.end_stroke(&mut mesh).rejected.is_none());
                    }
                }
                let result = render.sync(&mut mesh, &mut target);
                patched += result.vertices_patched;
                rebuilt += result.chunks_rebuilt;
                assert_eq!(shown(&target), expected(&mesh), "step {step}");
                assert!(mesh.dirty_chunks().is_empty());
                // The asset depends on the surface, not on the edits behind it.
                let mut fresh = Mesh::from(Sphere::new(1.0));
                RenderMesh::default().sync(&mut mesh.clone(), &mut fresh);
                for attribute in [
                    Mesh::ATTRIBUTE_POSITION,
                    Mesh::ATTRIBUTE_NORMAL,
                    Mesh::ATTRIBUTE_UV_0,
                ] {
                    assert_eq!(target.attribute(attribute), fresh.attribute(attribute));
                }
                assert!(
                    target
                        .indices()
                        .unwrap()
                        .iter()
                        .eq(fresh.indices().unwrap().iter())
                );
            }
            if step % 7 == 6 {
                pipeline.restore_history(&mut mesh, false).unwrap();
                render.sync(&mut mesh, &mut target);
                assert_eq!(shown(&target), expected(&mesh), "undo at step {step}");
            }
        }
        assert!(patched > 0 && rebuilt > 0);
        assert_eq!(render.sync(&mut mesh, &mut target), SyncResult::default());
    }

    #[test]
    fn hard_edges_stay_hard_outside_the_stroke_and_flat_sides_stay_flat() {
        let source = Mesh::from(bevy::prelude::Cuboid::new(1.0, 1.0, 1.0));
        let imported = HalfEdgeMesh::from_bevy_mesh_welded(&source).unwrap();
        let corners: Vec<_> = imported.vertices().iter().filter(|v| v.hard).collect();
        assert_eq!(corners.len(), 8);
        for vertex in corners {
            assert!(vertex.normal.dot(vertex.position.normalize()) > 0.8);
        }
        let mut mesh = partition_mesh(&imported, &PartitionConfig::default());
        let mut render = RenderMesh::default();
        let mut target = Mesh::from(Sphere::new(1.0));
        render.sync(&mut mesh, &mut target);
        // Entering sculpt mode does not change how the cube looks.
        let attributes = |mesh: &Mesh| {
            let mut corners = shown(mesh).concat();
            corners.sort_unstable();
            corners.dedup();
            corners
        };
        assert_eq!(attributes(&target), attributes(&source));

        let mut pipeline = SculptingPipeline::with_config(
            BrushPreset {
                radius: 0.15,
                ..BrushPreset::pull()
            },
            PipelineConfig {
                tessellation_enabled: true,
                ..Default::default()
            },
        );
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
                render.sync(&mut mesh, &mut target);
            }
            assert!(pipeline.end_stroke(&mut mesh).rejected.is_none());
            render.sync(&mut mesh, &mut target);
            assert_eq!(
                shown(&target),
                shown(&crate::merge_chunks(&mesh).mesh.to_bevy_mesh())
            );
            let mut fresh = Mesh::from(Sphere::new(1.0));
            RenderMesh::default().sync(&mut mesh.clone(), &mut fresh);
            assert_eq!(
                target.attribute(Mesh::ATTRIBUTE_NORMAL),
                fresh.attribute(Mesh::ATTRIBUTE_NORMAL)
            );
        }
        // The brush reached the front and the top near it. The rest of the cube
        // still has flat sides that are lit as such.
        let mut untouched = 0;
        for corners in shown(&target) {
            let read = |c: &Corner, i: usize| {
                Vec3::new(
                    f32::from_bits(c[i]),
                    f32::from_bits(c[i + 1]),
                    f32::from_bits(c[i + 2]),
                )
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

    #[test]
    fn a_small_dab_patches_only_nearby_vertices() {
        let source = Sphere::new(1.0).mesh().uv(96, 48);
        let mut mesh = partition_mesh(
            &HalfEdgeMesh::from_bevy_mesh_welded(&source).unwrap(),
            &PartitionConfig::default(),
        );
        let mut render = RenderMesh::default();
        let mut target = Mesh::from(Sphere::new(1.0));
        render.sync(&mut mesh, &mut target);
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
        let result = render.sync(&mut mesh, &mut target);
        assert_eq!(result.chunks_rebuilt, 0);
        assert!((1..200).contains(&result.vertices_patched), "{result:?}");
    }
}
