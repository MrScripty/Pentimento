//! Ray queries against the live sculpted surface.
//!
//! Chunk bounds are maintained by every edit, so a query only visits triangles in
//! the chunks the ray enters, nearest first, and can never see stale geometry.

use super::{Aabb, ChunkId, ChunkedMesh, MeshChunk};
use glam::Vec3;
use painting::half_edge::FaceId;

/// Nearest intersection of a ray with the surface, in mesh-local space.
#[derive(Debug, Clone, Copy)]
pub struct SurfaceHit {
    pub position: Vec3,
    /// Interpolated unit vertex normal, or the face normal at hard edges and where
    /// interpolation vanishes.
    pub normal: Vec3,
    /// Multiple of the query direction from the origin to the hit.
    pub distance: f32,
    pub chunk: ChunkId,
    pub face: FaceId,
}

impl Aabb {
    /// Ray parameter at which a ray enters this box (0 when starting inside).
    pub fn ray_entry(&self, origin: Vec3, direction: Vec3) -> Option<f32> {
        let (mut enter, mut exit) = (0.0f32, f32::INFINITY);
        for axis in 0..3 {
            let (min, max) = (self.min[axis] - origin[axis], self.max[axis] - origin[axis]);
            if direction[axis] == 0.0 {
                if min > 0.0 || max < 0.0 {
                    return None;
                }
                continue;
            }
            let (a, b) = (min / direction[axis], max / direction[axis]);
            enter = enter.max(a.min(b));
            exit = exit.min(a.max(b));
        }
        // One part in 2^20 absorbs slab rounding for flat boxes.
        (enter <= exit * (1.0 + 1e-6) + f32::MIN_POSITIVE).then_some(enter)
    }
}

impl ChunkedMesh {
    /// Nearest surface point along a ray. `direction` need not be normalized.
    pub fn raycast(&self, origin: Vec3, direction: Vec3) -> Option<SurfaceHit> {
        if !origin.is_finite() || !direction.is_finite() || direction == Vec3::ZERO {
            return None;
        }
        let mut chunks: Vec<_> = self
            .chunks
            .iter()
            .filter_map(|(&id, chunk)| {
                Some((chunk.bounds.ray_entry(origin, direction)?, id, &**chunk))
            })
            .collect();
        chunks.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.1.0.cmp(&b.1.0)));
        let mut best: Option<SurfaceHit> = None;
        for (entry, id, chunk) in chunks {
            if best.is_some_and(|hit| hit.distance < entry) {
                break;
            }
            nearest_in_chunk(id, chunk, origin, direction, &mut best);
        }
        best
    }
}

fn nearest_in_chunk(
    id: ChunkId,
    chunk: &MeshChunk,
    origin: Vec3,
    direction: Vec3,
    best: &mut Option<SurfaceHit>,
) {
    let mut nearest = best.map_or(f32::INFINITY, |hit| hit.distance);
    let mut found = None;
    let vertices = chunk.mesh.vertices();
    for face in chunk.mesh.faces() {
        let Some(corners) = chunk.mesh.get_triangle_vertices(face.id) else {
            continue;
        };
        let [a, b, c] = corners.map(|v| vertices[v.0 as usize].position);
        if let Some((distance, u, v)) = intersect(origin, direction, a, b, c)
            && distance < nearest
        {
            nearest = distance;
            found = Some((face.id, corners, u, v));
        }
    }
    let Some((face, corners, u, v)) = found else {
        return;
    };
    let [a, b, c] = corners.map(|v| &vertices[v.0 as usize]);
    let w = 1.0 - u - v;
    let interpolated = (a.normal * w + b.normal * u + c.normal * v).try_normalize();
    let normal = if interpolated.is_none() || a.hard || b.hard || c.hard {
        (b.position - a.position)
            .cross(c.position - a.position)
            .try_normalize()
            .or(interpolated)
    } else {
        interpolated
    };
    if let Some(normal) = normal {
        *best = Some(SurfaceHit {
            position: a.position * w + b.position * u + c.position * v,
            normal,
            distance: nearest,
            chunk: id,
            face,
        });
    }
}

/// Two-sided Moller-Trumbore. Edges are inclusive with a small tolerance so a ray
/// through a shared edge cannot slip between its two triangles.
#[inline(always)]
fn intersect(origin: Vec3, direction: Vec3, a: Vec3, b: Vec3, c: Vec3) -> Option<(f32, f32, f32)> {
    const EDGE: f32 = 1e-6;
    let edge1 = b - a;
    let edge2 = c - a;
    let h = direction.cross(edge2);
    let determinant = edge1.dot(h);
    // Dense meshes have arbitrarily small triangles: only an exactly singular
    // determinant is rejected, never one that is merely small.
    if determinant == 0.0 {
        return None;
    }
    let f = 1.0 / determinant;
    let s = origin - a;
    let u = f * s.dot(h);
    let q = s.cross(edge1);
    let v = f * direction.dot(q);
    let t = f * edge2.dot(q);
    (u >= -EDGE && v >= -EDGE && u + v <= 1.0 + EDGE && t > 0.0 && t.is_finite())
        .then_some((t, u, v))
}

