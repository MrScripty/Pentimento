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
use pentimento_color::ColorSpace;
use pentimento_renderer as render;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::f32::consts::{PI, TAU};
use std::io::Cursor;
use std::mem::size_of_val;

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

/// Convert the stored linear AP1 values to the signed linear Rec.709 interface
/// shared by Bevy and the offline lighting sampler. Do not clamp to the gamut.
pub(super) fn extended_rgb() -> Mat3 {
    ColorSpace::AcesCg.transform_to(ColorSpace::Rec709)
}

/// Keep the full range of float samples during reduction. Ordinary image
/// resizers can clamp float channels to [0,1]. Weight each sample by its
/// overlap with the destination pixel so small lights retain their power
/// even when the dimensions do not divide evenly.
pub(super) fn reduce_light(
    source: (u32, u32),
    size: (u32, u32),
    read: impl Fn(u32, u32) -> Vec3 + Sync,
) -> Vec<[f32; 3]> {
    let (width, height) = size;
    let contributions = |i: u32, from: u32, to: u32| {
        // In units of 1/to source pixels, all boundaries are integers.
        let step = u64::from(to);
        let start = u64::from(i) * u64::from(from);
        let end = start + u64::from(from);
        (start / step..end.div_ceil(step)).map(move |j| {
            let overlap = end.min((j + 1) * step) - start.max(j * step);
            (j as u32, overlap as f64)
        })
    };
    let area = f64::from(source.0) * f64::from(source.1);
    (0..width * height)
        .into_par_iter()
        .map(|i| {
            let (x, y) = (i % width, i / width);
            if size == source {
                return read(x, y).to_array();
            }
            let xs = contributions(x, source.0, width);
            let mut sum = bevy::math::DVec3::ZERO;
            for (sy, wy) in contributions(y, source.1, height) {
                for (sx, wx) in xs.clone() {
                    sum += read(sx, sy).as_dvec3() * (wx * wy);
                }
            }
            (sum / area).as_vec3().to_array()
        })
        .collect()
}

/// A document carries one complete representation. Also reject finite AP1
/// colors that overflow the float lighting interface on conversion.
pub(super) fn valid_pixels(count: usize, packed: &[u32], acescg: &[[f32; 3]]) -> bool {
    if acescg.is_empty() {
        return packed.len() == count;
    }
    let matrix = extended_rgb();
    packed.is_empty()
        && acescg.len() == count
        && acescg.iter().all(|pixel| {
            let value = Vec3::from(*pixel);
            value.is_finite() && (matrix * value).is_finite()
        })
}

