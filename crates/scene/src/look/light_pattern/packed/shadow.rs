//! Maps for additional directional lights when WebGL has no free shadow
//! sampler. Project the current display triangles into parallel light space.
//! No camera, selection or file data needs to change.
use super::*;
use bevy::camera::primitives::Aabb;
use bevy::ecs::message::MessageCursor;
use bevy::mesh::Indices;
use pentimento_ipc::LightKind;
use web_time::Instant;

/// Resolution of the supplementary maps. Four depths fit one atlas texel.
pub(super) const EDGE: usize = 512;

#[derive(PartialEq, Clone)]
struct Caster {
    id: Entity,
    mesh: AssetId<Mesh>,
    place: Mat4,
    center: Vec3,
    half: Vec3,
}

#[derive(PartialEq, Clone, Copy)]
struct Sun {
    id: Entity,
    direction: Vec3,
    power: Vec3,
    shadows: bool,
}

#[derive(Default)]
pub(super) struct Sunlight {
    sources: Vec<Sun>,
    casters: Vec<Caster>,
    pub ready: Vec<SunMap>,
    events: MessageCursor<AssetEvent<Mesh>>,
    job: Option<Raster>,
}

impl Sunlight {
    pub fn observe(&mut self, world: &mut World) -> bool {
        let mut lights = world
            .query_filtered::<(Entity, &SceneLight, &GlobalTransform), Without<DirectionalLight>>();
        let mut sources: Vec<_> = lights
            .iter(world)
            .filter(|(_, light, _)| {
                light.settings.enabled && light.settings.kind == LightKind::Directional
            })
            .map(|(id, light, place)| {
                let power = crate::look::lights::color(&light.settings)
                    .to_linear()
                    .to_f32_array_no_alpha();
                Sun {
                    id,
                    direction: *place.back(),
                    power: Vec3::from_array(power) * light.settings.intensity,
                    shadows: light.settings.shadows,
                }
            })
            .collect();
        sources.sort_unstable_by_key(|s| s.id);
        if sources.is_empty() && self.sources.is_empty() {
            return false;
        }
        let mut casters = Vec::new();
        if sources.iter().any(|s| s.shadows) {
            let mut meshes = world.query_filtered::<(
                Entity,
                &Mesh3d,
                &GlobalTransform,
                &Aabb,
                &InheritedVisibility,
            ), (
                With<MeshMaterial3d<StandardMaterial>>,
                Without<crate::CanvasPlane>,
                Without<crate::Ground>,
                Without<bevy::light::NotShadowCaster>,
            )>();
            for (id, handle, place, bounds, visible) in meshes.iter(world) {
                if visible.get() {
                    casters.push(Caster {
                        id,
                        mesh: handle.0.id(),
                        place: place.to_matrix(),
                        center: bounds.center.into(),
                        half: bounds.half_extents.into(),
                    });
                }
            }
        }
        // Inserting and removing the lightmap moves entities between archetypes.
        // Enumeration order is not a change to the projected geometry.
        casters.sort_unstable_by_key(|c| c.id);
        let changed=self.events.read(world.resource::<Messages<AssetEvent<Mesh>>>())
            .any(|event|matches!(event,AssetEvent::Modified{id} if casters.iter().any(|c|&c.mesh==id)));
        if !changed && self.sources == sources && self.casters == casters {
            return false;
        }
        debug!(
            "Sunlight update sources={} casters={} changed={} different={}",
            sources.len(),
            casters.len(),
            changed,
            self.casters != casters
        );
        self.sources = sources;
        self.casters = casters;
        self.ready.clear();
        self.job = None;
        true
    }

    pub fn prepare(&mut self, world: &World, deadline: Instant) -> Result<bool, String> {
        let meshes = world.resource::<Assets<Mesh>>();
        while self.ready.len() < self.sources.len() {
            let sun = self.sources[self.ready.len()];
            if self.job.is_none() {
                self.job = Some(Raster::new(sun, &self.casters)?);
            }
            let job = self.job.as_mut().unwrap();
            if !job.paint(&self.casters, meshes, deadline) {
                return Ok(false);
            }
            self.ready.push(self.job.take().unwrap().map);
        }
        Ok(true)
    }
}

/// A light and its visibility are published together. The scene uses an
/// orthographic transform into [0,1] with +Z toward the lamp.
pub(super) struct SunMap {
    pub id: Entity,
    pub direction: Vec3,
    pub power: Vec3,
    pub matrix: Mat4,
    pub depth: Vec<f32>,
}

struct Raster {
    map: SunMap,
    object: usize,
    corner: usize,
}

