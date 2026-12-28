/// At greater lengths f32 cannot distinguish neighbouring texel centres
/// from their boundaries. The actual allocation also needs `valid_extent`.
pub const MAX_CANVAS_SIZE: u32 = 1 << (f32::MANTISSA_DIGITS - 1);

/// Paint uses u32 indices and linear RGBA planes. A plane must fit in
/// one allocation. The caller also checks memory and any graphics device.
pub const fn valid_extent(width: u32, height: u32) -> bool {
    let count = (width as u64) * (height as u64);
    count != 0
        && width <= MAX_CANVAS_SIZE
        && height <= MAX_CANVAS_SIZE
        && count <= u32::MAX as u64
        && count <= isize::MAX as u64 / size_of::<[f32; 4]>() as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_thin_image_needs_fewer_indices_than_a_large_square() {
        assert!(valid_extent(65_537, 19));
        assert!(!valid_extent(65_536, 65_536));
        assert!(!valid_extent(0, 42));
        assert!(!valid_extent(u32::MAX, 1));
    }
}

/// Coordinate scale factor (1/4 pixel precision).
pub const COORD_SCALE: f32 = 4.0;

/// Size scale factor (diameter * 256).
pub const SIZE_SCALE: f32 = 256.0;

/// Maximum delta for i8 encoding.
pub const MAX_XY_DELTA: i8 = 127;

/// Default tile size for CPU surface.
pub const DEFAULT_TILE_SIZE: u32 = 128;
