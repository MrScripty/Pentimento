//! Convert scene-linear output to a display colour. The EXR writer bypasses
//! these curves. AgX and Filmic use analytic fits in place of the GPU LUTs.
use glam::{Mat3, Vec3};
use serde::{Deserialize, Serialize};

/// Display curve applied only to PNG after exposure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ToneMapping {
    None,
    Reinhard,
    Neutral,
    Aces,
    AgX,
    Filmic,
}

pub(super) fn display(rgb: Vec3, tone: Option<ToneMapping>) -> Vec3 {
    let rgb = rgb.clamp(Vec3::ZERO, Vec3::splat(1e10));
    match tone {
        // Explicit v1 preview requests retain the original per-channel mapping.
        None => rgb / (1. + rgb),
        Some(ToneMapping::Reinhard) => rgb / (1. + rgb.dot(Vec3::new(0.2126, 0.7152, 0.0722))),
        Some(ToneMapping::None) => rgb,
        Some(ToneMapping::Neutral) => neutral(rgb),
        Some(ToneMapping::Aces) => aces(rgb),
        Some(ToneMapping::AgX) => agx(rgb),
        Some(ToneMapping::Filmic) => {
            let curve = |x: Vec3| {
                (x * (0.15 * x + 0.05) + 0.004) / (x * (0.15 * x + 0.5) + 0.06) - 0.02 / 0.3
            };
            curve(2. * rgb) / curve(Vec3::splat(11.2))
        }
    }
    .clamp(Vec3::ZERO, Vec3::ONE)
}

/// Khronos PBR Neutral, with the same shoulder and toe as Bevy.
fn neutral(rgb: Vec3) -> Vec3 {
    let low = rgb.min_element();
    let c = rgb
        - if low < 0.08 {
            low - 6.25 * low * low
        } else {
            0.04
        };
    let peak = c.max_element();
    if peak <= 0.76 {
        return c;
    }
    let compressed = 1. - 0.24 * 0.24 / (peak - 0.52);
    (c * (compressed / peak)).lerp(
        Vec3::splat(compressed),
        1. - 1. / (1. + 0.15 * (peak - compressed)),
    )
}

/// Stephen Hill's ACES fit, using the Bevy viewport's matrices.
fn aces(rgb: Vec3) -> Vec3 {
    let input = Mat3::from_cols_array(&[
        0.59719, 0.076, 0.0284, 0.35458, 0.90834, 0.13383, 0.04823, 0.01566, 0.83777,
    ]);
    let output = Mat3::from_cols_array(&[
        1.60475, -0.10208, -0.00327, -0.53108, 1.10813, -0.07276, -0.07367, -0.00605, 1.07602,
    ]);
    let v = input * rgb;
    output * ((v * (v + 0.0245786) - 0.000090537) / (v * (0.983729 * v + 0.432951) + 0.238081))
}

fn agx(rgb: Vec3) -> Vec3 {
    let inset = Mat3::from_cols_array(&[
        0.84248, 0.04233, 0.04238, 0.07843, 0.87847, 0.07843, 0.07909, 0.07920, 0.87919,
    ]);
    let contrast = |v: f32| {
        let x = ((v.max(1e-7).log2() + 12.47393) / 16.5).clamp(0., 1.);
        (((((15.5 * x - 40.14) * x + 31.96) * x - 6.868) * x + 0.4298) * x + 0.1191) * x - 0.00232
    };
    (inset.inverse() * (inset * rgb).map(contrast))
        .max(Vec3::ZERO)
        .powf(2.2)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tone_curves_preserve_neutral_grays_and_bound_highlights() {
        for curve in [
            ToneMapping::Neutral,
            ToneMapping::None,
            ToneMapping::Reinhard,
            ToneMapping::Aces,
            ToneMapping::AgX,
            ToneMapping::Filmic,
        ] {
            let mut previous = 0.;
            for value in [0., 0.01, 0.18, 1., 10., 100., 65504.] {
                let c = display(Vec3::splat(value), Some(curve));
                assert!(c.is_finite() && c.min_element() >= 0. && c.max_element() <= 1.);
                assert!(
                    c.max_element() - c.min_element() < 0.001,
                    "{curve:?} {value} {c}"
                );
                assert!(c.x >= previous - 1e-4, "{curve:?} {value} {c}");
                previous = c.x;
            }
        }
    }
}
