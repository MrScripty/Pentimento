//! Small pictures that the renderer sends as the address of a PNG image.
use std::{io::Cursor, sync::Arc};

/// Larger pictures than this are not from the renderer.
const MAX_SIDE: u32 = 1024;

/// Pixels with straight alpha, sRGB, four bytes each.
#[derive(Debug, Clone, PartialEq)]
pub struct Picture {
    pub size: [u32; 2],
    pub rgba: Arc<[u8]>,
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
    })
}

fn base64(text: &str) -> Option<Vec<u8>> {
    let text = text.trim_end_matches('=').as_bytes();
    let mut bytes = Vec::with_capacity(text.len() * 3 / 4);
    let (mut held, mut bits) = (0u32, 0);
    for digit in text {
        let value = match digit {
            b'A'..=b'Z' => digit - b'A',
            b'a'..=b'z' => digit - b'a' + 26,
            b'0'..=b'9' => digit - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        held = held << 6 | u32::from(value);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            bytes.push((held >> bits) as u8);
            held &= (1 << bits) - 1;
        }
    }
    Some(bytes)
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
        let picture = read_picture(&format!("data:image/png;base64,{}", encode(&file))).unwrap();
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

    fn encode(bytes: &[u8]) -> String {
        const DIGITS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let digits = bytes.chunks(3).flat_map(|chunk| {
            let all = chunk.iter().fold(0u32, |all, b| all << 8 | u32::from(*b))
                << (8 * (3 - chunk.len()));
            (0..=chunk.len()).map(move |i| DIGITS[(all >> (18 - 6 * i) & 63) as usize] as char)
        });
        digits.collect()
    }
}
