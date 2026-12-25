//! How much of the overlay is worth drawing from where the camera is.
//!
//! Wires closer together than a few pixels would only darken the surface, and cost
//! several times its memory.

use super::group_mesh::Extent;
use super::session::Stage;
use bevy::prelude::*;
use painting::poly_mesh::Element;
use painting::poly_mesh::pick::View;
use painting::poly_mesh::tools::Sight;

/// Pixels of a usual edge from which on wires are drawn, and points.
const WIRES: f32 = 3.0;
const POINTS: f32 = 8.0;
/// What is drawn already stays until it is this much smaller, so nothing flickers.
const STAYS: f32 = 0.7;

/// Parts of the overlay that are large enough on the screen to be drawn.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Detail {
    pub wires: bool,
    pub points: bool,
}

/// The camera in the space of the object.
#[derive(Clone, Copy, PartialEq)]
pub(super) struct Lens {
    view: View,
    /// Pixels of a unit at a distance of one.
    scale: f32,
    /// A small object has all its wires from everywhere.
    all: bool,
    /// Vertices are selected, so points are wanted at all.
    points: bool,
}

impl Lens {
    /// `large` is the number of elements from which on some are left out.
    pub fn new(view: View, stage: &Stage, large: usize) -> Self {
        let clip = view.clip_from_mesh;
        let across = Vec3::new(clip.x_axis.x, clip.y_axis.x, clip.z_axis.x);
        Self {
            view,
            scale: across.length() * view.size.x / 2.0,
            all: stage.mesh.vertex_count().max(stage.mesh.face_count()) <= large,
            points: stage.selection.kind() == Element::Vertex,
        }
    }
    pub fn sees(&self, extent: &Extent) -> bool {
        if extent.bounds.is_empty() {
            return false;
        }
        let cover = self.view.cover(&extent.bounds);
        cover.is_some_and(|[low, high]| {
            high.cmpge(Vec2::ZERO).all() && low.cmple(self.view.size).all()
        })
    }
    /// The detail for a group out of sight.
    pub fn least(&self) -> Detail {
        Detail {
            wires: self.all,
            points: self.all && self.points,
        }
    }
    /// The detail for a group that has another one now.
    pub fn detail(&self, extent: &Extent, before: Detail) -> Detail {
        let near = match self.view.sight {
            Sight::From(eye) => extent.nearest(eye),
            Sight::Along(_) => extent.nearest(Vec3::ZERO),
        };
        let depth = (self.view.clip_from_mesh * near.extend(1.0)).w;
        let edge = extent.edge * self.scale / depth.max(1.0e-6);
        let is_enough = |on: bool, limit: f32| edge >= if on { limit * STAYS } else { limit };
        Detail {
            wires: self.all || is_enough(before.wires, WIRES),
            points: self.points && (self.all || is_enough(before.points, POINTS)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::session::Space;
    use super::super::view::Sighting;
    use super::*;
    use painting::poly_mesh::PolyMesh;
    use painting::poly_mesh::search::Bounds;

    #[test]
    fn near_groups_have_wires_and_nearer_ones_points() {
        let points = vec![Vec3::ZERO, Vec3::X, Vec3::ONE];
        let mesh = PolyMesh::from_polygons(points, [&[0u32, 1, 2][..]], false).unwrap();
        let stage = Stage::new(mesh, Element::Vertex);
        let extent = Extent {
            bounds: Bounds {
                low: Vec3::splat(-0.5),
                high: Vec3::splat(0.5),
            },
            edge: 0.01,
        };
        let lens = |distance: f32, large: usize| {
            let size = Vec2::splat(1000.0);
            let view = Sighting::looking(Vec3::Z * distance, Vec3::ZERO, size);
            let space = Space::new(&GlobalTransform::IDENTITY);
            Lens::new(view.local(&space, true), &stage, large)
        };
        let detail = |distance: f32, before: Detail| lens(distance, 0).detail(&extent, before);
        let none = Detail::default();
        // A unit has 1207 pixels at a distance of one, and the group begins at 0.5.
        let all = detail(1.5, none);
        assert!(all.wires && all.points);
        let wires = detail(3.5, none);
        assert!(wires.wires && !wires.points);
        assert_eq!(detail(5.5, none), none);
        assert!(detail(5.5, wires).wires, "it does not flicker at the limit");
        assert_eq!(detail(9.0, wires), none);
        assert!(
            lens(50.0, 10).detail(&extent, none).points,
            "a small object"
        );
        assert!(lens(3.0, 0).sees(&extent));
        let aside = Extent {
            bounds: Bounds {
                low: Vec3::new(10.0, 0.0, 0.0),
                high: Vec3::new(11.0, 1.0, 1.0),
            },
            edge: 0.01,
        };
        assert!(!lens(3.0, 0).sees(&aside));
    }
}
