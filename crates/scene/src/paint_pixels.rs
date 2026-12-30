//! Signed linear Rec.709 storage shared by the editor and texture interchange.
//! RGB can exceed display white or be negative. Alpha is always linear.
use bevy::prelude::*;
use exr::prelude::f16;
use pentimento_color::ColorSpace;

#[inline]
pub(crate) fn decode(bytes: [u8; 8]) -> [f32; 4] {
    std::array::from_fn(|i| f16::from_le_bytes([bytes[2 * i], bytes[2 * i + 1]]).to_f32())
}

#[inline]
pub(crate) fn encode(pixel: [f32; 4]) -> [u8; 8] {
    let [r, g, b, a] = pixel.map(|v| f16::from_f32(v.clamp(-65504., 65504.)).to_le_bytes());
    [r[0], r[1], g[0], g[1], b[0], b[1], a[0], a[1]]
}

pub(crate) fn extended(color: [f32; 4]) -> bool {
    color[..3].iter().any(|c| !(0.0..=1.).contains(c))
}

/// Match ACEScg transport by converting both linear operands before modulation.
/// Leave white multipliers exact, including transparent hidden colors.
pub(crate) fn tint(source: [f32; 4], color: [f32; 4]) -> [f32; 4] {
    if color == [1.; 4] {
        return source;
    }
    if source == [1.; 4] {
        return color;
    }
    let to_ap1 = ColorSpace::AcesCg.from_rec709();
    let texture = to_ap1 * Vec4::from_array(source).truncate();
    let multiplier = to_ap1 * Vec4::from_array(color).truncate();
    let rgb = ColorSpace::AcesCg.transform_to(ColorSpace::Rec709) * (texture * multiplier);
    rgb.extend(source[3] * color[3]).to_array()
}

/// The isolated paint stack contributes associated linear Rec.709. Composite it
/// over the tinted straight texture in ACEScg, then return straight scene RGB.
pub(crate) fn over(paint: [f32; 4], base: [f32; 4]) -> [u8; 8] {
    if paint[3] == 0. {
        return encode(base);
    }
    let to_ap1 = ColorSpace::AcesCg.from_rec709();
    let keep = base[3] * (1. - paint[3]);
    let alpha = paint[3] + keep;
    let top = to_ap1 * Vec4::from_array(paint).truncate();
    let below = to_ap1 * Vec4::from_array(base).truncate();
    let rgb = ColorSpace::AcesCg.transform_to(ColorSpace::Rec709) * ((top + below * keep) / alpha);
    encode(rgb.extend(alpha).to_array())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tint_multiplies_scene_colors_in_acescg_and_alpha_separately() {
        let source = [3., -0.2, 0.5, 0.75];
        let material = [0.4, 0.8, 0.25, 0.5];
        let tinted = Vec4::from_array(tint(source, material));
        let to_ap1 = ColorSpace::AcesCg.from_rec709();
        let expected = (to_ap1 * Vec4::from_array(source).truncate())
            * (to_ap1 * Vec4::from_array(material).truncate());
        assert!((to_ap1 * tinted.truncate()).abs_diff_eq(expected, 1e-6));
        assert_eq!(tinted.w, 0.375);
    }

    #[test]
    fn half_storage_and_over_preserve_extended_rgb() {
        let original = [4., -0.25, 0.125, 0.5];
        assert_eq!(encode(original), [0, 68, 0, 180, 0, 48, 0, 56]);
        assert_eq!(decode(encode(original)), original);
        assert_eq!(over([1., 1., 1., 0.], original), encode(original));
        // Alpha = 1/2 + 1/2 * 1/2. The source is already associated.
        let mixed = decode(over([0.25, 0., 0., 0.5], original));
        let expected = Vec4::new(1.25 / 0.75, -0.0625 / 0.75, 0.03125 / 0.75, 0.75);
        assert!(Vec4::from_array(mixed).abs_diff_eq(expected, 0.001));
    }
}
