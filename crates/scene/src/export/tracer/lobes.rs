//! How a surface sends light on: a coat, reflections, glass and what the body scatters.
//!
//! Reflections come from facets that are spread as GGX says, with the shadows that they
//! throw on each other after Smith, as in the viewport. Light that would bounce between
//! facets is given back, so rough metal does not darken. Directions are chosen by the
//! facets that can be seen (Heitz 2018, "Sampling the GGX Distribution of Visible
//! Normals"), so each path keeps nearly all of its light.
use super::*;
use std::sync::LazyLock;

/// Finer facets look the same and exceed the precision of the numbers.
const FINEST: f32 = 1e-3;
/// Lamps without extent need something to be seen in. The viewport has the same limit.
const FINEST_FOR_POINTS: f32 = 0.089 * 0.089;
/// Facets behind a matte bounce. Finer ones would show as single bright pixels.
const BLURRED: f32 = 0.2;
/// Reflections of what is no metal, straight on.
const COAT: f32 = 0.04;

pub(super) struct Lobes {
    coat: f32,
    coat_alpha: f32,
    /// Reflections straight on, and how fine their facets are.
    f0: Vec3,
    alpha: f32,
    /// What bounces between facets would add, as a factor.
    again: Vec3,
    /// How much of the light from everywhere is reflected toward the viewer.
    mirrored: Vec3,
    /// What the body scatters back, and through a thin sheet to its other side.
    pub body: Vec3,
    pub through: Vec3,
}

