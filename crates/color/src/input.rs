//! Identify declared source colors and convert directly into scene-linear AP1.
use crate::{ColorSpace, profiles, srgb_to_linear, xyz_d65};
use exr::meta::MetaData;
use glam::{Mat3, Vec3};
use image::{DynamicImage, Rgba32FImage};
use serde::{Deserialize, Serialize};
use std::{
    io::Cursor,
    str::FromStr,
    sync::{Arc, LazyLock},
};

/// Explicit interpretation of color samples. Use [into_acescg] for
/// automatic detection or [assigned_acescg] to override file metadata.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum SourceSpace {
    #[serde(rename = "srgb")]
    Srgb,
    #[serde(rename = "lin_rec709")]
    LinearRec709,
    /// P3 primaries, D65 white and the sRGB transfer function.
    #[serde(rename = "display-p3")]
    DisplayP3,
    #[serde(rename = "lin_p3")]
    LinearP3,
    /// BT.2020 primaries with the BT.709 transfer function.
    #[serde(rename = "rec2020")]
    Rec2020,
    #[serde(rename = "lin_rec2020")]
    LinearRec2020,
    /// Adobe RGB (1998) primaries and the 563/256 power curve.
    #[serde(rename = "adobergb")]
    AdobeRgb,
    #[serde(rename = "lin_adobergb")]
    LinearAdobeRgb,
    #[serde(rename = "acescg")]
    AcesCg,
    #[serde(rename = "aces2065-1")]
    Aces2065_1,
}

impl FromStr for SourceSpace {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        use serde::de::value::{Error, StrDeserializer};
        Self::deserialize(StrDeserializer::<Error>::new(value)).map_err(|e| e.to_string())
    }
}

enum Transform {
    Rgb(Mat3, Transfer),
    Icc(Arc<moxcms::TransformF32Executor>),
}

#[derive(Clone, Copy)]
enum Transfer {
    Linear,
    Srgb,
    Power(f32),
    Bt709,
    Pq,
    Hlg,
}

impl Transfer {
    fn decode(self, v: f32) -> f32 {
        match self {
            Self::Linear => v,
            Self::Srgb => srgb_to_linear(v),
            Self::Power(p) => v.abs().powf(p).copysign(v),
            Self::Bt709 => {
                if v < 0.081 {
                    v / 4.5
                } else {
                    ((v + 0.099) / 1.099).powf(1. / 0.45)
                }
            }
            Self::Pq => {
                // ST 2084. Map reference diffuse white (203 cd/m²) to one.
                let p = f64::from(v).powf(32. / 2523.);
                let l = ((p - 3424. / 4096.).max(0.) / (2413. / 128. - 2392. / 128. * p))
                    .powf(16384. / 2610.);
                (l * 10000. / 203.) as f32
            }
            // Inverse HLG OETF, prior to any display-specific system gamma.
            Self::Hlg => {
                if v <= 0.5 {
                    v * v / 3.
                } else {
                    (((v - 0.5599107) / 0.17883277).exp() + 0.28466892) / 12.
                }
            }
        }
    }
}

/// Whether the file declares color information. The same metadata validation
/// and precedence rules apply as for [into_acescg].
pub fn has_profile(bytes: &[u8]) -> Result<bool, String> {
    Ok(declared(bytes)?.is_some())
}

/// Convert decoded color pixels to linear ACEScg, preserving alpha and signed
/// HDR. The caller may [crate::unassociate] EXR samples after conversion.
/// Returns `None` only when the original 8-bit samples can be used as
/// sRGB directly. Untagged integer files default to sRGB, float to linear
/// Rec.709. Data maps should bypass this function entirely.
///
/// PNG precedence is cICP, iCCP, sRGB, then gAMA and cHRM. PQ uses 203
/// cd/m² as reference white. HLG uses scene-relative inverse OETF values.
/// Also recognizes RGB ICC profiles in JPEG, WebP and BMP, and EXR xy tags.
pub fn into_acescg(bytes: &[u8], pixels: &DynamicImage) -> Result<Option<Rgba32FImage>, String> {
    let transform = declared(bytes)?.unwrap_or_else(|| {
        let transfer = if depth(pixels) == 32 {
            Transfer::Linear
        } else {
            Transfer::Srgb
        };
        Transform::Rgb(ColorSpace::AcesCg.from_rec709(), transfer)
    });
    convert(pixels, transform)
}

