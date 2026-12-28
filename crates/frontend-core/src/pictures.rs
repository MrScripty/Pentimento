//! Small pictures that the renderer sends as the address of a PNG image.
use base64::{
    Engine as _,
    engine::general_purpose::{STANDARD, STANDARD_NO_PAD},
};
use std::{io::Cursor, sync::Arc};

/// Larger pictures than this are not from the renderer.
const MAX_SIDE: u32 = 1024;

/// Pixels with straight alpha, sRGB, four bytes each.
#[derive(Debug, Clone, PartialEq)]
pub struct Picture {
    pub size: [u32; 2],
    pub rgba: Arc<[u8]>,
    /// The original validated PNG for controls backed by native HTML image elements.
    pub address: Arc<str>,
}

/// Reads `data:image/png;base64,...`. None for anything else, also for the empty
/// address of something that has no picture.
pub fn read_picture(address: &str) -> Option<Picture> {
    let bytes = base64(address.strip_prefix("data:image/png;base64,")?)?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    let mut reader = image::ImageReader::with_format(Cursor::new(bytes), image::ImageFormat::Png);
    reader.limits(limits);
    let image = reader.decode().ok()?.into_rgba8();
    Some(Picture {
        size: [image.width(), image.height()],
        rgba: image.into_raw().into(),
        address: address.into(),
    })
}

fn base64(text: &str) -> Option<Vec<u8>> {
    let engine = if text.ends_with('=') {
        STANDARD
    } else {
        STANDARD_NO_PAD
    };
    engine.decode(text).ok()
}

/// The renderer gives brush previews as linear coverage. Let the native
/// image compositor apply the coverage once as the alpha of the swatch.
pub fn brush_sample([width, height]: [u32; 2], coverage: &[u8]) -> Option<String> {
    use image::{ExtendedColorType, ImageEncoder, codecs::png::PngEncoder};
    if width == 0 || height == 0 || (width as usize).checked_mul(height as usize)? != coverage.len()
    {
        return None;
    }
    let mut pixels = Vec::new();
    pixels
        .try_reserve_exact(coverage.len().checked_mul(2)?)
        .ok()?;
    for &alpha in coverage {
        pixels.extend_from_slice(&[222, alpha]);
    }
    let mut png = Vec::new();
    PngEncoder::new(&mut png)
        .write_image(&pixels, width, height, ExtendedColorType::La8)
        .ok()?;
    let mut address = String::from("data:image/png;base64,");
    STANDARD.encode_string(&png, &mut address);
    Some(address)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_is_read_from_its_address() {
        // Two pixels: opaque red and half clear blue.
        let mut file = Vec::new();
        let pixels = image::RgbaImage::from_raw(2, 1, vec![255, 0, 0, 255, 0, 0, 255, 128]);
        pixels
            .unwrap()
            .write_to(&mut Cursor::new(&mut file), image::ImageFormat::Png)
            .unwrap();
        let picture = read_picture(&format!(
            "data:image/png;base64,{}",
            STANDARD_NO_PAD.encode(&file)
        ))
        .unwrap();
        assert_eq!(picture.size, [2, 1]);
        assert_eq!(*picture.rgba, [255, 0, 0, 255, 0, 0, 255, 128]);
    }

    #[test]
    fn anything_else_is_no_picture() {
        for address in [
            "",
            "data:image/png;base64,",
            "data:image/png;base64,AAAA",
            "data:image/png;base64,\u{fc}",
            "https://example.com/a.png",
        ] {
            assert_eq!(read_picture(address), None, "{address}");
        }
        assert_eq!(base64("aGk="), Some(b"hi".to_vec()));
    }

    #[test]
    fn preview_keeps_the_exact_sample_coverage() {
        let data = brush_sample([2, 1], &[14, 235]).unwrap();
        assert_eq!(
            *read_picture(&data).unwrap().rgba,
            [222, 222, 222, 14, 222, 222, 222, 235]
        );
        assert!(brush_sample([u32::MAX, 2], &[1, 2]).is_none());
        assert!(brush_sample([2, 1], &[1]).is_none());
    }
}