/// Where a path goes on, and what is left of its light.
pub(super) struct Turn {
    pub direction: Vec3,
    pub keep: Vec3,
    pub kind: Kind,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Kind {
    /// A reflection in which one can recognize something.
    Sharp,
    Matte,
    /// Into the body, from where it comes back near by.
    Body,
    /// To the other side of the surface, bent or scattered.
    Bent,
    Through,
}

/// The share of light that a surface reflects under an angle, straight on and in excess
/// of that, for the roughness of facets and the cosine of the angle.
const SIZE: usize = 24;
static REFLECTED: LazyLock<[[Vec2; SIZE]; SIZE]> = LazyLock::new(|| {
    let step = |i: usize| (i as f32 / (SIZE - 1) as f32).max(0.01);
    std::array::from_fn(|row| {
        let alpha = step(row).powi(2);
        std::array::from_fn(|column| {
            let cosine = step(column);
            let view = Vec3::new((1. - cosine * cosine).sqrt(), 0., cosine);
            let mut sum = Vec2::ZERO;
            const STEPS: usize = 24;
            for i in 0..STEPS * STEPS {
                let jitter = Vec2::new(
                    ((i % STEPS) as f32 + 0.5) / STEPS as f32,
                    ((i / STEPS) as f32 + 0.5) / STEPS as f32,
                );
                let half = facet(view, alpha, jitter);
                let out = 2. * view.dot(half) * half - view;
                if out.z > 0. {
                    let rim = (1. - view.dot(half).clamp(0., 1.)).powi(5);
                    sum += Vec2::new(1. - rim, rim) * seen(view.z, out.z, alpha);
                }
            }
            sum / (STEPS * STEPS) as f32
        })
    })
});

fn reflected(alpha: f32, cosine: f32) -> Vec2 {
    let place = |v: f32| v.clamp(0., 1.) * (SIZE - 1) as f32;
    let (row, column) = (place(alpha.sqrt()), place(cosine));
    let (r, c) = (row as usize, column as usize);
    let (below, right) = ((r + 1).min(SIZE - 1), (c + 1).min(SIZE - 1));
    let across = |line: &[Vec2; SIZE]| line[c].lerp(line[right], column.fract());
    across(&REFLECTED[r]).lerp(across(&REFLECTED[below]), row.fract())
}

/// A facet that `view` sees, both around the third axis.
fn facet(view: Vec3, alpha: f32, jitter: Vec2) -> Vec3 {
    let stretched = Vec3::new(alpha * view.x, alpha * view.y, view.z).normalize();
    let flat = stretched.truncate().length_squared();
    let first = if flat > 1e-12 {
        Vec3::new(-stretched.y, stretched.x, 0.) / flat.sqrt()
    } else {
        Vec3::X
    };
    let second = stretched.cross(first);
    let radius = jitter.x.sqrt();
    let (sine, cosine) = (TAU * jitter.y).sin_cos();
    let a = radius * cosine;
    let half = 0.5 * (1. + stretched.z);
    let b = (1. - half) * (1. - a * a).max(0.).sqrt() + half * radius * sine;
    let up = (1. - a * a - b * b).max(0.).sqrt();
    let found = a * first + b * second + up * stretched;
    Vec3::new(alpha * found.x, alpha * found.y, found.z.max(1e-6)).normalize()
}

fn shadow(cosine: f32, alpha: f32) -> f32 {
    (alpha * alpha + (1. - alpha * alpha) * cosine * cosine).sqrt()
}

/// How much of what a visible facet sends out gets past the others.
fn seen(view: f32, out: f32, alpha: f32) -> f32 {
    let (a, b) = (shadow(view, alpha), shadow(out, alpha));
    (out * (view + a)) / (view * b + out * a).max(1e-12)
}

/// How many facets lie across a direction.
fn facets(normal: Vec3, half: Vec3, alpha: f32) -> f32 {
    let square = alpha * alpha;
    // Written so that it stays exact next to the middle of a fine highlight.
    let spread = normal.cross(half).length_squared() + square * normal.dot(half).powi(2);
    square / (PI * spread * spread).max(1e-20)
}

/// How likely `bounce` is to choose a direction, per solid angle.
fn density(normal: Vec3, view: Vec3, incoming: Vec3, alpha: f32) -> f32 {
    let half = (view + incoming).normalize_or_zero();
    let n_v = normal.dot(view).max(1e-3);
    facets(normal, half, alpha) * 0.5 / (n_v + shadow(n_v, alpha))
}

/// Reflected light per incident light and solid angle, without the reflectance.
fn highlight(normal: Vec3, view: Vec3, incoming: Vec3, alpha: f32) -> f32 {
    let half = (view + incoming).normalize_or_zero();
    let (n_v, n_l) = (normal.dot(view).max(1e-3), normal.dot(incoming).max(0.));
    facets(normal, half, alpha) * 0.5
        / (n_l * shadow(n_v, alpha) + n_v * shadow(n_l, alpha)).max(1e-9)
}

fn grazing(f0: Vec3, cosine: f32) -> Vec3 {
    f0 + (Vec3::ONE - f0) * (1. - cosine.clamp(0., 1.)).powi(5)
}

/// Reflection where light goes from one clear medium to another. `ratio` is the index of
/// refraction on its side over that behind the surface.
pub(super) fn clear(cosine: f32, ratio: f32) -> f32 {
    let bent = ratio * ratio * (1. - cosine * cosine);
    if bent >= 1. {
        return 1.;
    }
    let behind = (1. - bent).sqrt();
    let along = (ratio * cosine - behind) / (ratio * cosine + behind);
    let across = (ratio * behind - cosine) / (ratio * behind + cosine);
    0.5 * (along * along + across * across)
}

impl Hit {
    /// `blurred` once a matte surface has spread the light of a path.
    pub(super) fn lobes(&self, facing: f32, blurred: bool) -> Lobes {
        let least = if blurred { BLURRED } else { FINEST };
        let alpha = self.roughness.powi(2).max(least);
        let glassy = ((self.ior - 1.) / (self.ior + 1.)).powi(2);
        let plain = self.reflectance + (glassy - self.reflectance) * self.glass;
        let f0 = Vec3::splat(plain).lerp(self.color, self.metallic);
        let split = reflected(alpha, facing);
        let whole = (split.x + split.y).max(1e-3);
        let again = Vec3::ONE + f0 * (1. / whole - 1.);
        // What a white surface does not reflect enters it.
        let white = plain + (1. - plain) * self.metallic;
        let matte = 1. - (white * split.x + split.y) * (1. + white * (1. / whole - 1.));
        let matte = matte.clamp(0., 1.);
        let fibers = self.color.sqrt() * self.sheen * (1. - facing).powi(2);
        let (sheet, far) = self.sheet;
        Lobes {
            coat: self.coat,
            coat_alpha: self.coat_roughness.powi(2).max(least),
            f0,
            alpha,
            again,
            mirrored: (f0 * split.x + split.y) * again,
            body: (self.color + fibers).min(Vec3::ONE) * (matte * (1. - sheet)),
            through: far * matte * sheet,
        }
    }
}

impl Lobes {
    fn coat_at(&self, cosine: f32) -> f32 {
        self.coat * grazing(Vec3::splat(COAT), cosine).x
    }

