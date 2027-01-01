//! Fine fibers on top of a surface, as on velvet or dusty fruit.
//!
//! MaterialX has two models. "Production Friendly Microfacet Sheen BRDF" by Conty and Kulla
//! (2017) with the fitted share of light from the MaterialX library, and "Practical
//! Multiple-Scattering Sheen Using Linearly Transformed Cosines" by Zeltner, Burley and
//! Chiang (2022). Light that the fibers leave reaches what is below. As in MaterialX only the
//! direction of view decides how much.
use super::*;

#[derive(Clone, Copy, Debug)]
pub(crate) struct Fuzz {
    pub(crate) amount: f32,
    pub(crate) color: Vec3,
    pub(crate) roughness: f32,
    pub(crate) zeltner: bool,
}

fn square(x: f32) -> f32 {
    x * x
}

fn width(roughness: f32, zeltner: bool) -> f32 {
    // The fits begin here.
    roughness.clamp(if zeltner { 0.01 } else { 0.005 }, 1.)
}

/// The share of even light that white fibers return at this cosine.
pub(crate) fn fiber_share(cosine: f32, roughness: f32, zeltner: bool) -> f32 {
    let (x, y) = (cosine.clamp(1e-4, 1.), width(roughness, zeltner));
    let share = if zeltner {
        let s = y * (0.0206607 + 1.58491 * y) / (0.0379424 + y * (1.32227 + y));
        let m = y * (-0.193854 + y * (-1.14885 + y * (1.7932 - 0.95943 * y * y))) / (0.046391 + y);
        let o =
            y * (0.000654023 + (-0.0207818 + 0.119681 * y) * y) / (1.26264 + y * (-1.92021 + y));
        (-0.5 * square((x - m) / s)).exp() / (s * TAU.sqrt()) + o
    } else {
        let sum =
            |a: [f32; 6]| a[0] + a[1] * x + a[2] * y + a[3] * x * y + a[4] * x * x + a[5] * y * y;
        sum([
            13.673,
            -68.78018,
            799.08825,
            -905.000_6,
            60.28956,
            1_086.964_7,
        ]) / sum([1., 61.57746, 442.782_1, 2_597.493_2, 121.81241, 3_045.550_8])
    };
    share.clamp(0., 1.)
}

impl Fuzz {
    fn share(&self, nv: f32) -> f32 {
        fiber_share(nv, self.roughness, self.zeltner)
    }

    fn width(&self) -> f32 {
        // The fits begin here.
        self.roughness
            .clamp(if self.zeltner { 0.01 } else { 0.005 }, 1.)
    }

    /// How much light reaches what is below.
    pub(super) fn open(&self, nv: f32) -> f32 {
        1. - self.amount * self.share(nv)
    }

    /// Where the plane of view lies, and the change of the lobe of Zeltner and others.
    fn lobe(&self, normal: Vec3, view: Vec3) -> ([Vec3; 2], f32, f32) {
        let (x, y) = (normal.dot(view).clamp(0., 1.), self.width());
        let along = (view - normal * normal.dot(view))
            .try_normalize()
            .unwrap_or_else(|| normal.any_orthonormal_vector());
        let a = (2.58126 * x + 0.813703 * y) * y / (1. + 0.310327 * x * x + 2.60994 * x * y);
        let b = (1. - x).sqrt() * (y - 1.) * y * y * y
            / (0.0000254053 + 1.71228 * x - 1.71506 * x * y + 1.34174 * y * y);
        ([along, normal.cross(along)], a, b)
    }

    /// Density of [`Self::sample`].
    pub(super) fn density(&self, normal: Vec3, view: Vec3, incoming: Vec3) -> f32 {
        let nl = normal.dot(incoming);
        if nl <= 0. {
            return 0.;
        }
        if !self.zeltner {
            return nl / PI;
        }
        let ([along, across], a, b) = self.lobe(normal, view);
        let place = Vec3::new(
            a * incoming.dot(along) + b * nl,
            a * incoming.dot(across),
            nl,
        );
        nl / PI * square(a / place.length_squared())
    }

    /// Light per steradian, without the cosine.
    pub(super) fn reflection(&self, normal: Vec3, view: Vec3, incoming: Vec3) -> Vec3 {
        let (nv, nl) = (normal.dot(view), normal.dot(incoming));
        if nv <= 0. || nl <= 0. {
            return Vec3::ZERO;
        }
        let value = if self.zeltner {
            self.share(nv) * self.density(normal, view, incoming) / nl
        } else {
            let nh = normal.dot((view + incoming).normalize_or_zero());
            let sharp = self.width().recip();
            (2. + sharp) * (1. - nh * nh).max(0.).powf(sharp * 0.5)
                / (TAU * 4. * (nl + nv - nl * nv))
        };
        self.color * (self.amount * value)
    }

    pub(super) fn sample(&self, normal: Vec3, view: Vec3, random: &mut Random) -> Vec3 {
        let even = random.cosine_hemisphere(normal);
        if !self.zeltner {
            return even;
        }
        let ([along, across], a, b) = self.lobe(normal, view);
        let z = even.dot(normal);
        (along * ((even.dot(along) - z * b) / a) + across * (even.dot(across) / a) + normal * z)
            .normalize()
    }

    /// The color that even light takes on.
    pub(super) fn guide(&self, nv: f32) -> Vec3 {
        self.color * (self.amount * self.share(nv))
    }
}
