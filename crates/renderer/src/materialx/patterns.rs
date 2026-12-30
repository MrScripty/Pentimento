//! Point samples of 2D masks and cellular fields. Tiled shapes are centered
//! on the tile. Their staggered variants use a half-column offset per row.
use super::*;

pub(super) enum Pattern {
    Circle,
    Cloverleaf,
    Hexagon,
    Grid,
    Crosshatch,
}

const ROW_HEIGHT: f32 = 0.866025;

impl Pattern {
    fn contains(&self, p: Vec2, size: f32) -> bool {
        let p = p.abs();
        match self {
            Self::Circle => p.length_squared() <= size * size,
            Self::Cloverleaf => {
                let near = p.max_element() * 2. - size.abs();
                let far = p.min_element() * 2.;
                near * near + far * far <= size * size
            }
            Self::Hexagon => p.x.max(p.x * 0.5 + p.y * ROW_HEIGHT) <= size,
            Self::Grid => p.max_element() > 1. - size,
            Self::Crosshatch => (p.x - p.y).abs() * std::f32::consts::FRAC_1_SQRT_2 <= size,
        }
    }

    pub(super) fn sample(&self, mut p: Vec2, size: f32, tiled: bool, staggered: bool) -> Vec4 {
        let inside = if !tiled {
            self.contains(p, size)
        } else if !staggered || matches!(self, Self::Grid | Self::Crosshatch) {
            if staggered && p.y.rem_euclid(2.) > 1. {
                p.x += 0.5;
            }
            self.contains((p - p.floor()) * 2. - 1., size)
        } else {
            let height = if matches!(self, Self::Cloverleaf) {
                0.5
            } else {
                ROW_HEIGHT
            };
            if p.y.rem_euclid(2. * height) > height {
                p.x += 0.5;
            }
            let x = p.x.rem_euclid(1.);
            let y = p.y.rem_euclid(height);
            self.contains(Vec2::new(x.min(1. - x), y), size * 0.5)
                || self.contains(Vec2::new(x - 0.5, height - y), size * 0.5)
        };
        if inside { Vec4::ONE } else { Vec4::ZERO }
    }
}

pub(super) fn line(point: Vec4, segment: Vec4, radius: Vec4) -> Vec4 {
    let p = xy(point);
    let d = xy(segment);
    let length = d.length_squared();
    let nearest = if length > 0. {
        d * (p.dot(d) / length).clamp(0., 1.)
    } else {
        Vec2::ZERO
    };
    if p.distance(nearest) <= radius.x {
        Vec4::ONE
    } else {
        Vec4::ZERO
    }
}

// Use the same lattice as noise2d/3d. Integer lattice samples are independent
// of interpolation, and cell coordinates never enter a texture index.
fn cell(p: Vec3) -> Vec3 {
    let band = |d| painting::tip::noise3(p + Vec3::splat(d));
    Vec3::new(band(0.), band(19.), band(43.))
}

pub(super) fn worley(p: Vec3, jitter: f32, volume: bool, solid: bool) -> Vec4 {
    let base = p.floor();
    let local = p - base;
    let mut nearest = Vec3::splat(f32::INFINITY);
    let mut value = Vec3::ZERO;
    let depth = if volume { 1 } else { 0 };
    for z in -depth..=depth {
        for y in -1..=1 {
            for x in -1..=1 {
                let offset = Vec3::new(x as f32, y as f32, z as f32);
                let random = cell(base + offset);
                let mut delta = offset + 0.5 + jitter * (random - 0.5) - local;
                if !volume {
                    delta.z = 0.;
                }
                let d = delta.length_squared();
                if d < nearest.x {
                    value = random;
                    nearest = Vec3::new(d, nearest.x, nearest.y);
                } else if d < nearest.y {
                    nearest = Vec3::new(nearest.x, d, nearest.y);
                } else if d < nearest.z {
                    nearest.z = d;
                }
            }
        }
    }
    if solid {
        value.extend(0.)
    } else {
        nearest.map(f32::sqrt).extend(0.)
    }
}