    /// What is left of light that passes the coat twice.
    pub(super) fn under_coat(&self, facing: f32) -> f32 {
        1. - self.coat_at(facing)
    }

    /// The same surface with facets that show lamps without extent.
    pub(super) fn for_points(&self) -> Self {
        Self {
            alpha: self.alpha.max(FINEST_FOR_POINTS),
            coat_alpha: self.coat_alpha.max(FINEST_FOR_POINTS),
            ..*self
        }
    }

    /// The share of light from everywhere that comes back.
    pub(super) fn all(&self, facing: f32) -> Vec3 {
        let coat = self.coat_at(facing);
        (self.body + self.through + self.mirrored) * (1. - coat) + coat
    }

    /// Reflections of a lamp, per light that arrives and solid angle.
    pub(super) fn shine(&self, normal: Vec3, view: Vec3, incoming: Vec3) -> Vec3 {
        let half = (view + incoming).normalize_or_zero();
        let cosine = view.dot(half);
        let own = |alpha: f32| highlight(normal, view, incoming, alpha);
        let mut out = grazing(self.f0, cosine)
            * self.again
            * (own(self.alpha) * self.under_coat(normal.dot(view)));
        if self.coat > 0. {
            out += Vec3::splat(self.coat_at(cosine) * own(self.coat_alpha));
        }
        out
    }

    /// The share of reflections that look for lamps in the coat.
    fn coat_share(&self, facing: f32) -> f32 {
        let coat = self.coat_at(facing);
        coat / (coat + self.under_coat(facing) * self.mirrored.element_sum() / 3.).max(1e-6)
    }

    /// Choose a direction in which a lamp would show.
    pub(super) fn glance(&self, normal: Vec3, view: Vec3, random: &mut Random) -> Option<Vec3> {
        let in_coat = random.next() < self.coat_share(normal.dot(view));
        let alpha = if in_coat { self.coat_alpha } else { self.alpha };
        bounce(normal, view, alpha, random).map(|(direction, ..)| direction)
    }

    /// How likely `glance` is to choose a direction, per solid angle.
    pub(super) fn glance_density(&self, normal: Vec3, view: Vec3, incoming: Vec3) -> f32 {
        let coat = self.coat_share(normal.dot(view));
        let own = |alpha: f32| density(normal, view, incoming, alpha);
        own(self.alpha) * (1. - coat)
            + if coat > 0. {
                own(self.coat_alpha) * coat
            } else {
                0.
            }
    }

