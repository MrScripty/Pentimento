//! A panorama of light from all directions.
//!
//! It is kept as a small image in the project. The renderer needs the six faces of a
//! cube, which are made from it whenever the surroundings change. This makes the one
//! that is seen behind the scene, and `reflections/` those that light it.

use bevy::asset::RenderAssetUsages;
use bevy::prelude::*;
use bevy::render::render_resource::{
    Extent3d, TextureDimension, TextureFormat, TextureViewDescriptor, TextureViewDimension,
};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::f32::consts::{PI, TAU};
use std::io::Cursor;

/// Widest panorama kept in a project. Wider files are made smaller.
pub(super) const MOST_WIDTH: u32 = 4096;
/// Widest panorama that is read at all.
const MOST_READ_WIDTH: u32 = 16384;
/// Largest edge of the cube behind the scene.
const MOST_EDGE: u32 = if cfg!(target_arch = "wasm32") {
    256
} else {
    1024
};
/// Brightest value a pixel can hold.
const BRIGHTEST: f32 = 65408.0;

/// Rows run from the zenith down to the nadir. The middle of a row looks along -Z,
/// and columns turn to the right.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Environment {
    width: u32,
    height: u32,
    /// Three numbers with a common exponent, as `Rgb9e5Ufloat` stores them.
    #[serde(with = "painting::pixel_codec")]
    pixels: Vec<u32>,
}

pub(super) fn pack(color: Vec3) -> u32 {
    let color = color.max(Vec3::ZERO).min(Vec3::splat(BRIGHTEST));
    let largest = color.max_element();
    if largest < 1.0e-6 {
        return 0;
    }
    // The exponent leaves nine bits for the largest number.
    let mut exponent = largest.log2().floor() as i32 + 1;
    if (largest / 2.0f32.powi(exponent - 9)).round() >= 512.0 {
        exponent += 1;
    }
    let exponent = exponent.max(-15);
    let [r, g, b] = (color / 2.0f32.powi(exponent - 9)).round().to_array();
    (r as u32) | (g as u32) << 9 | (b as u32) << 18 | ((exponent + 15) as u32) << 27
}

pub(super) fn unpack(value: u32) -> Vec3 {
    let part = |shift: u32| (value >> shift & 511) as f32;
    Vec3::new(part(0), part(9), part(18)) * 2.0f32.powi((value >> 27) as i32 - 24)
}

/// Pixels of a panorama at some size.
pub(super) struct Level {
    width: usize,
    height: usize,
    pixels: Vec<Vec3>,
}

impl Level {
    /// Average groups of pixels to at most this width.
    fn reduced(self, width: usize) -> Self {
        let by = self.width.div_ceil(width.max(1));
        if by < 2 {
            return self;
        }
        let (width, height) = (self.width / by, (self.height / by).max(1));
        let pixels = (0..width * height)
            .into_par_iter()
            .map(|i| {
                let (x, y) = (i % width * by, i / width * by);
                let rows = (y..(y + by).min(self.height)).map(|y| y * self.width + x);
                let sum: Vec3 = rows.flat_map(|at| &self.pixels[at..at + by]).sum();
                sum / (by * by) as f32
            })
            .collect();
        Self {
            width,
            height,
            pixels,
        }
    }

    pub fn at(&self, direction: Vec3) -> Vec3 {
        sample(self.width, self.height, direction, |i| self.pixels[i])
    }
}

impl Environment {
    /// Interpolate packed pixels in linear light without expanding the entire panorama.
    pub(super) fn at(&self, direction: Vec3) -> Vec3 {
        sample(self.width as usize, self.height as usize, direction, |i| {
            unpack(self.pixels[i])
        })
    }
}

