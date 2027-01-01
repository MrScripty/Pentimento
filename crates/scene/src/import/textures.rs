//! Decodes the images of a model into textures that can be painted and saved.

use bevy::asset::RenderAssetUsages;
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use image::{DynamicImage, ImageReader, Limits, RgbaImage};
use pentimento_color::ColorSpace;
use rayon::prelude::*;
use std::borrow::Cow;
use std::io::Cursor;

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

    fn make(
        &self,
        source_space: Option<pentimento_color::SourceSpace>,
    ) -> Result<Image, DecodeError> {
        let pixels = match self {
            Self::Color { image, alpha } => {
                let source = decode_source(image)?;
                let mut managed = match source_space {
                    Some(space) => pentimento_color::assigned_acescg(space, &source),
                    None => pentimento_color::into_acescg(image, &source),
                }
                .map_err(|e| DecodeError::Color(format!("Cannot convert color texture: {e}")))?;
                let alpha = alpha.as_deref().map(decode_source).transpose()?;
                // Even an sRGB8 source needs float storage when its separate
                // opacity mask carries more than eight bits per channel.
                if managed.is_none()
                    && alpha.as_ref().is_some_and(|mask| {
                        mask.color().bits_per_pixel() > 8 * u16::from(mask.color().channel_count())
                    })
                {
                    let float = DynamicImage::ImageRgba32F(source.to_rgba32f());
                    managed = pentimento_color::assigned_acescg(
                        pentimento_color::SourceSpace::Srgb,
                        &float,
                    )
                    .map_err(DecodeError::Color)?;
                }
                if let Some(mut aces) = managed {
                    if image.starts_with(b"\x76\x2f\x31\x01") {
                        pentimento_color::unassociate(&mut aces);
                    }
                    return wide_texture(aces, alpha);
                }
                let mut pixels = source.into_rgba8();
                if let Some(alpha) = alpha {
                    let alpha = fit(alpha.into_rgba8(), pixels.dimensions());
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
                    None => Ok(None),
                };
                let (roughness, metallic) = (read(roughness)?, read(metallic)?);
                let size = [&roughness, &metallic]
                    .into_iter()
                    .flatten()
                    .map(|i| i.dimensions())
                    .max()
                    .ok_or(DecodeError::Unreadable)?;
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
        Ok(texture(pixels, format))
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
    painting::valid_extent(size.0, size.1).then_some(size)
}

// Bevy samples scene-linear Rec.709. Its float format also holds colors outside
// those primaries, including negative components. Only display output clips.
fn wide_texture(
    mut pixels: image::Rgba32FImage,
    alpha: Option<DynamicImage>,
) -> Result<Image, DecodeError> {
    let (width, height) = pixels.dimensions();
    if let Some(alpha) = alpha {
        let opacity = alpha.into_rgba32f();
        let opacity = if opacity.dimensions() == (width, height) {
            opacity
        } else {
            image::imageops::resize(
                &opacity,
                width,
                height,
                image::imageops::FilterType::Triangle,
            )
        };
        let opaque = opacity.pixels().all(|p| p[3] == 1.);
        for (pixel, mask) in pixels.pixels_mut().zip(opacity.pixels()) {
            pixel[3] = mask[if opaque { 0 } else { 3 }];
        }
    }
    let transform = ColorSpace::AcesCg.transform_to(ColorSpace::Rec709);
    let mut output = Vec::new();
    output
        .try_reserve_exact(pixels.len() * 2)
        .map_err(|e| DecodeError::Resource(format!("Cannot allocate color texture: {e}")))?;
    for p in pixels.pixels() {
        let value = Vec4::from_array(p.0);
        let linear = (transform * value.truncate()).extend(value.w);
        if !linear.is_finite()
            || linear.abs().max_element() > 65504.
            || !(0. ..=1.).contains(&linear.w)
        {
            return Err(DecodeError::Color(
                "The color texture exceeds finite half-float RGB or [0,1] alpha.".into(),
            ));
        }
        output.extend_from_slice(&crate::paint_pixels::encode(linear.to_array()));
    }
    Ok(Image::new(
        Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        output,
        TextureFormat::Rgba16Float,
        RenderAssetUsages::default(),
    ))
}

#[derive(Debug)]
enum DecodeError {
    Color(String),
    Unreadable,
    Resource(String),
}

impl DecodeError {
    /// Missing or damaged maps are reported with the model's import notes.
    /// Resource errors must abort the import before publishing any objects.
    fn optional<T>(result: Result<T, Self>) -> Result<Option<T>, String> {
        match result {
            Ok(value) => Ok(Some(value)),
            Err(Self::Unreadable) => Ok(None),
            Err(Self::Resource(problem) | Self::Color(problem)) => Err(problem),
        }
    }
}

/// Preserve the source resolution. Only explicit operations, such as
/// creating a slide or matching a separate opacity map, resize the pixels.
fn decode(bytes: &[u8]) -> Result<RgbaImage, DecodeError> {
    decode_source(bytes).map(DynamicImage::into_rgba8)
}

fn decode_source(bytes: &[u8]) -> Result<DynamicImage, DecodeError> {
    let (width, height) = dimensions(bytes).ok_or(DecodeError::Unreadable)?;
    let mut reader = reader(bytes).ok_or(DecodeError::Unreadable)?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(width);
    limits.max_image_height = Some(height);
    // Source samples may be RGBA32F. Include scratch space for decoding.
    let workspace = u64::from(width) * u64::from(height) * 64 + (1 << 20);
    painting::memory::room_for(workspace).map_err(|e| {
        DecodeError::Resource(format!("Cannot decode the {width} × {height} texture. {e}"))
    })?;
    limits.max_alloc = Some(workspace);
    reader.limits(limits);
    reader.decode().map_err(|error| match error {
        image::ImageError::Limits(limit) => DecodeError::Resource(format!(
            "Cannot decode the {width} × {height} texture at full resolution. {limit}"
        )),
        _ => DecodeError::Unreadable,
    })
}

/// Retain the source precision until the slide has been color managed.
#[cfg(feature = "atmosphere")]
pub(crate) fn read_picture(bytes: &[u8]) -> Result<DynamicImage, String> {
    DecodeError::optional(decode_source(bytes))?.ok_or_else(|| "Unreadable image".into())
}

fn fit(pixels: RgbaImage, size: (u32, u32)) -> RgbaImage {
    if pixels.dimensions() == size {
        return pixels;
    }
    let filter = image::imageops::FilterType::Triangle;
    image::imageops::resize(&pixels, size.0, size.1, filter)
}

#[cfg(all(feature = "agent", not(target_arch = "wasm32")))]
pub(super) fn make_one(
    texture: &Texture<'_>,
    source_space: Option<pentimento_color::SourceSpace>,
) -> Result<Option<Image>, String> {
    DecodeError::optional(texture.make(source_space))
}

/// Make all textures of a model. An image that cannot be read gives none.
pub(super) fn make_all(textures: &[Texture]) -> Result<Vec<Option<Image>>, String> {
    let sizes = textures.par_iter().map(|t| {
        t.files()
            .into_iter()
            .filter_map(|f| dimensions(f))
            .map(|(width, height)| {
                u64::from(width)
                    * u64::from(height)
                    * if matches!(t, Texture::Color { .. }) {
                        8
                    } else {
                        4
                    }
            })
            .max()
            .unwrap_or(0)
    });
    let (bytes, largest) = sizes
        .map(|n| Some((n, n)))
        .try_reduce(
            || (0, 0),
            |(a, first), (b, second)| Some((a.checked_add(b)?, first.max(second))),
        )
        .ok_or("Model texture size overflow")?;
    let scratch = largest.saturating_mul(8).saturating_add(1 << 20);
    if largest != 0 {
        painting::memory::room_for(bytes.saturating_add(scratch))
            .map_err(|e| format!("Cannot load the model's textures at source resolution. {e}"))?;
    }
    // Limit concurrent decoders when each has a large temporary image.
    let parallel = rayon::current_num_threads();
    let together = painting::memory::room().map_or(parallel, |free| {
        ((free.saturating_sub(bytes) / scratch) as usize).clamp(1, parallel)
    });
    let mut made = Vec::with_capacity(textures.len());
    for part in textures.chunks(together) {
        let batch: Result<Vec<_>, String> = part
            .par_iter()
            .map(|texture| DecodeError::optional(texture.make(None)))
            .collect();
        made.extend(batch?);
    }
    Ok(made)
}

/// Whether an image holds directions, as opposed to gray heights.
pub(super) fn is_normal_map(bytes: &[u8]) -> Result<bool, String> {
    let Some(pixels) = DecodeError::optional(decode(bytes))? else {
        return Ok(false);
    };
    let gray = |p: &image::Rgba<u8>| p[0].abs_diff(p[2]) < 8 && p[1].abs_diff(p[2]) < 8;
    let total = pixels.pixels().len();
    Ok(pixels.pixels().filter(|p| !gray(p)).count() > total / 2)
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
    fn separate_linear_opacity_preserves_more_than_eight_bits() {
        let mask = image::ImageBuffer::from_pixel(2, 1, image::Luma([12345_u16]));
        let mut bytes = Vec::new();
        mask.write_to(&mut Cursor::new(&mut bytes), image::ImageFormat::Png)
            .unwrap();
        let image = Texture::Color {
            image: Cow::Owned(png(2, 1, |_, _| [128, 0, 0, 255])),
            alpha: Some(Cow::Owned(bytes)),
        }
        .make(None)
        .unwrap();
        assert_eq!(image.texture_descriptor.format, TextureFormat::Rgba16Float);
        let pixel = crate::paint_pixels::decode(image.data.unwrap()[..8].try_into().unwrap());
        assert!((pixel[0] - 0.21586).abs() < 0.0001);
        assert!((pixel[3] - 12345. / 65535.).abs() < 0.0001);
    }

    #[test]
    fn wide_images_keep_their_resolution_and_damaged_inputs_are_left_out() {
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
        assert_eq!((first.width(), first.height()), (8192, 2));
        assert!(made[1..].iter().all(Option::is_none));
    }
}
