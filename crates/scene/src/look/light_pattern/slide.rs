//! Pictures that lights shine through, like slides in a projector.

use crate::look::environment::{HalfPixel, PreviewPixel};
use crate::look::environment::{extended_rgb, reduce_light, valid_pixels};
#[cfg(not(target_arch = "wasm32"))]
use bevy::asset::RenderAssetUsages;
use bevy::color::Srgba;
use bevy::prelude::*;
#[cfg(not(target_arch = "wasm32"))]
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use serde::{Deserialize, Serialize};
#[cfg(not(target_arch = "wasm32"))]
use std::io::Read;
use std::mem::size_of_val;
#[cfg(not(target_arch = "wasm32"))]
use std::path::Path;
use std::sync::LazyLock;

/// Longest edge of a picture in a project. Larger ones are made smaller.
const MOST_EDGE: u32 = 1024;
/// Largest file that is read.
const MOST_BYTES: u64 = 1 << 28;
const LONGEST_NAME: usize = 256;

/// A picture from a file, which the project carries along.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Slide {
    pub name: String,
    pub width: u32,
    pub height: u32,
    /// Red, green, blue and one unused byte of each pixel, as sRGB.
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        with = "painting::pixel_codec"
    )]
    pixels: Vec<u32>,
    /// Managed pictures transmit signed scene-linear ACEScg, with alpha
    /// composited over white in linear light.
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        with = "painting::pixel_codec"
    )]
    acescg: Vec<[f32; 3]>,
}

