//! What only pictures need of a surface: how strongly it reflects, and light within it and
//! behind it.
use super::*;
#[cfg(feature = "mesh_painting")]
use painting::shading::{LONGEST, Property, Shades};

/// Numbers that matter only as far as light enters or passes are stored times that, so
/// that they blend. See `painting::shading`.
pub(in crate::export) struct Body {
    pub reflections: f32,
    scatter: f32,
    glow: f32,
    through: f32,
    reach: Vec3,
    far_color: Vec3,
    maps: Option<Box<Maps>>,
}

struct Maps {
    /// Reflections, scatter, glow and through.
    amounts: Picture,
    /// Reach over the longest one, in metres.
    reach: Option<(Picture, f32)>,
    far_color: Option<Picture>,
}

/// The body at one place, with a reach in metres.
pub(in crate::export) struct At {
    pub reflections: f32,
    pub scatter: f32,
    pub reach: Vec3,
    pub glow: f32,
    pub through: f32,
    pub far_color: Vec3,
}

impl Body {
    /// Reflections, scatter, glow and through. The others are times those that they belong to.
    #[cfg(test)]
    pub(in crate::export) fn of(amounts: [f32; 4], reach: Vec3, far_color: Vec3) -> Self {
        let [reflections, scatter, glow, through] = amounts;
        Self {
            reflections,
            scatter,
            glow,
            through,
            reach,
            far_color,
            maps: None,
        }
    }

    /// A surface that light does not enter.
    #[cfg(not(feature = "mesh_painting"))]
    pub(super) fn plain(reflections: f32) -> Self {
        Self {
            reflections,
            scatter: 0.,
            glow: 0.,
            through: 0.,
            reach: Vec3::ZERO,
            far_color: Vec3::ZERO,
            maps: None,
        }
    }

    /// What tells the bodies of two objects with one material apart, if they are even.
    pub(in crate::export) fn key(&self) -> [u32; 10] {
        let [a, b, c] = self.reach.to_array();
        let [d, e, f] = self.far_color.to_array();
        let amounts = [self.reflections, self.scatter, self.glow, self.through];
        let [g, h, i, j] = amounts;
        [a, b, c, d, e, f, g, h, i, j].map(f32::to_bits)
    }

    pub(in crate::export) fn is_painted(&self) -> bool {
        self.maps.is_some()
    }

    #[cfg(feature = "mesh_painting")]
    pub(super) fn even(shades: &Shades) -> Self {
        let of = |p: Property| shades[p as usize];
        Self {
            reflections: of(Property::Reflections),
            scatter: of(Property::Scatter),
            glow: of(Property::Glow),
            through: of(Property::Through),
            reach: Vec3::from(Property::REACH.map(of)) * LONGEST,
            far_color: Vec3::from(Property::THROUGH_COLOR.map(of)),
            maps: None,
        }
    }

    #[cfg(feature = "mesh_painting")]
    pub(super) fn painted(texels: &Texels) -> Result<Self, String> {
        // Which properties occur at all, and how far the farthest reach goes.
        let (width, height) = texels.size;
        let rows = texels.rows();
        let most = |a: Shades, b: Shades| std::array::from_fn(|i| a[i].max(b[i]));
        let nothing = [f32::NEG_INFINITY; Property::COUNT];
        let largest = (0..height.div_ceil(rows))
            .into_par_iter()
            .map(|i| {
                let count = (width * rows.min(height - i * rows)) as usize;
                let shades = texels.band(i as usize, count);
                shades.into_iter().fold(nothing, most)
            })
            .reduce(|| nothing, most);
        let longest = Property::REACH
            .map(|p| largest[p as usize])
            .into_iter()
            .fold(0., f32::max);
        let four = |[a, b, c]: [f32; 3]| [a, b, c, 0.];
        let amounts = |s: &Shades| {
            use Property::{Glow, Reflections, Scatter, Through};
            [Reflections, Scatter, Glow, Through].map(|p| s[p as usize])
        };
        let amounts = texels.picture(amounts)?;
        let reach = if longest > 0. {
            let share = |s: &Shades| four(Property::REACH.map(|p| s[p as usize] / longest));
            Some((texels.picture(share)?, longest * LONGEST))
        } else {
            None
        };
        let far_color = if largest[Property::Through as usize] > 0. {
            let color = |s: &Shades| four(Property::THROUGH_COLOR.map(|p| s[p as usize]));
            Some(texels.picture(color)?)
        } else {
            None
        };
        Ok(Self {
            maps: Some(Box::new(Maps {
                amounts,
                reach,
                far_color,
            })),
            ..Self::even(&texels.base)
        })
    }

