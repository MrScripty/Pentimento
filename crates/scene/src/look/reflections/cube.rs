//! Light on the six faces of a cube, as cube textures are laid out.

use super::super::environment::{PreviewPixel, cube_side};
use super::lobe::Sample;
use bevy::math::{Vec2, Vec3};
use rayon::prelude::*;

/// Where the texture shows a direction of the world, and the other way around.
pub(super) fn in_the_world(direction: Vec3) -> Vec3 {
    direction * Vec3::new(1.0, 1.0, -1.0)
}

/// The direction of a texel in the texture.
pub(super) fn direction(face: usize, edge: usize, x: usize, y: usize) -> Vec3 {
    let place = |v: usize| (v as f32 + 0.5) / edge as f32 * 2.0 - 1.0;
    cube_side(face as u32, place(x), place(y)).normalize()
}

/// The face that a direction meets, where on it, and how long the direction is there.
#[inline(always)]
fn meet(direction: Vec3) -> (usize, Vec2, f32) {
    let size = direction.abs();
    let (face, place, long) = if size.x >= size.y && size.x >= size.z {
        let back = direction.x < 0.0;
        let s = if back { direction.z } else { -direction.z };
        (usize::from(back), Vec2::new(s, -direction.y), size.x)
    } else if size.y >= size.z {
        let down = direction.y < 0.0;
        let t = if down { -direction.z } else { direction.z };
        (2 + usize::from(down), Vec2::new(direction.x, t), size.y)
    } else {
        let back = direction.z < 0.0;
        let s = if back { -direction.x } else { direction.x };
        (4 + usize::from(back), Vec2::new(s, -direction.y), size.z)
    };
    (face, place / long, long)
}

/// Each face has a border of one texel from its neighbours, so that no seam is seen.
pub(super) struct Cube {
    edge: usize,
    texels: Vec<Vec3>,
}

impl Cube {
    /// Light by the direction in the texture.
    pub fn new(edge: usize, light: impl Fn(Vec3) -> Vec3 + Sync) -> Self {
        let texel = |i: usize| {
            let (face, x, y) = (i / (edge * edge), i % edge, i / edge % edge);
            light(direction(face, edge, x, y))
        };
        // Every texel can be much work, and there may be few.
        let texels = (0..edge * edge * 6).into_par_iter().with_max_len(64);
        Self::from_texels(edge, texels.map(texel).collect())
    }

    /// Rows of all faces one after the other, without borders.
    pub fn from_texels(edge: usize, inner: Vec<Vec3>) -> Self {
        let wide = edge + 2;
        let mut texels = vec![Vec3::ZERO; wide * wide * 6];
        for (i, row) in inner.chunks_exact(edge).enumerate() {
            let at = (i / edge * wide + i % edge + 1) * wide + 1;
            texels[at..at + edge].copy_from_slice(row);
        }
        let mut cube = Self { edge, texels };
        let last = edge as i32;
        for face in 0..6 {
            for along in -1..=last {
                for (x, y) in [(along, -1), (along, last), (-1, along), (last, along)] {
                    let place = |v: i32| (v as f32 + 0.5) / edge as f32 * 2.0 - 1.0;
                    let light = cube.inside(cube_side(face as u32, place(x), place(y)));
                    let at = cube.index(face, x, y);
                    cube.texels[at] = light;
                }
            }
        }
        cube
    }

    pub fn edge(&self) -> usize {
        self.edge
    }

    fn index(&self, face: usize, x: i32, y: i32) -> usize {
        let wide = self.edge + 2;
        (face * wide + (y + 1) as usize) * wide + (x + 1) as usize
    }

    /// The light in a direction without using any border.
    fn inside(&self, direction: Vec3) -> Vec3 {
        let (face, place, _) = meet(direction);
        let last = (self.edge - 1) as f32;
        let place = (place * 0.5 + 0.5) * self.edge as f32 - 0.5;
        let place = place.clamp(Vec2::ZERO, Vec2::splat(last));
        let (low, part) = (place.floor(), place.fract());
        let high = (low + 1.0).min(Vec2::splat(last));
        let texel = |x: f32, y: f32| self.texels[self.index(face, x as i32, y as i32)];
        let top = texel(low.x, low.y).lerp(texel(high.x, low.y), part.x);
        let bottom = texel(low.x, high.y).lerp(texel(high.x, high.y), part.x);
        top.lerp(bottom, part.y)
    }

    /// The light where a direction meets a face.
    #[inline(always)]
    fn on(&self, face: usize, place: Vec2) -> Vec3 {
        let wide = self.edge + 2;
        let place = (place * 0.5 + 0.5) * self.edge as f32 + 0.5;
        // No place on the face is outside of its border.
        let (x, y) = (place.x as usize, place.y as usize);
        let (x, y) = (x.min(self.edge), y.min(self.edge));
        let part = place - Vec2::new(x as f32, y as f32);
        let at = (face * wide + y) * wide + x;
        let (top, bottom) = (&self.texels[at..at + 2], &self.texels[at + wide..][..2]);
        let top = top[0].lerp(top[1], part.x);
        top.lerp(bottom[0].lerp(bottom[1], part.x), part.y)
    }

