//! Layer blend modes over associated (premultiplied) linear RGBA.
use serde::{Deserialize, Serialize};

/// How a layer or a brush mixes with what lies below it.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum LayerBlend {
    #[default]
    Normal,
    Multiply,
    Screen,
    Overlay,
    Darken,
    Lighten,
    ColorDodge,
    ColorBurn,
    HardLight,
    SoftLight,
    Difference,
    Exclusion,
    Add,
    Subtract,
    Hue,
    Saturation,
    Color,
    Luminosity,
}

impl LayerBlend {
    pub const ALL: [Self; 18] = [
        Self::Normal,
        Self::Multiply,
        Self::Screen,
        Self::Overlay,
        Self::Darken,
        Self::Lighten,
        Self::ColorDodge,
        Self::ColorBurn,
        Self::HardLight,
        Self::SoftLight,
        Self::Difference,
        Self::Exclusion,
        Self::Add,
        Self::Subtract,
        Self::Hue,
        Self::Saturation,
        Self::Color,
        Self::Luminosity,
    ];
    pub(crate) fn is_normal(&self) -> bool {
        *self == Self::Normal
    }
    /// Modes the first separable compositor already defined.
    pub(crate) fn is_original(&self) -> bool {
        matches!(
            self,
            Self::Normal | Self::Multiply | Self::Screen | Self::Overlay
        )
    }

    /// Blend of straight colours, before either alpha is applied.
    #[inline]
    pub(crate) fn mix(self, cs: [f32; 3], cb: [f32; 3]) -> [f32; 3] {
        let each = |f: fn(f32, f32) -> f32| std::array::from_fn(|c| f(cs[c], cb[c]));
        match self {
            Self::Normal => cs,
            Self::Multiply => each(|s, b| b * s),
            Self::Screen => each(|s, b| b + s - b * s),
            Self::Overlay => each(|s, b| hard_light(b, s)),
            Self::Darken => each(f32::min),
            Self::Lighten => each(f32::max),
            Self::ColorDodge => each(|s, b| {
                if b <= 0.0 {
                    0.0
                } else if s >= 1.0 {
                    1.0
                } else {
                    (b / (1.0 - s)).min(1.0)
                }
            }),
            Self::ColorBurn => each(|s, b| {
                if b >= 1.0 {
                    1.0
                } else if s <= 0.0 {
                    0.0
                } else {
                    1.0 - ((1.0 - b) / s).min(1.0)
                }
            }),
            Self::HardLight => each(hard_light),
            Self::SoftLight => each(|s, b| {
                if s <= 0.5 {
                    b - (1.0 - 2.0 * s) * b * (1.0 - b)
                } else {
                    let d = if b <= 0.25 {
                        ((16.0 * b - 12.0) * b + 4.0) * b
                    } else {
                        b.sqrt()
                    };
                    b + (2.0 * s - 1.0) * (d - b)
                }
            }),
            Self::Difference => each(|s, b| (s - b).abs()),
            Self::Exclusion => each(|s, b| s + b - 2.0 * s * b),
            Self::Add => each(|s, b| (s + b).min(1.0)),
            Self::Subtract => each(|s, b| (b - s).max(0.0)),
            Self::Hue => with_light(with_saturation(cs, saturation(cb)), light(cb)),
            Self::Saturation => with_light(with_saturation(cb, saturation(cs)), light(cb)),
            Self::Color => with_light(cs, light(cb)),
            Self::Luminosity => with_light(cb, light(cs)),
        }
    }
}

fn hard_light(s: f32, b: f32) -> f32 {
    if s <= 0.5 {
        2. * s * b
    } else {
        1. - 2. * (1. - s) * (1. - b)
    }
}
fn light(c: [f32; 3]) -> f32 {
    0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]
}
fn saturation(c: [f32; 3]) -> f32 {
    c[0].max(c[1]).max(c[2]) - c[0].min(c[1]).min(c[2])
}
/// Move a colour to a brightness, keeping its hue and staying inside the gamut.
fn with_light(c: [f32; 3], target: f32) -> [f32; 3] {
    let shift = target - light(c);
    let mut c = c.map(|v| v + shift);
    let l = light(c);
    let low = c[0].min(c[1]).min(c[2]);
    let high = c[0].max(c[1]).max(c[2]);
    if low < 0.0 {
        c = c.map(|v| l + (v - l) * l / (l - low).max(f32::MIN_POSITIVE));
    }
    if high > 1.0 {
        c = c.map(|v| l + (v - l) * (1.0 - l) / (high - l).max(f32::MIN_POSITIVE));
    }
    c.map(|v| v.clamp(0.0, 1.0))
}
fn with_saturation(c: [f32; 3], target: f32) -> [f32; 3] {
    let low = c[0].min(c[1]).min(c[2]);
    let range = saturation(c);
    if range <= 0.0 {
        return [0.0; 3];
    }
    c.map(|v| (v - low) * target / range)
}