impl Raster {
    fn new(sun: Sun, casters: &[Caster]) -> Result<Self, String> {
        let mut map = SunMap {
            id: sun.id,
            direction: sun.direction,
            power: sun.power,
            matrix: Mat4::IDENTITY,
            depth: vec![],
        };
        if sun.shadows && !casters.is_empty() {
            let (x, y) = sun.direction.any_orthonormal_pair();
            let rot = Mat4::from_mat3(Mat3::from_cols(x, y, sun.direction).transpose());
            let mut low = Vec3::splat(f32::INFINITY);
            let mut high = -low;
            for caster in casters {
                let m = rot * caster.place;
                let pos = m.transform_point3(caster.center);
                let reach = Mat3::from_mat4(m).abs() * caster.half;
                low = low.min(pos - reach);
                high = high.max(pos + reach);
            }
            let edge = (high - low).max_element().max(0.001) * 1.02;
            map.matrix = Mat4::from_translation(Vec3::splat(0.5) - (high + low) * (0.5 / edge))
                * Mat4::from_scale(Vec3::splat(edge.recip()))
                * rot;
            if !map.matrix.is_finite() {
                return Err("The scene is too large to project a shadow.".into());
            }
            map.depth
                .try_reserve_exact(EDGE * EDGE)
                .map_err(|e| format!("Cannot allocate a shadow map. {e}"))?;
            map.depth.resize(EDGE * EDGE, 0.);
        }
        Ok(Self {
            map,
            object: 0,
            corner: 0,
        })
    }

    fn paint(&mut self, casters: &[Caster], meshes: &Assets<Mesh>, deadline: Instant) -> bool {
        if self.map.depth.is_empty() {
            return true;
        }
        while let Some(caster) = casters.get(self.object) {
            if let Some(mesh) = meshes.get(caster.mesh)
                && let Ok(positions) = mesh.try_attribute(Mesh::ATTRIBUTE_POSITION)
                && let Some(positions) = positions.as_float3()
            {
                let m = self.map.matrix * caster.place;
                let indices = mesh.try_indices().ok();
                let len = indices.map_or(positions.len(), Indices::len);
                let position = |i| {
                    let index = match indices {
                        Some(Indices::U16(v)) => v[i] as usize,
                        Some(Indices::U32(v)) => v[i] as usize,
                        None => i,
                    };
                    positions
                        .get(index)
                        .map(|p| m.transform_point3(Vec3::from_array(*p)))
                };
                while self.corner + 3 <= len {
                    let i = self.corner;
                    if let (Some(a), Some(b), Some(c)) =
                        (position(i), position(i + 1), position(i + 2))
                    {
                        rasterize(&mut self.map.depth, [a, b, c]);
                    }
                    self.corner += 3;
                    if self.corner % 192 == 0 && Instant::now() >= deadline {
                        return false;
                    }
                }
            }
            self.object += 1;
            self.corner = 0;
            if Instant::now() >= deadline {
                return false;
            }
        }
        true
    }
}

fn rasterize(depth: &mut [f32], triangle: [Vec3; 3]) {
    let [a, b, c] =
        triangle.map(|p| Vec3::new(p.x * EDGE as f32 - 0.5, p.y * EDGE as f32 - 0.5, p.z));
    let u = b - a;
    let v = c - a;
    let determinant = u.xy().perp_dot(v.xy());
    if determinant.abs() < 1e-8 {
        return;
    }
    let inv = determinant.recip();
    let lo = a
        .min(b)
        .min(c)
        .xy()
        .ceil()
        .as_uvec2()
        .min(UVec2::splat(EDGE as u32 - 1));
    let hi = a
        .max(b)
        .max(c)
        .xy()
        .floor()
        .as_uvec2()
        .min(UVec2::splat(EDGE as u32 - 1));
    for y in lo.y..=hi.y {
        for x in lo.x..=hi.x {
            let p = Vec2::new(x as f32, y as f32) - a.xy();
            let s = p.perp_dot(v.xy()) * inv;
            let t = u.xy().perp_dot(p) * inv;
            if s >= -1e-6 && t >= -1e-6 && s + t <= 1.000001 {
                let entry = &mut depth[y as usize * EDGE + x as usize];
                *entry = entry.max(a.z + u.z * s + v.z * t);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn nearest_caster_is_selected_regardless_of_winding() {
        let mut depth = vec![0.; EDGE * EDGE];
        for z in [0.1, 0.8, 0.5] {
            let mut tri = [
                Vec3::new(0., 0., z),
                Vec3::new(0., 1., z),
                Vec3::new(1., 0., z),
            ];
            if z > 0.7 {
                tri.reverse();
            }
            rasterize(&mut depth, tri);
        }
        assert_eq!(depth[EDGE + 1], 0.8);
        assert_eq!(depth[EDGE * EDGE - 1], 0.);
    }
}
