//! Random patterns in space. Everything is a pure function of the place and a
//! seed, so an object shows the same pattern whatever its UV layout.

use glam::{Vec2, Vec3, Vec4, Vec4Swizzles};

/// A lattice cell and the place inside it, from 0 to 1.
#[inline(always)]
pub(super) fn cell(x: f32) -> (i32, f32) {
    // The conversion rounds towards zero and saturates; `floor` would be a call.
    let i = x as i32;
    let i = i.wrapping_sub(i32::from((i as f32) > x));
    (i, (x - i as f32).clamp(0.0, 1.0))
}

#[inline(always)]
pub(super) fn hash(x: i32, y: i32, z: i32, seed: u32) -> u32 {
    scramble(
        (x as u32).wrapping_mul(0x9E37_79B1)
            ^ (y as u32).wrapping_mul(0x85EB_CA77)
            ^ (z as u32).wrapping_mul(0xC2B2_AE3D)
            ^ seed.wrapping_mul(0x27D4_EB2F),
    )
}

#[inline(always)]
pub(super) fn scramble(mut h: u32) -> u32 {
    h ^= h >> 15;
    h = h.wrapping_mul(0x2C1B_3C6D);
    h ^= h >> 12;
    h = h.wrapping_mul(0x297A_2D39);
    h ^ (h >> 15)
}

/// A hash as a number from 0 up to 1.
#[inline(always)]
pub(super) fn unit(h: u32) -> f32 {
    (h >> 8) as f32 / (1u32 << 24) as f32
}

/// Three independent numbers from one hash.
#[inline(always)]
pub(super) fn units(h: u32) -> Vec3 {
    let more = scramble(h ^ 0x5BD1_E995);
    Vec3::new(unit(h), unit(more), unit(scramble(more)))
}

