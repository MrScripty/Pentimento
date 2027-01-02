//! One highlight. Its width can differ between two directions, as on brushed metal.
use super::*;

/// A highlight that is longer in one direction than in the other.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Stretch {
    /// Along the surface, at right angles to its normal.
    pub along: Vec3,
    /// Widths along this direction and across it, as alpha of GGX.
    pub widths: Vec2,
}

impl Stretch {
    /// As glTF and the viewport have it: the highlight widens along `along`. Also the
    /// roughness with the same area, which stands for both widths in the energy tables.
    pub(crate) fn new(roughness: f32, amount: f32, along: Vec3) -> (Self, f32) {
        let across = alpha(roughness);
        Self::from_widths(
            along,
            Vec2::new(across + (1. - across) * amount * amount, across),
        )
    }

    pub(crate) fn from_widths(along: Vec3, widths: Vec2) -> (Self, f32) {
        let widths = widths.clamp(Vec2::splat(NARROWEST), Vec2::ONE);
        (
            Self { along, widths },
            (widths.x * widths.y).sqrt().sqrt().min(1.),
        )
    }
}

/// A finite minimum width lets point lights illuminate a polished surface.
const NARROWEST: f32 = 0.001;

fn alpha(roughness: f32) -> f32 {
    roughness.powi(2).clamp(NARROWEST, 1.)
}

pub(super) struct Ggx {
    normal: Vec3,
    /// The width, or the smaller sharpness of a stretched one.
    pub alpha: f32,
    /// Both directions, divided into their widths.
    stretch: Option<(Vec3, Vec3, Vec2)>,
}

impl Ggx {
    pub fn new(normal: Vec3, roughness: f32) -> Self {
        Self {
            normal,
            alpha: alpha(roughness),
            stretch: None,
        }
    }

    pub fn stretched(normal: Vec3, stretch: &Stretch, least: f32) -> Self {
        let widths = stretch.widths.max(Vec2::splat(alpha(least)));
        // A normal map can turn the normal away from the direction.
        let along = (stretch.along - normal * stretch.along.dot(normal))
            .try_normalize()
            .unwrap_or_else(|| normal.any_orthonormal_vector());
        Self {
            normal,
            alpha: widths.max_element(),
            stretch: Some((along, normal.cross(along), widths)),
        }
    }

    fn smith_root(&self, v: Vec3, cosine: f32) -> f32 {
        let square = cosine * cosine;
        let lateral = match self.stretch {
            None => self.alpha.powi(2) * (1. - square),
            Some((x, y, widths)) => (Vec2::new(v.dot(x), v.dot(y)) * widths).length_squared(),
        };
        (square + lateral).sqrt()
    }

    fn distribution(&self, half: Vec3) -> f32 {
        let height = self.normal.dot(half);
        match self.stretch {
            None => {
                // The cross product preserves precision near a sharp highlight.
                let spread =
                    self.normal.cross(half).length_squared() + (self.alpha * height).powi(2);
                (self.alpha / spread).powi(2) / PI
            }
            Some((x, y, widths)) => {
                let lateral = Vec2::new(half.dot(x), half.dot(y)) / widths;
                let spread = lateral.length_squared() + height * height;
                1. / (PI * widths.x * widths.y * spread * spread)
            }
        }
    }

    // D G₂ / (4 cos_v cos_l), using height-correlated Smith masking.
    pub fn reflection(&self, half: Vec3, view: Vec3, incoming: Vec3) -> f32 {
        let (nv, nl) = (self.normal.dot(view), self.normal.dot(incoming));
        self.distribution(half)
            / (2. * (nl * self.smith_root(view, nv) + nv * self.smith_root(incoming, nl)))
    }

    // Visible-normal density times the reflection Jacobian 1 / (4 |v.h|).
    pub fn density(&self, half: Vec3, view: Vec3) -> f32 {
        let nv = self.normal.dot(view);
        self.distribution(half) / (2. * (nv + self.smith_root(view, nv)))
    }

    // Dupuy & Benyoub (2023), Sampling Visible GGX Normals with Spherical Caps.
    // Stretch the view towards the normal, sample the visible spherical cap
    // in that frame, then transform its half vector back to world space.
    pub fn visible_normal(&self, view: Vec3, u: Vec2) -> Vec3 {
        let normal = self.normal;
        let nv = normal.dot(view);
        let widen = |v: Vec3| match self.stretch {
            None => v * self.alpha,
            Some((x, y, widths)) => x * (v.dot(x) * widths.x) + y * (v.dot(y) * widths.y),
        };
        let tangent = widen(view - normal * nv);
        let length = (tangent.length_squared() + nv * nv).sqrt();
        let z = 1. - u.x * (1. + nv / length);
        let radius = (1. - z * z).max(0.).sqrt();
        let (x, y) = normal.any_orthonormal_pair();
        let (s, c) = (TAU * u.y).sin_cos();
        let lateral = tangent / length + radius * (x * c + y * s);
        (normal * (nv / length + z) + widen(lateral)).normalize_or_zero()
    }

    // The visible-normal density contains D G₁(v) |v.h| / cos_v.
    // After the reflection or refraction Jacobian cancels, both events
    // have the same residual visibility G₂(v,l) / G₁(v).
    pub fn visibility(&self, view: Vec3, incoming: Vec3) -> f32 {
        let (nv, nl) = (self.normal.dot(view), self.normal.dot(incoming));
        let root = self.smith_root(view, nv);
        nl * (nv + root) / (nl * root + nv * self.smith_root(incoming, nl))
    }
}