impl Slide {
    /// Read a picture. Light passes freely where it is transparent.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn read(path: &Path) -> Result<Self, String> {
        if !path.is_absolute() {
            return Err("Enter the full path of the file, starting with /.".into());
        }
        let mut file = crate::project_file::open_regular(path)?;
        let length = file.metadata().map_err(|e| e.to_string())?.len();
        if length > MOST_BYTES {
            return Err("This picture is larger than 256 MB. Use a smaller version of it.".into());
        }
        let mut bytes = Vec::with_capacity(length as usize);
        (&mut file)
            .take(MOST_BYTES)
            .read_to_end(&mut bytes)
            .map_err(|e| format!("Cannot read the picture: {e}"))?;
        Self::decode(
            path.file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
            &bytes,
        )
    }

    pub fn decode(name: String, bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() as u64 > MOST_BYTES {
            return Err("This picture is larger than 256 MB. Use a smaller version of it.".into());
        }
        let picture = crate::import::read_picture(bytes)?;
        let source = (picture.width(), picture.height());
        let longest = source.0.max(source.1).max(MOST_EDGE);
        let edge =
            |v: u32| (u64::from(v) * u64::from(MOST_EDGE) / u64::from(longest)).max(1) as u32;
        let (width, height) = (edge(source.0), edge(source.1));
        let (pixels, acescg) = if let Some(managed) =
            pentimento_color::into_acescg(bytes, &picture)?
        {
            drop(picture);
            // OpenEXR uses associated alpha. Integer picture formats supply
            // unassociated colors. The import transform leaves alpha alone.
            let associated = image::guess_format(bytes).ok() == Some(image::ImageFormat::OpenExr);
            let values = reduce_light(source, (width, height), |x, y| {
                let [r, g, b, a] = managed.get_pixel(x, y).0;
                let rgb = Vec3::new(r, g, b);
                let coverage = a.clamp(0., 1.);
                if associated {
                    rgb + Vec3::splat(1. - coverage)
                } else {
                    Vec3::ONE.lerp(rgb, coverage)
                }
            });
            (Vec::new(), values)
        } else {
            // Keep the existing 8-bit sRGB slide format and compositing.
            let image = picture.into_rgba8();
            let image = if source == (width, height) {
                image
            } else {
                image::imageops::resize(
                    &image,
                    width,
                    height,
                    image::imageops::FilterType::Triangle,
                )
            };
            (
                image.pixels().map(|pixel| clear(pixel.0)).collect(),
                Vec::new(),
            )
        };
        let slide = Self {
            name,
            width,
            height,
            pixels,
            acescg,
        };
        slide.validate()?;
        Ok(slide)
    }

    /// The projection sampler and both viewport implementations use the
    /// same signed linear Rec.709 interface.
    pub(super) fn pixel(&self, index: usize) -> Vec3 {
        if !self.acescg.is_empty() {
            return extended_rgb() * Vec3::from(self.acescg[index]);
        }
        static LINEAR: LazyLock<[f32; 256]> =
            LazyLock::new(|| std::array::from_fn(|i| Srgba::gamma_function(i as f32 / 255.)));
        let [r, g, b, _] = self.pixels[index].to_le_bytes();
        Vec3::from_array([r, g, b].map(|v| LINEAR[v as usize]))
    }

    pub(super) fn linear_pixels(&self) -> impl Iterator<Item = Vec3> + '_ {
        (0..self.width as usize * self.height as usize).map(|index| self.pixel(index))
    }

    /// Four colors, for tests.
    #[cfg(test)]
    pub(crate) fn example() -> Self {
        Self {
            name: "Four".into(),
            width: 2,
            height: 2,
            pixels: vec![0xff2040c0, 0xff40e060, 0xffc06020, 0xffffffff],
            acescg: Vec::new(),
        }
    }

    /// Average transmitted power in linear light.
    pub(in crate::look) fn mean(&self) -> Vec3 {
        let sum: bevy::math::DVec3 = self.linear_pixels().map(|p| p.as_dvec3()).sum();
        (sum / (f64::from(self.width) * f64::from(self.height))).as_vec3()
    }

    pub fn validate(&self) -> Result<(), String> {
        let fits = |edge: u32| (1..=MOST_EDGE).contains(&edge);
        let valid = fits(self.width)
            && fits(self.height)
            && valid_pixels(
                self.width as usize * self.height as usize,
                &self.pixels,
                &self.acescg,
            )
            && self.name.len() <= LONGEST_NAME;
        valid
            .then_some(())
            .ok_or("A picture of the project's lights is damaged.".into())
    }

    /// Memory that it takes.
    pub fn bytes(&self) -> usize {
        size_of_val(self.pixels.as_slice()) + size_of_val(self.acescg.as_slice())
    }

    pub(super) fn managed(&self) -> bool {
        !self.acescg.is_empty()
    }

    /// Filter in float before quantizing each level. Building the atlas
    /// from already rounded halves would lose highlights above 65504 even
    /// when a smaller level could represent their average.
    pub(super) fn write_managed_levels(&self, data: &mut Vec<u8>) -> u32 {
        use std::borrow::Cow;
        let mut pixels = Cow::Borrowed(self.acescg.as_slice());
        let mut size = (self.width, self.height);
        let mut levels = 0;
        let transform = extended_rgb();
        loop {
            for rgb in pixels.iter() {
                let half = HalfPixel::encode(transform * Vec3::from(*rgb));
                data.extend_from_slice(bytemuck::bytes_of(&half));
            }
            levels += 1;
            if size == (1, 1) {
                return levels;
            }
            let next = ((size.0 / 2).max(1), (size.1 / 2).max(1));
            pixels = Cow::Owned(reduce_light(size, next, |x, y| {
                pixels[(y * size.0 + x) as usize].into()
            }));
            size = next;
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn srgb_levels(&self) -> (Vec<u8>, u32) {
        let (mut width, mut height) = (self.width as usize, self.height as usize);
        let mut level: Vec<Vec3> = self.linear_pixels().collect();
        let mut data: Vec<u8> = bytemuck::cast_slice(&self.pixels).to_vec();
        let mut levels = 1;
        while width.max(height) > 1 {
            let (half_width, half_height) = ((width / 2).max(1), (height / 2).max(1));
            let next = |i: usize| {
                let (x, y) = (i % half_width * 2, i / half_width * 2);
                let (right, below) = ((x + 1).min(width - 1), (y + 1).min(height - 1));
                let corners = [(x, y), (right, y), (x, below), (right, below)];
                corners
                    .map(|(x, y)| level[y * width + x])
                    .iter()
                    .sum::<Vec3>()
                    * 0.25
            };
            level = (0..half_width * half_height).map(next).collect();
            data.extend(level.iter().flat_map(coded));
            (width, height) = (half_width, half_height);
            levels += 1;
        }
        (data, levels)
    }

    /// The picture as a texture, with smaller versions for where it is far away.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn image(&self) -> Image {
        let (data, levels, format) = if self.managed() {
            let mut data = Vec::with_capacity(self.acescg.len() * 8);
            let levels = self.write_managed_levels(&mut data);
            (data, levels, TextureFormat::Rgba16Float)
        } else {
            let (data, levels) = self.srgb_levels();
            (data, levels, TextureFormat::Rgba8UnormSrgb)
        };
        let mut image = Image::new_uninit(
            Extent3d {
                width: self.width,
                height: self.height,
                depth_or_array_layers: 1,
            },
            TextureDimension::D2,
            format,
            RenderAssetUsages::RENDER_WORLD,
        );
        image.sampler = super::sampler();
        image.texture_descriptor.mip_level_count = levels;
        image.data = Some(data);
        image
    }
}