/// Assign source primaries and transfer explicitly, ignoring all file tags.
/// Returns `None` for reusable sRGB8 samples, as in [into_acescg].
pub fn assigned_acescg(
    space: SourceSpace,
    pixels: &DynamicImage,
) -> Result<Option<Rgba32FImage>, String> {
    let (matrix, transfer) = space.transform();
    convert(pixels, Transform::Rgb(matrix, transfer))
}

impl SourceSpace {
    /// Decode RGB and convert a single color to scene-linear ACEScg without
    /// clamping. Gamut matrices are initialized once and shared across samples.
    pub fn to_acescg(self, rgb: Vec3) -> Vec3 {
        let (matrix, transfer) = self.transform();
        matrix * rgb.map(|v| transfer.decode(v))
    }

    fn transform(self) -> (Mat3, Transfer) {
        static DISPLAY_P3: LazyLock<Mat3> = LazyLock::new(|| {
            p3_matrix(ColorSpace::Rec709.primaries()[3]).expect("valid Display P3 primaries")
        });
        static BT2020: LazyLock<Mat3> =
            LazyLock::new(|| rec2020_matrix().expect("valid BT.2020 primaries"));
        static ADOBE_RGB: LazyLock<Mat3> = LazyLock::new(|| {
            let d65 = ColorSpace::Rec709.primaries()[3];
            ap1_matrix([[0.64, 0.33], [0.21, 0.71], [0.15, 0.06], d65])
                .expect("valid Adobe RGB primaries")
        });
        match self {
            Self::Srgb => (ColorSpace::AcesCg.from_rec709(), Transfer::Srgb),
            Self::LinearRec709 => (ColorSpace::AcesCg.from_rec709(), Transfer::Linear),
            Self::DisplayP3 => (*DISPLAY_P3, Transfer::Srgb),
            Self::LinearP3 => (*DISPLAY_P3, Transfer::Linear),
            Self::Rec2020 => (*BT2020, Transfer::Bt709),
            Self::LinearRec2020 => (*BT2020, Transfer::Linear),
            Self::AdobeRgb => (*ADOBE_RGB, Transfer::Power(563. / 256.)),
            Self::LinearAdobeRgb => (*ADOBE_RGB, Transfer::Linear),
            Self::AcesCg => (Mat3::IDENTITY, Transfer::Linear),
            Self::Aces2065_1 => (
                ColorSpace::Aces2065_1.transform_to(ColorSpace::AcesCg),
                Transfer::Linear,
            ),
        }
    }
}

/// Result of reading only the declared color encoding. Allows the caller
/// to choose its own interpretation of an untagged file.
pub enum ProfiledImage {
    /// No embedded source profile or color tags.
    Untagged,
    /// The caller's original 8-bit samples can be used as sRGB.
    Srgb8,
    /// Linear ACEScg, retaining the source alpha association.
    AcesCg(Rgba32FImage),
}

/// Read metadata once and convert only tagged samples, without applying
/// the default image interpretation from [into_acescg].
pub fn profiled_acescg(bytes: &[u8], pixels: &DynamicImage) -> Result<ProfiledImage, String> {
    let Some(transform) = declared(bytes)? else {
        return Ok(ProfiledImage::Untagged);
    };
    Ok(match convert(pixels, transform)? {
        None => ProfiledImage::Srgb8,
        Some(image) => ProfiledImage::AcesCg(image),
    })
}

fn depth(pixels: &DynamicImage) -> u16 {
    pixels.color().bits_per_pixel() / u16::from(pixels.color().channel_count())
}