/// Associated source-over. Transparent hidden RGB stays in authoring data but
/// contributes no light to the composite; no conversion mutates those raw bits.
#[inline]
pub fn over(src: [f32; 4], dst: [f32; 4]) -> [f32; 4] {
    if src[3] == 0. {
        return dst;
    }
    let dst = if dst[3] == 0. { [0.; 4] } else { dst };
    let inv = 1. - src[3];
    [
        src[0] + dst[0] * inv,
        src[1] + dst[1] * inv,
        src[2] + dst[2] * inv,
        src[3] + dst[3] * inv,
    ]
}

/// Blend followed by source-over, in the existing linear working space.
/// Inputs are associated RGBA, with opacity already applied to the source once.
/// C = (1-as)*Pb + (1-ab)*Ps + as*ab*B(Cb,Cs); a = as + ab*(1-as).
/// Transparent hidden RGB is never divided or introduced into visible output.
/// Normal retains the original arithmetic, including its exact rounding behavior.
#[inline]
pub fn blend_over(src: [f32; 4], dst: [f32; 4], mode: LayerBlend) -> [f32; 4] {
    if mode == LayerBlend::Normal || src[3] == 0. || dst[3] == 0. {
        return over(src, dst);
    }
    let a = src[3];
    let b = dst[3];
    let straight = |p: [f32; 4]| [0, 1, 2].map(|c| (p[c] / p[3]).clamp(0., 1.));
    let mixed = mode.mix(straight(src), straight(dst));
    let mut out = [0.; 4];
    for c in 0..3 {
        out[c] = (1. - a) * dst[c] + (1. - b) * src[c] + a * b * mixed[c];
    }
    out[3] = a + b * (1. - a);
    // Only roundoff can leave the associated unit gamut for valid inputs.
    for c in 0..3 {
        out[c] = out[c].clamp(0., out[3]);
    }
    out
}

/// Blend that recolours existing paint and never adds or removes any.
#[inline]
pub fn blend_inside(src: [f32; 4], dst: [f32; 4], mode: LayerBlend) -> [f32; 4] {
    if src[3] == 0. || dst[3] == 0. {
        return dst;
    }
    let straight = |p: [f32; 4]| [0, 1, 2].map(|c| (p[c] / p[3]).clamp(0., 1.));
    let mixed = mode.mix(straight(src), straight(dst));
    let mut out = dst;
    for c in 0..3 {
        out[c] = ((1. - src[3]) * dst[c] + src[3] * dst[3] * mixed[c]).clamp(0., dst[3]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_mode_keeps_valid_associated_colours() {
        let levels = [0.0, 0.2, 0.5, 0.75, 1.0];
        for mode in LayerBlend::ALL {
            for a in [0.0, 0.3, 1.0] {
                for b in [0.0, 0.6, 1.0] {
                    for r in levels {
                        for g in levels {
                            let src = [r * a, g * a, 0.4 * a, a];
                            let dst = [g * b, 0.7 * b, r * b, b];
                            for out in [blend_over(src, dst, mode), blend_inside(src, dst, mode)] {
                                assert!(
                                    out[..3].iter().all(|v| *v >= 0.0 && *v <= out[3] + 1e-6)
                                        && out[3] <= 1.0,
                                    "{mode:?} {src:?} {dst:?} {out:?}"
                                );
                            }
                            assert_eq!(blend_inside(src, dst, mode)[3], dst[3]);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn known_results_on_opaque_colours() {
        let s = [0.25, 0.5, 0.75, 1.0];
        let b = [0.5, 0.5, 0.5, 1.0];
        let near = |mode, expected: [f32; 3]| {
            let out = blend_over(s, b, mode);
            for c in 0..3 {
                assert!((out[c] - expected[c]).abs() < 1e-5, "{mode:?}: {out:?}");
            }
        };
        near(LayerBlend::Darken, [0.25, 0.5, 0.5]);
        near(LayerBlend::Lighten, [0.5, 0.5, 0.75]);
        near(LayerBlend::Difference, [0.25, 0.0, 0.25]);
        near(LayerBlend::Add, [0.75, 1.0, 1.0]);
        near(LayerBlend::Subtract, [0.25, 0.0, 0.0]);
        near(LayerBlend::HardLight, [0.25, 0.5, 0.75]);
        near(LayerBlend::ColorDodge, [0.5 / 0.75, 1.0, 1.0]);
        near(LayerBlend::ColorBurn, [0.0, 0.0, 1.0 - 0.5 / 0.75]);
        // A grey backdrop has no hue or saturation to keep.
        near(LayerBlend::Hue, [0.5; 3]);
        let out = blend_over(s, b, LayerBlend::Luminosity);
        let expected = light([0.25, 0.5, 0.75]);
        assert!(out[..3].iter().all(|v| (v - expected).abs() < 1e-5));
        let out = blend_over(s, b, LayerBlend::Color);
        assert!((light([out[0], out[1], out[2]]) - 0.5).abs() < 1e-5 && out[2] > out[0]);
    }
}
