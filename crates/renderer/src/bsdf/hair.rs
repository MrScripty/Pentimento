//! Light in a strand of hair. It is mirrored by the surface, goes through, or leaves after
//! turns inside. After Chiang et al. 2016, "A Practical and Controllable Hair and Fur Model
//! for Production Path Tracing", in the form of Pharr, Jakob and Humphreys.
use super::*;

/// The model of a strand where a ray touches it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Hair {
    /// From the root to the tip.
    pub along: Vec3,
    /// From one side to the other, -1 to 1.
    pub across: f32,
    pub radius: f32,
    /// How rough it is along the strand and around it, 0 to 1.
    pub roughness: [f32; 2],
    /// The angle of the scales on its surface.
    pub tilt: f32,
    pub ior: f32,
    pub color: Vec3,
}

/// Ways of light: mirrored, through, mirrored once inside, and all others.
const WAYS: usize = 4;
/// Smoother strands are not worth their noise.
const SMOOTHEST: f32 = 0.03;

/// What all directions of incoming light have in common.
struct Lobes {
    frame: glam::Mat3,
    sin: f32,
    cos: f32,
    /// Spread along the strand.
    wide: [f32; WAYS],
    /// Spread around it.
    around: f32,
    /// Sines and cosines of the outgoing angle as the scales turn it.
    turned: [Vec2; 3],
    /// Middle of each way around the strand.
    middle: [f32; 3],
    passing: [Vec3; WAYS],
    chance: [f32; WAYS],
}

fn fresnel_exact(cosine: f32, ior: f32) -> f32 {
    let cosine = cosine.clamp(0., 1.);
    let inside = (1. - (1. - cosine * cosine) / (ior * ior)).max(0.).sqrt();
    let parallel = (ior * cosine - inside) / (ior * cosine + inside);
    let across = (cosine - ior * inside) / (cosine + ior * inside);
    0.5 * (parallel * parallel + across * across)
}

/// Logarithm of the modified Bessel function of order zero.
fn log_bessel(x: f32) -> f32 {
    if x > 12. {
        return x + 0.5 * (-TAU.ln() - x.ln() + 1. / (8. * x));
    }
    let (mut sum, mut term) = (1., 1.);
    for i in 1..14 {
        term *= (0.5 * x / i as f32).powi(2);
        sum += term;
    }
    f32::ln(sum)
}

/// Spread along the strand, after d'Eon et al. 2011.
fn longitudinal(incoming: Vec2, outgoing: Vec2, wide: f32) -> f32 {
    let a = incoming.y * outgoing.y / wide;
    let b = incoming.x * outgoing.x / wide;
    let size = if wide <= 0.1 {
        -1. / wide + std::f32::consts::LN_2 - (2. * wide).ln()
    } else {
        -((1. / wide).sinh() * 2. * wide).ln()
    };
    (log_bessel(a) - b + size).exp()
}

fn below_logistic(x: f32, s: f32) -> f32 {
    1. / (1. + (-x / s).exp())
}

/// Spread around the strand, for an angle between -π and π.
fn logistic(x: f32, s: f32) -> f32 {
    let e = (-x.abs() / s).exp();
    let whole = 2. * below_logistic(PI, s) - 1.;
    e / (s * (1. + e).powi(2) * whole)
}

fn wrapped(angle: f32) -> f32 {
    angle - TAU * ((angle + PI) / TAU).floor()
}

impl Hair {
    /// How much light a strand of this color takes along its radius, so that a thick bundle
    /// has the color.
    fn absorption(&self) -> Vec3 {
        let n = self.roughness[1];
        let fit = [5.969, -0.215, 2.532, -10.73, 5.574, 0.245];
        let fit = fit.iter().rev().fold(0., |sum, v| sum * n + v);
        let color = self.color.clamp(Vec3::splat(1e-3), Vec3::splat(0.999));
        (color.map(f32::ln) / fit).powf(2.)
    }

    /// The next ray begins behind the strand or beside it.
    pub fn clearance(&self, dir: Vec3) -> f32 {
        1.01 * self.radius / self.along.cross(dir).length().max(0.05)
    }