fn convert(pixels: &DynamicImage, transform: Transform) -> Result<Option<Rgba32FImage>, String> {
    if depth(pixels) == 8
        && matches!(transform, Transform::Rgb(m, Transfer::Srgb) if m == ColorSpace::AcesCg.from_rec709())
    {
        return Ok(None);
    }
    let pixel_count = u64::from(pixels.width()) * u64::from(pixels.height());
    if pixel_count > isize::MAX as u64 / size_of::<[f32; 4]>() as u64 {
        return Err("Image is too large for a float RGBA buffer".into());
    }
    let mut image = pixels.to_rgba32f();
    match transform {
        Transform::Icc(executor) => {
            // A bounded scratch tile keeps the profile executor out of the
            // per-pixel loop without allocating a second float image.
            let mut scratch = [0_f32; 4096];
            for pixels in image.as_mut().chunks_mut(scratch.len()) {
                let converted = &mut scratch[..pixels.len()];
                executor
                    .transform(pixels, converted)
                    .map_err(|e| format!("ICC conversion failed: {e}"))?;
                for (dst, src) in pixels
                    .as_chunks_mut::<4>()
                    .0
                    .iter_mut()
                    .zip(converted.as_chunks::<4>().0)
                {
                    dst[..3].copy_from_slice(&src[..3]);
                }
            }
        }
        Transform::Rgb(matrix, transfer) => {
            for pixel in image.pixels_mut() {
                let rgb = Vec3::from_slice(&pixel.0).map(|v| transfer.decode(v));
                pixel.0[..3].copy_from_slice(&(matrix * rgb).to_array());
            }
        }
    }
    if !image.as_raw().iter().all(|v| v.is_finite()) {
        return Err("Color input or transform contains non-finite samples".into());
    }
    Ok(Some(image))
}

fn declared(bytes: &[u8]) -> Result<Option<Transform>, String> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return png_color(bytes);
    }
    if bytes.starts_with(b"\x76\x2f\x31\x01") {
        return Ok(exr_matrix(bytes)?.map(|m| Transform::Rgb(m, Transfer::Linear)));
    }
    let jpeg;
    let profile = if let Some(data) = bytes.strip_prefix(b"\xff\xd8") {
        jpeg = profiles::jpeg(data)?;
        jpeg.as_deref()
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        profiles::webp(&bytes[12..])?
    } else if bytes.starts_with(b"BM") {
        profiles::bmp(bytes)?
    } else {
        None
    };
    profile
        .map(|p| profiles::transform(p).map(Transform::Icc))
        .transpose()
}

fn ap1_matrix(xy: [[f64; 2]; 4]) -> Result<Mat3, String> {
    let matrix = (ColorSpace::AcesCg.to_xyz_d65().inverse() * xyz_d65(xy)?).as_mat3();
    if !matrix.is_finite() {
        return Err("Invalid RGB primaries".into());
    }
    Ok(matrix)
}

/// Linear EXR RGB to ACEScg. Untagged images use Rec.709. All parts must
/// agree on chromaticities. Reading this metadata does not decode pixels.
pub fn exr_to_acescg(bytes: &[u8]) -> Result<Mat3, String> {
    Ok(exr_matrix(bytes)?.unwrap_or_else(|| ColorSpace::AcesCg.from_rec709()))
}

fn exr_matrix(bytes: &[u8]) -> Result<Option<Mat3>, String> {
    let meta = MetaData::read_from_buffered(bytes, false)
        .map_err(|e| format!("Invalid EXR header: {e}"))?;
    let xy = meta
        .headers
        .first()
        .ok_or("Missing EXR header")?
        .shared_attributes
        .chromaticities;
    if meta
        .headers
        .iter()
        .any(|h| h.shared_attributes.chromaticities != xy)
    {
        return Err("EXR parts have conflicting chromaticities".into());
    }
    let Some(xy) = xy else {
        return Ok(None);
    };
    if let Some(src) = ColorSpace::ALL
        .into_iter()
        .find(|s| s.chromaticities() == xy)
    {
        return Ok(Some(src.transform_to(ColorSpace::AcesCg)));
    }
    let data = [xy.red, xy.green, xy.blue, xy.white].map(|v| [f64::from(v.0), f64::from(v.1)]);
    ap1_matrix(data).map(Some)
}

fn p3_matrix(white: [f64; 2]) -> Result<Mat3, String> {
    ap1_matrix([[0.68, 0.32], [0.265, 0.69], [0.15, 0.06], white])
}

fn rec2020_matrix() -> Result<Mat3, String> {
    let d65 = ColorSpace::Rec709.primaries()[3];
    ap1_matrix([[0.708, 0.292], [0.170, 0.797], [0.131, 0.046], d65])
}