#[inline(always)]
pub(super) fn smooth(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

const GRADIENTS: [Vec4; 16] = [
    Vec4::new(1.0, 1.0, 0.0, 0.0),
    Vec4::new(-1.0, 1.0, 0.0, 0.0),
    Vec4::new(1.0, -1.0, 0.0, 0.0),
    Vec4::new(-1.0, -1.0, 0.0, 0.0),
    Vec4::new(1.0, 0.0, 1.0, 0.0),
    Vec4::new(-1.0, 0.0, 1.0, 0.0),
    Vec4::new(1.0, 0.0, -1.0, 0.0),
    Vec4::new(-1.0, 0.0, -1.0, 0.0),
    Vec4::new(0.0, 1.0, 1.0, 0.0),
    Vec4::new(0.0, -1.0, 1.0, 0.0),
    Vec4::new(0.0, 1.0, -1.0, 0.0),
    Vec4::new(0.0, -1.0, -1.0, 0.0),
    Vec4::new(1.0, 1.0, 0.0, 0.0),
    Vec4::new(-1.0, 1.0, 0.0, 0.0),
    Vec4::new(0.0, -1.0, 1.0, 0.0),
    Vec4::new(0.0, -1.0, -1.0, 0.0),
];

/// Gradient noise, about -1 to 1 and 0 on average.
#[inline]
pub(super) fn gradient(p: Vec3, seed: u32) -> f32 {
    gradient_round(p, seed, 0)
}

/// Gradient noise that repeats after `period` cells in z, or never for 0.
#[inline]
pub(super) fn gradient_round(p: Vec3, seed: u32, period: i32) -> f32 {
    let ((ix, x), (iy, y), (iz, z)) = (cell(p.x), cell(p.y), cell(p.z));
    let (z0, z1) = match period {
        0 => (iz, iz.wrapping_add(1)),
        n => (iz.rem_euclid(n), iz.wrapping_add(1).rem_euclid(n)),
    };
    let hx = [ix, ix.wrapping_add(1)].map(|i| (i as u32).wrapping_mul(0x9E37_79B1));
    let hy = [iy, iy.wrapping_add(1)].map(|i| (i as u32).wrapping_mul(0x85EB_CA77));
    let salt = seed.wrapping_mul(0x27D4_EB2F);
    let hz = [z0, z1].map(|i| (i as u32).wrapping_mul(0xC2B2_AE3D) ^ salt);
    // One vector per edge along x: both ends of each of the four edges.
    let corner = |a: usize, b: usize, c: usize| {
        let g = GRADIENTS[(scramble(hx[a] ^ hy[b] ^ hz[c]) >> 13 & 15) as usize];
        g.dot(Vec4::new(x - a as f32, y - b as f32, z - c as f32, 0.0))
    };
    let low = Vec4::new(
        corner(0, 0, 0),
        corner(0, 1, 0),
        corner(0, 0, 1),
        corner(0, 1, 1),
    );
    let high = Vec4::new(
        corner(1, 0, 0),
        corner(1, 1, 0),
        corner(1, 0, 1),
        corner(1, 1, 1),
    );
    let ease = |t: f32| t * t * t * (t * (t * 6.0 - 15.0) + 10.0);
    let along = low + (high - low) * ease(x);
    let sheet = along.xz() + (along.yw() - along.xz()) * ease(y);
    sheet.x + (sheet.y - sheet.x) * ease(z)
}

/// Three independent values, for pushing places around.
#[inline]
pub(super) fn gradient3(p: Vec3, seed: u32) -> Vec3 {
    Vec3::new(
        gradient(p, seed),
        gradient(p + Vec3::new(31.4, -17.2, 5.9), seed ^ 0xA5A5),
        gradient(p + Vec3::new(-7.7, 41.3, -23.1), seed ^ 0x5A5A),
    )
}

/// The next octave's place: turned, so that the lattices never line up, which
/// would show as a grid.
#[inline(always)]
fn turned(p: Vec3) -> Vec3 {
    Vec3::new(
        0.80 * p.y + 0.60 * p.z,
        -0.80 * p.x + 0.36 * p.y - 0.48 * p.z,
        -0.60 * p.x - 0.48 * p.y + 0.64 * p.z,
    )
}

/// Share of a pattern to show when one of its cells is `texels` wide. Finer ones
/// would only flicker.
#[inline(always)]
pub(super) fn fade(texels: f32) -> f32 {
    (texels - 1.0).clamp(0.0, 1.0)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Style {
    Soft,
    Billowy,
    Ridged,
}

/// Settings of layered noise.
#[derive(Clone, Copy)]
pub(super) struct Octaves {
    /// How many sizes are layered; a part of one is a faint one.
    pub count: f32,
    /// Strength of each octave compared with the one before.
    pub roughness: f32,
    /// How much finer each octave is than the one before.
    pub step: f32,
}

/// Layered gradient noise from 0 to 1. `p` is in cells of the largest octave and
/// `texel` is the size of one texel in the same unit.
#[inline]
pub(super) fn layered(p: Vec3, texel: f32, o: Octaves, style: Style, seed: u32) -> f32 {
    // Turning a place that is endlessly far away would not give a number.
    let (mut p, mut texel) = (p.clamp(Vec3::splat(-1.0e9), Vec3::splat(1.0e9)), texel);
    let (mut sum, mut total, mut strength, mut left) = (0.0, 0.0, 1.0, o.count.clamp(1.0, 12.0));
    let mut seed = seed;
    while left > 0.0 {
        let part = strength * left.min(1.0);
        let shown = fade(1.0 / texel.max(1.0e-9));
        total += part;
        // A vanished octave leaves its average behind.
        let mean = match style {
            Style::Soft => 0.0,
            Style::Billowy => 0.27,
            Style::Ridged => 0.56,
        };
        if shown > 0.0 {
            let n = gradient(p, seed);
            let n = match style {
                Style::Soft => n,
                Style::Billowy => n.abs(),
                Style::Ridged => (1.0 - n.abs()).powi(2),
            };
            sum += part * (mean + (n - mean) * shown);
        } else {
            // Finer octaves are gone as well.
            let rest = remaining(strength, left, o.roughness) - part;
            total += rest;
            sum += (part + rest) * mean;
            break;
        }
        p = turned(p) * o.step + 11.3;
        texel *= o.step;
        strength *= o.roughness;
        left -= 1.0;
        seed = seed.wrapping_add(0x9E37);
    }
    let v = sum / total;
    let v = match style {
        Style::Soft => 0.5 + v * 0.85,
        Style::Billowy => v * 1.7,
        Style::Ridged => (v - 0.1) * 1.25,
    };
    v.clamp(0.0, 1.0)
}

/// Summed strength of this octave and all finer ones.
fn remaining(mut strength: f32, mut left: f32, roughness: f32) -> f32 {
    let mut sum = 0.0;
    while left > 0.0 {
        sum += strength * left.min(1.0);
        strength *= roughness;
        left -= 1.0;
    }
    sum
}

/// How distances are measured between the points of a cell pattern.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Metric {
    Round,
    Square,
    Diamond,
}

impl Metric {
    #[inline(always)]
    fn length(self, d: Vec3) -> f32 {
        match self {
            Self::Round => d.length_squared(),
            Self::Square => d.abs().max_element(),
            Self::Diamond => d.abs().element_sum(),
        }
    }
    #[inline(always)]
    fn finish(self, d: f32) -> f32 {
        if self == Self::Round { d.sqrt() } else { d }
    }
}

#[derive(Clone, Copy, Default)]
pub(super) struct Cells {
    /// Distances to the nearest and second nearest point.
    pub first: f32,
    pub second: f32,
    /// Distance to the border between the two cells.
    pub border: f32,
    /// Names the cell.
    pub id: u32,
}

/// Offsets of the cells around one, nearest first, so that most need no look.
const AROUND: [[i32; 3]; 27] = around();
const fn around() -> [[i32; 3]; 27] {
    let mut out = [[0; 3]; 27];
    let (mut n, mut reach) = (0, 0);
    while reach <= 3 {
        let mut i = 0;
        while i < 27 {
            let d = [i % 3 - 1, i / 3 % 3 - 1, i / 9 - 1];
            if d[0] * d[0] + d[1] * d[1] + d[2] * d[2] == reach {
                out[n] = d;
                n += 1;
            }
            i += 1;
        }
        reach += 1;
    }
    out
}

/// Cells around scattered points, one to each unit of space. `jitter` 0 is a grid.
#[inline]
pub(super) fn cells(p: Vec3, jitter: f32, metric: Metric, border: bool, seed: u32) -> Cells {
    let ((ix, x), (iy, y), (iz, z)) = (cell(p.x), cell(p.y), cell(p.z));
    let f = Vec3::new(x, y, z);
    let jitter = jitter.clamp(0.0, 1.0);
    let point = |d: [i32; 3]| {
        let h = hash(
            ix.wrapping_add(d[0]),
            iy.wrapping_add(d[1]),
            iz.wrapping_add(d[2]),
            seed,
        );
        let at = Vec3::from(d.map(|v| v as f32)) + 0.5 + (units(h) - 0.5) * jitter;
        (at - f, h)
    };
    let mut out = Cells {
        first: f32::MAX,
        second: f32::MAX,
        ..Cells::default()
    };
    let (mut nearest, mut nearest_cell) = (Vec3::ZERO, [0; 3]);
    for d in AROUND {
        // The nearest any point of that cell can be.
        let gap = |d: i32, f: f32| match d {
            -1 => f,
            1 => 1.0 - f,
            _ => 0.0,
        };
        let gap = Vec3::new(gap(d[0], x), gap(d[1], y), gap(d[2], z));
        if metric.length(gap) > out.second {
            continue;
        }
        let (to, id) = point(d);
        let distance = metric.length(to);
        if distance < out.first {
            out.second = out.first;
            out.first = distance;
            out.id = id;
            (nearest, nearest_cell) = (to, d);
        } else if distance < out.second {
            out.second = distance;
        }
    }
    out.first = metric.finish(out.first);
    out.second = metric.finish(out.second);
    if border {
        let mut least = f32::MAX;
        if metric == Metric::Round {
            // Exact distance to the plane between the nearest point and each other.
            for d in AROUND.iter().skip(1) {
                let d = std::array::from_fn(|i| nearest_cell[i] + d[i]);
                let (to, _) = point(d);
                let across = to - nearest;
                let length = across.length_squared();
                if length > 1.0e-9 {
                    least = least.min((nearest + to).dot(across) * 0.5 / length.sqrt());
                }
            }
        } else {
            least = (out.second - out.first) * 0.5;
        }
        out.border = least.max(0.0);
    }
    out
}

/// A pattern of rows of rectangles on a plane.
#[derive(Clone, Copy)]
pub(super) struct Bricks {
    pub size: Vec2,
    /// Width of the joint, how far the edge is rounded, and how uneven it is.
    pub joint: f32,
    pub bevel: f32,
    pub wobble: f32,
    /// How far every other row is moved, in bricks.
    pub shift: f32,
}

/// Height of a brick from 0 in the joint to 1 on top, and the name of the brick.
#[inline]
pub(super) fn bricks(p: Vec2, texel: f32, b: Bricks, seed: u32) -> (f32, u32) {
    let push = if b.wobble > 0.0 {
        let q = Vec3::new(p.x, p.y, 0.0) / (b.size.y * 0.55).max(1.0e-9);
        Vec2::new(gradient(q, seed ^ 77), gradient(q + 19.7, seed ^ 78))
            * (b.wobble * b.size.y * 0.09)
    } else {
        Vec2::ZERO
    };
    let p = p + push;
    let (row, y) = cell(p.y / b.size.y);
    let shifted = p.x / b.size.x + (row.rem_euclid(2)) as f32 * b.shift;
    let (column, x) = cell(shifted);
    let from_edge = |t: f32, size: f32| (t.min(1.0 - t)) * size;
    let edge = Vec2::new(from_edge(x, b.size.x), from_edge(y, b.size.y)) - b.joint * 0.5;
    // Corners are rounded by the same amount as edges.
    let round = b.bevel.max(1.0e-9);
    let inner = (Vec2::splat(round) - edge).max(Vec2::ZERO);
    let depth = round - inner.length();
    (rise(depth, round, texel), hash(column, row, 3, seed))
}

/// Profile of a bevelled edge `depth` inside its outline.
#[inline(always)]
pub(super) fn rise(depth: f32, bevel: f32, texel: f32) -> f32 {
    let width = bevel.max(texel);
    smooth((depth + (width - bevel) * 0.5) / width)
}

/// Six-sided tiles: height as for bricks and the name of the tile. `size` is the
/// width across the flats.
#[inline]
pub(super) fn hexagons(
    p: Vec2,
    texel: f32,
    size: f32,
    joint: f32,
    bevel: f32,
    seed: u32,
) -> (f32, u32) {
    const TALL: f32 = 1.732_050_8;
    let q = p / size;
    let nearest = |q: Vec2| {
        let ((ix, x), (iy, y)) = (cell(q.x), cell(q.y / TALL));
        ((ix, iy), Vec2::new(x - 0.5, (y - 0.5) * TALL))
    };
    let (a, from_a) = nearest(q);
    let (b, from_b) = nearest(q + Vec2::new(0.5, TALL * 0.5));
    let (name, from) = if from_a.length_squared() < from_b.length_squared() {
        (hash(a.0, a.1, 5, seed), from_a.abs())
    } else {
        (hash(b.0, b.1, 6, seed), from_b.abs())
    };
    let edge = 0.5 - from.x.max(from.x * 0.5 + from.y * TALL * 0.5);
    (rise(edge * size - joint * 0.5, bevel, texel), name)
}

/// Round dots, one to a cell: a dome from 0 at the rim to 1, and the dot's name.
#[inline]
pub(super) fn dots(p: Vec2, texel: f32, spread: Dots, seed: u32) -> (f32, u32) {
    let q = p / spread.spacing;
    let ((ix, x), (iy, y)) = (cell(q.x), cell(q.y));
    let mut best = (0.0f32, 0u32);
    for dy in -1..=1 {
        for dx in -1..=1 {
            let h = hash(ix.wrapping_add(dx), iy.wrapping_add(dy), 9, seed);
            let r = units(h);
            let radius = spread.radius * (1.0 - spread.vary * r.z);
            let at =
                Vec2::new(dx as f32, dy as f32) + 0.5 + (Vec2::new(r.x, r.y) - 0.5) * spread.jitter;
            let inside = radius - at.distance(Vec2::new(x, y));
            let bevel = radius * (1.0 - spread.hardness).max(0.02);
            let v = rise(inside, bevel, texel / spread.spacing);
            if v > best.0 {
                best = (v, h);
            }
        }
    }
    best
}

#[derive(Clone, Copy)]
pub(super) struct Dots {
    pub spacing: f32,
    /// In spacings, as are the other lengths.
    pub radius: f32,
    pub jitter: f32,
    pub vary: f32,
    pub hardness: f32,
}

#[derive(Clone, Copy)]
pub(super) struct Scratches {
    pub length: f32,
    pub width: f32,
    pub density: f32,
    /// Main direction in radians, and how far scratches stray from it, 0 to 1.
    pub angle: f32,
    pub stray: f32,
    pub bend: f32,
}

/// Fine lines in all directions, strongest in their middle.
#[inline]
pub(super) fn scratches(p: Vec2, texel: f32, s: Scratches, seed: u32) -> f32 {
    let mut found = 0.0f32;
    // A line thinner than a texel gets fainter instead of flickering.
    let width = s.width.max(texel * 0.75);
    let strength = s.width / width;
    for layer in 0..3u32 {
        let scale = [1.0, 0.73, 0.52][layer as usize];
        let size = s.length * scale;
        let turn = Vec2::from_angle(layer as f32 * 1.1);
        let q = turn.rotate(p) / size + layer as f32 * 5.3;
        let bent = if s.bend > 0.0 {
            q + Vec2::splat(gradient(Vec3::new(q.x, q.y, layer as f32), seed ^ 5)) * s.bend * 0.12
        } else {
            q
        };
        let ((ix, x), (iy, y)) = (cell(bent.x), cell(bent.y));
        for dy in -1..=1 {
            for dx in -1..=1 {
                let h = hash(ix.wrapping_add(dx), iy.wrapping_add(dy), layer as i32, seed);
                let r = units(h);
                if unit(scramble(h ^ 0x77)) > s.density {
                    continue;
                }
                let angle =
                    s.angle + layer as f32 * 1.1 + (r.z - 0.5) * std::f32::consts::PI * s.stray;
                let along = Vec2::from_angle(angle);
                let from = Vec2::new(x, y) - Vec2::new(dx as f32, dy as f32) - Vec2::new(r.x, r.y);
                let reach = 0.35 + 0.6 * unit(scramble(h ^ 0x91));
                let t = from.dot(along) / reach;
                let taper = (1.0 - t * t).max(0.0);
                let across = from.perp_dot(along).abs() * size;
                let line = (1.0 - across / width).max(0.0);
                found = found.max(line * taper * (0.35 + 0.65 * unit(scramble(h ^ 0x33))));
            }
        }
    }
    found * strength
}

#[cfg(test)]
mod tests {
    use super::*;

    fn places() -> impl Iterator<Item = Vec3> {
        (0..4000u32).map(|i| (units(scramble(i)) - 0.5) * 37.0)
    }

    #[test]
    fn noise_is_bounded_varied_and_continuous() {
        let o = Octaves {
            count: 6.0,
            roughness: 0.5,
            step: 2.0,
        };
        for style in [Style::Soft, Style::Billowy, Style::Ridged] {
            let (mut low, mut high, mut sum) = (1.0f32, 0.0f32, 0.0);
            for p in places() {
                let v = layered(p, 0.001, o, style, 3);
                assert!((0.0..=1.0).contains(&v));
                let near = layered(p + 1.0e-4, 0.001, o, style, 3);
                assert!((v - near).abs() < 0.02, "{style:?} {p}: {v} {near}");
                (low, high, sum) = (low.min(v), high.max(v), sum + v);
            }
            let mean = sum / 4000.0;
            assert!(low < 0.25 && high > 0.75, "{style:?} {low} {high}");
            assert!((0.3..0.7).contains(&mean), "{style:?} averages {mean}");
        }
        assert_ne!(gradient(Vec3::splat(0.3), 1), gradient(Vec3::splat(0.3), 2));
    }

    #[test]
    fn detail_finer_than_a_texel_fades_to_its_average() {
        let o = Octaves {
            count: 8.0,
            roughness: 0.6,
            step: 2.0,
        };
        for style in [Style::Soft, Style::Billowy, Style::Ridged] {
            let values: Vec<_> = places().map(|p| layered(p, 4.0, o, style, 1)).collect();
            assert!(values.iter().all(|v| (v - values[0]).abs() < 1.0e-6));
            let mean = places()
                .map(|p| layered(p, 1.0e-4, o, style, 1))
                .sum::<f32>()
                / 4000.0;
            assert!(
                (values[0] - mean).abs() < 0.12,
                "{style:?} {} {mean}",
                values[0]
            );
        }
    }

    #[test]
    fn repeating_noise_closes() {
        for p in places().take(200) {
            let p = Vec3::new(p.x, p.y, p.z.abs() % 7.0);
            let a = gradient_round(p, 5, 7);
            let b = gradient_round(p + Vec3::Z * 7.0, 5, 7);
            assert!((a - b).abs() < 1.0e-3);
        }
    }

    #[test]
    fn cells_match_an_exhaustive_search() {
        for metric in [Metric::Round, Metric::Square, Metric::Diamond] {
            for p in places().take(500) {
                let found = cells(p, 1.0, metric, true, 9);
                let base = p.floor();
                let mut all = Vec::new();
                for x in -1..=1 {
                    for y in -1..=1 {
                        for z in -1..=1 {
                            let c = base + Vec3::new(x as f32, y as f32, z as f32);
                            let h = hash(c.x as i32, c.y as i32, c.z as i32, 9);
                            all.push((metric.finish(metric.length(c + units(h) - p)), h));
                        }
                    }
                }
                all.sort_by(|a, b| a.0.total_cmp(&b.0));
                assert!((found.first - all[0].0).abs() < 1.0e-4);
                assert!((found.second - all[1].0).abs() < 1.0e-4);
                assert_eq!(found.id, all[0].1);
                assert!(found.border >= 0.0 && found.border <= found.second);
            }
        }
    }

    #[test]
    fn unusable_places_give_bounded_values() {
        let o = Octaves {
            count: 3.0,
            roughness: 0.5,
            step: 2.0,
        };
        for bad in [f32::INFINITY, f32::MAX, -1.0e30, 1.0e12] {
            let v = layered(Vec3::splat(bad), 1.0e-9, o, Style::Soft, 0);
            assert!((0.0..=1.0).contains(&v), "{bad} gives {v}");
            assert!(
                cells(Vec3::splat(bad), 1.0, Metric::Round, true, 0)
                    .first
                    .is_finite()
            );
        }
    }

    #[test]
    fn plane_patterns_stay_between_nothing_and_full() {
        for p in places() {
            let q = Vec2::new(p.x, p.y);
            let b = Bricks {
                size: Vec2::new(2.0, 1.0),
                joint: 0.1,
                bevel: 0.05,
                wobble: 0.5,
                shift: 0.5,
            };
            let d = Dots {
                spacing: 1.0,
                radius: 0.4,
                jitter: 0.5,
                vary: 0.5,
                hardness: 0.5,
            };
            let s = Scratches {
                length: 2.0,
                width: 0.02,
                density: 0.8,
                angle: 0.0,
                stray: 1.0,
                bend: 0.5,
            };
            for v in [
                bricks(q, 0.01, b, 1).0,
                hexagons(q, 0.01, 1.0, 0.1, 0.05, 1).0,
                dots(q, 0.01, d, 1).0,
                scratches(q, 0.01, s, 1),
            ] {
                assert!((0.0..=1.0).contains(&v), "{v}");
            }
        }
    }
}
