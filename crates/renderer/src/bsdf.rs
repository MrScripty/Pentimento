//! Surface scattering shared by analytic lights and path continuation.
//! All directions point away from the intersection. A continuation samples
//! one term of the BSDF, so its weight uses that term's own density.
use super::{Hit, PI, Random, TAU, Vec3};

const COAT_F0: Vec3 = Vec3::splat(0.04);

fn fresnel(f0: Vec3, cosine: f32) -> Vec3 {
    f0.lerp(Vec3::ONE, (1. - cosine.clamp(0., 1.)).powi(5))
}

struct Ggx {
    alpha: f32,
}

impl Ggx {
    fn new(roughness: f32) -> Self {
        // A finite minimum width lets point lights illuminate a polished surface.
        Self {
            alpha: roughness.powi(2).clamp(0.001, 1.),
        }
    }

    fn smith_root(&self, cosine: f32) -> f32 {
        let square = cosine * cosine;
        (square + self.alpha.powi(2) * (1. - square)).sqrt()
    }

    fn distribution(&self, normal: Vec3, half: Vec3) -> f32 {
        // The cross product preserves precision near a sharp highlight.
        let spread = normal.cross(half).length_squared() + (self.alpha * normal.dot(half)).powi(2);
        (self.alpha / spread).powi(2) / PI
    }

    // D G₂ / (4 cos_v cos_l), using height-correlated Smith masking.
    fn reflection(&self, normal: Vec3, half: Vec3, nv: f32, nl: f32) -> f32 {
        self.distribution(normal, half)
            / (2. * (nl * self.smith_root(nv) + nv * self.smith_root(nl)))
    }

    // Visible-normal density times the reflection Jacobian 1 / (4 |v.h|).
    fn density(&self, normal: Vec3, half: Vec3, nv: f32) -> f32 {
        self.distribution(normal, half) / (2. * (nv + self.smith_root(nv)))
    }

    // Dupuy & Benyoub (2023), Sampling Visible GGX Normals with Spherical Caps.
    // Stretch the view towards the normal, sample the visible spherical cap
    // in that frame, then transform its half vector back to world space.
    fn visible_normal(&self, normal: Vec3, view: Vec3, nv: f32, random: &mut Random) -> Vec3 {
        let tangent = (view - normal * nv) * self.alpha;
        let length = (tangent.length_squared() + nv * nv).sqrt();
        let u = random.pair();
        let z = 1. - u.x * (1. + nv / length);
        let radius = (1. - z * z).max(0.).sqrt();
        let (x, y) = normal.any_orthonormal_pair();
        let (s, c) = (TAU * u.y).sin_cos();
        let lateral = tangent / length + radius * (x * c + y * s);
        (normal * (nv / length + z) + self.alpha * lateral).normalize_or_zero()
    }

    // The visible-normal density contains D G₁(v) |v.h| / cos_v.
    // After the reflection or refraction Jacobian cancels, both events
    // have the same residual visibility G₂(v,l) / G₁(v).
    fn visibility(&self, nv: f32, nl: f32) -> f32 {
        let root = self.smith_root(nv);
        nl * (nv + root) / (nl * root + nv * self.smith_root(nl))
    }
}

impl Hit {
    fn eta(&self) -> f32 {
        if self.entering {
            self.ior.recip()
        } else {
            self.ior
        }
    }

    // Tint on entry only, matching the shadow transmission convention.
    fn tint(&self) -> Vec3 {
        if self.entering {
            self.transmission_color
        } else {
            Vec3::ONE
        }
    }

    // Snell's law gives the critical angle, including for rough facets.
    // Map unpolarized dielectric Fresnel at normal incidence to the authored F0.
    fn glass_reflection(&self, cosine: f32) -> Vec3 {
        let eta = self.eta();
        if eta == 1. {
            return self.dielectric_f0;
        }
        let contrast = |a: f32, b: f32| ((a - b) / (a + b)).powi(2);
        let reference = contrast(eta, 1.);
        // At extreme IORs even the normal incidence contrast rounds to one.
        if reference == 1. {
            return Vec3::ONE;
        }
        let cos2 = 1. - eta.powi(2) * (1. - cosine * cosine);
        if cos2 <= 0. {
            return Vec3::ONE;
        }
        let transmitted = cos2.sqrt();
        let polarized = contrast(eta * cosine, transmitted) + contrast(cosine, eta * transmitted);
        let edge = ((polarized * 0.5 - reference) / (1. - reference)).clamp(0., 1.);
        self.dielectric_f0.lerp(Vec3::ONE, edge)
    }

    fn coat_pass(&self, cosine: f32) -> f32 {
        1. - self.coat * fresnel(COAT_F0, cosine).x
    }

    fn specular_probability(&self, nv: f32) -> f32 {
        // Retain support for grazing reflections even on a dark material.
        fresnel(self.dielectric_f0, nv)
            .max_element()
            .clamp(0.05, 0.95)
    }

    fn diffuse(&self, nv: f32, nl: f32, vh: f32) -> Vec3 {
        // Tint the grazing retroreflection without adding another energy source.
        let fibers = self.sheen * (1. - vh).powi(5);
        self.color.lerp(self.color.sqrt(), fibers)
            * (Vec3::ONE - fresnel(self.dielectric_f0, nv))
            * (Vec3::ONE - fresnel(self.dielectric_f0, nl))
    }

