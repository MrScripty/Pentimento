//! Decodes the images of a model into textures that can be painted and saved.

use bevy::asset::RenderAssetUsages;
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use image::{ImageReader, Limits, RgbaImage};
use rayon::prelude::*;
use std::borrow::Cow;
use std::io::Cursor;

/// Longest edge of a texture in a project. Larger images are made smaller.
const MOST_EDGE: u32 = 4096;
/// Longest edge of an image that is read at all.
const MOST_READ_EDGE: u32 = 16384;
/// Decoded textures of one model together, which is what a project can hold.
const MOST_BYTES: u64 = 2 << 30;
/// Images worked on together. One of the largest takes a gigabyte while it is read.
const TOGETHER: usize = 4;

pub(super) type File<'a> = Cow<'a, [u8]>;

/// How to make a texture from image files.
#[derive(Clone, Debug)]
pub(super) enum Texture<'a> {
    Color {
        image: File<'a>,
        /// A second image that holds the opacity.
        alpha: Option<File<'a>>,
    },
    /// Roughness in green and metalness in blue, as glTF stores them.
    Data(File<'a>),
    Normal {
        image: File<'a>,
        strength: f32,
    },
    Occlusion {
        image: File<'a>,
        strength: f32,
    },
    /// Two gray images. A missing one leaves the value of the material.
    Surface {
        roughness: Option<File<'a>>,
        metallic: Option<File<'a>>,
    },
}

impl<'a> Texture<'a> {
    fn files(&self) -> Vec<&File<'a>> {
        match self {
            Self::Color { image, alpha } => std::iter::once(image).chain(alpha).collect(),
            Self::Data(image) | Self::Normal { image, .. } | Self::Occlusion { image, .. } => {
                vec![image]
            }
            Self::Surface {
                roughness,
                metallic,
            } => roughness.iter().chain(metallic).collect(),
        }
    }

    fn make(&self) -> Option<Image> {
        let pixels = match self {
            Self::Color { image, alpha } => {
                let mut pixels = decode(image)?;
                if let Some(alpha) = alpha {
                    let alpha = fit(decode(alpha)?, pixels.dimensions());
                    let opaque = alpha.pixels().all(|p| p[3] == 255);
                    for (p, a) in pixels.pixels_mut().zip(alpha.pixels()) {
                        p[3] = if opaque { a[0] } else { a[3] };
                    }
                }
                pixels
            }
            Self::Data(image) => decode(image)?,
            Self::Normal { image, strength } => {
                let mut pixels = decode(image)?;
                if *strength != 1.0 {
                    let scale = |v: u8| ((v as f32 - 127.5) * strength + 127.5).round() as u8;
                    pixels
                        .pixels_mut()
                        .for_each(|p| (p[0], p[1]) = (scale(p[0]), scale(p[1])));
                }
                pixels
            }
            Self::Occlusion { image, strength } => {
                let mut pixels = decode(image)?;
                if *strength != 1.0 {
                    pixels.pixels_mut().for_each(|p| {
                        p[0] = (255.0 - (255.0 - p[0] as f32) * strength).round() as u8;
                    });
                }
                pixels
            }
            Self::Surface {
                roughness,
                metallic,
            } => {
                let read = |file: &Option<File>| match file {
                    Some(file) => decode(file).map(Some),
                    None => Some(None),
                };
                let (roughness, metallic) = (read(roughness)?, read(metallic)?);
                let size = [&roughness, &metallic]
                    .into_iter()
                    .flatten()
                    .map(|i| i.dimensions())
                    .max()?;
                let mut pixels = RgbaImage::from_pixel(size.0, size.1, image::Rgba([255; 4]));
                for (channel, from) in [(1, roughness), (2, metallic)] {
                    if let Some(from) = from.map(|i| fit(i, size)) {
                        let pairs = pixels.pixels_mut().zip(from.pixels());
                        pairs.for_each(|(p, v)| p[channel] = v[0]);
                    }
                }
                pixels
            }
        };
        let format = match self {
            Self::Color { .. } => TextureFormat::Rgba8UnormSrgb,
            _ => TextureFormat::Rgba8Unorm,
        };
        Some(texture(pixels, format))
    }
}

fn texture(pixels: RgbaImage, format: TextureFormat) -> Image {
    let size = Extent3d {
        width: pixels.width(),
        height: pixels.height(),
        depth_or_array_layers: 1,
    };
    let data = pixels.into_raw();
    let usage = RenderAssetUsages::default();
    Image::new(size, TextureDimension::D2, data, format, usage)
}

fn reader(bytes: &[u8]) -> Option<ImageReader<Cursor<&[u8]>>> {
    ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()
        .filter(|reader| reader.format().is_some())
}

fn dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    let size = reader(bytes)?.into_dimensions().ok()?;
    (size.0.min(size.1) > 0 && size.0.max(size.1) <= MOST_READ_EDGE).then_some(size)
}

/// Read an image and bring it to a size that a project can hold.
fn decode(bytes: &[u8]) -> Option<RgbaImage> {
    let (width, height) = dimensions(bytes)?;
    let mut reader = reader(bytes)?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(MOST_READ_EDGE);
    limits.max_image_height = Some(MOST_READ_EDGE);
    // Room for 16 bits per channel at the largest size.
    limits.max_alloc = Some(u64::from(MOST_READ_EDGE).pow(2) * 8);
    reader.limits(limits);
    let pixels = reader.decode().ok()?.into_rgba8();
    Some(fit(pixels, reduced((width, height))))
}

