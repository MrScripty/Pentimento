//! Query authoring triangles independently of viewport, lighting and brush state.
//! One spatial index serves every ray in the batch, then drops before the next mesh.
use super::*;
pub use painting::FaceSides;

#[derive(schemars::JsonSchema, Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SurfaceRay {
    /// World metres.
    pub origin: [f32; 3],
    /// World direction. The length is ignored.
    pub direction: [f32; 3],
    /// Optional exclusive upper bound in metres.
    pub max_distance: Option<f32>,
}

#[derive(schemars::JsonSchema, Debug, Serialize)]
pub struct SurfaceHit {
    pub id: String,
    /// Use directly in a surface stroke or as the start of a connected fill.
    pub sample: SurfaceSample,
    /// Vertex indices corresponding to the three barycentric weights.
    pub vertices: [u32; 3],
    pub distance: f32,
    /// Geometric position and face normal in world space.
    pub position: [f32; 3],
    pub normal: [f32; 3],
    /// Corresponding object-local values for a sculpt sample.
    pub local_position: [f32; 3],
    pub local_normal: [f32; 3],
    /// Original mesh UV coordinates, first pixel row at V = 0.
    pub uv0: Option<[f32; 2]>,
    /// Bottom-left coordinates for sample_paint and UV strokes when inside the atlas.
    pub paint_uv: Option<[f32; 2]>,
}

fn invalid(message: impl Into<String>) -> Failure {
    Failure::new(Code::InvalidRequest, message)
}

impl ProjectDocument {
    pub(super) fn raycast(
        &self,
        id: Option<&str>,
        mut rays: Vec<SurfaceRay>,
        sides: FaceSides,
        include_hidden: bool,
        mut progress: impl FnMut(usize, usize) -> bool,
    ) -> Result<Outcome, Failure> {
        if rays.is_empty() {
            return Err(invalid("Supply at least one world ray"));
        }
        for (i, ray) in rays.iter_mut().enumerate() {
            let direction = Vec3::from(ray.direction).try_normalize();
            if !Vec3::from(ray.origin).is_finite()
                || direction.is_none()
                || ray.max_distance.is_some_and(|d| !d.is_finite() || d <= 0.)
            {
                return Err(invalid(format!(
                    "Ray {i} needs a finite origin, nonzero direction and positive range"
                )));
            }
            ray.direction = direction.unwrap().to_array();
        }
        let objects = match id {
            Some(key) => std::slice::from_ref(&self.objects[self.index_of(key).map_err(invalid)?]),
            None => &self.objects[..],
        };
        let mut hits: Vec<Option<SurfaceHit>> = Vec::new();
        let bytes =
            (rays.len() as u64).saturating_mul((size_of::<Option<SurfaceHit>>() + 20) as u64);
        painting::memory::room_for(bytes).map_err(|e| invalid(e.to_string()))?;
        hits.try_reserve_exact(rays.len())
            .map_err(|e| invalid(format!("Cannot allocate ray results. {e}")))?;
        hits.resize_with(rays.len(), || None);
        let total = objects.len().saturating_mul(rays.len());
        let mut poll = |done: usize| {
            progress(done, total)
                .then_some(())
                .ok_or_else(|| Failure::new(Code::Cancelled, "Ray query cancelled"))
        };
        poll(0)?;
        for (n, object) in objects.iter().enumerate() {
            if object.hidden && !include_hidden {
                continue;
            }
            let placement = object.placement(0, Vec3::ZERO);
            let linear = placement.linear;
            let inverse = linear.inverse();
            if !inverse.is_finite() {
                return Err(invalid(format!(
                    "Object {} has a singular transform",
                    object.id
                )));
            }
            let local_sides = match (sides, linear.determinant() < 0.) {
                (FaceSides::Front, true) => FaceSides::Back,
                (FaceSides::Back, true) => FaceSides::Front,
                (other, _) => other,
            };
            let mesh = match &object.mesh {
                Some(mesh) => mesh.ray_mesh(),
                None => object.triangles().and_then(|m| m.ray_mesh()),
            }
            .map_err(invalid)?;
            for (i, (ray, prior)) in rays.iter().zip(hits.iter_mut()).enumerate() {
                if i % 4096 == 0 && (i > 0 || n > 0) {
                    poll(n.saturating_mul(rays.len()).saturating_add(i))?;
                }
                let limit = prior
                    .as_ref()
                    .map_or(ray.max_distance.unwrap_or(f32::INFINITY), |hit| {
                        hit.distance
                    });
                let origin = inverse * (Vec3::from(ray.origin) - placement.origin);
                let direction = inverse * Vec3::from(ray.direction);
                let Some(hit) = mesh.raycast(origin, direction, limit, local_sides) else {
                    continue;
                };
                let p = hit.point;
                let [a, b, c] = mesh.face_positions(p.face);
                let (u, v) = (b - a, c - a);
                let local_normal = u.as_dvec3().cross(v.as_dvec3()).normalize().as_vec3();
                let normal = (linear * u)
                    .as_dvec3()
                    .cross((linear * v).as_dvec3())
                    .normalize()
                    .as_vec3();
                let uv = mesh.uv(&p);
                let paint_uv = uv
                    .filter(|p| p.min_element() >= 0. && p.max_element() <= 1.)
                    .map(|p| [p.x, 1. - p.y]);
                *prior = Some(SurfaceHit {
                    id: object.id.to_string(),
                    vertices: mesh.render_corners(p.face),
                    sample: SurfaceSample {
                        face: p.face,
                        barycentric: p.barycentric.to_array(),
                        pressure: 1.,
                    },
                    distance: hit.t,
                    position: (placement.origin + linear * p.position).to_array(),
                    normal: normal.to_array(),
                    local_position: p.position.to_array(),
                    local_normal: local_normal.to_array(),
                    uv0: uv.map(|v| v.to_array()),
                    paint_uv,
                });
            }
        }
        poll(total)?;
        Ok(Outcome::RayHits { hits })
    }
}
