//! The camera as seen from the edited object.

use super::session::Space;
use bevy::prelude::*;
use bevy::window::PrimaryWindow;
use painting::poly_mesh::pick::View;
use painting::poly_mesh::tools::Sight;

/// What a frame knows about camera and pointer.
#[derive(Clone, Copy)]
pub(super) struct Sighting {
    pub clip_from_world: Mat4,
    eye: Vec3,
    /// Direction of the view if all rays are parallel.
    parallel: Option<Vec3>,
    pub forward: Vec3,
    pub right: Vec3,
    pub up: Vec3,
    pub size: Vec2,
}

impl Sighting {
    pub fn of(world: &mut World) -> Option<Self> {
        let mut cameras = world
            .query_filtered::<(&Camera, &GlobalTransform, Option<&Projection>), With<crate::MainCamera>>();
        Self::through(cameras.single(world).ok()?)
    }

    pub fn through(
        (camera, transform, projection): (&Camera, &GlobalTransform, Option<&Projection>),
    ) -> Option<Self> {
        let forward = *transform.forward();
        let parallel = matches!(projection, Some(Projection::Orthographic(_)));
        Some(Self {
            clip_from_world: camera.clip_from_view() * transform.to_matrix().inverse(),
            eye: transform.translation(),
            parallel: parallel.then_some(forward),
            forward,
            right: *transform.right(),
            up: *transform.up(),
            size: camera.logical_viewport_size()?,
        })
    }

    #[cfg(test)]
    pub fn looking(eye: Vec3, at: Vec3, size: Vec2) -> Self {
        let transform = Transform::from_translation(eye).looking_at(at, Vec3::Y);
        let project = bevy::math::proj::perspective_infinite_reverse(
            std::f32::consts::FRAC_PI_4,
            size.x / size.y,
            0.1,
        );
        Self {
            clip_from_world: project * transform.to_matrix().inverse(),
            eye,
            parallel: None,
            forward: *transform.forward(),
            right: *transform.right(),
            up: *transform.up(),
            size,
        }
    }

    /// Pixel of a point in the scene, if it is in front of the camera.
    pub fn project(&self, point: Vec3) -> Option<Vec2> {
        let clip = self.clip_from_world * point.extend(1.0);
        (clip.w > 0.0).then(|| {
            let ndc = clip.truncate() / clip.w;
            Vec2::new(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5) * self.size
        })
    }

    /// The ray behind a pixel.
    pub fn ray(&self, pixel: Vec2) -> (Vec3, Vec3) {
        let ndc = Vec2::new(
            pixel.x / self.size.x * 2.0 - 1.0,
            1.0 - pixel.y / self.size.y * 2.0,
        );
        // Any depth between near and far gives a point on the ray.
        let inverse = self.clip_from_world.inverse();
        let point = inverse.project_point3(ndc.extend(0.5));
        match self.parallel {
            Some(direction) => (
                point - direction * (point - self.eye).dot(direction),
                direction,
            ),
            None => (self.eye, (point - self.eye).normalize_or(self.forward)),
        }
    }

    /// Length in the scene of one pixel at a point.
    pub fn pixel_size(&self, at: Vec3) -> f32 {
        let far = (at - self.eye).dot(self.forward).max(1.0e-6);
        let at = self.eye + self.forward * far;
        let (Some(a), Some(b)) = (self.project(at), self.project(at + self.right * far * 0.01))
        else {
            return 1.0e-3;
        };
        far * 0.01 / a.distance(b).max(1.0e-6)
    }

    /// A point just in front of the surface it lies on, so lines there stay visible.
    pub fn lifted(&self, point: Vec3) -> Vec3 {
        match self.parallel {
            Some(direction) => point - direction * (point - self.eye).dot(direction) * 0.003,
            None => point.lerp(self.eye, 0.003),
        }
    }

    /// A place behind a pixel in front of everything else.
    pub fn in_front(&self, pixel: Vec2) -> Vec3 {
        let (origin, direction) = self.ray(pixel);
        origin + direction * 0.25
    }

    /// Turn a flat shape at a point toward the camera.
    pub fn facing(&self, at: Vec3) -> Isometry3d {
        let turn = Quat::from_mat3(&Mat3::from_cols(self.right, self.up, -self.forward));
        Isometry3d::new(at, turn)
    }

    /// Where the ray behind a pixel meets a plane.
    pub fn on_plane(&self, pixel: Vec2, point: Vec3, normal: Vec3) -> Option<Vec3> {
        let (origin, direction) = self.ray(pixel);
        let slope = direction.dot(normal);
        // Seen from its edge a plane has no useful place for a pixel.
        if slope.abs() < 0.02 {
            return None;
        }
        let distance = (point - origin).dot(normal) / slope;
        (distance > 0.0).then(|| origin + direction * distance)
    }

    /// Place along a line that is closest to the ray behind a pixel.
    pub fn along_line(&self, pixel: Vec2, point: Vec3, axis: Vec3) -> Option<f32> {
        let (origin, direction) = self.ray(pixel);
        // The plane through the line that faces the camera best.
        let normal = axis.cross(direction).cross(axis).try_normalize()?;
        if axis.cross(direction).length_squared() < 0.01 {
            return None;
        }
        let distance = (point - origin).dot(normal) / direction.dot(normal);
        (distance > 0.0).then(|| (origin + direction * distance - point).dot(axis))
    }

    /// The same view in the space of an object.
    pub fn local(&self, space: &Space, see_through: bool) -> View {
        let sight = match self.parallel {
            Some(direction) => Sight::Along(space.inverse.transform_vector3(direction)),
            None => Sight::From(space.inverse.transform_point3(self.eye)),
        };
        View {
            clip_from_mesh: self.clip_from_world * Mat4::from(space.world),
            sight,
            size: self.size,
            see_through,
        }
    }

    pub fn local_ray(&self, space: &Space, pixel: Vec2) -> (Vec3, Vec3) {
        let (origin, direction) = self.ray(pixel);
        (
            space.inverse.transform_point3(origin),
            space
                .inverse
                .transform_vector3(direction)
                .normalize_or(Vec3::NEG_Z),
        )
    }
}

/// Place of the pointer in the view, if it is over the window.
pub(super) fn pointer(world: &mut World) -> Option<Vec2> {
    let mut windows = world.query_filtered::<&Window, With<PrimaryWindow>>();
    windows.single(world).ok()?.cursor_position()
}
