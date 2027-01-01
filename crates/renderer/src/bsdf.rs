//! Surface scattering shared by analytic lights and path continuation.
//! All directions point away from the intersection. A continuation samples
//! one term of the BSDF, so its weight uses that term's own density.
use super::{Hit, PI, Random, TAU, Vec2, Vec3};
mod diffuse;
pub(crate) use diffuse::Diffuse;
mod glass;
pub(super) use glass::{Glass, NESTING};
mod lobes;
#[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
pub(crate) use lobes::{energy_tables, gpu_ggx_energy};

const COAT_F0: Vec3 = Vec3::splat(0.04);
const SHARP_LIMIT: f32 = 0.2;
const POINT_WIDTH: f32 = 0.089;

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
    fn visible_normal(&self, normal: Vec3, view: Vec3, nv: f32, u: Vec2) -> Vec3 {
        let tangent = (view - normal * nv) * self.alpha;
        let length = (tangent.length_squared() + nv * nv).sqrt();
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
    fn diffuse_only(&self) -> bool {
        self.diffuse_bsdf.is_some_and(|d| d.standalone)
    }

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

    /// Approximate the light between facets as diffuse, using the missing
    /// energy at both ends. A transmitted leaf shares the same energy budget.
    pub(super) fn body_brdf(&self, view: Vec3, incoming: Vec3) -> Vec3 {
        self.matte(view, incoming, false) * (1. - self.sheet.0)
    }

    pub(super) fn sheet_brdf(&self, view: Vec3, incoming: Vec3) -> Vec3 {
        self.matte(view, incoming, true) * self.sheet.0
    }

    fn matte(&self, view: Vec3, incoming: Vec3, sheet: bool) -> Vec3 {
        let nv = self.normal.dot(view);
        let nl = self.normal.dot(incoming);
        let opaque = (1. - self.glass) * (1. - self.metallic);
        if nv <= 0. || (!sheet && nl <= 0.) || opaque == 0. {
            return Vec3::ZERO;
        }
        let color = self.matte_color(nv, nl.abs(), view.dot(incoming), sheet);
        if self.diffuse_only() {
            return color / PI;
        }
        self.matte_energy(self.budget(nv), self.budget(nl.abs())) * color * (opaque / PI)
    }

    fn matte_color(&self, nv: f32, nl: f32, vl: f32, sheet: bool) -> Vec3 {
        if sheet {
            return self.sheet.1;
        }
        // Even light returns `sheen * (1 - nv)²` of the fiber color, as in the
        // viewport: the cosine-weighted mean of (1 - nl)² is one sixth. The
        // limit keeps bright cloth from returning more light than arrives.
        let amount = 6. * (1. - nv).powi(2) * (1. - nl).powi(2);
        let fibers = (self.color.sqrt() * self.sheen).min((Vec3::ONE - self.color).max(Vec3::ZERO));
        let color = self.color + fibers * amount;
        self.diffuse_bsdf
            .map_or(color, |d| color * d.response(nv, nl, vl))
    }

    /// What a sample of surrounding light finds at the point that is seen, with its
    /// diffuse part. If the path goes on, light that spreads below the surface is
    /// left to the path, which continues from where that light entered.
    pub(super) fn light_response(
        &self,
        view: Vec3,
        incoming: Vec3,
        continues: bool,
    ) -> (Vec3, Vec3) {
        let share = self.below.as_ref().filter(|_| continues);
        let body = self.body_brdf(view, incoming) * (1. - share.map_or(0., |b| b.share));
        (body + self.shine(view, incoming), body)
    }

    /// Reflection per steradian. The lamp integrator applies the cosine.
    #[cfg(test)]
    pub(super) fn brdf(&self, view: Vec3, incoming: Vec3) -> Vec3 {
        self.body_brdf(view, incoming) + self.shine(view, incoming)
    }

    /// Match the viewport's minimum highlight width for zero-area lamps.
    pub(super) fn point_brdf(&self, view: Vec3, incoming: Vec3) -> Vec3 {
        self.body_brdf(view, incoming) + self.glossy(view, incoming, POINT_WIDTH)
    }

    pub(super) fn shine(&self, view: Vec3, incoming: Vec3) -> Vec3 {
        self.glossy(view, incoming, 0.)
    }

    fn glossy(&self, view: Vec3, incoming: Vec3, minimum: f32) -> Vec3 {
        let nv = self.normal.dot(view);
        let nl = self.normal.dot(incoming);
        if self.diffuse_only() || nv <= 0. || nl <= 0. {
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
        let highlight =
            |width: f32| Ggx::new(width.max(minimum)).reflection(self.normal, half, nv, nl);
        let (v, l) = (self.budget(nv), self.budget(nl));
        let mut out = specular * (highlight(self.roughness) * v.pass * l.pass);
        if self.metallic > 0. {
            out += self.metal_energy(v, l) * (self.metallic / PI);
        }
        if self.coat > 0. {
            out += self.coat * fresnel(COAT_F0, vh) * highlight(self.coat_roughness);
        }
        out
    }

    /// Sample just the two visible-normal distributions for an extended lamp.
    /// The ordinary lamp sample covers the diffuse multiple-scattering tail.
    pub(super) fn glance(&self, view: Vec3, random: &mut Random) -> Option<Vec3> {
        let nv = self.normal.dot(view);
        if self.diffuse_only() || nv <= 0. {
            return None;
        }
        let width = if random.next() < self.budget(nv).coat_share(self) {
            self.coat_roughness
        } else {
            self.roughness
        };
        let half = Ggx::new(width).visible_normal(self.normal, view, nv, random.pair());
        let dir = (-view).reflect(half);
        (dir.dot(self.normal) > 0.).then_some(dir)
    }

    pub(super) fn glance_density(&self, view: Vec3, incoming: Vec3) -> f32 {
        let nv = self.normal.dot(view);
        if self.diffuse_only() || nv <= 0. || self.normal.dot(incoming) <= 0. {
            return 0.;
        }
        let Some(half) = (view + incoming).try_normalize() else {
            return 0.;
        };
        let coat = self.budget(nv).coat_share(self);
        (1. - coat) * Ggx::new(self.roughness).density(self.normal, half, nv)
            + coat * Ggx::new(self.coat_roughness).density(self.normal, half, nv)
    }

    /// Marginal probability density of the reflection events in scatter_event.
    /// Refracted rays and transmission through leaves are on the other side.
    pub(super) fn reflection_pdf(&self, view: Vec3, incoming: Vec3) -> f32 {
        let nv = self.normal.dot(view);
        let nl = self.normal.dot(incoming);
        if nv <= 0. || nl <= 0. {
            return 0.;
        }
        if self.diffuse_only() {
            return nl / PI;
        }
        let Some(half) = (view + incoming).try_normalize() else {
            return 0.;
        };
        let v = self.budget(nv);
        let opaque = (1. - self.metallic) * (1. - self.glass);
        let diffuse = opaque * (1. - v.specular(false)) * (1. - self.sheet.0)
            + self.metallic * (1. - v.specular(true));
        let mut glossy = self.metallic * v.specular(true) + opaque * v.specular(false);
        if self.glass > 0. {
            let vh = view.dot(half).clamp(0., 1.);
            let reflect = self.glass_reflection(vh).element_sum() / 3.;
            glossy += (1. - self.metallic) * self.glass * reflect;
        }
        let base =
            diffuse * nl / PI + glossy * Ggx::new(self.roughness).density(self.normal, half, nv);
        v.pass * base + (1. - v.pass) * Ggx::new(self.coat_roughness).density(self.normal, half, nv)
    }

    #[cfg(test)]
    pub(super) fn scatter(&self, view: Vec3, random: &mut Random) -> Option<(Vec3, Vec3)> {
        self.scatter_event(view, random).map(|(d, w, _, _)| (d, w))
    }

    /// Direction, BSDF times cosine divided by density, sharp interaction,
    /// and whether a diffuse bounce can move to a subsurface entry point.
    pub(super) fn scatter_event(
        &self,
        view: Vec3,
        random: &mut Random,
    ) -> Option<(Vec3, Vec3, bool, bool)> {
        let nv = self.normal.dot(view);
        if nv <= 0. {
            return None;
        }
        if self.diffuse_only() {
            let dir = random.cosine_hemisphere(self.normal);
            let weight = self.matte_color(nv, self.normal.dot(dir), view.dot(dir), false);
            return Some((dir, weight, false, true));
        }
        let v = self.budget(nv);
        let coat = 1. - v.pass;
        if random.next() < coat {
            let lobe = Ggx::new(self.coat_roughness);
            let half = lobe.visible_normal(self.normal, view, nv, random.pair());
            let dir = (-view).reflect(half);
            let nl = self.normal.dot(dir);
            if nl <= 0. {
                return None;
            }
            let weight = self.coat * fresnel(COAT_F0, view.dot(half)) / coat;
            return Some((
                dir,
                weight * lobe.visibility(nv, nl),
                lobe.alpha < SHARP_LIMIT,
                false,
            ));
        }

        let metal = random.next() < self.metallic;
        let glass = !metal && random.next() < self.glass;
        if glass && self.ior == 1. && self.dielectric_f0 == Vec3::ZERO {
            return Some((-view, self.tint(), true, false));
        }
        let specular = if glass { 1. } else { v.specular(metal) };
        if !glass && random.next() >= specular {
            let sheet = !metal && self.sheet.0 > 0. && random.next() < self.sheet.0;
            let dir = random.cosine_hemisphere(if sheet { -self.normal } else { self.normal });
            let nl = self.normal.dot(dir).abs();
            let l = self.budget(nl);
            let weight = if metal {
                self.metal_energy(v, l)
            } else {
                self.matte_energy(v, l) * self.matte_color(nv, nl, view.dot(dir), sheet)
            };
            return Some((
                dir,
                weight / (v.pass * (1. - specular)),
                false,
                !metal && !sheet,
            ));
        }

        let lobe = Ggx::new(self.roughness);
        let half = lobe.visible_normal(self.normal, view, nv, random.pair());
        let vh = view.dot(half).clamp(0., 1.);
        let weight = if glass {
            let reflection = self.glass_reflection(vh);
            let probability = reflection.element_sum() / 3.;
            if random.next() >= probability {
                let eta = self.eta();
                let dir = (-view).refract(half, eta).try_normalize()?;
                if self.normal.dot(dir) >= 0. {
                    return None;
                }
                // As in the project tracer, unresolved refraction between
                // facets continues through the glass. Radiance changes by η².
                let weight =
                    self.tint() * eta.powi(2) * (Vec3::ONE - reflection) / (1. - probability);
                return Some((dir, weight, true, false));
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
        Some((
            dir,
            weight * self.budget(nl).pass * lobe.visibility(nv, nl),
            lobe.alpha < SHARP_LIMIT,
            false,
        ))
    }
}

#[cfg(test)]
mod tests;
