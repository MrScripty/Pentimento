//! Painted roughness and metalness.
//!
//! A layer keeps both beside its colour, as `[roughness * a, a, metalness * b, b]`:
//! two values, each with its own coverage, so a layer can change one of them and
//! let the other show through. They need no colour space and never blend other
//! than by covering.

/// Material a brush lays along with, or instead of, its colour.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MaterialPaint {
    pub roughness: Option<f32>,
    pub metallic: Option<f32>,
}

impl MaterialPaint {
    pub fn is_empty(&self) -> bool {
        self.roughness.is_none() && self.metallic.is_none()
    }

    /// The painted value over what lies below it.
    pub fn over(&self, below: [f32; 4], coverage: f32) -> [f32; 4] {
        let one = |v: Option<f32>, below: [f32; 2]| {
            let Some(v) = v else {
                return below;
            };
            let rest = 1.0 - coverage;
            let a = (coverage + below[1] * rest).clamp(0.0, 1.0);
            [(v * coverage + below[0] * rest).clamp(0.0, a), a]
        };
        let [r, ra] = one(self.roughness, [below[0], below[1]]);
        let [m, ma] = one(self.metallic, [below[2], below[3]]);
        [r, ra, m, ma]
    }
}

/// One layer's material over what lies below it, weakened by `scale`.
#[inline]
pub fn over(above: [f32; 4], scale: f32, below: [f32; 4]) -> [f32; 4] {
    let above = above.map(|v| v * scale);
    let (r, m) = (1.0 - above[1], 1.0 - above[3]);
    let out = [
        above[0] + below[0] * r,
        above[1] + below[1] * r,
        above[2] + below[2] * m,
        above[3] + below[3] * m,
    ];
    let (ra, ma) = (out[1].clamp(0.0, 1.0), out[3].clamp(0.0, 1.0));
    [out[0].clamp(0.0, ra), ra, out[2].clamp(0.0, ma), ma]
}

/// Roughness and metalness of a surface under a painted texel.
#[inline]
pub fn on_surface(painted: [f32; 4], [roughness, metallic]: [f32; 2]) -> [f32; 2] {
    [
        painted[0] + roughness * (1.0 - painted[1]),
        painted[2] + metallic * (1.0 - painted[3]),
    ]
}

pub fn is_valid(texels: &[[f32; 4]]) -> bool {
    texels.iter().all(|p| {
        p.iter().all(|v| v.is_finite() && (0.0..=1.0).contains(v)) && p[0] <= p[1] && p[2] <= p[3]
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_value_leaves_the_other_showing_through() {
        let rough = MaterialPaint {
            roughness: Some(0.25),
            metallic: None,
        };
        let p = rough.over([0.0; 4], 1.0);
        assert_eq!(on_surface(p, [0.9, 0.6]), [0.25, 0.6]);
        let half = rough.over([0.0; 4], 0.5);
        assert!((on_surface(half, [0.75, 0.6])[0] - 0.5).abs() < 1.0e-6);
        assert!(is_valid(&[p, half]));
    }

    #[test]
    fn upper_layers_cover_by_their_own_strength() {
        let lay = |v| {
            MaterialPaint {
                roughness: Some(v),
                metallic: Some(v),
            }
            .over([0.0; 4], 1.0)
        };
        let out = over(lay(1.0), 0.25, lay(0.0));
        assert_eq!(on_surface(out, [0.5, 0.5]), [0.25, 0.25]);
    }
}