fn sample(width: usize, height: usize, direction: Vec3, read: impl Fn(usize) -> Vec3) -> Vec3 {
    let u = 0.5 + direction.x.atan2(-direction.z) / TAU;
    let v = direction.y.clamp(-1.0, 1.0).acos() / PI;
    let (x, y) = (u * width as f32 - 0.5, v * height as f32 - 0.5);
    let (part_x, part_y) = (x - x.floor(), y - y.floor());
    let (x, y) = (x.floor() as i64, y.floor() as i64);
    let texel = |x: i64, y: i64| {
        let x = x.rem_euclid(width as i64) as usize;
        let y = y.clamp(0, height as i64 - 1) as usize;
        read(y * width + x)
    };
    let top = texel(x, y).lerp(texel(x + 1, y), part_x);
    let bottom = texel(x, y + 1).lerp(texel(x + 1, y + 1), part_x);
    top.lerp(bottom, part_y)
}

/// Where a texel of a cube texture is on its cube.
#[inline(always)]
pub(super) fn cube_side(face: u32, s: f32, t: f32) -> Vec3 {
    match face {
        0 => Vec3::new(1.0, -t, -s),
        1 => Vec3::new(-1.0, -t, s),
        2 => Vec3::new(s, 1.0, t),
        3 => Vec3::new(s, -1.0, -t),
        4 => Vec3::new(s, -t, 1.0),
        _ => Vec3::new(-s, -t, -1.0),
    }
}

/// The direction in the world that a texel of a cube texture shows. Cube textures are
/// left-handed, so the renderer looks them up with Z turned around.
fn cube_direction(face: u32, s: f32, t: f32) -> Vec3 {
    (cube_side(face, s, t) * Vec3::new(1.0, 1.0, -1.0)).normalize()
}

/// A cube texture with its smaller levels. Each has the rows of all faces.
pub(super) fn cube_image(edge: u32, levels: &[Vec<u32>]) -> Image {
    let size = Extent3d {
        width: edge,
        height: edge,
        depth_or_array_layers: 6,
    };
    // All levels of a face come before the next face.
    let faces = (0..6).flat_map(|face| levels.iter().map(move |level| (face, level)));
    let parts = faces.map(|(face, level)| {
        let texels = level.len() / 6;
        bytemuck::cast_slice::<u32, u8>(&level[face * texels..][..texels])
    });
    let data = parts.collect::<Vec<_>>().concat();
    let mut image = Image::new_uninit(
        size,
        TextureDimension::D2,
        TextureFormat::Rgb9e5Ufloat,
        // Only the graphics card reads it, and it is large.
        RenderAssetUsages::RENDER_WORLD,
    );
    image.texture_descriptor.mip_level_count = levels.len() as u32;
    image.data = Some(data);
    image.texture_view_descriptor = Some(TextureViewDescriptor {
        dimension: Some(TextureViewDimension::Cube),
        ..default()
    });
    image
}

impl Environment {
    /// Draw a panorama from the light in every direction.
    pub fn draw(width: u32, light: impl Fn(Vec3) -> Vec3 + Sync) -> Self {
        let height = width / 2;
        let pixels = (0..width * height)
            .into_par_iter()
            .map(|i| {
                let u = ((i % width) as f32 + 0.5) / width as f32;
                let v = ((i / width) as f32 + 0.5) / height as f32;
                let (side, forward) = ((u - 0.5) * TAU).sin_cos();
                let (flat, up) = (v * PI).sin_cos();
                pack(light(Vec3::new(side * flat, up, -forward * flat)))
            })
            .collect();
        Self {
            width,
            height,
            pixels,
        }
    }

