//! How dense a medium is from place to place.
//!
//! The density scales absorption, scattering and light alike. A way through the medium
//! therefore counts like a longer or shorter way through an even one, and every law for
//! even media holds for the amount that lies on the way.
use super::*;
use crate::Density;
use glam::Affine3A;
use std::sync::Arc;

/// Cells along a block. Blocks without anything in them are skipped.
pub(super) const BLOCK: usize = 8;

pub(super) struct Grid {
    pub density: Arc<Density>,
    /// From the world to cells.
    pub cells: Affine3A,
    pub size: [usize; 3],
    pub blocks: [usize; 3],
    pub filled: Vec<bool>,
}

impl Grid {
    /// `low` and `high` are the corners of the mesh before it is placed.
    pub fn new(density: Arc<Density>, place: Affine3A, low: Vec3, high: Vec3) -> Self {
        let size = density.size.map(|n| n as usize);
        let extent = (high - low).max(Vec3::splat(f32::MIN_POSITIVE));
        let scale = Vec3::from_array(density.size.map(|n| n as f32)) / extent;
        let cells = Affine3A::from_scale(scale) * Affine3A::from_translation(-low);
        let blocks = size.map(|n| n.div_ceil(BLOCK));
        let mut filled = vec![false; blocks.iter().product()];
        for (i, &value) in density.values.iter().enumerate() {
            if value <= 0. {
                continue;
            }
            let at = [i % size[0], i / size[0] % size[1], i / size[0] / size[1]];
            // Values reach into the cells around them.
            let from = at.map(|n| n.saturating_sub(1) / BLOCK);
            let to = [0, 1, 2].map(|k| ((at[k] + 1) / BLOCK).min(blocks[k] - 1));
            for z in from[2]..=to[2] {
                for y in from[1]..=to[1] {
                    for x in from[0]..=to[0] {
                        filled[x + blocks[0] * (y + blocks[1] * z)] = true;
                    }
                }
            }
        }
        Self {
            density,
            cells: cells * place.inverse(),
            size,
            blocks,
            filled,
        }
    }

    /// Between the centers of cells the density changes evenly.
    fn at(&self, cell: Vec3) -> f32 {
        let last = Vec3::from_array(self.size.map(|n| (n - 1) as f32));
        let place = (cell - 0.5).clamp(Vec3::ZERO, last);
        let part = place.fract();
        let low = place.as_uvec3().to_array().map(|n| n as usize);
        let high = [0, 1, 2].map(|k| (low[k] + 1).min(self.size[k] - 1));
        let value = |x, y, z| self.density.values[x + self.size[0] * (y + self.size[1] * z)];
        let line = |y, z| value(low[0], y, z) * (1. - part.x) + value(high[0], y, z) * part.x;
        let plane = |z| line(low[1], z) * (1. - part.y) + line(high[1], z) * part.y;
        plane(low[2]) * (1. - part.z) + plane(high[2]) * part.z
    }

    /// How far a ray goes until it leaves a block without anything in it, or nothing.
    fn empty(&self, cell: Vec3, way: Vec3) -> f32 {
        let size = BLOCK as f32;
        let last = Vec3::from_array(self.blocks.map(|n| (n - 1) as f32));
        let block = (cell / size).floor().clamp(Vec3::ZERO, last);
        let [x, y, z] = block.as_uvec3().to_array().map(|n| n as usize);
        if self.filled[x + self.blocks[0] * (y + self.blocks[1] * z)] {
            return 0.;
        }
        let side = Vec3::select(way.cmpgt(Vec3::ZERO), block + 1., block) * size;
        let room = (side - cell) / way;
        Vec3::select(way.cmpeq(Vec3::ZERO), Vec3::INFINITY, room).min_element()
    }

