//! Pointer queries against the live sculpted surface.
//!
//! Every query reads the chunks being edited, never the published mesh asset, so
//! later samples of a stroke land on the surface its earlier samples left behind.

use bevy::prelude::*;
use sculpting::{ChunkedMesh, Displacement};

/// Farthest the brush moves between two surface samples, in brush radii. Without
/// intermediate samples a fast stroke would cut straight through a curved surface.
const SAMPLE_STEP: f32 = 0.25;
/// Samples closer than this many pixels add nothing.
const MIN_SAMPLE_PIXELS: f32 = 4.0;
/// Bounds the work of one pointer event.
const MAX_SAMPLES: f32 = 32.0;
/// Longest distance in pixels at which a steadied brush trails behind the cursor.
const LONGEST_ROPE: f32 = 80.0;

/// Where a ray meets the surface, in world space.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Sight {
    /// The place on the sculpted surface, which strokes work on.
    pub position: Vec3,
    /// Where that place is seen. Painted height may move it.
    pub seen: Vec3,
    /// Unit normal of the sculpted surface.
    pub normal: Vec3,
}

/// `displacement` moves what is shown of the surface.
pub(crate) fn pick(
    ray: &Ray3d,
    mesh: &ChunkedMesh,
    displacement: Option<&Displacement>,
    transform: &GlobalTransform,
) -> Option<Sight> {
    let inverse = transform.affine().inverse();
    let origin = inverse.transform_point3(ray.origin);
    let direction = inverse.transform_vector3(*ray.direction);
    let hit = match displacement {
        Some(displacement) => mesh.raycast_moved(origin, direction, displacement)?,
        None => mesh.raycast(origin, direction)?,
    };
    let sight = Sight {
        position: transform.transform_point(hit.position),
        seen: transform.transform_point(hit.seen),
        // Inverse transpose, including nonuniform scale; rotation alone is wrong.
        normal: (inverse.matrix3.transpose() * hit.normal).try_normalize()?,
    };
    let finite = sight.position.is_finite() && sight.seen.is_finite();
    (finite && sight.normal.is_finite()).then_some(sight)
}

/// The view through which the pointer reaches the sculpted object.
#[derive(Clone, Copy)]
pub(crate) struct PointerView<'a> {
    pub camera: &'a Camera,
    pub camera_transform: &'a GlobalTransform,
    pub transform: &'a GlobalTransform,
    /// Painted height that moves the shown surface.
    pub displacement: Option<&'a Displacement>,
}

impl PointerView<'_> {
    pub fn hit(&self, cursor: Vec2, mesh: &ChunkedMesh) -> Option<Sight> {
        let ray = self
            .camera
            .viewport_to_world(self.camera_transform, cursor)
            .ok()?;
        pick(&ray, mesh, self.displacement, self.transform)
    }

    /// Where a drag that began beside the object first crosses onto it.
    pub fn reach(&self, from: Vec2, to: Vec2, mesh: &ChunkedMesh) -> Option<Vec2> {
        let steps = (from.distance(to) / 2.0).ceil().clamp(1.0, 1024.0) as u32;
        (1..=steps)
            .map(|i| from.lerp(to, i as f32 / steps as f32))
            .find(|cursor| self.hit(*cursor, mesh).is_some())
    }

    /// The point under the cursor at the depth of `grabbed`, on or off the surface,
    /// and the direction back toward the camera.
    fn drag(&self, cursor: Vec2, grabbed: Vec3) -> Option<(Vec3, Vec3)> {
        let ray = self
            .camera
            .viewport_to_world(self.camera_transform, cursor)
            .ok()?;
        let forward = *self.camera_transform.forward();
        let slope = ray.direction.dot(forward);
        if slope <= 1e-6 {
            return None;
        }
        let point = ray.origin + *ray.direction * ((grabbed - ray.origin).dot(forward) / slope);
        point.is_finite().then_some((point, -forward))
    }

    /// Length in the space of the object that covers `pixels` on screen at `at`.
    pub fn length_of(&self, pixels: f32, at: Vec3) -> f32 {
        let scale = self.transform.affine().matrix3.determinant().abs().cbrt();
        let project = |point| {
            self.camera
                .world_to_viewport(self.camera_transform, point)
                .ok()
        };
        let probe = at.distance(self.camera_transform.translation()).max(1e-3) * 0.01;
        match (
            project(at),
            project(at + *self.camera_transform.right() * probe),
        ) {
            (Some(a), Some(b)) if a != b => probe * pixels / (a.distance(b) * scale),
            _ => 0.0,
        }
    }

    /// Cursor distance between samples for a brush of `radius` mesh units at `at`.
    fn sample_pixels(&self, at: Vec3, radius: f32) -> f32 {
        let scale = self.transform.affine().matrix3.determinant().abs().cbrt();
        let side = at + *self.camera_transform.right() * (radius * scale);
        let project = |point| {
            self.camera
                .world_to_viewport(self.camera_transform, point)
                .ok()
        };
        match (project(at), project(side)) {
            (Some(a), Some(b)) => (a.distance(b) * SAMPLE_STEP).max(MIN_SAMPLE_PIXELS),
            _ => f32::INFINITY,
        }
    }
}

