//! MaterialX diffuse closures. The factor multiplies a Lambertian BRDF
//! and also its cosine-sampled throughput.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Diffuse {
    pub(crate) burley: bool,
    pub(crate) roughness: f32,
    pub(crate) standalone: bool,
}

impl Diffuse {
    pub(super) fn response(self, nv: f32, nl: f32, vl: f32) -> f32 {
        if self.burley {
            // Burley (2012). The squared half-angle cosine is (1+v.l)/2.
            let edge = self.roughness * (1. + vl) - 0.5;
            let factor = |cosine: f32| 1. + edge * (1. - cosine).powi(5);
            factor(nv) * factor(nl)
        } else {
            // Oren–Nayar, single scattering. Projected dot product is
            // cos(phi_i - phi_o) * sin(theta_i) * sin(theta_o).
            let variance = self.roughness * self.roughness;
            let base = 1. - 0.5 * variance / (variance + 0.33);
            let retro = 0.45 * variance / (variance + 0.09);
            base + retro * (vl - nv * nl).max(0.) / nv.max(nl).max(f32::EPSILON)
        }
    }
}
