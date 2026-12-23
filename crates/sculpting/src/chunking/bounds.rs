//! Axis-aligned boxes for spatial queries.

use glam::Vec3;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Aabb {
    pub min: Vec3,
    pub max: Vec3,
}

impl Aabb {
    pub fn new(min: Vec3, max: Vec3) -> Self {
        Self { min, max }
    }

    /// A box around nothing, for growing with [`Self::include_point`].
    pub fn empty() -> Self {
        Self {
            min: Vec3::splat(f32::MAX),
            max: Vec3::splat(f32::MIN),
        }
    }

    pub fn around(points: &[Vec3]) -> Self {
        points.iter().fold(Self::empty(), |mut bounds, &point| {
            bounds.include_point(point);
            bounds
        })
    }

    pub fn include_point(&mut self, point: Vec3) {
        self.min = self.min.min(point);
        self.max = self.max.max(point);
    }

    pub fn intersects_sphere(&self, center: Vec3, radius: f32) -> bool {
        let closest = center.clamp(self.min, self.max);
        closest.distance_squared(center) <= radius * radius
    }

    pub fn center(&self) -> Vec3 {
        (self.min + self.max) * 0.5
    }

    pub fn size(&self) -> Vec3 {
        self.max - self.min
    }

    pub fn longest_axis(&self) -> usize {
        let size = self.size();
        if size.x >= size.y && size.x >= size.z {
            0
        } else if size.y >= size.z {
            1
        } else {
            2
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sphere_overlap_counts_the_nearest_point_of_the_box() {
        let bounds = Aabb::new(Vec3::ZERO, Vec3::ONE);
        assert!(bounds.intersects_sphere(Vec3::splat(0.5), 0.1));
        assert!(!bounds.intersects_sphere(Vec3::splat(3.0), 0.5));
        assert!(bounds.intersects_sphere(Vec3::new(1.5, 0.5, 0.5), 0.5));
    }

    #[test]
    fn the_longest_axis_follows_the_size() {
        for (size, axis) in [([10., 5., 2.], 0), ([2., 10., 5.], 1), ([2., 5., 10.], 2)] {
            let bounds = Aabb::new(Vec3::ZERO, Vec3::from_array(size));
            assert_eq!(bounds.longest_axis(), axis);
        }
    }
}