    /// Read a .hdr or .exr file. Its size is checked before it is decoded.
    pub fn read(bytes: &[u8]) -> Result<Self, String> {
        let unreadable = || "This panorama cannot be read. Use a .hdr or .exr file.".to_string();
        let reader = || {
            image::ImageReader::new(Cursor::new(bytes))
                .with_guessed_format()
                .ok()
                .filter(|r| {
                    use image::ImageFormat::{Hdr, OpenExr};
                    matches!(r.format(), Some(Hdr | OpenExr))
                })
                .ok_or_else(unreadable)
        };
        let (width, height) = reader()?.into_dimensions().map_err(|_| unreadable())?;
        if width > MOST_READ_WIDTH || height > MOST_READ_WIDTH / 2 || height == 0 {
            return Err(format!(
                "This panorama is {width} by {height} pixels. Up to {MOST_READ_WIDTH} by {} \
                 can be read.",
                MOST_READ_WIDTH / 2
            ));
        }
        let shape = width as f32 / height as f32;
        if !(1.8..=2.2).contains(&shape) || height < 4 {
            return Err(
                "This picture is no panorama. A panorama is twice as wide as it is high.".into(),
            );
        }
        let mut reader = reader()?;
        let mut limits = image::Limits::default();
        limits.max_alloc = Some(u64::from(MOST_READ_WIDTH).pow(2) / 2 * 16);
        reader.limits(limits);
        let image = reader.decode().map_err(|_| unreadable())?.into_rgb32f();
        let pixels = image.as_raw().as_chunks::<3>().0.par_iter().map(|p| {
            // Damaged numbers would spread over the whole scene.
            let color = Vec3::from(p.map(|v| if v.is_finite() { v } else { 0.0 }));
            color.clamp(Vec3::ZERO, Vec3::splat(BRIGHTEST))
        });
        let level = Level {
            width: width as usize,
            height: height as usize,
            pixels: pixels.collect(),
        };
        let level = level.reduced(MOST_WIDTH as usize);
        Ok(Self {
            width: level.width as u32,
            height: level.height as u32,
            pixels: level.pixels.into_par_iter().map(pack).collect(),
        })
    }

    /// Check a panorama from a project file.
    pub fn validate(&self) -> Result<(), String> {
        let fits = (4..=MOST_WIDTH).contains(&self.width)
            && (2..=MOST_WIDTH).contains(&self.height)
            && self.pixels.len() == self.width as usize * self.height as usize;
        fits.then_some(())
            .ok_or("The project's surroundings are damaged.".into())
    }

    pub fn bytes(&self) -> usize {
        self.pixels.len() * 4
    }

    pub(super) fn level(&self) -> Level {
        Level {
            width: self.width as usize,
            height: self.height as usize,
            pixels: self.pixels.par_iter().map(|p| unpack(*p)).collect(),
        }
    }

    /// The cube texture of this panorama, blurred by an angle in radians.
    pub fn cube(&self, blur: f32) -> Image {
        // Seven samples across, set apart by most of the angle, cover the blur.
        const REACH: i32 = 3;
        let spacing = blur * 0.75;
        let blurred = blur > 0.004;
        let mut level = self.level();
        let wanted = if blurred {
            level = level.reduced((TAU / spacing) as usize + 8);
            (PI / 2.0 / spacing) as u32
        } else {
            self.width / 4
        };
        let edge = wanted.next_power_of_two().clamp(32, MOST_EDGE);
        let sample = |direction: Vec3| {
            if !blurred {
                return level.at(direction);
            }
            let (right, up) = direction.any_orthonormal_pair();
            let (mut sum, mut weights) = (Vec3::ZERO, 0.0);
            for i in -REACH..=REACH {
                for j in -REACH..=REACH {
                    let (x, y) = (i as f32 * spacing, j as f32 * spacing);
                    let weight = (-(x * x + y * y) / (2.0 * blur * blur)).exp();
                    let near = (direction + right * x + up * y).normalize();
                    sum += level.at(near) * weight;
                    weights += weight;
                }
            }
            sum / weights
        };
        let texels = edge * edge * 6;
        let pixels: Vec<u32> = (0..texels)
            .into_par_iter()
            .map(|i| {
                let place = |v: u32| (v as f32 + 0.5) / edge as f32 * 2.0 - 1.0;
                let (s, t) = (place(i % edge), place(i / edge % edge));
                pack(sample(cube_direction(i / (edge * edge), s, t)))
            })
            .collect();
        cube_image(edge, &[pixels])
    }
}