    /// Reflection per steradian. The lamp integrator applies the cosine.
    pub(super) fn brdf(&self, view: Vec3, incoming: Vec3) -> Vec3 {
        let nv = self.normal.dot(view);
        let nl = self.normal.dot(incoming);
        if nv <= 0. || nl <= 0. {
            return Vec3::ZERO;
        }
        let Some(half) = (view + incoming).try_normalize() else {
            return Vec3::ZERO;
        };
        let vh = view.dot(half).clamp(0., 1.);
        let mut dielectric = fresnel(self.dielectric_f0, vh);
        if self.glass > 0. {
            dielectric = dielectric.lerp(self.glass_reflection(vh), self.glass);
        }
        let specular = dielectric.lerp(fresnel(self.color, vh), self.metallic);
        let glossy = Ggx::new(self.roughness).reflection(self.normal, half, nv, nl);
        let matte = (1. - self.metallic) * (1. - self.glass) / PI;
        let base = specular * glossy + self.diffuse(nv, nl, vh) * matte;
        if self.coat == 0. {
            return base;
        }
        let varnish = Ggx::new(self.coat_roughness).reflection(self.normal, half, nv, nl);
        base * self.coat_pass(nv) * self.coat_pass(nl) + self.coat * fresnel(COAT_F0, vh) * varnish
    }

    /// Marginal probability density per steradian of sampling this reflection
    /// by any lobe. Mesh lights do not directly sample refractive paths.
    pub(super) fn reflection_pdf(&self, view: Vec3, incoming: Vec3) -> f32 {
        let nv = self.normal.dot(view);
        let nl = self.normal.dot(incoming);
        if nv <= 0. || nl <= 0. {
            return 0.;
        }
        let Some(half) = (view + incoming).try_normalize() else {
            return 0.;
        };
        let specular = self.specular_probability(nv);
        let opaque = (1. - self.metallic) * (1. - self.glass);
        let mut glossy = self.metallic + opaque * specular;
        if self.glass > 0. {
            let vh = view.dot(half).clamp(0., 1.);
            let reflect = self.glass_reflection(vh).element_sum() / 3.;
            glossy += (1. - self.metallic) * self.glass * reflect;
        }
        let base = opaque * (1. - specular) * nl / PI
            + glossy * Ggx::new(self.roughness).density(self.normal, half, nv);
        let pass = self.coat_pass(nv);
        pass * base + (1. - pass) * Ggx::new(self.coat_roughness).density(self.normal, half, nv)
    }

    /// Sample the next direction and its BSDF times cosine divided by density.
    /// A facet directing light into the wrong hemisphere contributes zero.
    pub(super) fn scatter(&self, view: Vec3, random: &mut Random) -> Option<(Vec3, Vec3)> {
        let nv = self.normal.dot(view);
        if nv <= 0. {
            return None;
        }
        // Sample the outer interface with its Fresnel probability. Going
        // through it cancels the view-side attenuation of all base lobes.
        let coat = 1. - self.coat_pass(nv);
        if random.next() < coat {
            let lobe = Ggx::new(self.coat_roughness);
            let half = lobe.visible_normal(self.normal, view, nv, random);
            let dir = (-view).reflect(half);
            let nl = self.normal.dot(dir);
            if nl <= 0. {
                return None;
            }
            let weight = self.coat * fresnel(COAT_F0, view.dot(half)) / coat;
            return Some((dir, weight * lobe.visibility(nv, nl)));
        }

        // Metal and glass are material mixing weights. Choosing them in
        // proportion to those weights cancels their factors in the estimator.
        let metal = random.next() < self.metallic;
        let glass = !metal && random.next() < self.glass;
        // An index-matched interface has no visible facets. Applying a
        // masking term to its straight-through path would darken it.
        if glass && self.ior == 1. && self.dielectric_f0 == Vec3::ZERO {
            return Some((-view, self.tint() * self.coat_pass(nv)));
        }
        let mut specular = 1.;
        if !metal && !glass {
            specular = self.specular_probability(nv);
            if random.next() >= specular {
                let dir = random.cosine_hemisphere(self.normal);
                let nl = self.normal.dot(dir);
                let vh = view.dot((view + dir).normalize_or_zero()).clamp(0., 1.);
                let weight = self.diffuse(nv, nl, vh) / (1. - specular);
                return Some((dir, weight * self.coat_pass(nl)));
            }
        }

        let lobe = Ggx::new(self.roughness);
        let half = lobe.visible_normal(self.normal, view, nv, random);
        let vh = view.dot(half).clamp(0., 1.);
        let weight = if glass {
            let reflection = self.glass_reflection(vh);
            let probability = reflection.element_sum() / 3.;
            if random.next() >= probability {
                // Radiance changes by eta² on crossing an interface.
                let eta = self.eta();
                let dir = (-view).refract(half, eta).try_normalize()?;
                let nl = -self.normal.dot(dir);
                if nl <= 0. {
                    return None;
                }
                let weight =
                    self.tint() * eta.powi(2) * (Vec3::ONE - reflection) / (1. - probability);
                return Some((dir, weight * self.coat_pass(nl) * lobe.visibility(nv, nl)));
            }
            reflection / probability
        } else {
            let f0 = if metal {
                self.color
            } else {
                self.dielectric_f0
            };
            fresnel(f0, vh) / specular
        };
        let dir = (-view).reflect(half);
        let nl = self.normal.dot(dir);
        if nl <= 0. {
            return None;
        }
        Some((dir, weight * self.coat_pass(nl) * lobe.visibility(nv, nl)))
    }
}

#[cfg(test)]
mod tests;