    pub fn at(&self, direction: Vec3) -> Vec3 {
        let (face, place, _) = meet(direction);
        self.on(face, place)
    }

    /// The same with half the edge.
    pub fn half(&self) -> Option<Self> {
        let edge = self.edge / 2;
        let texel = |i: usize| {
            let (face, x, y) = (i / (edge * edge), i % edge * 2, i / edge % edge * 2);
            let at = self.index(face, x as i32, y as i32);
            let next = at + self.edge + 2;
            let rows = [&self.texels[at..at + 2], &self.texels[next..next + 2]];
            rows.into_iter().flatten().sum::<Vec3>() / 4.0
        };
        let texels = (0..edge * edge * 6).into_par_iter().map(texel);
        (edge > 0).then(|| Self::from_texels(edge, texels.collect()))
    }

    /// The texels without borders, as the graphics card stores them.
    pub fn packed<P: PreviewPixel>(&self) -> Vec<P> {
        let rows = self.texels.par_chunks_exact(self.edge + 2).enumerate();
        rows.filter(|(row, _)| (1..=self.edge).contains(&(row % (self.edge + 2))))
            .flat_map_iter(|(_, row)| row[1..=self.edge].iter().copied().map(P::encode))
            .collect()
    }
}

/// The mean of samples around a direction.
pub(super) fn blend(levels: &[Cube], samples: &[Sample], direction: Vec3) -> Vec3 {
    let (right, up) = direction.any_orthonormal_pair();
    // Texels away from the middle of a face are seen under a smaller angle.
    let smaller = -1.5 * meet(direction).2.log2();
    let last = (levels.len() - 1) as f32;
    let mut light = Vec3::ZERO;
    for sample in samples {
        let Vec3 { x, y, z } = sample.direction;
        let (face, place, _) = meet(right * x + up * y + direction * z);
        // A mean of two levels would cost twice as much and be no closer.
        let level = (sample.level + smaller).clamp(0.0, last) + 0.5;
        light += levels[level as usize].on(face, place) * sample.weight;
    }
    light
}

const LANES: usize = 8;

/// Some texels side by side, for the processor to work on at once.
struct Texels {
    /// The middle of them, and the sine of how far they reach from there.
    middle: Vec3,
    reach: f32,
    direction: [[f32; LANES]; 3],
    light: [[f32; LANES]; 3],
    /// The part of all directions that a texel takes up.
    angle: [f32; LANES],
}

/// A cube to sum up in full.
pub(super) struct Sum(Vec<Texels>);

impl Sum {
    pub fn new(cube: &Cube) -> Self {
        let edge = cube.edge;
        let texel = |i: usize| {
            let (face, x, y) = (i / (edge * edge), i % edge, i / edge % edge);
            let direction = direction(face, edge, x, y);
            let long = meet(direction).2;
            let light = cube.texels[cube.index(face, x as i32, y as i32)];
            (direction.to_array(), light.to_array(), long.powi(3))
        };
        let count = edge * edge * 6;
        assert_eq!(count % LANES, 0);
        let group = |first: usize| {
            let texels: [_; LANES] = std::array::from_fn(|lane| texel(first + lane));
            let directions = texels.map(|t| Vec3::from(t.0));
            let middle = directions.iter().sum::<Vec3>().normalize();
            let far = |reach: f32, d: &Vec3| reach.max(d.cross(middle).length());
            Texels {
                middle,
                reach: directions.iter().fold(0.0, far),
                direction: std::array::from_fn(|axis| texels.map(|t| t.0[axis])),
                light: std::array::from_fn(|color| texels.map(|t| t.1[color])),
                angle: texels.map(|t| t.2),
            }
        };
        Self((0..count).step_by(LANES).map(group).collect())
    }

    /// Mean of the light in front of a surface, weighted by the cosine to its normal.
    #[inline(always)]
    pub fn mean(&self, normal: Vec3, weight: impl Fn(f32) -> f32) -> Vec3 {
        let mut light = [[0.0f32; LANES]; 3];
        let mut all = [0.0f32; LANES];
        for texels in &self.0 {
            if texels.middle.dot(normal) < -texels.reach {
                continue;
            }
            let mut weights = [0.0f32; LANES];
            for lane in 0..LANES {
                let [x, y, z] = &texels.direction;
                let facing = x[lane] * normal.x + y[lane] * normal.y + z[lane] * normal.z;
                let facing = if facing > 0.0 { facing } else { 0.0 };
                weights[lane] = weight(facing) * texels.angle[lane];
                all[lane] += weights[lane];
            }
            for (sum, color) in light.iter_mut().zip(&texels.light) {
                for lane in 0..LANES {
                    sum[lane] += color[lane] * weights[lane];
                }
            }
        }
        let all: f32 = all.iter().sum();
        Vec3::from(light.map(|color| color.iter().sum::<f32>() / all))
    }
}