    /// Choose where a path goes on, apart from glass. `None` if its light is lost.
    pub(super) fn turn(&self, normal: Vec3, view: Vec3, random: &mut Random) -> Option<Turn> {
        let facing = normal.dot(view).clamp(1e-3, 1.);
        let coat = self.coat_at(facing);
        if coat > 0. && random.next() < coat {
            let (direction, half, left) = bounce(normal, view, self.coat_alpha, random)?;
            let real = self.coat_at(view.dot(half)) / coat;
            return Some(Turn {
                direction,
                keep: Vec3::splat(left * real),
                kind: sharpness(self.coat_alpha),
            });
        }
        let weights = [self.mirrored, self.body, self.through].map(|v| v.element_sum().max(0.));
        let total: f32 = weights.iter().sum();
        if total <= 0. {
            return None;
        }
        let mut choice = random.next() * total;
        if choice < weights[0] {
            let (direction, half, left) = bounce(normal, view, self.alpha, random)?;
            let color = grazing(self.f0, view.dot(half)) * self.again;
            return Some(Turn {
                direction,
                keep: color * (left * total / weights[0]),
                kind: sharpness(self.alpha),
            });
        }
        choice -= weights[0];
        let (kind, color, weight, side) = if choice < weights[1] || weights[2] == 0. {
            (Kind::Body, self.body, weights[1], normal)
        } else {
            (Kind::Through, self.through, weights[2], -normal)
        };
        (weight > 0.).then(|| Turn {
            direction: random.cosine_hemisphere(side),
            keep: color * (total / weight),
            kind,
        })
    }

