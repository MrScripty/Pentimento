//! The same whole-element block can back a resting paint layer, a project
//! file and a save on a different platform. Only checked blocks may be reused.

use super::{compress, decompress};

pub const BLOCK_BYTES: usize = 1 << 20;

/// Bytes per block for elements of a positive size.
pub fn block_size(stride: usize) -> usize {
    (BLOCK_BYTES / stride).max(1) * stride
}

/// Group bytes by their place within each element for compression.
pub fn shuffle(bytes: &[u8], stride: usize) -> Vec<u8> {
    let count = bytes.len() / stride;
    let mut shuffled = vec![0; bytes.len()];
    for (lane, output) in shuffled.chunks_exact_mut(count.max(1)).enumerate() {
        for (value, element) in output.iter_mut().zip(bytes.chunks_exact(stride)) {
            *value = element[lane];
        }
    }
    shuffled
}

pub fn unshuffle(shuffled: &[u8], bytes: &mut [u8], stride: usize) {
    let count = bytes.len() / stride;
    for (lane, input) in shuffled.chunks_exact(count.max(1)).enumerate() {
        for (value, element) in input.iter().zip(bytes.chunks_exact_mut(stride)) {
            element[lane] = *value;
        }
    }
}

/// A compressed block of shuffled bytes, or the original bytes if smaller.
/// Plain data is always in element order. Lengths are in bytes.
#[derive(Clone)]
pub struct StoredBlock {
    data: Box<[u8]>,
    plain: bool,
    length: usize,
    stride: usize,
    uniform: Option<Box<[u8]>>,
}

impl StoredBlock {
    pub(crate) fn pack(bytes: &[u8], stride: usize) -> Self {
        let packed = compress(&shuffle(bytes, stride));
        let plain = packed.is_none();
        Self {
            data: packed.map_or_else(|| bytes.into(), Vec::into_boxed_slice),
            plain,
            length: bytes.len(),
            stride,
            uniform: None,
        }
    }

    /// Verify an external block before it can become editable state. Check
    /// decompression even when a caller will keep the compressed bytes.
    pub fn checked(data: &[u8], plain: bool, length: usize, stride: usize) -> Option<Self> {
        if stride == 0
            || length == 0
            || length > BLOCK_BYTES
            || !length.is_multiple_of(stride)
            || data.is_empty()
            || data.len() > length
        {
            return None;
        }
        let uniform = if plain {
            if data.len() != length {
                return None;
            }
            let first = &data[..stride];
            data.chunks_exact(stride)
                .all(|e| e == first)
                .then(|| first.into())
        } else {
            let mut bytes = vec![0; length];
            if !decompress(data, &mut bytes) {
                return None;
            }
            // A solid layer has a single repeated byte in every lane. Compare
            // the bits so signed zeros and floating-point payloads survive.
            let lanes = bytes.chunks_exact(length / stride);
            lanes
                .clone()
                .all(|lane| lane.iter().all(|&v| v == lane[0]))
                .then(|| lanes.map(|lane| lane[0]).collect())
        };
        Some(Self {
            data: data.into(),
            plain,
            length,
            stride,
            uniform,
        })
    }

    pub fn stored(&self) -> (&[u8], bool) {
        (&self.data, self.plain)
    }
    pub fn byte_len(&self) -> usize {
        self.length
    }
    pub fn stride(&self) -> usize {
        self.stride
    }
    pub fn held(&self) -> usize {
        self.data.len() + self.uniform.as_ref().map_or(0, |value| value.len())
    }
    pub(crate) fn uniform(&self) -> Option<&[u8]> {
        self.uniform.as_deref()
    }

    pub fn unpack(&self, output: &mut [u8]) -> bool {
        if output.len() != self.length {
            return false;
        }
        if self.plain {
            output.copy_from_slice(&self.data);
        } else {
            let mut shuffled = vec![0; self.length];
            if !decompress(&self.data, &mut shuffled) {
                return false;
            }
            unshuffle(&shuffled, output, self.stride);
        }
        true
    }
}