/// How the pointer gesture of one stroke follows the surface.
#[derive(Debug, Clone, Copy)]
pub(crate) struct StrokeTrace {
    pub stroke_id: u64,
    /// Where a Grab stroke took hold of what is seen, in world space, and the way from
    /// there to the sculpted surface.
    grabbed: Option<(Vec3, Vec3)>,
    cursor: Vec2,
    last: Vec3,
    lifted: bool,
    /// Distance at which the cursor pulls the brush like a rope. It takes the
    /// tremble out of a line, whatever the rate of the pointer events.
    rope: f32,
}

/// One surface sample of a stroke.
#[derive(Debug, Clone, Copy)]
pub(crate) struct StrokeSample {
    pub world_pos: Vec3,
    pub normal: Vec3,
    /// The cursor left the surface since the previous sample.
    pub landed: bool,
}

impl StrokeTrace {
    /// `steady` from 0 to 1 is the length of the rope between cursor and brush.
    pub fn new(stroke_id: u64, cursor: Vec2, hit: Sight, grab: bool, steady: f32) -> Self {
        Self {
            stroke_id,
            grabbed: grab.then_some((hit.seen, hit.position - hit.seen)),
            cursor,
            last: hit.seen,
            lifted: false,
            rope: if grab { 0.0 } else { steady * LONGEST_ROPE },
        }
    }

    /// Positions to sample on the way to `cursor`, ending there or at the end of
    /// the rope.
    pub fn path(
        &self,
        cursor: Vec2,
        view: &PointerView,
        radius: f32,
    ) -> impl Iterator<Item = Vec2> + use<> {
        // A grab depends only on where the cursor is.
        let step = match self.grabbed {
            Some(_) => f32::INFINITY,
            None => view.sample_pixels(self.last, radius),
        };
        let from = self.cursor;
        let pulled = from.distance(cursor) - self.rope;
        let cursor = match self.rope > 0.0 {
            true => from.move_towards(cursor, pulled.max(0.0)),
            false => cursor,
        };
        let count = match self.rope > 0.0 && pulled <= 0.0 {
            true => 0,
            false => (from.distance(cursor) / step)
                .ceil()
                .clamp(1.0, MAX_SAMPLES) as u32,
        };
        (1..=count).map(move |i| from.lerp(cursor, i as f32 / count as f32))
    }

    pub fn sample(
        &mut self,
        cursor: Vec2,
        view: &PointerView,
        mesh: &ChunkedMesh,
    ) -> Option<StrokeSample> {
        self.cursor = cursor;
        let sample = match self.grabbed {
            Some((seen, below)) => view.drag(cursor, seen).map(|(seen, normal)| Sight {
                position: seen + below,
                seen,
                normal,
            }),
            None => view.hit(cursor, mesh),
        };
        let Some(Sight {
            position: world_pos,
            seen,
            normal,
        }) = sample
        else {
            self.lifted = true;
            return None;
        };
        self.last = seen;
        Some(StrokeSample {
            world_pos,
            normal,
            landed: std::mem::take(&mut self.lifted) && self.grabbed.is_none(),
        })
    }
}

#[cfg(test)]
#[path = "sculpt_picking_tests.rs"]
mod tests;
