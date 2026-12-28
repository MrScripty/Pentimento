//! Independent Zstandard blocks for layer storage and portable projects.
//! The browser and native encoders need not choose the same representation.
//! The output must fit the buffer declared by the document.

#[path = "stored_block.rs"]
mod stored;
pub use stored::{BLOCK_BYTES, StoredBlock, block_size, shuffle, unshuffle};

/// Compress only when the result is smaller than the plain block.
pub fn compress(bytes: &[u8]) -> Option<Vec<u8>> {
    #[cfg(not(target_arch = "wasm32"))]
    let packed = zstd::bulk::compress(bytes, 1).ok()?;
    #[cfg(target_arch = "wasm32")]
    let packed = portable_compress(bytes);
    (packed.len() < bytes.len()).then_some(packed)
}

/// Decode exactly one block into its original space.
pub fn decompress(packed: &[u8], bytes: &mut [u8]) -> bool {
    #[cfg(not(target_arch = "wasm32"))]
    return zstd::bulk::decompress_to_buffer(packed, bytes).is_ok_and(|size| size == bytes.len());
    #[cfg(target_arch = "wasm32")]
    portable_decompress(packed, bytes)
}

#[cfg(any(test, target_arch = "wasm32"))]
fn portable_compress(bytes: &[u8]) -> Vec<u8> {
    use ruzstd::encoding::{CompressionLevel, compress_to_vec};
    compress_to_vec(bytes, CompressionLevel::Fastest)
}

#[cfg(any(test, target_arch = "wasm32"))]
fn portable_decompress(packed: &[u8], bytes: &mut [u8]) -> bool {
    use std::io::Read;
    let Ok(mut decoder) = ruzstd::decoding::StreamingDecoder::new(packed) else {
        return false;
    };
    decoder.read_exact(bytes).is_ok()
        && matches!(decoder.read(&mut [0]), Ok(0))
        && decoder.into_inner().is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_and_portable_blocks_open_in_both_decoders() {
        for length in [7, 4096, 131_071, 131_072, 131_073, 1 << 20] {
            let data: Vec<_> = (0..length).map(|i| ((i / 17) ^ (i % 5)) as u8).collect();
            let mut restored = vec![0; length];
            let web = portable_compress(&data);
            assert!(length < 4096 || web.len() < length);
            for packed in [Some(web), compress(&data)].into_iter().flatten() {
                assert!(decompress(&packed, &mut restored));
                assert_eq!(restored, data);
                restored.fill(0);
                assert!(portable_decompress(&packed, &mut restored));
                assert_eq!(restored, data);
                assert!(!portable_decompress(&packed, &mut restored[1..]));
                assert!(!portable_decompress(
                    &packed[..packed.len() / 2],
                    &mut restored
                ));
            }
        }
    }
}
