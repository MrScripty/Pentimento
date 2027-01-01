//! Single passes as pictures for the screen.
use super::*;

/// What a picture is made of, for looking at it apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Pass {
    /// Color of surfaces without light.
    Albedo,
    /// Directions as colors: from -1 to 1 along X, Y and Z becomes red, green and blue
    /// from none to full.
    Normal,
    /// Near is bright and far is dark, between the nearest and farthest surface.
    Depth,
    /// Light that arrives after the first surface, with the display curve.
    Direct,
    /// Light that went on to further surfaces, with the display curve.
    Indirect,
    /// Expected error of the picture relative to its brightness. White is a tenth or more.
    Noise,
}

/// An error of this share of the brightness is white.
const NOISY: f32 = 0.1;

impl Pass {
    pub const ALL: [Self; 6] = [
        Self::Albedo,
        Self::Normal,
        Self::Depth,
        Self::Direct,
        Self::Indirect,
        Self::Noise,
    ];
}

/// Colors are in the space of `matrix`, and light gets the exposure and curve of the film.
pub(super) fn rgba8(
    film: &Film,
    passes: impl IndexedParallelIterator<Item = Option<Passes>> + Clone,
    matrix: Option<Mat3>,
    pass: Pass,
) -> Vec<u8> {
    let exposure = film.settings.exposure;
    let colors = |v: Vec3| matrix.map_or(v, |m| m * v);
    let none = || (f32::INFINITY, 0_f32);
    let (near, far) = if pass == Pass::Depth {
        passes
            .clone()
            .flatten()
            .filter(|p| p.coverage > 0.)
            .map(|p| (p.distance, p.distance))
            .reduce(none, |a, b| (a.0.min(b.0), a.1.max(b.1)))
    } else {
        none()
    };
    let depth = |p: &Passes| match far > near {
        true => 1. - 0.95 * (p.distance - near) / (far - near),
        false => 1.,
    };
    let mut bytes = vec![0; 4 * film.pixels.len()];
    bytes
        .par_chunks_exact_mut(4)
        .zip(passes)
        .for_each(|(pixel, passes)| {
            let Some(p) = passes else { return };
            let light = |v: Vec3| tone::display(colors(v) * exposure, film.tone);
            let shown = match pass {
                Pass::Albedo => colors(p.albedo).clamp(Vec3::ZERO, Vec3::ONE) * p.coverage,
                // These are numbers and not light, so the curve of the screen is undone.
                Pass::Normal => ((p.normal + 1.) * 0.5 * p.coverage).map(color::srgb_to_linear),
                Pass::Depth => Vec3::splat(color::srgb_to_linear(depth(&p) * p.coverage)),
                Pass::Direct => light(p.first),
                Pass::Indirect => light(p.indirect),
                Pass::Noise => {
                    // Like the filter: the variance of the noisiest channel while tracing,
                    // which is the same number before and after the output transform.
                    let mean = colors(p.first + p.indirect).max_element().max(1e-6);
                    let error = (p.guide_variance / p.samples.max(1) as f32).sqrt();
                    let share = (error / mean / NOISY).min(1.);
                    Vec3::splat(color::srgb_to_linear(share))
                }
            };
            let shown = shown.to_array().map(painting::srgb::linear_to_srgb);
            pixel[..3].copy_from_slice(&shown);
            pixel[3] = 255;
        });
    bytes
}