#[cfg(all(test, feature = "bevy"))]
mod tests {
    use super::*;
    use crate::{PartitionConfig, partition_mesh};

    #[test]
    fn a_flat_side_faces_its_own_way_right_up_to_the_hard_edge() {
        let cube = bevy::mesh::Mesh::from(bevy::prelude::Cuboid::new(1.0, 1.0, 1.0));
        let imported = painting::half_edge::HalfEdgeMesh::from_bevy_mesh_welded(&cube).unwrap();
        let mesh = partition_mesh(&imported, &PartitionConfig::default());
        for x in [-0.49, -0.2, 0.0, 0.3, 0.49] {
            let hit = mesh.raycast(Vec3::new(x, 0.4, 2.0), Vec3::NEG_Z).unwrap();
            assert_eq!(hit.normal, Vec3::Z);
        }
    }
    use bevy::prelude::{Meshable, Sphere};
    use painting::half_edge::{HalfEdgeMesh, VertexId};

    fn sphere(scale: f32) -> ChunkedMesh {
        let source = Sphere::new(scale).mesh().uv(48, 24);
        partition_mesh(
            &HalfEdgeMesh::from_bevy_mesh_welded(&source).unwrap(),
            &PartitionConfig {
                target_faces: 100,
                min_faces: 20,
                max_faces: 200,
            },
        )
    }

    #[test]
    fn finds_the_nearest_surface_across_chunks_at_any_scale() {
        for scale in [1e-3, 1.0, 1e3] {
            let mesh = sphere(scale);
            assert!(mesh.chunk_count() > 4);
            for direction in [
                Vec3::X,
                Vec3::new(0.3, -0.7, 0.2),
                Vec3::new(-1.0, 0.01, 0.0),
            ] {
                let outward = direction.normalize();
                let hit = mesh.raycast(outward * scale * 3.0, -direction).unwrap();
                assert!((hit.position.length() / scale - 1.0).abs() < 0.01);
                assert!(hit.position.normalize().dot(outward) > 0.999);
                assert!(hit.normal.dot(outward) > 0.98);
            }
            assert!(
                mesh.raycast(Vec3::X * scale * 3.0, Vec3::Y * 2.0).is_none(),
                "tangent miss"
            );
        }
    }

    #[test]
    fn agrees_with_a_test_of_every_triangle_before_and_after_a_stroke() {
        let mut mesh = sphere(1.0);
        let mut pipeline = crate::SculptingPipeline::new(crate::BrushPreset {
            radius: 0.4,
            strength: 1.0,
            ..crate::BrushPreset::push()
        });
        let input = crate::BrushInput {
            position: Vec3::Z,
            normal: Vec3::Z,
            pressure: 1.0,
            timestamp_ms: 0,
        };
        for _ in 0..2 {
            let mut hits = 0;
            for step in 0..200 {
                let angle = step as f32 * 0.7;
                let origin = Vec3::new(angle.sin() * 1.1, (step as f32 / 100.0) - 1.0, 4.0);
                let direction = Vec3::new(angle.cos() * 0.05, 0.02, -1.0);
                let mut nearest: Option<f32> = None;
                for chunk in mesh.chunks.values() {
                    for face in chunk.mesh.faces() {
                        let corners = chunk.mesh.get_face_vertices(face.id);
                        let [a, b, c] =
                            [0, 1, 2].map(|i| chunk.mesh.vertex(corners[i]).unwrap().position);
                        if let Some((t, ..)) = intersect(origin, direction, a, b, c) {
                            nearest = Some(nearest.map_or(t, |n| n.min(t)));
                        }
                    }
                }
                let hit = mesh.raycast(origin, direction).map(|hit| hit.position);
                assert_eq!(hit.is_some(), nearest.is_some());
                if let (Some(hit), Some(t)) = (hit, nearest) {
                    assert!(hit.distance(origin + direction * t) < 1e-5);
                    hits += 1;
                }
            }
            assert!((50..200).contains(&hits), "{hits}");
            pipeline.begin_stroke(0, input);
            assert!(pipeline.process_input(input, &mut mesh).vertices_modified > 0);
            assert!(pipeline.end_stroke(&mut mesh).rejected.is_none());
        }
    }

    #[test]
    fn edited_geometry_is_hit_without_an_index_rebuild() {
        let mut mesh = sphere(1.0);
        for chunk in mesh.chunks.values_mut() {
            for index in 0..chunk.mesh.vertex_count() {
                let vertex = chunk.mesh.vertex_mut(VertexId(index as u32)).unwrap();
                vertex.position *= 2.0;
            }
            chunk.recalculate_bounds();
        }
        let hit = mesh.raycast(Vec3::Z * 5.0, Vec3::NEG_Z).unwrap();
        assert!((hit.position.z - 2.0).abs() < 0.03);
    }
}