    /// How much lies between two places of a ray, up to `most`, and where that is reached.
    pub fn amount(&self, origin: Vec3, dir: Vec3, [start, end]: [f64; 2], most: f64) -> (f64, f64) {
        let from = self.cells.transform_point3(origin);
        let way = self.cells.transform_vector3(dir);
        // One look for each cell on the way.
        let steps = ((end - start) * f64::from(way.length())).ceil().max(1.);
        let step = (end - start) / steps;
        let (mut i, mut sum) = (0., 0.);
        while i < steps {
            let t = start + (i + 0.5) * step;
            let cell = from + way * t as f32;
            let room = f64::from(self.empty(cell, way));
            if room > 0. {
                i += (room / step).floor().max(1.);
                continue;
            }
            let density = f64::from(self.at(cell));
            if sum + density * step >= most && density > 0. {
                return (most, start + i * step + (most - sum) / density);
            }
            sum += density * step;
            i += 1.;
        }
        (sum, end)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grid(size: [u32; 3], value: impl Fn([u32; 3]) -> f32) -> Grid {
        let cells = (0..size.iter().product())
            .map(|i| value([i % size[0], i / size[0] % size[1], i / size[0] / size[1]]));
        let density = Density {
            size,
            values: cells.collect(),
        };
        let place = Affine3A::from_scale_rotation_translation(
            Vec3::new(2., 1., 4.),
            glam::Quat::from_rotation_y(0.5),
            Vec3::new(3., -1., 2.),
        );
        Grid::new(Arc::new(density), place, Vec3::ZERO, Vec3::ONE)
    }

    #[test]
    fn a_slope_is_summed_along_any_way_and_its_places_are_found() {
        // Twice as dense for each half of the height.
        let grid = grid([4, 32, 4], |[_, y, _]| (y as f32 + 0.5) / 32.);
        let place = grid.cells.inverse();
        let [a, b] = [Vec3::new(1., 2., 1.), Vec3::new(3., 30., 3.)]
            .map(|cell| place.transform_point3(cell));
        let (dir, length) = ((b - a).normalize(), f64::from(a.distance(b)));
        let (all, end) = grid.amount(a, dir, [0., length], f64::INFINITY);
        assert!((all - 0.5 * length).abs() < 1e-3 * length, "{all}");
        assert_eq!(end, length);
        // A quarter of it lies before the place where the square of the height grew by one.
        let share = |t: f64| {
            let height = (2. + 28. * t / length) / 32.;
            (height * height - (1. / 16f64).powi(2))
                / ((15f64 / 16.).powi(2) - (1f64 / 16.).powi(2))
        };
        let (some, place) = grid.amount(a, dir, [0., length], all * 0.25);
        assert_eq!(some, all * 0.25);
        assert!((share(place) - 0.25).abs() < 2e-3, "{}", share(place));
    }

    #[test]
    fn empty_blocks_are_skipped_and_lose_nothing() {
        let mut full = grid([40, 40, 40], |[x, y, z]| {
            let apart = Vec3::new(x as f32, y as f32, z as f32) - Vec3::new(31., 12., 20.);
            (4. - apart.length()).max(0.)
        });
        let skipping = full.filled.clone();
        assert!(skipping.iter().filter(|f| **f).count() < 20);
        let place = full.cells.inverse();
        let mut random = Random::seeded(5);
        let mut met = 0;
        for _ in 0..400 {
            // From anywhere past a place near the ball.
            let mut near = |center: Vec3, by: f32| {
                let (u, v) = (random.pair(), random.next());
                center + by * (Vec3::new(u.x, u.y, v) - 0.5)
            };
            let from = near(Vec3::splat(20.), 50.);
            let to = near(Vec3::new(31.5, 12.5, 20.5), 12.);
            let [a, b] = [from, from + 1.5 * (to - from)].map(|cell| place.transform_point3(cell));
            let way = (b - a).normalize();
            let ends = [0., f64::from(a.distance(b))];
            full.filled.clone_from(&skipping);
            let quick = full.amount(a, way, ends, f64::INFINITY).0;
            full.filled.fill(true);
            let slow = full.amount(a, way, ends, f64::INFINITY).0;
            assert!((quick - slow).abs() < 1e-9 + 1e-5 * slow, "{quick} {slow}");
            met += usize::from(slow > 0.);
        }
        assert!((40..400).contains(&met), "{met}");
    }
}
