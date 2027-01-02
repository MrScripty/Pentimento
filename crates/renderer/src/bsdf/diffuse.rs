//! MaterialX diffuse closures, in parts of the light that an even reflection of white returns.
use super::{PI, Vec3};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Rough {
    /// Oren and Nayar 1994 with single scattering.
    Oren,
    /// Burley 2012.
    Burley,
    /// Energy preserving Oren–Nayar: Portsmouth, Kutz and Hill 2024.
    Even,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Diffuse {
    pub(crate) model: Rough,
    pub(crate) roughness: f32,
    pub(crate) standalone: bool,
}

impl Diffuse {
    pub(super) fn response(self, color: Vec3, nv: f32, nl: f32, vl: f32) -> Vec3 {
        let r = self.roughness;
        match self.model {
            Rough::Burley => {
                // The squared half-angle cosine is (1+v.l)/2.
                let edge = r * (1. + vl) - 0.5;
                let factor = |cosine: f32| 1. + edge * (1. - cosine).powi(5);
                color * (factor(nv) * factor(nl))
            }
            Rough::Oren => {
                // The projected dot product is cos(phi_i - phi_o) * sin(theta_i) * sin(theta_o).
                let variance = r * r;
                let base = 1. - 0.5 * variance / (variance + 0.33);
                let retro = 0.45 * variance / (variance + 0.09);
                color * (base + retro * (vl - nv * nl).max(0.) / nv.max(nl).max(f32::EPSILON))
            }
            Rough::Even => {
                let scale = 1. / (1. + (0.5 - 2. / (3. * PI)) * r);
                let mut retro = vl - nv * nl;
                if retro > 0. {
                    retro /= nv.max(nl);
                }
                // What one bounce returns, from a direction and on average.
                let once = |cosine: f32| {
                    let c = cosine.clamp(1e-4, 1.);
                    let s = (1. - c * c).sqrt();
                    let g = s * (c.acos() - s * c) + 2. / 3. * (s / c * (1. - s * s * s) - s);
                    scale * (1. + r * g / PI)
                };
                let mean = scale * (1. + (2. / 3. - 28. / (15. * PI)) * r);
                let again = color * color * mean / (Vec3::ONE - color * (1. - mean).max(0.));
                let missing = |x: f32| (1. - x).max(f32::EPSILON);
                color * (scale * (1. + r * retro))
                    + again * (missing(once(nv)) * missing(once(nl)) / missing(mean))
            }
        }
    }
}
