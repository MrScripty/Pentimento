//! Scene-linear RGB and EXR color metadata. The primaries, conversion via
//! XYZ D65 and Bradford adaptation are adapted from Crispen's gamut.rs at
//! 7d8006c1642920f03ce0387cf669a84aecce99d5, copyright (c) 2026 Puma.
//! See CRISPEN-LICENSE for the MIT terms.
#![forbid(unsafe_code)]

mod display;
pub use display::DisplayLut;
mod input;
mod profiles;
pub use input::{
    ProfiledImage, SourceSpace, assigned_acescg, exr_to_acescg, has_profile, into_acescg,
    profiled_acescg,
};

use exr::{math::Vec2, meta::attribute::Chromaticities};
use glam::{DMat3, DVec3, Mat3, Vec3};
use serde::{Deserialize, Serialize};
use std::{fmt, str::FromStr, sync::LazyLock};

/// Linear primaries for path integration and scene-referred output.
/// These transforms do not tone map or apply a display transfer function.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum ColorSpace {
    /// Linear sRGB primaries with D65 white.
    #[default]
    #[serde(rename = "rec709")]
    Rec709,
    /// ACEScg, AP1 primaries with ACES white.
    #[serde(rename = "acescg")]
    AcesCg,
    /// ACES2065-1, AP0 primaries with ACES white.
    #[serde(rename = "aces2065-1")]
    Aces2065_1,
}

impl ColorSpace {
    const ALL: [Self; 3] = [Self::Rec709, Self::AcesCg, Self::Aces2065_1];

    fn primaries(self) -> [[f64; 2]; 4] {
        const D65: [f64; 2] = [0.3127, 0.3290];
        const D60: [f64; 2] = [0.32168, 0.33767];
        match self {
            Self::Rec709 => [[0.64, 0.33], [0.30, 0.60], [0.15, 0.06], D65],
            Self::AcesCg => [[0.713, 0.293], [0.165, 0.830], [0.128, 0.044], D60],
            Self::Aces2065_1 => [[0.7347, 0.2653], [0., 1.], [0.0001, -0.0770], D60],
        }
    }

    /// CIE xy locations for an EXR chromaticities attribute.
    pub fn chromaticities(self) -> Chromaticities {
        let [red, green, blue, white] = self.primaries().map(|[x, y]| Vec2(x as f32, y as f32));
        Chromaticities {
            red,
            green,
            blue,
            white,
        }
    }

    /// Convert linear Rec.709 inputs into this working space.
    #[allow(clippy::wrong_self_convention)]
    pub fn from_rec709(self) -> Mat3 {
        Self::Rec709.transform_to(self)
    }

    /// Convert scene-linear RGB between gamuts, adapting the white point.
    /// Out-of-gamut and high dynamic range values remain unclipped.
    pub fn transform_to(self, dst: Self) -> Mat3 {
        static TRANSFORMS: LazyLock<[[Mat3; 3]; 3]> = LazyLock::new(|| {
            let xyz = ColorSpace::ALL.map(ColorSpace::to_xyz_d65);
            xyz.map(|src| xyz.map(|dst| (dst.inverse() * src).as_mat3()))
        });
        if self == dst {
            Mat3::IDENTITY
        } else {
            TRANSFORMS[self as usize][dst as usize]
        }
    }

    fn to_xyz_d65(self) -> DMat3 {
        xyz_d65(self.primaries()).expect("valid built-in primaries")
    }
}

// Use the same Bradford adaptation for named spaces and imported xy data.
// EXR allows imaginary primaries (including AP0's negative blue y).
fn xyz_d65([red, green, blue, white]: [[f64; 2]; 4]) -> Result<DMat3, String> {
    if ![red, green, blue, white]
        .into_iter()
        .flatten()
        .all(f64::is_finite)
        || white[1] <= 0.
        || white[0] <= 0.
        || white[0] + white[1] >= 1.
    {
        return Err("Invalid RGB chromaticities or white point".into());
    }
    let xyz = |[x, y]: [f64; 2]| DVec3::new(x, y, 1. - x - y);
    let primaries = DMat3::from_cols(xyz(red), xyz(green), xyz(blue));
    if primaries.determinant().abs() < 1e-12 {
        return Err("Degenerate RGB primaries".into());
    }
    let src = xyz(white) / white[1];
    let native = primaries * DMat3::from_diagonal(primaries.inverse() * src);
    let d65 = ColorSpace::Rec709.primaries()[3];
    let dst = xyz(d65) / d65[1];
    let bradford = DMat3::from_cols(
        DVec3::new(0.8951, -0.7502, 0.0389),
        DVec3::new(0.2664, 1.7135, -0.0685),
        DVec3::new(-0.1614, 0.0367, 1.0296),
    );
    let scale = DMat3::from_diagonal((bradford * dst) / (bradford * src));
    let result = if white == d65 {
        native
    } else {
        bradford.inverse() * scale * bradford * native
    };
    if !result.is_finite() || result.determinant().abs() < 1e-12 {
        return Err("Invalid RGB color transform".into());
    }
    Ok(result)
}

