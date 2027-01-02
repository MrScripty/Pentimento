//! Static, topology-preserving displacement. Replace both acceleration levels
//! and emitter areas together. The original mesh is retained only while an
//! object has a displacement binding, so edits never compound.
use super::*;
use crate::{Studio, emitter};
use glam::{DVec3, Quat};
use painting::{RayIndex, RayMesh};
use std::collections::BTreeMap;

struct MeshState {
    surface: crate::shape::Surface,
    normals: std::sync::Arc<Vec<Vec3>>,
}

#[derive(Default)]
pub(crate) struct Originals(BTreeMap<usize, MeshState>);

impl Originals {
    pub(crate) fn active(&self) -> bool {
        !self.0.is_empty()
    }

    fn swap(&mut self, studio: &mut Studio) {
        for (&i, mesh) in &mut self.0 {
            let object = &mut studio.objects[i];
            std::mem::swap(&mut mesh.surface, &mut object.surface);
            std::mem::swap(&mut mesh.normals, &mut object.normals);
        }
    }

    fn prepare(studio: &Studio, graphs: &[Option<MaterialX>]) -> Result<Self, String> {
        let mut prepared = Self::default();
        for (i, binding) in graphs.iter().enumerate() {
            let Some(d) = binding.as_ref().and_then(|m| m.0.displacement.as_ref()) else {
                continue;
            };
            let object = &studio.objects[i];
            let mesh = d.apply(object, studio.working_space).map_err(|error| {
                format!("MaterialX displacement on object {}: {error}", object.id)
            })?;
            prepared.0.insert(i, mesh);
        }
        Ok(prepared)
    }

    pub(crate) fn bind(
        &mut self,
        studio: &mut Studio,
        mut next: Vec<Option<MaterialX>>,
    ) -> Result<bool, String> {
        let swap_graphs = |studio: &mut Studio, bindings: &mut Vec<Option<MaterialX>>| {
            for (object, graph) in studio.objects.iter_mut().zip(bindings) {
                std::mem::swap(&mut object.materialx, graph);
            }
        };
        // Return to the input meshes while keeping the previous displaced
        // geometry available for rollback. Only the final commit replaces
        // either the emitter distribution or top-level spatial index.
        self.swap(studio);
        let mut replacements = match Self::prepare(studio, &next) {
            Ok(prepared) => prepared,
            Err(error) => {
                self.swap(studio);
                return Err(error);
            }
        };
        let changed = self.active() || replacements.active();
        replacements.swap(studio);
        swap_graphs(studio, &mut next);
        let prepare = || -> Result<_, String> {
            let index = if changed {
                let bounds: Vec<_> = studio.objects.iter().map(|g| g.surface.bounds()).collect();
                Some(RayIndex::new(&bounds).map_err(|e| format!("Invalid displaced bounds: {e}"))?)
            } else {
                None
            };
            let volumes = crate::volume::Volumes::new(studio)?;
            Ok((index, emitter::Emitters::new(studio)?, volumes))
        };
        match prepare() {
            Ok((index, lights, volumes)) => {
                studio.volumes = volumes;
                if let Some(index) = index {
                    studio.index = index;
                }
                studio.emitters = lights;
                *self = replacements;
                Ok(changed)
            }
            Err(error) => {
                swap_graphs(studio, &mut next);
                replacements.swap(studio);
                self.swap(studio);
                Err(error)
            }
        }
    }
}

impl Displacement {
    // The tangent basis is orthonormal in world space and follows the UV
    // handedness, matching normal maps. A purely normal offset needs no UVs.
    fn offset(&self, sample: &Sample, r: &mut [Vec4]) -> Result<Vec3, String> {
        Program::evaluate(&self.code, sample, r);
        let d = r[self.offset].truncate();
        let normal = sample.normal;
        let mut offset = normal * d.z;
        if d.x != 0. || d.y != 0. {
            let axis = |direction| {
                sample
                    .object
                    .mapped_normal(sample.point.face, normal, direction, false, 0.)
                    .ok_or("vector displacement requires non-degenerate UVs")
            };
            offset += axis(Vec3::X)? * d.x + axis(Vec3::Y)? * d.y;
        }
        Ok(offset)
    }

