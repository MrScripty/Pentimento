//! Shared sRGB conversion for painting, texture export and offline pictures.

/// Colour conversion by table. Every changed texel passes through here on the way
/// to the screen, and the powers of the exact curve were most of that time.
struct SrgbTables {
    linear: [f32; 256],
    /// Smallest linear value of each byte.
    from: [f32; 257],
    /// Byte at the start of each step of [`Self::STEP`] in a float's bits.
    start: Vec<u8>,
}
impl SrgbTables {
    /// Darker values all encode to zero.
    const DARKEST: u32 = (1.0f32 / 8192.).to_bits();
    const ONE: u32 = 1.0f32.to_bits();
    const STEP: u32 = 16;

    fn exact(v: f32) -> u8 {
        // Compute the half-byte cutoffs once, in double precision. Applying
        // the transfer curve per pixel with powf(f32) gives different byte
        // boundaries on hosts that use different elementary math libraries.
        let v = f64::from(v);
        let s = if v <= 0.0031308 {
            v * 12.92
        } else {
            1.055 * v.powf(1. / 2.4) - 0.055
        };
        (s * 255.).round() as u8
    }
    fn new() -> Self {
        let linear = std::array::from_fn(|i| {
            let v = i as f64 / 255.;
            (if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }) as f32
        });
        let from = std::array::from_fn(|byte| match byte {
            0 => 0.,
            256 => f32::INFINITY,
            _ => {
                let (mut below, mut at) = (0, Self::ONE);
                while at - below > 1 {
                    let middle = (below + at) / 2;
                    if Self::exact(f32::from_bits(middle)) as usize >= byte {
                        at = middle;
                    } else {
                        below = middle;
                    }
                }
                f32::from_bits(at)
            }
        });
        let start = (Self::DARKEST >> Self::STEP..=Self::ONE >> Self::STEP)
            .map(|step| Self::exact(f32::from_bits(step << Self::STEP)))
            .collect();
        Self {
            linear,
            from,
            start,
        }
    }
    #[inline]
    fn encode(&self, v: f32) -> u8 {
        let bits = v.to_bits();
        if !(v > 0.) || bits < Self::DARKEST {
            return 0;
        }
        if bits >= Self::ONE {
            return 255;
        }
        let step = (bits >> Self::STEP) - (Self::DARKEST >> Self::STEP);
        // A step is narrower than any byte, so that at most one more begins in it. Which
        // it is cannot be guessed, so there is no branch.
        let byte = self.start[step as usize];
        byte + u8::from(v >= self.from[byte as usize + 1])
    }
}
static SRGB: std::sync::LazyLock<SrgbTables> = std::sync::LazyLock::new(SrgbTables::new);
/// Decode a single sRGB channel. Alpha uses a linear scale.
#[inline]
pub fn srgb_to_linear(v: u8) -> f32 {
    SRGB.linear[v as usize]
}
/// Round to the nearest sRGB byte. Out-of-gamut values saturate.
#[inline]
pub fn linear_to_srgb(v: f32) -> u8 {
    SRGB.encode(v)
}

/// Convert a linear canvas or tile for upload to an sRGB texture.
/// Preserve the input alpha convention and quantize opacity linearly.
pub fn rgba8(tile_data: &[[f32; 4]]) -> Vec<u8> {
    let mut output = Vec::with_capacity(tile_data.len() * 4);

    for pixel in tile_data {
        output.push(linear_to_srgb(pixel[0]));
        output.push(linear_to_srgb(pixel[1]));
        output.push(linear_to_srgb(pixel[2]));
        output.push((pixel[3].clamp(0.0, 1.0) * 255.0).round() as u8);
    }

    output
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn color_tables_follow_the_exact_curve() {
        for i in 0..=1_000_000 {
            let v = i as f32 / 1_000_000.;
            assert_eq!(linear_to_srgb(v), SrgbTables::exact(v), "{v}");
        }
        assert_eq!([-1., f32::NAN, 2.].map(linear_to_srgb), [0, 0, 255]);
        // The first value of every byte, the last one before it, and every step's ends.
        let steps = SrgbTables::DARKEST >> SrgbTables::STEP..=SrgbTables::ONE >> SrgbTables::STEP;
        let steps = steps.map(|step| f32::from_bits(step << SrgbTables::STEP));
        for v in SRGB.from[1..256].iter().copied().chain(steps) {
            for v in [v.next_down(), v] {
                assert_eq!(linear_to_srgb(v), SrgbTables::exact(v), "{v}");
            }
        }
        for byte in 0..=255 {
            assert_eq!(linear_to_srgb(srgb_to_linear(byte)), byte);
        }
    }
}
