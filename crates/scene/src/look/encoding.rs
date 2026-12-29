//! Encode CPU and viewport render output with the same colour metadata.
use exr::meta::attribute::Chromaticities;
use exr::prelude::{Encoding, Image as Light, SpecificChannels, Vec2 as Place, WritableImage, f16};

pub(crate) fn exr_file(pixels: &[[f16; 4]], width: u32, height: u32) -> Result<Vec<u8>, String> {
    let (width, height) = (width as usize, height as usize);
    let channels = SpecificChannels::rgba(|at: Place<usize>| {
        let [r, g, b, a] = pixels[at.y() * width + at.x()];
        (r, g, b, a)
    });
    let mut light =
        Light::from_encoded_channels((width, height), Encoding::SMALL_LOSSLESS, channels);
    // Rec. 709, the colours of the renderer.
    light.attributes.chromaticities = Some(Chromaticities {
        red: Place(0.64, 0.33),
        green: Place(0.30, 0.60),
        blue: Place(0.15, 0.06),
        white: Place(0.3127, 0.3290),
    });
    let mut bytes = std::io::Cursor::new(Vec::new());
    let written = light.write().to_buffered(&mut bytes);
    written.map_err(|e| format!("Cannot write the picture: {e}"))?;
    Ok(bytes.into_inner())
}

pub(crate) fn png_file(pixels: &[u8], width: u32, height: u32) -> Result<Vec<u8>, String> {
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