/// Rows run from the zenith down to the nadir. The middle of a row looks along -Z,
/// and columns turn to the right.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Environment {
    width: u32,
    height: u32,
    /// Legacy panoramas and built-in skies store positive linear Rec.709.
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        with = "painting::pixel_codec"
    )]
    pixels: Vec<u32>,
    /// Imported lighting uses signed scene-linear ACEScg.
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        with = "painting::pixel_codec"
    )]
    acescg: Vec<[f32; 3]>,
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
    pub(super) fn managed(&self) -> bool {
        !self.acescg.is_empty()
    }

    /// All pixels in linear Rec.709, as [Self::at] mixes them.
    pub(super) fn table(&self) -> render::table::Picture {
        let matrix = extended_rgb();
        let pixels = if self.managed() {
            let pixels = self.acescg.par_iter();
            pixels.map(|p| matrix * Vec3::from(*p)).collect()
        } else {
            self.pixels.par_iter().map(|p| unpack(*p)).collect()
        };
        render::table::Picture {
            width: self.width,
            height: self.height,
            pixels: render::table::Pixels::Linear(pixels),
            repeats: false,
        }
    }

    /// Interpolate in the stored linear gamut, then transform once per ray.
    pub(super) fn at(&self, direction: Vec3) -> Vec3 {
        let (w, h) = (self.width as usize, self.height as usize);
        if self.managed() {
            extended_rgb() * sample(w, h, direction, |i| self.acescg[i].into())
        } else {
            sample(w, h, direction, |i| unpack(self.pixels[i]))
        }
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

/// Where a texel of a panorama looks, as `sample` finds it.
pub(super) fn direction(size: [u32; 2], x: u32, y: u32) -> Vec3 {
    let turn = ((x as f32 + 0.5) / size[0] as f32 - 0.5) * TAU;
    let (sine, cosine) = ((y as f32 + 0.5) / size[1] as f32 * PI).sin_cos();
    Vec3::new(sine * turn.sin(), cosine, -sine * turn.cos())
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

/// Only the viewport upload needs a filterable texture format. The offline
/// renderer samples the signed f32 project pixels without this quantization.
pub(super) trait PreviewPixel: bytemuck::Pod + Send + Sync {
    const FORMAT: TextureFormat;
    fn encode(color: Vec3) -> Self;
}

impl PreviewPixel for u32 {
    const FORMAT: TextureFormat = TextureFormat::Rgb9e5Ufloat;
    fn encode(color: Vec3) -> Self {
        pack(color)
    }
}

pub(super) type HalfPixel = [u16; 4];

impl PreviewPixel for HalfPixel {
    const FORMAT: TextureFormat = TextureFormat::Rgba16Float;
    fn encode(color: Vec3) -> Self {
        color
            .extend(1.)
            .to_array()
            .map(|v| exr::prelude::f16::from_f32(v.clamp(-65504., 65504.)).to_bits())
    }
}

/// A cube texture with its smaller levels. Each has the rows of all faces.
pub(super) fn cube_image<P: PreviewPixel>(edge: u32, levels: &[Vec<P>]) -> Image {
    // All levels of a face come before the next face.
    let faces = (0..6).flat_map(|face| levels.iter().map(move |level| (face, level)));
    let parts = faces.map(|(face, level)| {
        let texels = level.len() / 6;
        bytemuck::cast_slice::<P, u8>(&level[face * texels..][..texels])
    });
    let data = parts.collect::<Vec<_>>().concat();
    cube_bytes::<P>(edge, levels.len() as u32, data)
}

fn cube_bytes<P: PreviewPixel>(edge: u32, levels: u32, data: Vec<u8>) -> Image {
    let size = Extent3d {
        width: edge,
        height: edge,
        depth_or_array_layers: 6,
    };
    let mut image = Image::new_uninit(
        size,
        TextureDimension::D2,
        P::FORMAT,
        // Only the graphics card reads it, and it is large.
        RenderAssetUsages::RENDER_WORLD,
    );
    image.texture_descriptor.mip_level_count = levels;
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
            acescg: Vec::new(),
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
        limits.max_image_width = Some(width);
        limits.max_image_height = Some(height);
        let count = u64::from(width) * u64::from(height);
        // Allow for RGBA32F source samples, decoder scratch and the
        // reduced three-channel result.
        let workspace = count * 32 + (1 << 20);
        painting::memory::room_for(workspace)
            .map_err(|e| format!("Cannot decode the panorama. {e}"))?;
        limits.max_alloc = Some(workspace);
        reader.limits(limits);
        let to_aces = if reader.format() == Some(image::ImageFormat::OpenExr) {
            pentimento_color::exr_to_acescg(bytes)?
        } else {
            ColorSpace::AcesCg.from_rec709()
        };
        let image = reader.decode().map_err(|_| unreadable())?;
        if (image.width(), image.height()) != (width, height) {
            return Err(unreadable());
        }
        // Both decoders produce interleaved RGB or RGBA floats. Read them
        // in place to avoid making a second full-resolution RGB image.
        let samples = image.as_flat_samples_f32().ok_or_else(unreadable)?;
        let target_width = width.min(MOST_WIDTH);
        let target_height =
            ((u64::from(height) * u64::from(target_width)) / u64::from(width)) as u32;
        let acescg = reduce_light((width, height), (target_width, target_height), |x, y| {
            let at = y as usize * samples.layout.height_stride
                + x as usize * samples.layout.width_stride;
            to_aces * Vec3::from_slice(&samples.samples[at..])
        });
        let panorama = Self {
            width: target_width,
            height: target_height,
            pixels: Vec::new(),
            acescg,
        };
        panorama
            .validate()
            .map_err(|_| "This panorama contains invalid light values.")?;
        Ok(panorama)
    }

    /// Check a panorama from a project file.
    pub fn validate(&self) -> Result<(), String> {
        let fits = (4..=MOST_WIDTH).contains(&self.width)
            && (2..=MOST_WIDTH).contains(&self.height)
            && valid_pixels(
                self.width as usize * self.height as usize,
                &self.pixels,
                &self.acescg,
            );
        fits.then_some(())
            .ok_or("The project's surroundings are damaged.".into())
    }

    pub fn bytes(&self) -> usize {
        size_of_val(self.pixels.as_slice()) + size_of_val(self.acescg.as_slice())
    }

    pub(super) fn level(&self) -> Level {
        let pixels = if self.managed() {
            let transform = extended_rgb();
            self.acescg
                .par_iter()
                .map(|p| transform * Vec3::from(*p))
                .collect()
        } else {
            self.pixels.par_iter().map(|p| unpack(*p)).collect()
        };
        Level {
            width: self.width as usize,
            height: self.height as usize,
            pixels,
        }
    }

    /// The cube texture of this panorama, blurred by an angle in radians.
    pub fn cube(&self, blur: f32) -> Image {
        if self.managed() {
            self.cube_as::<HalfPixel>(blur)
        } else {
            self.cube_as::<u32>(blur)
        }
    }

    fn cube_as<P: PreviewPixel>(&self, blur: f32) -> Image {
        // Seven samples across, set apart by most of the angle, cover the blur.
        const REACH: i32 = 3;
        let spacing = blur * 0.75;
        let blurred = blur > 0.004;
        // An unblurred managed sky can sample the project directly. A
        // separate full-resolution float copy would cost 96 MiB at 4K.
        let level = if self.managed() {
            None
        } else {
            Some(self.level())
        };
        let mut reduced = None;
        let wanted = if blurred {
            let max_width = (TAU / spacing) as u32 + 8;
            if let Some(level) = level {
                reduced = Some(level.reduced(max_width as usize));
            } else if self.width > max_width {
                let height = (self.height * max_width / self.width).max(1);
                let pixels =
                    reduce_light((self.width, self.height), (max_width, height), |x, y| {
                        self.acescg[(y * self.width + x) as usize].into()
                    });
                let transform = extended_rgb();
                reduced = Some(Level {
                    width: max_width as usize,
                    height: height as usize,
                    pixels: pixels
                        .into_iter()
                        .map(|p| transform * Vec3::from(p))
                        .collect(),
                });
            }
            (PI / 2.0 / spacing) as u32
        } else {
            reduced = level;
            self.width / 4
        };
        let edge = wanted.next_power_of_two().clamp(32, MOST_EDGE);
        let at = |dir| {
            reduced
                .as_ref()
                .map_or_else(|| self.at(dir), |level| level.at(dir))
        };
        let sample = |direction: Vec3| {
            if !blurred {
                return at(direction);
            }
            let (right, up) = direction.any_orthonormal_pair();
            let (mut sum, mut weights) = (Vec3::ZERO, 0.0);
            for i in -REACH..=REACH {
                for j in -REACH..=REACH {
                    let (x, y) = (i as f32 * spacing, j as f32 * spacing);
                    let weight = (-(x * x + y * y) / (2.0 * blur * blur)).exp();
                    let near = (direction + right * x + up * y).normalize();
                    sum += at(near) * weight;
                    weights += weight;
                }
            }
            sum / weights
        };
        let mut data = vec![0; edge as usize * edge as usize * 6 * size_of::<P>()];
        data.par_chunks_exact_mut(size_of::<P>())
            .enumerate()
            .for_each(|(index, bytes)| {
                let i = index as u32;
                let place = |v: u32| (v as f32 + 0.5) / edge as f32 * 2.0 - 1.0;
                let (s, t) = (place(i % edge), place(i / edge % edge));
                let pixel = P::encode(sample(cube_direction(i / (edge * edge), s, t)));
                bytes.copy_from_slice(bytemuck::bytes_of(&pixel));
            });
        cube_bytes::<P>(edge, 1, data)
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
    fn renderer_exr_panoramas_store_acescg_and_sample_signed_rec709() {
        use exr::prelude::f16;
        use pentimento_renderer::encoding::exr_file;

        let mut pixels = [[2., 0.5, 1., 1.].map(f16::from_f32); 32];
        pixels[1] = [-1., 1., 0.5, 1.].map(f16::from_f32);
        for (space, hdr, signed) in [
            (ColorSpace::Rec709, [2., 0.5, 1.], [-1., 1., 0.5]),
            (
                ColorSpace::AcesCg,
                [3.015947, 0.299341, 1.040481],
                [-2.368473, 1.265787, 0.471521],
            ),
            (
                ColorSpace::Aces2065_1,
                [4.088752, 0.037161, 1.06111],
                [-3.849595, 1.601079, 0.446579],
            ),
        ] {
            let bytes = exr_file(space, &pixels, 8, 4).unwrap();
            let panorama = Environment::read(&bytes).unwrap();
            assert_eq!(panorama.bytes(), 8 * 4 * 12);
            assert!(panorama.pixels.is_empty());
            let ap1 = space.transform_to(ColorSpace::AcesCg);
            for (i, pixel) in pixels[..2].iter().enumerate() {
                let source = Vec3::from_slice(&pixel.map(f16::to_f32));
                let saved = Vec3::from(panorama.acescg[i]);
                assert!(saved.abs_diff_eq(ap1 * source, 2e-6), "{space}");
            }
            let converted = panorama.level();
            assert!(converted.pixels[0].abs_diff_eq(hdr.into(), 3e-6), "{space}");
            assert!(
                converted.pixels[1].abs_diff_eq(signed.into(), 3e-6),
                "{space}"
            );
        }
    }

    #[test]
    fn untagged_exr_defaults_to_linear_rec709_and_custom_primaries_are_respected() {
        use exr::prelude::{Encoding, Image as Exr, SpecificChannels, Vec2 as Xy, WritableImage};
        let mut other = ColorSpace::AcesCg.chromaticities();
        other.white = Xy(0.3127, 0.329);
        for tag in [None, Some(other)] {
            let channels = SpecificChannels::rgb(|_: Xy<usize>| (2_f32, 0.5_f32, 1_f32));
            let mut exr = Exr::from_encoded_channels((8, 4), Encoding::SMALL_LOSSLESS, channels);
            exr.attributes.chromaticities = tag;
            let mut bytes = Cursor::new(Vec::new());
            exr.write().to_buffered(&mut bytes).unwrap();
            let panorama = Environment::read(bytes.get_ref()).unwrap();
            let sample = panorama.at(Vec3::NEG_Z);
            let source = Vec3::new(2., 0.5, 1.);
            if tag.is_none() {
                assert!(sample.abs_diff_eq(source, 1e-6));
            } else {
                let matrix = pentimento_color::exr_to_acescg(bytes.get_ref()).unwrap();
                assert!(sample.abs_diff_eq(extended_rgb() * (matrix * source), 1e-6));
                assert!(!sample.abs_diff_eq(source, 0.01));
            }
        }
    }

    #[test]
    fn project_panorama_formats_are_exclusive_and_finite() {
        let prior = Environment::draw(8, |_| Vec3::splat(0.5));
        let text = serde_json::to_string(&prior).unwrap();
        assert!(!text.contains("acescg"));
        let mut read: Environment = serde_json::from_str(&text).unwrap();
        read.validate().unwrap();
        assert_eq!(read.at(Vec3::NEG_Z), Vec3::splat(0.5));
        assert_eq!(read.bytes(), 32 * 4);
        read.acescg = vec![[0.; 3]; 32];
        assert!(read.validate().is_err());
        read.pixels.clear();
        read.validate().unwrap();
        read.acescg[1][2] = f32::INFINITY;
        assert!(read.validate().is_err());
        read.acescg[1][2] = f32::NAN;
        assert!(read.validate().is_err());
    }

    #[test]
    fn full_float_samples_and_signed_viewport_cubes() {
        let value = Vec3::new(-0.1234567, 2.134567, 0.0345678);
        let bytes = aces_exr(value.extend(1.));
        let mut panorama = Environment::read(&bytes).unwrap();
        assert_eq!(panorama.acescg[0], value.to_array());
        let rgb = panorama.at(Vec3::NEG_Z);
        assert!(rgb.x < 0.);
        assert!((ColorSpace::AcesCg.from_rec709() * rgb).abs_diff_eq(value, 1e-6));
        let cube = panorama.cube(0.);
        assert_eq!(cube.texture_descriptor.format, TextureFormat::Rgba16Float);
        let data = cube.data.unwrap();
        let red = exr::prelude::f16::from_le_bytes([data[0], data[1]]).to_f32();
        assert!((red - rgb.x).abs() < 0.002);
        panorama = Environment::read(&aces_exr(Vec4::new(100000.25, 0., 0., 1.))).unwrap();
        assert_eq!(panorama.acescg[0][0], 100000.25);
        assert!(panorama.at(Vec3::X).x > 100000.);
        assert!(Environment::read(&aces_exr(Vec4::splat(f32::NAN))).is_err());
    }

    /// A full-precision constant scene-linear AP1 file.
    pub(in crate::look) fn aces_exr(value: Vec4) -> Vec<u8> {
        use exr::prelude::{Encoding, Image as Exr, SpecificChannels, Vec2 as Xy, WritableImage};
        let channels = SpecificChannels::rgba(|_: Xy<usize>| (value.x, value.y, value.z, value.w));
        let mut exr = Exr::from_encoded_channels((8, 4), Encoding::SMALL_LOSSLESS, channels);
        exr.attributes.chromaticities = Some(ColorSpace::AcesCg.chromaticities());
        let mut bytes = Cursor::new(Vec::new());
        exr.write().to_buffered(&mut bytes).unwrap();
        bytes.into_inner()
    }

    #[test]
    fn reduction_keeps_the_last_column_and_signed_channels() {
        let reduced = reduce_light((5, 1), (2, 1), |x, _| {
            if x == 4 {
                Vec3::new(-3., 15., 0.)
            } else {
                Vec3::ZERO
            }
        });
        assert_eq!(reduced, [[0.; 3], [-1.2, 6., 0.]]);
    }

    #[test]
    fn files_are_read_and_others_refused() {
        let bytes = hdr(8, 4, |x, _| [128, 64, 0, if x < 4 { 129 } else { 131 }]);
        let read = Environment::read(&bytes).unwrap();
        assert_eq!((read.width, read.height), (8, 4));
        assert!(
            (extended_rgb() * Vec3::from(read.acescg[0])).distance(Vec3::new(1.0, 0.5, 0.0)) < 0.02
        );
        assert!(
            (extended_rgb() * Vec3::from(read.acescg[7])).distance(Vec3::new(4.0, 2.0, 0.0)) < 0.06
        );
        read.validate().unwrap();
        assert!(Environment::read(&bytes[..60]).is_err());
        assert!(Environment::read(b"no picture").is_err());
        let square = hdr(8, 8, |_, _| [128; 4]);
        assert!(Environment::read(&square).unwrap_err().contains("twice"));
        let huge = b"#?RADIANCE\nFORMAT=32-bit_rle_rgbe\n\n-Y 500000 +X 1000000\n";
        assert!(Environment::read(huge).unwrap_err().contains("pixels"));
        let mut damaged = read;
        damaged.acescg.pop();
        assert!(damaged.validate().is_err());
    }
}