/// Light that falls on a surface facing `normal` from all texels of a cube.
#[cfg(test)]
pub(super) fn irradiance(texels: &[u32], edge: usize, normal: Vec3) -> Vec3 {
    let light = |(i, texel): (usize, &u32)| {
        let place = |v: usize| (v as f32 + 0.5) / edge as f32 * 2.0 - 1.0;
        let (s, t) = (place(i % edge), place(i / edge % edge));
        let direction = cube_direction((i / (edge * edge)) as u32, s, t);
        // Texels near the corners of a face are seen under a smaller angle.
        let angle = 4.0 / (edge * edge) as f32 / (1.0 + s * s + t * t).powf(1.5);
        unpack(*texel) * direction.dot(normal).max(0.0) * angle
    };
    texels.iter().enumerate().map(light).sum()
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    /// A Radiance file without compression.
    pub fn hdr(width: u32, height: u32, color: impl Fn(u32, u32) -> [u8; 4]) -> Vec<u8> {
        let mut bytes =
            format!("#?RADIANCE\nFORMAT=32-bit_rle_rgbe\n\n-Y {height} +X {width}\n").into_bytes();
        for y in 0..height {
            for x in 0..width {
                bytes.extend(color(x, y));
            }
        }
        bytes
    }

    #[test]
    fn packed_colors_keep_their_brightness() {
        let colors = [
            Vec3::ZERO,
            Vec3::ONE,
            Vec3::new(0.001, 0.0005, 0.0),
            Vec3::new(511.9, 3.0, 0.25),
            Vec3::new(1.0e9, 60000.0, 1.0),
        ];
        for color in colors {
            let expected = color.min(Vec3::splat(BRIGHTEST));
            let error = (unpack(pack(color)) - expected).abs().max_element();
            assert!(error <= expected.max_element() / 500.0, "{color}: {error}");
        }
        assert_eq!(unpack(pack(Vec3::splat(-1.0))), Vec3::ZERO);
    }

    #[test]
    fn every_direction_keeps_its_light_in_the_cube() {
        let light = |d: Vec3| (d + 1.0) * 2.0;
        let environment = Environment::draw(256, light);
        for blur in [0.0, 0.02] {
            let cube = environment.cube(blur);
            let edge = cube.width() as usize;
            let texels = bytemuck::cast_slice::<u8, u32>(cube.data.as_ref().unwrap());
            assert_eq!(texels.len(), edge * edge * 6);
            for (i, texel) in texels.iter().enumerate().step_by(97) {
                let place = |v: usize| (v as f32 + 0.5) / edge as f32 * 2.0 - 1.0;
                let face = (i / (edge * edge)) as u32;
                let direction = cube_direction(face, place(i % edge), place(i / edge % edge));
                let error = (unpack(*texel) - light(direction)).abs().max_element();
                assert!(error < 0.06, "face {face} {direction}: {error}");
            }
        }
    }

    #[test]
    fn a_strong_blur_spreads_a_small_lamp() {
        let lamp = |d: Vec3| Vec3::splat(if d.x > 0.98 { 100.0 } else { 0.0 });
        let environment = Environment::draw(512, lamp);
        let dark = |blur: f32| {
            let cube = environment.cube(blur);
            let texels = bytemuck::cast_slice::<u8, u32>(cube.data.as_ref().unwrap());
            texels.iter().filter(|t| **t == 0).count() as f32 / texels.len() as f32
        };
        assert!(dark(0.0) > 0.98);
        assert!(dark(0.3) < 0.9);
    }

    #[test]
    fn files_are_read_and_others_refused() {
        let bytes = hdr(8, 4, |x, _| [128, 64, 0, if x < 4 { 129 } else { 131 }]);
        let read = Environment::read(&bytes).unwrap();
        assert_eq!((read.width, read.height), (8, 4));
        assert!(unpack(read.pixels[0]).distance(Vec3::new(1.0, 0.5, 0.0)) < 0.02);
        assert!(unpack(read.pixels[7]).distance(Vec3::new(4.0, 2.0, 0.0)) < 0.06);
        read.validate().unwrap();
        assert!(Environment::read(&bytes[..60]).is_err());
        assert!(Environment::read(b"no picture").is_err());
        let square = hdr(8, 8, |_, _| [128; 4]);
        assert!(Environment::read(&square).unwrap_err().contains("twice"));
        let huge = b"#?RADIANCE\nFORMAT=32-bit_rle_rgbe\n\n-Y 500000 +X 1000000\n";
        assert!(Environment::read(huge).unwrap_err().contains("pixels"));
        let mut damaged = read;
        damaged.pixels.pop();
        assert!(damaged.validate().is_err());
    }
}
