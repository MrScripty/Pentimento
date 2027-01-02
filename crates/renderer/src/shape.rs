//! The shape of an object where it stands in the world. Objects can share one.
use glam::{Affine3A, BVec3, Vec2, Vec3};
use painting::{FaceSides, RayMesh, SurfaceHit, SurfacePoint};
use std::sync::Arc;

use crate::strands::Strands;

/// Answers in the world. An object of its own has its shape there. A shared shape stays
/// where it was made, and rays are brought to it.
#[derive(Clone)]
pub(crate) struct Surface {
    shape: Shape,
    place: Option<Place>,
}

#[derive(Clone)]
pub(crate) enum Shape {
    Mesh(Arc<RayMesh>),
    Strands(Arc<Strands>),
}

/// Do the same with either shape.
macro_rules! of {
    ($shape:expr, $it:ident => $do:expr, $strands:ident => $else:expr) => {
        match &$shape {
            Shape::Mesh($it) => $do,
            Shape::Strands($strands) => $else,
        }
    };
}

impl Shape {
    /// Corners of a face. A piece of a strand has its end twice.
    fn places(&self, face: u32, moment: f32) -> [Vec3; 3] {
        of!(*self, mesh => mesh.face_positions_at(face, moment), strands => {
            let [a, b] = strands.piece(face, moment).ends;
            [a, b, b]
        })
    }

    #[cfg(feature = "gpu")]
    pub fn index(&self) -> &painting::RayIndex {
        of!(*self, mesh => mesh.index(), strands => strands.index())
    }

    /// What the card keeps of a face as the shutter opens. A piece of a strand has its radii
    /// in place of the last corner.
    #[cfg(feature = "gpu")]
    pub fn packed(&self, face: u32) -> [Vec3; 3] {
        of!(*self, mesh => mesh.face_positions(face), strands => {
            let piece = strands.piece(face, 0.);
            let [a, b] = piece.ends;
            [a, b, Vec3::new(piece.radii[0], piece.radii[1], 0.)]
        })
    }

    pub fn face_count(&self) -> usize {
        of!(*self, mesh => mesh.face_count(), strands => strands.count())
    }

    pub fn render_corners(&self, face: u32) -> [u32; 3] {
        of!(*self, mesh => mesh.render_corners(face), strands => strands.corners(face))
    }

    #[cfg(feature = "gpu")]
    pub fn uvs(&self) -> &[[f32; 2]] {
        of!(*self, mesh => mesh.uvs(), strands => strands.uvs())
    }

    /// Places of the vertices at later moments.
    pub fn later(&self) -> &[Vec<Vec3>] {
        of!(*self, mesh => mesh.later(), strands => strands.later())
    }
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
            shape: Shape::Mesh(Arc::new(mesh)),
            place: None,
        }
    }
}

impl From<Strands> for Surface {
    fn from(strands: Strands) -> Self {
        Self {
            shape: Shape::Strands(Arc::new(strands)),
            place: None,
        }
    }
}

impl Surface {
    pub fn shared(mesh: Shape, shape: u32, world_from_shape: Affine3A) -> Self {
        let place = Place {
            shape,
            world_from_shape,
            shape_from_world: world_from_shape.inverse(),
        };
        Self {
            shape: mesh,
            place: Some(place),
        }
    }

    /// Keep only one of two shapes that are the same.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn share(&mut self, other: &Self) {
        use rayon::prelude::*;
        let count = self.face_count();
        let alike = |face: u32| {
            [0., 0.5, 1.]
                .iter()
                .all(|moment| self.shape.places(face, *moment) == other.shape.places(face, *moment))
        };
        let (here, there) = (self.strands().is_some(), other.strands().is_some());
        if here == there
            && count == other.face_count()
            && (0..count as u32).into_par_iter().all(alike)
        {
            self.shape = other.shape.clone();
        }
    }

    /// The shape as it is kept. A shared one isn't in the world.
    #[cfg(feature = "gpu")]
    pub fn own(&self) -> &Shape {
        &self.shape
    }

    /// Hair, if it is that, and how large it is in the world.
    pub fn strands(&self) -> Option<(&Strands, f32)> {
        let Shape::Strands(strands) = &self.shape else {
            return None;
        };
        let size = |p: &Place| p.world_from_shape.matrix3.determinant().abs().cbrt();
        Some((strands, self.place.as_ref().map_or(1., size)))
    }

    /// The direction of a strand in the world.
    pub fn carried(&self, way: Vec3) -> Vec3 {
        match &self.place {
            Some(place) => place.world_from_shape.transform_vector3(way),
            None => way,
        }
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
        let (low, high) = of!(self.shape, mesh => mesh.bounds(), strands => {
            let root = strands.index().preorder().next();
            root.map_or((Vec3::ZERO, Vec3::ZERO), |(low, high, _)| (low, high))
        });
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
        let cast = |origin, dir| {
            of!(self.shape, mesh => mesh.raycast_at(origin, dir, limit, sides, moment),
                strands => strands.raycast(origin, dir, limit, moment))
        };
        let Some(place) = &self.place else {
            return cast(origin, dir);
        };
        let from = place.shape_from_world.transform_point3(origin);
        let way = place.shape_from_world.transform_vector3(dir);
        let mut hit = cast(from, way)?;
        hit.point.position = place.world_from_shape.transform_point3(hit.point.position);
        Some(hit)
    }

    pub fn face_positions(&self, face: u32) -> [Vec3; 3] {
        self.placed(self.shape.places(face, 0.))
    }

    pub fn face_positions_at(&self, face: u32, moment: f32) -> [Vec3; 3] {
        self.placed(self.shape.places(face, moment))
    }

    pub fn face_count(&self) -> usize {
        self.shape.face_count()
    }

    pub fn render_corners(&self, face: u32) -> [u32; 3] {
        self.shape.render_corners(face)
    }

    pub fn face_uvs(&self, face: u32) -> Option<[Vec2; 3]> {
        of!(self.shape, mesh => mesh.face_uvs(face), strands => strands.face_uvs(face))
    }

    pub fn uv(&self, point: &SurfacePoint) -> Option<Vec2> {
        let [a, b, c] = self.face_uvs(point.face)?;
        let w = point.barycentric;
        Some(a * w.x + b * w.y + c * w.z)
    }

    /// Places of the vertices at later moments. A shared shape has none.
    pub fn later(&self) -> &[Vec<Vec3>] {
        self.shape.later()
    }
}