    pub(in crate::export) fn at(&self, uv: Option<Vec2>) -> At {
        let mut amounts = [self.reflections, self.scatter, self.glow, self.through];
        let (mut reach, mut far_color) = (self.reach, self.far_color);
        if let Some((maps, uv)) = self.maps.as_ref().zip(uv) {
            amounts = maps.amounts.sample(uv).to_array();
            reach = maps.reach.as_ref().map_or(Vec3::ZERO, |(map, longest)| {
                map.sample(uv).truncate() * *longest
            });
            far_color = maps
                .far_color
                .as_ref()
                .map_or(Vec3::ZERO, |map| map.sample(uv).truncate());
        }
        let [reflections, scatter, glow, through] = amounts;
        At {
            reflections,
            scatter,
            reach: reach / scatter.max(1e-3),
            glow: (glow / scatter.max(1e-3)).min(1.),
            through,
            far_color: (far_color / through.max(1e-3)).min(Vec3::ONE),
        }
    }
}

#[cfg(all(test, feature = "mesh_painting"))]
mod tests {
    use super::*;
    use painting::shading::ORDINARY;

    /// Skin on the left, a leaf on the right and polished stone at the top.
    #[test]
    fn painted_bodies_keep_their_reach_and_colour_where_they_blend() {
        let (width, height) = (300, 100);
        let lay = |(x, y, w, h): (u32, u32, u32, u32), out: &mut [Shades]| {
            for (i, shades) in out.iter_mut().enumerate() {
                let (x, y) = (x + i as u32 % w, y + i as u32 / w);
                assert!(y < 100 && h <= 100);
                let mut set = |property: Property, value: f32| shades[property as usize] = value;
                if y < 20 {
                    set(Property::Reflections, 1.);
                } else if x < 150 {
                    // Thinner toward the middle.
                    let share = if x < 75 { 1. } else { 0.5 };
                    set(Property::Scatter, share);
                    set(Property::ReachRed, 0.012 * share);
                    set(Property::ReachBlue, 0.003 * share);
                    set(Property::Glow, 0.6 * share);
                } else {
                    set(Property::Through, 0.5);
                    set(Property::ThroughGreen, 0.4);
                }
            }
        };
        let texels = Texels {
            size: (width, height),
            base: ORDINARY,
            lay: &lay,
        };
        let body = Body::painted(&texels).unwrap();
        assert!(body.is_painted());
        let at = |x, y| body.at(Some(Vec2::new(x, y)));
        let (whole, half) = (at(0.1, 0.6), at(0.4, 0.6));
        assert_eq!(whole.scatter, 1.);
        assert!((half.scatter - 0.5).abs() < 0.01);
        for skin in [whole, half] {
            let expected = Vec3::new(0.012, 0., 0.003);
            assert!(
                (skin.reach - expected).abs().max_element() < 1e-4,
                "{}",
                skin.reach
            );
            assert!((skin.glow - 0.6).abs() < 0.01 && skin.through == 0.);
        }
        let leaf = at(0.8, 0.6);
        assert!((leaf.through - 0.5).abs() < 0.01 && leaf.scatter == 0.);
        assert!((leaf.far_color - Vec3::Y * 0.8).abs().max_element() < 0.01);
        assert_eq!(at(0.5, 0.1).reflections, 1.);
        assert!((leaf.reflections - 0.5).abs() < 0.01);
    }
}