    /// Choose whether clear glass reflects a path or lets it through.
    pub(super) fn bend(&self, hit: &Hit, view: Vec3, random: &mut Random) -> Option<Turn> {
        let normal = hit.normal;
        let (a, b) = normal.any_orthonormal_pair();
        let own = Vec3::new(view.dot(a), view.dot(b), view.dot(normal).max(1e-3)).normalize();
        let half = facet(own, self.alpha, random.pair());
        let half = a * half.x + b * half.y + normal * half.z;
        let ratio = if hit.entering { 1. / hit.ior } else { hit.ior };
        let reflects = random.next() < clear(view.dot(half).clamp(0., 1.), ratio);
        let bent = (-view).refract(half, ratio);
        let (direction, kind) = if reflects || bent == Vec3::ZERO {
            (2. * view.dot(half) * half - view, sharpness(self.alpha))
        } else {
            (bent, Kind::Bent)
        };
        let out = normal.dot(direction) * if kind == Kind::Bent { -1. } else { 1. };
        if out <= 0. {
            return None;
        }
        // Facets that hide each other send light on to others, which is not followed. All
        // of it goes on, so rough glass does not darken.
        Some(Turn {
            direction: direction.normalize(),
            keep: Vec3::ONE,
            kind,
        })
    }
}

fn sharpness(alpha: f32) -> Kind {
    if alpha < BLURRED {
        Kind::Sharp
    } else {
        Kind::Matte
    }
}

/// A reflection in a facet: its direction, the facet and what the others let pass.
fn bounce(normal: Vec3, view: Vec3, alpha: f32, random: &mut Random) -> Option<(Vec3, Vec3, f32)> {
    let (a, b) = normal.any_orthonormal_pair();
    let own = Vec3::new(view.dot(a), view.dot(b), view.dot(normal).max(1e-3)).normalize();
    let half = facet(own, alpha, random.pair());
    let out = 2. * own.dot(half) * half - own;
    let world = |v: Vec3| a * v.x + b * v.y + normal * v.z;
    (out.z > 0.).then(|| {
        (
            world(out).normalize(),
            world(half),
            seen(own.z, out.z, alpha),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit(color: Vec3, metallic: f32, roughness: f32) -> Hit {
        Hit {
            position: Vec3::ZERO,
            normal: Vec3::Y,
            object: 0,
            entering: true,
            opacity: 1.,
            two_sided: false,
            occlusion: 1.,
            ior: 1.5,
            glass: 0.,
            coat: 0.,
            coat_roughness: 0.1,
            sheen: 0.,
            reflectance: 0.04,
            sheet: (0., Vec3::ZERO),
            below: None,
            color,
            emission: Vec3::ZERO,
            metallic,
            roughness,
        }
    }

    fn view(facing: f32) -> Vec3 {
        Vec3::new((1. - facing * facing).sqrt(), facing, 0.)
    }

    /// The light that a surface shows where the same light comes from everywhere.
    fn furnace(hit: &Hit, facing: f32) -> Vec3 {
        let mut random = Random(7);
        let lobes = hit.lobes(facing, false);
        let count = 60_000;
        let mut sum = Vec3::ZERO;
        for _ in 0..count {
            if hit.glass > 0. {
                sum += lobes
                    .bend(hit, view(facing), &mut random)
                    .map_or(Vec3::ZERO, |t| t.keep);
            } else {
                sum += lobes
                    .turn(Vec3::Y, view(facing), &mut random)
                    .map_or(Vec3::ZERO, |t| t.keep);
            }
        }
        sum / count as f32
    }

    #[test]
    fn white_surfaces_neither_lose_nor_make_light() {
        for facing in [0.2, 0.6, 1.] {
            for roughness in [0.05, 0.4, 0.7, 1.] {
                for (metallic, coat, glass, sheet) in [
                    (0., 0., 0., 0.),
                    (1., 0., 0., 0.),
                    (0.5, 0., 0., 0.),
                    (0., 1., 0., 0.),
                    (0., 0., 1., 0.),
                    (0., 0., 0., 0.6),
                ] {
                    let mut hit = hit(Vec3::ONE, metallic, roughness);
                    (hit.coat, hit.glass, hit.sheet) = (coat, glass, (sheet, Vec3::ONE));
                    let got = furnace(&hit, facing).x;
                    let lost = if glass > 0. && roughness > 0.3 {
                        0.2
                    } else {
                        0.025
                    };
                    assert!(
                        got < 1.025 && got > 1. - lost,
                        "facing {facing}, roughness {roughness}, metal {metallic}, coat {coat}, \
                         glass {glass}, sheet {sheet}: {got}"
                    );
                }
            }
        }
    }

    /// Lamps are looked up and paths are chosen by different formulas. Both have to
    /// describe the same surface.
    #[test]
    fn lamps_and_paths_agree_on_reflections() {
        for (roughness, coat) in [(0.5, 0.), (0.8, 0.), (0.6, 1.)] {
            let mut hit = hit(Vec3::new(0.9, 0.5, 0.2), 1., roughness);
            (hit.coat, hit.coat_roughness) = (coat, 0.5);
            let (lobes, view) = (hit.lobes(0.7, false), view(0.7));
            let mut random = Random(3);
            let count = 400_000;
            let (mut looked, mut chosen) = (Vec3::ZERO, Vec3::ZERO);
            // Light from one half of the sky only, so that directions matter.
            let sky = |d: Vec3| if d.x < -0.3 { 1. } else { 0. };
            for _ in 0..count {
                let d = random.cosine_hemisphere(Vec3::Y);
                looked += lobes.shine(Vec3::Y, view, d) * PI * sky(d);
                if let Some(turn) = lobes.turn(Vec3::Y, view, &mut random) {
                    chosen += turn.keep * sky(turn.direction);
                }
            }
            let (looked, chosen) = (looked / count as f32, chosen / count as f32);
            assert!(
                (looked - chosen).abs().max_element() < 0.02 && looked.x > 0.1,
                "{roughness} {coat}: {looked} {chosen}"
            );
        }
    }

    #[test]
    fn clear_glass_reflects_as_fresnel_says() {
        assert!((clear(1., 1. / 1.5) - 0.04).abs() < 1e-4);
        assert!((clear(1., 1.5) - 0.04).abs() < 1e-4);
        assert_eq!(clear(0.5, 1.5), 1., "all of it beyond the critical angle");
        assert!(clear(0.01, 1. / 1.5) > 0.9);
    }
}