/// Read an image that belongs to no model, with edges of at most this length.
#[cfg(feature = "atmosphere")]
pub(crate) fn read_picture(bytes: &[u8], most_edge: u32) -> Option<RgbaImage> {
    let pixels = decode(bytes)?;
    let (width, height) = pixels.dimensions();
    let longest = width.max(height).max(most_edge);
    let edge = |v: u32| (u64::from(v) * u64::from(most_edge) / u64::from(longest)).max(1) as u32;
    Some(fit(pixels, (edge(width), edge(height))))
}

fn reduced((width, height): (u32, u32)) -> (u32, u32) {
    let longest = width.max(height);
    if longest <= MOST_EDGE {
        return (width, height);
    }
    let edge = |v: u32| (u64::from(v) * u64::from(MOST_EDGE) / u64::from(longest)).max(1) as u32;
    (edge(width), edge(height))
}

fn fit(pixels: RgbaImage, size: (u32, u32)) -> RgbaImage {
    if pixels.dimensions() == size {
        return pixels;
    }
    let filter = image::imageops::FilterType::Triangle;
    image::imageops::resize(&pixels, size.0, size.1, filter)
}

/// Make all textures of a model. An image that cannot be read gives none.
pub(super) fn make_all(textures: &[Texture]) -> Result<Vec<Option<Image>>, String> {
    let sizes = textures.par_iter().map(|t| {
        let sizes = t.files().into_iter().filter_map(|f| dimensions(f));
        let sizes = sizes.map(|size| {
            let (width, height) = reduced(size);
            u64::from(width) * u64::from(height) * 4
        });
        sizes.max().unwrap_or(0)
    });
    if sizes.sum::<u64>() > MOST_BYTES {
        return Err(format!(
            "The model's textures need more than {} GB. Make them smaller and import it again.",
            MOST_BYTES >> 30
        ));
    }
    let mut made = Vec::with_capacity(textures.len());
    for part in textures.chunks(TOGETHER) {
        made.par_extend(part.par_iter().map(Texture::make));
    }
    Ok(made)
}

/// Whether an image holds directions, as opposed to gray heights.
pub(super) fn is_normal_map(bytes: &[u8]) -> bool {
    let Some(pixels) = decode(bytes) else {
        return false;
    };
    let gray = |p: &image::Rgba<u8>| p[0].abs_diff(p[2]) < 8 && p[1].abs_diff(p[2]) < 8;
    let total = pixels.pixels().len();
    pixels.pixels().filter(|p| !gray(p)).count() * 2 > total
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    pub fn png(width: u32, height: u32, color: impl Fn(u32, u32) -> [u8; 4]) -> Vec<u8> {
        let image = RgbaImage::from_fn(width, height, |x, y| image::Rgba(color(x, y)));
        let mut bytes = Vec::new();
        image
            .write_to(&mut Cursor::new(&mut bytes), image::ImageFormat::Png)
            .unwrap();
        bytes
    }

    fn data(image: &Option<Image>) -> &[u8] {
        image.as_ref().unwrap().data.as_deref().unwrap()
    }

    #[test]
    fn separate_images_become_the_channels_the_material_reads() {
        let gray = |v: u8| Cow::Owned(png(2, 1, |_, _| [v, v, v, 255]));
        let textures = [
            Texture::Surface {
                roughness: Some(gray(40)),
                metallic: None,
            },
            Texture::Color {
                image: gray(90),
                alpha: Some(gray(128)),
            },
            Texture::Occlusion {
                image: gray(55),
                strength: 0.5,
            },
        ];
        let made = make_all(&textures).unwrap();
        assert_eq!(data(&made[0])[..4], [255, 40, 255, 255]);
        assert_eq!(data(&made[1])[..4], [90, 90, 90, 128]);
        assert_eq!(data(&made[2])[0], 155);
        let format = |i: usize| made[i].as_ref().unwrap().texture_descriptor.format;
        assert_eq!(format(0), TextureFormat::Rgba8Unorm);
        assert_eq!(format(1), TextureFormat::Rgba8UnormSrgb);
    }

    #[test]
    fn large_images_shrink_and_broken_or_huge_ones_are_left_out() {
        let wide = png(8192, 2, |_, _| [10, 20, 30, 255]);
        let mut huge = png(1, 1, |_, _| [0; 4]);
        // The header claims a size that would take gigabytes.
        huge[16..24].copy_from_slice(&[0, 1, 0, 0, 0, 1, 0, 0]);
        let mut cut = png(64, 64, |x, y| [x as u8, y as u8, 7, 255]);
        cut.truncate(100);
        let textures =
            [wide, huge, cut, b"no image".to_vec()].map(|b| Texture::Data(Cow::Owned(b)));
        let made = make_all(&textures).unwrap();
        let first = made[0].as_ref().unwrap();
        assert_eq!((first.width(), first.height()), (4096, 1));
        assert!(made[1..].iter().all(Option::is_none));
    }
}