    fn apply(&self, object: &Geometry, working_space: ColorSpace) -> Result<MeshState, String> {
        if !object.surface.later().is_empty() {
            return Err("a moving mesh cannot be displaced".into());
        }
        let count = object.normals.len();
        let faces = object.surface.face_count();
        // Include temporary accumulators, geometry and both ray-index builds.
        painting::memory::room_for(count as u64 * 128 + faces as u64 * 256)
            .map_err(|e| e.to_string())?;
        let mut registers = [Vec4::ZERO; MAX_REGISTERS];
        let mut positions = vec![Vec3::ZERO; count];
        let mut offsets = vec![DVec3::ZERO; count];
        let mut weights = vec![0u32; count];
        let mut before = vec![DVec3::ZERO; count];
        let mut after = vec![DVec3::ZERO; count];
        let mut triangles = Vec::with_capacity(faces);
        let mut uvs = if object.surface.face_uvs(0).is_some() {
            vec![[0.; 2]; count]
        } else {
            Vec::new()
        };
        for face in 0..faces as u32 {
            let corners = object.surface.render_corners(face);
            let points = object.surface.face_positions(face);
            let uv = object.surface.face_uvs(face);
            triangles.push(corners);
            let [a, b, c] = points.map(|p| p.as_dvec3());
            let area = (b - a).cross(c - a);
            for (corner, &index) in corners.iter().enumerate() {
                let i = index as usize;
                positions[i] = points[corner];
                if let Some(tex) = uv {
                    uvs[i] = tex[corner].to_array();
                }
                if area == DVec3::ZERO {
                    continue;
                }
                before[i] += area;
                let point = SurfacePoint {
                    face,
                    position: points[corner],
                    barycentric: [Vec3::X, Vec3::Y, Vec3::Z][corner],
                };
                let normal = object.normal(&point, 0.).ok_or("invalid original normal")?;
                let sample = Sample {
                    object,
                    point: &point,
                    normal,
                    working_space,
                    seconds: 0.,
                    moment: 0.,
                    view: normal,
                };
                offsets[i] += self.offset(&sample, &mut registers)?.as_dvec3();
                weights[i] += 1;
            }
        }
        // One final position per shared vertex avoids cracks where adjacent
        // faces have different tangent frames.
        for (i, p) in positions.iter_mut().enumerate() {
            if weights[i] != 0 {
                *p += (offsets[i] / f64::from(weights[i])).as_vec3();
            }
            if !p.is_finite() {
                return Err("non-finite displaced position".into());
            }
        }
        for (face, indices) in triangles.iter().enumerate() {
            let [a, b, c] = indices.map(|v| positions[v as usize].as_dvec3());
            let area = (b - a).cross(c - a);
            if area == DVec3::ZERO {
                let [p, q, r] = object
                    .surface
                    .face_positions(face as u32)
                    .map(|v| v.as_dvec3());
                if (q - p).cross(r - p) != DVec3::ZERO {
                    return Err("displacement collapsed a triangle".into());
                }
            }
            for &index in indices {
                after[index as usize] += area;
            }
        }
        // Rotate the supplied shading normals with the change in the
        // area-weighted geometric normal. This preserves authored smoothing,
        // hard edges and the input's winding convention on mirrored meshes.
        let turned = object.normals.iter().map(|n| object.surface.turned(*n));
        let mut normals: Vec<_> = turned.collect();
        for (i, n) in normals.iter_mut().enumerate() {
            if let (Some(a), Some(b)) = (before[i].try_normalize(), after[i].try_normalize()) {
                *n = (Quat::from_rotation_arc(a.as_vec3(), b.as_vec3()) * *n).normalize_or_zero();
            }
        }
        let surface = RayMesh::new(positions, triangles, uvs)
            .map_err(|e| format!("invalid displaced mesh: {e:?}"))?;
        Ok(MeshState {
            surface: surface.into(),
            normals: normals.into(),
        })
    }
}