impl fmt::Display for ColorSpace {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Rec709 => "rec709",
            Self::AcesCg => "acescg",
            Self::Aces2065_1 => "aces2065-1",
        })
    }
}

impl FromStr for ColorSpace {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "rec709" => Ok(Self::Rec709),
            "acescg" => Ok(Self::AcesCg),
            "aces2065-1" => Ok(Self::Aces2065_1),
            _ => Err("expected rec709, acescg or aces2065-1".into()),
        }
    }
}

/// Convert associated linear EXR pixels to straight alpha for texturing.
/// Preserve RGB at zero alpha, where it represents additive light. Leave
/// alpha itself unchanged, including fractional and out-of-range samples.
pub fn unassociate(pixels: &mut image::Rgba32FImage) {
    for pixel in pixels.pixels_mut() {
        let rgb = unassociate_rgb(Vec3::from_slice(&pixel.0), pixel.0[3]);
        pixel.0[..3].copy_from_slice(&rgb.to_array());
    }
}

/// Straight RGB for an individual associated EXR texel. At zero alpha
/// the stored RGB represents emission and remains unchanged.
pub fn unassociate_rgb(rgb: Vec3, alpha: f32) -> Vec3 {
    if alpha == 0. || alpha == 1. {
        rgb
    } else {
        (rgb / alpha).clamp(Vec3::splat(f32::MIN), Vec3::splat(f32::MAX))
    }
}

/// Decode an sRGB component before linear filtering and gamut conversion.
pub fn srgb_to_linear(value: f32) -> f32 {
    if value <= 0.04045 {
        value / 12.92
    } else {
        ((value + 0.055) / 1.055).powf(2.4)
    }
}

/// Linear colour of a glowing body, no part of which is brighter than one. This is
/// the usual fit to the colours of black bodies on a screen.
/// Kelvin is clamped to the authored range of 1000 to 20000 K.
pub fn temperature_rec709(kelvin: f32) -> Vec3 {
    let kelvin = kelvin.clamp(1000., 20_000.);
    let t = kelvin / 100.0;
    let red = match t <= 66.0 {
        true => 255.0,
        false => 329.698_73 * (t - 60.0).powf(-0.133_204_76),
    };
    let green = match t <= 66.0 {
        true => 99.470_8 * t.ln() - 161.119_57,
        false => 288.122_17 * (t - 60.0).powf(-0.075_514_85),
    };
    let blue = match t {
        t if t >= 66.0 => 255.0,
        t if t <= 19.0 => 0.0,
        t => 138.517_73 * (t - 10.0).ln() - 305.044_8,
    };
    let part = |v: f32| (v / 255.0).clamp(0.0, 1.0);
    Vec3::new(part(red), part(green), part(blue)).map(srgb_to_linear)
}

#[cfg(test)]
mod tests {
    use super::{ColorSpace::*, *};

    #[test]
    fn transforms_match_reference_primaries() {
        let red = AcesCg.from_rec709() * Vec3::X;
        assert!(red.abs_diff_eq(Vec3::new(0.6130974, 0.0701937, 0.0206156), 2e-6));
        let ap1_to_ap0 = Mat3::from_cols(
            Vec3::new(0.6954522, 0.0447946, -0.0055259),
            Vec3::new(0.1406787, 0.8596711, 0.0040252),
            Vec3::new(0.1638691, 0.0955343, 1.0015007),
        );
        assert!(
            AcesCg
                .transform_to(Aces2065_1)
                .abs_diff_eq(ap1_to_ap0, 2e-6)
        );
        assert_eq!(Aces2065_1.chromaticities().blue, Vec2(0.0001, -0.077));
        assert_eq!(AcesCg.chromaticities().white, Vec2(0.32168, 0.33767));
        assert_eq!(Rec709.chromaticities().white, Vec2(0.3127, 0.329));
    }

    #[test]
    fn transforms_preserve_neutrals_and_hdr_round_trips() {
        let hdr = Vec3::new(-0.25, 16., 0.025);
        for src in ColorSpace::ALL {
            assert_eq!(src.transform_to(src), Mat3::IDENTITY);
            for dst in ColorSpace::ALL {
                let forward = src.transform_to(dst);
                assert!((forward * Vec3::ONE).abs_diff_eq(Vec3::ONE, 2e-6));
                assert!((dst.transform_to(src) * (forward * hdr)).abs_diff_eq(hdr, 5e-6));
            }
        }
    }

    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn cli_and_json_use_the_same_space_names() {
        for (space, name) in ColorSpace::ALL
            .into_iter()
            .zip(["rec709", "acescg", "aces2065-1"])
        {
            assert_eq!(name.parse::<ColorSpace>(), Ok(space));
            assert_eq!(space.to_string(), name);
            let json = serde_json::to_string(&space).unwrap();
            assert_eq!(json, format!("\"{name}\""));
            assert_eq!(serde_json::from_str::<ColorSpace>(&json).unwrap(), space);
        }
        assert!("srgb".parse::<ColorSpace>().is_err());
    }
}

#[cfg(test)]
mod input_tests;