fn cicp(c: png::CodingIndependentCodePoints) -> Result<Transform, String> {
    if c.matrix_coefficients != 0 || !c.is_video_full_range_image {
        return Err("Only full-range RGB PNG cICP data is supported".into());
    }
    let transfer = match c.transfer_function {
        1 | 6 | 14 | 15 => Transfer::Bt709,
        4 => Transfer::Power(2.2),
        5 => Transfer::Power(2.8),
        8 => Transfer::Linear,
        13 => Transfer::Srgb,
        16 => Transfer::Pq,
        18 => Transfer::Hlg,
        v => return Err(format!("Unsupported PNG cICP transfer {v}")),
    };
    let d65 = ColorSpace::Rec709.primaries()[3];
    let matrix = match c.color_primaries {
        1 => ColorSpace::AcesCg.from_rec709(),
        5 => ap1_matrix([[0.64, 0.33], [0.29, 0.60], [0.15, 0.06], d65])?,
        6 | 7 => ap1_matrix([[0.63, 0.34], [0.31, 0.595], [0.155, 0.07], d65])?,
        9 => rec2020_matrix()?,
        11 | 12 => {
            let white = if c.color_primaries == 11 {
                [0.314, 0.351]
            } else {
                d65
            };
            p3_matrix(white)?
        }
        v => return Err(format!("Unsupported PNG cICP primaries {v}")),
    };
    Ok(Transform::Rgb(matrix, transfer))
}

fn png_color(bytes: &[u8]) -> Result<Option<Transform>, String> {
    let mut decoder = png::Decoder::new_with_limits(
        Cursor::new(bytes),
        png::Limits {
            bytes: profiles::MAX_ICC * 2,
        },
    );
    decoder.set_ignore_text_chunk(true);
    let reader = decoder
        .read_info()
        .map_err(|e| format!("Invalid PNG metadata: {e}"))?;
    let info = reader.info();
    if let Some(c) = info.coding_independent_code_points {
        return cicp(c).map(Some);
    }
    // png tolerates broken ancillary chunks by dropping them. Reject
    // missing declarations before falling through to a lower-priority tag.
    let mut chunks = &bytes[8..];
    while let Some(header) = chunks.first_chunk::<8>() {
        match &header[4..8] {
            b"IDAT" => break,
            b"cICP" => return Err("Invalid PNG cICP".into()),
            b"iCCP" if info.icc_profile.is_none() => {
                return Err("Invalid or oversized PNG ICC profile".into());
            }
            b"sRGB" if info.srgb.is_none() => return Err("Invalid PNG sRGB declaration".into()),
            b"gAMA" if info.gama_chunk.is_none() => return Err("Invalid PNG gamma".into()),
            b"cHRM" if info.chrm_chunk.is_none() => return Err("Invalid PNG chromaticities".into()),
            _ => {}
        }
        let n = u32::from_be_bytes(header[..4].try_into().unwrap()) as usize;
        chunks = chunks
            .get(12..)
            .and_then(|s| s.get(n..))
            .ok_or("Truncated PNG chunk")?;
    }
    if let Some(icc) = &info.icc_profile {
        return profiles::transform(icc).map(Transform::Icc).map(Some);
    }
    if info.srgb.is_some() {
        return Ok(Some(Transform::Rgb(
            ColorSpace::AcesCg.from_rec709(),
            Transfer::Srgb,
        )));
    }
    if info.chrm_chunk.is_none() && info.gama_chunk.is_none() {
        return Ok(None);
    }
    let matrix = if let Some(c) = info.chrm_chunk {
        let data = [c.red, c.green, c.blue, c.white].map(|(x, y)| {
            [
                f64::from(x.into_scaled()) / 100000.,
                f64::from(y.into_scaled()) / 100000.,
            ]
        });
        ap1_matrix(data)?
    } else {
        ColorSpace::AcesCg.from_rec709()
    };
    let transfer = info.gama_chunk.map_or(Transfer::Srgb, |gamma| {
        Transfer::Power(gamma.into_value().recip())
    });
    Ok(Some(Transform::Rgb(matrix, transfer)))
}