    fn lobes(&self, view: Vec3) -> Lobes {
        let [rough, around] = self.roughness.map(|v| v.clamp(SMOOTHEST, 1.));
        let h = self.across.clamp(-0.9999, 0.9999);
        let sin = view.dot(self.along).clamp(-0.9999, 0.9999);
        let cos = (1. - sin * sin).sqrt();
        let side = ((view - self.along * sin) / cos).normalize();
        let frame = glam::Mat3::from_cols(self.along, side, self.along.cross(side));
        let first = (0.726 * rough + 0.812 * rough * rough + 3.7 * rough.powi(20)).powi(2);
        let spread = 0.265 * around + 1.194 * around * around + 5.372 * around.powi(22);

        // Light goes through the strand at an angle, which a flat section accounts for.
        let sin_inside = sin / self.ior;
        let cos_inside = (1. - sin_inside * sin_inside).sqrt();
        let bent = (self.ior * self.ior - sin * sin).sqrt() / cos;
        let (out, inside) = (h.asin(), (h / bent).clamp(-1., 1.).asin());
        let pass = (self.absorption() * (-2. * inside.cos() / cos_inside)).map(f32::exp);

        let mirrored = fresnel_exact(cos * out.cos(), self.ior);
        let through = pass * (1. - mirrored).powi(2);
        let again = through * pass * mirrored;
        let rest = again * pass * mirrored / (Vec3::ONE - pass * mirrored);
        let passing = [Vec3::splat(mirrored), through, again, rest];
        let bright = passing.map(|v| v.element_sum() / 3.);
        let all: f32 = bright.iter().sum();
        let turn = |angle: f32| {
            let (s, c) = angle.sin_cos();
            Vec2::new(sin * c - cos * s, (cos * c + sin * s).abs())
        };
        Lobes {
            frame,
            sin,
            cos,
            wide: [first, 0.25 * first, 4. * first, 4. * first],
            around: (PI / 8.).sqrt() * spread,
            turned: [
                turn(2. * self.tilt),
                turn(-self.tilt),
                turn(-4. * self.tilt),
            ],
            middle: [0., 1., 2.].map(|p| 2. * p * inside - 2. * out + p * PI),
            passing,
            chance: bright.map(|v| v / all),
        }
    }

    /// Light that leaves towards `view`, and the density of finding `incoming`, both for
    /// each part of the whole sphere.
    pub fn response(&self, view: Vec3, incoming: Vec3) -> (Vec3, f32) {
        self.lobes(view).response(incoming)
    }

    /// A direction that light comes from, what it counts for and its density.
    pub fn sample(&self, view: Vec3, random: &mut Random) -> Option<(Vec3, Vec3)> {
        let lobes = self.lobes(view);
        let mut pick = random.next();
        let mut way = 0;
        while way + 1 < WAYS && pick >= lobes.chance[way] {
            pick -= lobes.chance[way];
            way += 1;
        }
        let [u, v] = random.pair().to_array();
        let out = lobes.turned.get(way).copied();
        let out = out.unwrap_or(Vec2::new(lobes.sin, lobes.cos));
        let wide = lobes.wide[way];
        let cos = 1. + wide * (u.max(1e-5) + (1. - u) * (-2. / wide).exp()).ln();
        let sin = (1. - cos * cos).max(0.).sqrt();
        let up = -cos * out.x + sin * (TAU * v).cos() * out.y;
        let flat = (1. - up * up).max(0.).sqrt();
        let u = random.next();
        let angle = if let Some(middle) = lobes.middle.get(way) {
            let low = below_logistic(-PI, lobes.around);
            let at = low + u * (1. - 2. * low);
            middle + (-lobes.around * (1. / at - 1.).ln()).clamp(-PI, PI)
        } else {
            TAU * u
        };
        let dir = lobes.frame * Vec3::new(up, flat * angle.cos(), flat * angle.sin());
        let dir = dir.try_normalize()?;
        let (light, density) = lobes.response(dir);
        (density > 0. && light.is_finite()).then(|| (dir, light / density))
    }
}

