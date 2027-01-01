//! Encode CPU and viewport render output with the same colour metadata.
use crate::ColorSpace;
use exr::prelude::{Encoding, Image as Light, SpecificChannels, Vec2 as Place, WritableImage, f16};

/// Encode premultiplied RGBA half floats, preserving signed linear values.
pub fn exr_file(
    space: ColorSpace,
    pixels: &[[f16; 4]],
    width: u32,
    height: u32,
) -> Result<Vec<u8>, String> {
    let (width, height) = (width as usize, height as usize);
    if pixels.is_empty() || width.checked_mul(height) != Some(pixels.len()) {
        return Err("EXR dimensions do not match pixel storage".into());
    }
    let channels = SpecificChannels::rgba(|at: Place<usize>| {
        let [r, g, b, a] = pixels[at.y() * width + at.x()];
        (r, g, b, a)
    });
    let mut light =
        Light::from_encoded_channels((width, height), Encoding::SMALL_LOSSLESS, channels);
    light.attributes.chromaticities = Some(space.chromaticities());
    let mut bytes = std::io::Cursor::new(Vec::new());
    let written = light.write().to_buffered(&mut bytes);
    written.map_err(|e| format!("Cannot write the picture: {e}"))?;
    Ok(bytes.into_inner())
}

/// Encode tightly packed straight-alpha RGBA8 with an sRGB tag.
pub fn png_file(pixels: &[u8], width: u32, height: u32) -> Result<Vec<u8>, String> {
    if pixels.is_empty()
        || (width as usize)
            .checked_mul(height as usize)
            .and_then(|n| n.checked_mul(4))
            != Some(pixels.len())
    {
        return Err("PNG dimensions do not match pixel storage".into());
    }
    let mut bytes = Vec::new();
    let mut encoder = png::Encoder::new(&mut bytes, width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_source_srgb(png::SrgbRenderingIntent::Perceptual);
    let failed = |e: png::EncodingError| format!("Cannot write the picture: {e}");
    let mut writer = encoder.write_header().map_err(failed)?;
    writer.write_image_data(pixels).map_err(failed)?;
    writer.finish().map_err(failed)?;
    Ok(bytes)
}