/// A pixel over white, by how much it covers.
fn clear([r, g, b, a]: [u8; 4]) -> u32 {
    let over = |v: u8| 255 - (u32::from(255 - v) * u32::from(a) / 255) as u8;
    u32::from_le_bytes([over(r), over(g), over(b), 255])
}

#[cfg(not(target_arch = "wasm32"))]
fn coded(light: &Vec3) -> [u8; 4] {
    use painting::srgb::linear_to_srgb as byte;
    [byte(light.x), byte(light.y), byte(light.z), 255]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn light_passes_where_a_picture_is_transparent() {
        assert_eq!(clear([10, 20, 30, 255]).to_le_bytes(), [10, 20, 30, 255]);
        assert_eq!(clear([10, 20, 30, 0]).to_le_bytes(), [255; 4]);
        let half = clear([0, 0, 0, 128]).to_le_bytes();
        assert_eq!(half[..3], [127; 3]);
    }

    #[test]
    fn managed_slide_preserves_hdr_signed_values_and_associated_exr_alpha() {
        use crate::look::environment::tests::aces_exr;
        use pentimento_color::ColorSpace;
        let value = Vec4::new(-1.125, 2.1234567, 0.03, 0.5);
        let mut slide = Slide::decode("filter.exr".into(), &aces_exr(value)).unwrap();
        let over = value.truncate() + Vec3::splat(0.5);
        assert_eq!(slide.acescg[0], over.to_array());
        assert_eq!(slide.bytes(), 8 * 4 * 12);
        assert!((ColorSpace::AcesCg.from_rec709() * slide.mean()).abs_diff_eq(over, 1e-6));
        let image = slide.image();
        assert_eq!(image.texture_descriptor.format, TextureFormat::Rgba16Float);
        let bytes = image.data.unwrap();
        assert_eq!(bytes.len(), 8 * (32 + 8 + 2 + 1));
        let last = &bytes[bytes.len() - 8..];
        let red = exr::prelude::f16::from_le_bytes([last[0], last[1]]).to_f32();
        assert!(red < 0. && (red - slide.pixel(0).x).abs() < 0.002);
        slide.pixels.push(0);
        assert!(slide.validate().is_err());
        slide.pixels.clear();
        slide.acescg[0][1] = f32::NAN;
        assert!(slide.validate().is_err());
    }

    #[test]
    fn exr_without_alpha_has_full_coverage() {
        use exr::prelude::{Encoding, Image as Exr, SpecificChannels, Vec2 as Xy, WritableImage};
        let channels = SpecificChannels::rgb(|_: Xy<usize>| (-0.25_f32, 4.375_f32, 0.25_f32));
        let mut exr = Exr::from_encoded_channels((2, 1), Encoding::SMALL_LOSSLESS, channels);
        exr.attributes.chromaticities = Some(pentimento_color::ColorSpace::AcesCg.chromaticities());
        let mut bytes = std::io::Cursor::new(Vec::new());
        exr.write().to_buffered(&mut bytes).unwrap();
        let slide = Slide::decode("no-alpha.exr".into(), bytes.get_ref()).unwrap();
        assert_eq!(slide.acescg, [[-0.25, 4.375, 0.25]; 2]);
    }

    #[test]
    fn signed_mip_levels_average_all_pixels_before_half_conversion() {
        let slide = Slide {
            name: "odd.exr".into(),
            width: 3,
            height: 1,
            pixels: Vec::new(),
            acescg: vec![[0.; 3], [0.; 3], [90000.; 3]],
        };
        let mut data = Vec::new();
        assert_eq!(slide.write_managed_levels(&mut data), 2);
        let last = exr::prelude::f16::from_le_bytes([data[24], data[25]]).to_f32();
        assert_eq!(last, 30000.);
    }

    #[test]
    fn smaller_versions_keep_the_average_light() {
        let (black, white) = (clear([0, 0, 0, 255]), clear([255; 4]));
        let slide = Slide {
            name: "bars.png".into(),
            width: 4,
            height: 2,
            pixels: [black, white].repeat(4),
            acescg: Vec::new(),
        };
        slide.validate().unwrap();
        let image = slide.image();
        assert_eq!(image.texture_descriptor.mip_level_count, 3);
        let data = image.data.unwrap();
        assert_eq!(data.len(), 4 * (8 + 2 + 1));
        assert_eq!(data[data.len() - 4..], [188, 188, 188, 255]);
        let cut = Slide { height: 3, ..slide };
        assert!(cut.validate().is_err());
    }
}
