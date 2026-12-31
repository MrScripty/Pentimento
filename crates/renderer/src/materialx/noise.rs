//! Point-sampled MaterialX noise. Use the same lattice coordinates, Jenkins
//! lookup3 seed, Perlin gradients and component offsets as the 1.39 GLSL
//! generator so different noise nodes agree on the same field.
use super::*;

fn lattice(p: Vec3, volume: bool, channel: Option<u32>) -> u32 {
    let mut keys = [p.x as i32 as u32, p.y as i32 as u32, p.z as i32 as u32, 0];
    let mut n = if volume { 3 } else { 2 };
    if let Some(c) = channel {
        keys[n] = c;
        n += 1;
    }
    let seed = 0xdead_beefu32 + 13 + 4 * n as u32;
    let mut state = [0, 1, 2].map(|i| seed.wrapping_add(if i < n { keys[i] } else { 0 }));
    if n == 4 {
        for (i, shift) in [4, 6, 8, 16, 19, 4].into_iter().enumerate() {
            let a = i % 3;
            let c = (i + 2) % 3;
            state[a] = state[a].wrapping_sub(state[c]) ^ state[c].rotate_left(shift);
            state[c] = state[c].wrapping_add(state[(i + 1) % 3]);
        }
        state[0] = state[0].wrapping_add(keys[3]);
    }
    for (i, shift) in [14, 11, 25, 16, 4, 14, 24].into_iter().enumerate() {
        let a = (i + 2) % 3;
        let b = state[(i + 1) % 3];
        state[a] = (state[a] ^ b).wrapping_sub(b.rotate_left(shift));
    }
    state[2]
}

pub(super) fn cell(p: Vec3, volume: bool) -> f32 {
    lattice(p.floor(), volume, None) as f32 / u32::MAX as f32
}

pub(super) fn cell_vector(p: Vec3, volume: bool) -> Vec3 {
    Vec3::from_array(
        [0, 1, 2].map(|axis| lattice(p.floor(), volume, Some(axis)) as f32 / u32::MAX as f32),
    )
}

fn gradient(seed: u32, d: Vec3, volume: bool) -> f32 {
    let h = seed & 15;
    let (u, v) = if volume {
        (
            if h < 8 { d.x } else { d.y },
            match h {
                0..=3 => d.y,
                12 | 14 => d.x,
                _ => d.z,
            },
        )
    } else if h & 4 == 0 {
        (d.x, 2. * d.y)
    } else {
        (d.y, 2. * d.x)
    };
    let sign = |v: f32, bit: u32| if h & bit == 0 { v } else { -v };
    sign(u, 1) + sign(v, 2)
}

fn perlin(p: Vec3, volume: bool, channels: usize) -> Vec3 {
    let base = p.floor();
    let d = p - base;
    let fade = d * d * d * (d * (d * 6. - 15.) + 10.);
    let count = if volume { 8 } else { 4 };
    let mut result = Vec3::ZERO;
    for corner in 0..count {
        let offset = Vec3::new(
            (corner & 1) as f32,
            ((corner >> 1) & 1) as f32,
            (corner >> 2) as f32,
        );
        let weights = Vec3::ONE - (fade - offset).abs();
        let weight = weights.x * weights.y * if volume { weights.z } else { 1. };
        let seed = lattice(base + offset, volume, None);
        for lane in 0..channels.min(3) {
            result[lane] += weight * gradient(seed >> (lane * 8), d - offset, volume);
        }
    }
    result * if volume { 0.982 } else { 0.6616 }
}

pub(super) fn field(
    p: Vec3,
    volume: bool,
    width: usize,
    octaves: usize,
    lacunarity: f32,
    diminish: f32,
    fractal: bool,
) -> Vec4 {
    let offset = if fractal {
        Vec3::new(19., 193., 17.)
    } else {
        Vec3::new(19., 73., 29.)
    };
    let shifted_lane = if width == 4 {
        Some(3)
    } else if fractal && width == 2 {
        Some(1)
    } else {
        None
    };
    let mut a = p;
    let mut b = p + offset;
    let mut weight = 1_f32;
    let mut sum = Vec4::ZERO;
    for _ in 0..octaves {
        if !a.is_finite() || !weight.is_finite() {
            break;
        }
        let mut v = perlin(a, volume, shifted_lane.unwrap_or(width)).extend(0.);
        if let Some(i) = shifted_lane {
            v[i] = perlin(b, volume, 1).x;
        }
        sum += v * weight;
        a *= lacunarity;
        b *= lacunarity;
        weight *= diminish;
    }
    sum
}
