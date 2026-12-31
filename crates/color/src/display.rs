//! Sampled display transforms. The caller owns the view/configuration and
//! supplies the table, so this crate never evaluates external scripts or files.
use crate::ColorSpace;
use glam::Vec3;

/// A display-referred RGB cube sampled in shaped linear ACEScg. For PNG, the
/// samples must already include the sRGB display transfer function.
#[derive(Clone, Debug)]
pub struct DisplayLut {
    size: usize,
    table: Vec<[f32; 3]>,
}

// Give negative values a quarter of the grid. The asinh transform is linear
// near zero and logarithmic for highlights. Zero lies exactly on a grid point.
const TOE: f32 = 0.02;
const NEGATIVE: f32 = 4.;
const POSITIVE: f32 = 64.;

fn shape(x: f32) -> f32 {
    let (scale, span) = if x < 0. {
        (NEGATIVE, 0.25)
    } else {
        (POSITIVE, 0.75)
    };
    0.25 + span * (x / TOE).asinh() / (scale / TOE).asinh()
}

fn inverse_shape(u: f32) -> f32 {
    let (scale, span) = if u < 0.25 {
        (NEGATIVE, 0.25)
    } else {
        (POSITIVE, 0.75)
    };
    TOE * ((u - 0.25) / span * (scale / TOE).asinh()).sinh()
}

impl DisplayLut {
    pub const MAX_SIZE: usize = 129;

    pub fn sample_count(size: usize) -> Result<usize, String> {
        if !(5..=Self::MAX_SIZE).contains(&size) || !(size - 1).is_multiple_of(4) {
            return Err("Display cube edge must be 4n+1, from 5 through 129".into());
        }
        Ok(size.pow(3))
    }

    /// Generate the linear ACEScg input lattice, red increasing fastest.
    /// Transform these samples in order with the selected display processor.
    pub fn lattice(size: usize) -> Result<Vec<[f32; 3]>, String> {
        let count = Self::sample_count(size)?;
        let axis: Vec<_> = (0..size)
            .map(|i| inverse_shape(i as f32 / (size - 1) as f32))
            .collect();
        Ok((0..count)
            .map(|i| {
                [
                    axis[i % size],
                    axis[i / size % size],
                    axis[i / (size * size)],
                ]
            })
            .collect())
    }

    pub fn new(size: usize, table: Vec<[f32; 3]>) -> Result<Self, String> {
        if Self::sample_count(size)? != table.len()
            || !table.iter().flatten().all(|v| v.is_finite())
        {
            return Err(
                "Display cube requires exactly one finite RGB triplet per lattice point".into(),
            );
        }
        Ok(Self { size, table })
    }

    pub fn size(&self) -> usize {
        self.size
    }

    /// Tetrahedral interpolation along the four corners of the selected
    /// simplex. Clipping to the sampled domain occurs on the display copy.
    pub fn apply(&self, acescg: [f32; 3]) -> Result<[f32; 3], String> {
        if !acescg.into_iter().all(f32::is_finite) {
            return Err("Non-finite display input".into());
        }
        let n = self.size;
        let p = acescg.map(|x| shape(x.clamp(-NEGATIVE, POSITIVE)).clamp(0., 1.) * (n - 1) as f32);
        let base = p.map(|x| (x as usize).min(n - 2));
        let i = base[0] + n * (base[1] + n * base[2]);
        let strides = [1, n, n * n];
        let mut axes = [0, 1, 2].map(|a| (p[a] - base[a] as f32, strides[a]));
        axes.sort_unstable_by(|a, b| b.0.total_cmp(&a.0));
        let [(x, dx), (y, dy), (z, dz)] = axes;
        let value = |j: usize| Vec3::from(self.table[j]);
        let rgb = value(i) * (1. - x)
            + value(i + dx) * (x - y)
            + value(i + dx + dy) * (y - z)
            + value(i + dx + dy + dz) * z;
        if !rgb.is_finite() {
            return Err("Display interpolation overflow".into());
        }
        Ok(rgb.to_array())
    }

    /// Straight-alpha, display-encoded RGBA8 from scene-linear premultiplied
    /// samples. Straightening precedes the nonlinear transform.
    pub fn rgba8(
        &self,
        pixel: [f32; 4],
        space: ColorSpace,
        exposure_stops: f32,
    ) -> Result<[u8; 4], String> {
        let [r, g, b, a] = pixel;
        let exposure = exposure_stops.exp2();
        if !exposure_stops.is_finite()
            || !exposure.is_finite()
            || !pixel.into_iter().all(f32::is_finite)
            || !(0. ..=1.).contains(&a)
        {
            return Err("Invalid exposure, color or alpha for display".into());
        }
        if a == 0. {
            return Ok([0; 4]);
        }
        let linear = space.transform_to(ColorSpace::AcesCg) * Vec3::new(r, g, b) * (exposure / a);
        let mapped = self.apply(linear.to_array())?;
        let byte = |v: f32| (255. * v.clamp(0., 1.)).round() as u8;
        Ok([byte(mapped[0]), byte(mapped[1]), byte(mapped[2]), byte(a)])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signed_lattice_knots_and_rgb_order_survive_interpolation() {
        let points = DisplayLut::lattice(17).unwrap();
        let lut = DisplayLut::new(17, points.clone()).unwrap();
        for p in points {
            let result = lut.apply(p).unwrap();
            for (actual, expected) in result.into_iter().zip(p) {
                assert!((actual - expected).abs() <= 3e-6 * expected.abs().max(1.));
            }
        }
        assert_eq!(lut.apply([0.; 3]).unwrap(), [0.; 3]);
    }

    #[test]
    fn straight_alpha_is_transformed_once_and_errors_are_explicit() {
        let lut = DisplayLut::new(33, DisplayLut::lattice(33).unwrap()).unwrap();
        let a = lut
            .rgba8([0.125, 0.25, 0.5, 0.5], ColorSpace::AcesCg, 1.)
            .unwrap();
        let b = lut
            .rgba8([0.5, 1., 2., 1.], ColorSpace::AcesCg, 0.)
            .unwrap();
        assert_eq!(&a[..3], &b[..3]);
        assert_eq!(a[3], 128);
        assert_eq!(lut.rgba8([0.; 4], ColorSpace::AcesCg, 2.).unwrap(), [0; 4]);
        assert!(lut.apply([f32::NAN; 3]).is_err());
        assert!(DisplayLut::new(5, vec![[f32::NAN; 3]; 125]).is_err());
        assert!(DisplayLut::new(5, vec![[0.; 3]; 124]).is_err());
        for size in [0, 1, 2, 128, usize::MAX] {
            assert!(DisplayLut::lattice(size).is_err());
        }
    }
}
