//! Bounded ICC extraction for the color-bearing containers that the scene imports.
//! PNG profile inflation is handled separately by the PNG decoder.
use moxcms::{
    ColorPrimaries, ColorProfile, DataColorSpace, Layout, ParsingOptions, RenderingIntent,
    TransformF32Executor, TransformOptions, XyY,
};
use std::sync::Arc;

pub(super) const MAX_ICC: usize = 4 * 1024 * 1024;

pub(super) fn transform(bytes: &[u8]) -> Result<Arc<TransformF32Executor>, String> {
    if !(132..=MAX_ICC).contains(&bytes.len()) {
        return Err("ICC profile is truncated or larger than 4 MiB".into());
    }
    let size = u32::from_be_bytes(bytes[..4].try_into().unwrap()) as usize;
    let tags = u32::from_be_bytes(bytes[128..132].try_into().unwrap()) as usize;
    if size > bytes.len() || size < 132 || tags > 512 || &bytes[36..40] != b"acsp" {
        return Err("Invalid ICC profile header or excessive tag count".into());
    }
    let profile = ColorProfile::new_from_slice_with_options(
        &bytes[..size],
        ParsingOptions {
            max_profile_size: MAX_ICC + 1,
            max_allowed_clut_size: MAX_ICC,
            max_allowed_trc_size: 65536,
        },
    )
    .map_err(|e| format!("Invalid ICC profile: {e}"))?;
    if profile.color_space != DataColorSpace::Rgb {
        return Err("Only RGB ICC input profiles are supported".into());
    }
    let lut = profile.lut_a_to_b_colorimetric.is_some() || profile.lut_a_to_b_perceptual.is_some();
    if !lut
        && (profile.red_trc.is_none()
            || profile.green_trc.is_none()
            || profile.blue_trc.is_none()
            || !profile.profile_volume().is_some_and(|v| v > 0.))
    {
        return Err("ICC profile lacks usable RGB colorants or tone curves".into());
    }
    let mut ap1 = ColorProfile::new_aces_cg_linear();
    // Use the exact ACES white rather than a correlated-temperature approximation.
    ap1.update_rgb_colorimetry(
        XyY {
            x: 0.32168,
            y: 0.33767,
            yb: 1.,
        },
        ColorPrimaries::ACES_CG,
    );
    profile
        .create_transform_f32(
            Layout::Rgba,
            &ap1,
            Layout::Rgba,
            TransformOptions {
                rendering_intent: RenderingIntent::RelativeColorimetric,
                allow_extended_range_rgb_xyz: true,
                prefer_fixed_point: false,
                ..Default::default()
            },
        )
        .map_err(|e| format!("Unsupported ICC transform: {e}"))
}

fn take<'a>(data: &mut &'a [u8], n: usize) -> Result<&'a [u8], String> {
    let (part, rest) = data.split_at_checked(n).ok_or("Truncated image metadata")?;
    *data = rest;
    Ok(part)
}

// JPEG ICC APP2 segments are numbered from one and may occur out of order.
pub(super) fn jpeg(mut data: &[u8]) -> Result<Option<Vec<u8>>, String> {
    let mut parts = Vec::new();
    let mut length = 0;
    while !data.is_empty() {
        if take(&mut data, 1)?[0] != 0xff {
            return Err("Invalid JPEG metadata marker".into());
        }
        while data.starts_with(&[0xff]) {
            data = &data[1..];
        }
        match take(&mut data, 1)?[0] {
            0xda | 0xd9 => break,
            0x01 | 0xd0..=0xd8 => continue,
            marker => {
                let n = u16::from_be_bytes(take(&mut data, 2)?.try_into().unwrap());
                let segment = take(
                    &mut data,
                    n.checked_sub(2).ok_or("Invalid JPEG segment")? as usize,
                )?;
                if marker != 0xe2 {
                    continue;
                }
                let Some(payload) = segment.strip_prefix(b"ICC_PROFILE\0") else {
                    continue;
                };
                let &[number, count, ref bytes @ ..] = payload else {
                    return Err("Truncated JPEG ICC segment".into());
                };
                if parts.is_empty() {
                    parts.resize(count as usize, None);
                }
                length += bytes.len();
                if length > MAX_ICC
                    || number == 0
                    || number > count
                    || parts.len() != count as usize
                    || parts[number as usize - 1].replace(bytes).is_some()
                {
                    return Err("Invalid or oversized JPEG ICC segments".into());
                }
            }
        }
    }
    if parts.is_empty() {
        return Ok(None);
    }
    let mut result = Vec::with_capacity(length);
    for part in parts {
        result.extend_from_slice(part.ok_or("Missing JPEG ICC segment")?);
    }
    Ok(Some(result))
}

pub(super) fn webp(mut data: &[u8]) -> Result<Option<&[u8]>, String> {
    let mut profile = None;
    while !data.is_empty() {
        let kind = take(&mut data, 4)?;
        let size = u32::from_le_bytes(take(&mut data, 4)?.try_into().unwrap()) as usize;
        let bytes = take(&mut data, size)?;
        if kind == b"ICCP" && profile.replace(bytes).is_some() {
            return Err("Duplicate WebP ICC profile".into());
        }
        take(&mut data, size % 2)?;
    }
    Ok(profile)
}

// BITMAPV5HEADER profile offsets are relative to the start of the DIB header.
pub(super) fn bmp(data: &[u8]) -> Result<Option<&[u8]>, String> {
    let Some(dib) = data.get(14..) else {
        return Ok(None);
    };
    if dib.len() < 124 || !dib.starts_with(&124u32.to_le_bytes()) {
        return Ok(None);
    }
    match &dib[56..60] {
        b"KNIL" => Err("Linked BMP color profiles are unsupported".into()),
        b"DEBM" => {
            let offset = u32::from_le_bytes(dib[112..116].try_into().unwrap()) as usize;
            let size = u32::from_le_bytes(dib[116..120].try_into().unwrap()) as usize;
            dib.get(offset..)
                .and_then(|v| v.get(..size))
                .map(Some)
                .ok_or_else(|| "Truncated BMP ICC profile".into())
        }
        _ => Ok(None),
    }
}