impl Lobes {
    fn response(&self, incoming: Vec3) -> (Vec3, f32) {
        let local = self.frame.transpose() * incoming;
        let sin = local.x.clamp(-1., 1.);
        let coming = Vec2::new(sin, (1. - sin * sin).sqrt());
        let angle = f32::atan2(local.z, local.y);
        let (mut light, mut density) = (Vec3::ZERO, 0.);
        for way in 0..WAYS {
            let (out, around) = match self.middle.get(way) {
                Some(middle) => (
                    self.turned[way],
                    logistic(wrapped(angle - middle), self.around),
                ),
                None => (Vec2::new(self.sin, self.cos), 1. / TAU),
            };
            let share = longitudinal(coming, out, self.wide[way]) * around;
            light += self.passing[way] * share;
            density += self.chance[way] * share;
        }
        (light, density)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strand(roughness: [f32; 2], across: f32, color: f32) -> Hair {
        Hair {
            along: Vec3::new(0.2, 0.9, -0.3).normalize(),
            across,
            radius: 1e-4,
            roughness,
            tilt: 0.035,
            ior: 1.55,
            color: Vec3::splat(color),
        }
    }

    fn sphere(random: &mut Random) -> Vec3 {
        let u = random.pair();
        let (z, angle) = (1. - 2. * u.x, TAU * u.y);
        let flat = (1. - z * z).sqrt();
        Vec3::new(flat * angle.cos(), flat * angle.sin(), z)
    }

    #[test]
    fn a_strand_without_color_keeps_all_light() {
        let mut random = Random::seeded(5);
        for rough in [0.2, 0.5, 1.] {
            for around in [0.2, 0.6, 1.] {
                // Averaged over the width, which the absorption of 0.999 hardly changes.
                let (mut even, mut density) = (0., 0.);
                let count = 60_000;
                for i in 0..count {
                    let across = 2. * (i as f32 + 0.5) / count as f32 - 1.;
                    let hair = strand([rough, around], across, 0.999);
                    let view = Vec3::new(0.7, 0.1, 0.7).normalize();
                    let (light, chance) = hair.response(view, sphere(&mut random));
                    even += light.x * 2. * TAU / count as f32;
                    density += chance * 2. * TAU / count as f32;
                }
                assert!((even - 1.).abs() < 0.05, "{rough} {around}: {even}");
                assert!((density - 1.).abs() < 0.05, "{rough} {around}: {density}");
            }
        }
    }

    #[test]
    fn samples_follow_their_density() {
        let mut random = Random::seeded(9);
        for (roughness, across) in [([0.1, 0.1], 0.3), ([0.3, 0.3], -0.8), ([0.9, 0.5], 0.)] {
            let hair = strand(roughness, across, 0.4);
            for view in [Vec3::Z, Vec3::new(0.3, 0.85, 0.1).normalize()] {
                // The mean of something uneven, by samples and by even directions.
                let value = |d: Vec3| (1. + d.x) * (1.2 - d.z) * (1. + d.y * d.y);
                let count = 200_000;
                let (mut ours, mut even) = (0., 0.);
                for _ in 0..count {
                    if let Some((dir, weight)) = hair.sample(view, &mut random) {
                        ours += f64::from(weight.x * value(dir));
                    }
                }
                // Narrow lobes need a grid in place of chance.
                let (rows, columns) = (1000, 1000);
                for i in 0..rows * columns {
                    let z = 2. * ((i / columns) as f32 + 0.5) / rows as f32 - 1.;
                    let angle = TAU * ((i % columns) as f32 + 0.5) / columns as f32;
                    let flat = (1. - z * z).sqrt();
                    let dir = Vec3::new(flat * angle.cos(), flat * angle.sin(), z);
                    even += f64::from(hair.response(view, dir).0.x * value(dir));
                }
                let (ours, even) = (
                    ours / f64::from(count),
                    even * 4. * std::f64::consts::PI / f64::from(rows * columns),
                );
                assert!((ours / even - 1.).abs() < 0.02, "{ours} {even}");
            }
        }
    }

    #[test]
    fn light_is_mirrored_to_the_side_that_was_hit() {
        // A ray on the upper half of a horizontal strand goes up.
        let hair = Hair {
            along: Vec3::X,
            ..strand([0.05, 0.05], 0., 0.001)
        };
        let piece = crate::strands::Piece {
            ends: [Vec3::NEG_X, Vec3::X],
            radii: [0.1; 2],
        };
        let hit = piece.touch(Vec3::new(0., 0.07, 1.), Vec3::NEG_Z, 9.);
        let hair = Hair {
            across: hit.unwrap().across,
            tilt: 0.,
            ..hair
        };
        let (up, _) = hair.response(Vec3::Z, Vec3::new(0., 1., 0.));
        let (down, _) = hair.response(Vec3::Z, Vec3::new(0., -1., 0.));
        assert!(up.x > 20. * down.x, "{up} {down}");
    }
}
