//! The shape of an object where it stands in the world. Objects can share one.
use glam::{Affine3A, BVec3, Vec2, Vec3};
use painting::{FaceSides, RayMesh, SurfaceHit, SurfacePoint};
use std::sync::Arc;

/// Answers in the world. An object of its own has its shape there. A shared shape stays
/// where it was made, and rays are brought to it.
pub(crate) struct Surface {
    mesh: Arc<RayMesh>,
    place: Option<Place>,
}

#[derive(Clone, Copy)]
pub(crate) struct Place {
    /// Number of the shared shape.
    pub shape: u32,
    pub world_from_shape: Affine3A,
    pub shape_from_world: Affine3A,
}

impl From<RayMesh> for Surface {
    fn from(mesh: RayMesh) -> Self {
        Self {
            mesh: Arc::new(mesh),
            place: None,
        }
    }
}

impl Surface {
    pub fn shared(mesh: Arc<RayMesh>, shape: u32, world_from_shape: Affine3A) -> Self {
        let place = Place {
            shape,
            world_from_shape,
            shape_from_world: world_from_shape.inverse(),
        };
        Self {
            mesh,
            place: Some(place),
        }
    }

    /// The mesh as it is kept. A shared one isn't in the world.
    #[cfg(feature = "gpu")]
    pub fn mesh(&self) -> &RayMesh {
        &self.mesh
    }

    /// Nothing if the mesh is in the world already.
    #[cfg(feature = "gpu")]
    pub fn place(&self) -> Option<&Place> {
        self.place.as_ref()
    }

    /// How far along each axis a shared shape was brought from where it was made.
    pub fn apart(&self) -> Option<Vec3> {
        let place = self.place.as_ref()?;
        Some(Vec3::from(place.world_from_shape.translation).abs())
    }

    /// A normal of the mesh in the world.
    pub fn turned(&self, normal: Vec3) -> Vec3 {
        match &self.place {
            Some(place) => {
                let back = place.shape_from_world.matrix3.transpose();
                (back * normal).normalize_or_zero()
            }
            None => normal,
        }
    }

    fn placed(&self, points: [Vec3; 3]) -> [Vec3; 3] {
        match &self.place {
            Some(place) => points.map(|p| place.world_from_shape.transform_point3(p)),
            None => points,
        }
    }

    pub fn bounds(&self) -> (Vec3, Vec3) {
        let (low, high) = self.mesh.bounds();
        let Some(place) = &self.place else {
            return (low, high);
        };
        let corner = |i: u32| {
            let far = BVec3::new(i & 1 != 0, i & 2 != 0, i & 4 != 0);
            place
                .world_from_shape
                .transform_point3(Vec3::select(far, high, low))
        };
        let start = (Vec3::INFINITY, Vec3::NEG_INFINITY);
        let (low, high) = (0..8)
            .map(corner)
            .fold(start, |(a, b), p| (a.min(p), b.max(p)));
        // The corners of its faces may be rounded to the outside.
        let room = 4. * f32::EPSILON * low.abs().max(high.abs());
        (low - room, high + room)
    }

    /// Distances count in lengths of `dir`, in either space.
    pub fn raycast_at(
        &self,
        origin: Vec3,
        dir: Vec3,
        limit: f32,
        sides: FaceSides,
        moment: f32,
    ) -> Option<SurfaceHit> {
        let Some(place) = &self.place else {
            return self.mesh.raycast_at(origin, dir, limit, sides, moment);
        };
        let from = place.shape_from_world.transform_point3(origin);
        let way = place.shape_from_world.transform_vector3(dir);
        let mut hit = self.mesh.raycast_at(from, way, limit, sides, moment)?;
        hit.point.position = place.world_from_shape.transform_point3(hit.point.position);
        Some(hit)
    }

    pub fn face_positions(&self, face: u32) -> [Vec3; 3] {
        self.placed(self.mesh.face_positions(face))
    }

    pub fn face_positions_at(&self, face: u32, moment: f32) -> [Vec3; 3] {
        self.placed(self.mesh.face_positions_at(face, moment))
    }

    pub fn face_count(&self) -> usize {
        self.mesh.face_count()
    }

    pub fn render_corners(&self, face: u32) -> [u32; 3] {
        self.mesh.render_corners(face)
    }

    pub fn face_uvs(&self, face: u32) -> Option<[Vec2; 3]> {
        self.mesh.face_uvs(face)
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn uv(&self, point: &SurfacePoint) -> Option<Vec2> {
        self.mesh.uv(point)
    }

    /// Places of the vertices at later moments. A shared shape has none.
    pub fn later(&self) -> &[Vec<Vec3>] {
        self.mesh.later()
    }
}
