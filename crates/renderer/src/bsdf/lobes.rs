//! GGX directional energy and its cosine-weighted hemispherical average.
//! A reciprocal multiple-scattering term returns the energy missing from
//! single scattering (Kulla and Conty, 2017).
use super::*;
use std::sync::LazyLock;

const SIZE: usize = 32;
const STEPS: usize = 32;

type Split = [Vec2; SIZE];

struct Row {
    /// Schlick reflectance is linear in F0. Store its two coefficients.
    split: Split,
    average: Vec2,
    coats: Vec<Coat>,
}

/// The angular distribution of a rough base generally differs from that
/// of its clear coat. Integrate attenuation on exit, preserving both widths.
struct Coat {
    exit: Split,
    once: Vec2,
    twice: Vec2,
}

fn interpolate<T>(table: &[T], x: f32, get: impl Fn(&T) -> Vec2) -> Vec2 {
    let place = x.clamp(0., 1.) * (SIZE - 1) as f32;
    let i = place as usize;
    get(&table[i]).lerp(get(&table[(i + 1).min(SIZE - 1)]), place.fract())
}

fn average(values: &Split) -> Vec2 {
    // Integrate the same linear interpolation used below against 2 cos θ.
    let mut sum = Vec2::ZERO;
    for (i, pair) in values.windows(2).enumerate() {
        let i = i as f32;
        sum += pair[0] * (i + 1. / 3.) + pair[1] * (i + 2. / 3.);
    }
    sum / ((SIZE - 1) * (SIZE - 1)) as f32
}

fn kernel(roughness: f32) -> [Split; SIZE] {
    let lobe = Ggx::new(Vec3::Z, roughness);
    std::array::from_fn(|column| {
        let nv = (column as f32 / (SIZE - 1) as f32).max(0.001);
        let view = Vec3::new((1. - nv * nv).sqrt(), 0., nv);
        let mut weights = [Vec2::ZERO; SIZE];
        for i in 0..STEPS * STEPS {
            let u = Vec2::new(
                ((i % STEPS) as f32 + 0.5) / STEPS as f32,
                ((i / STEPS) as f32 + 0.5) / STEPS as f32,
            );
            let half = lobe.visible_normal(view, u);
            let light = (-view).reflect(half);
            let nl = light.z;
            if nl > 0. {
                let rim = (1. - view.dot(half).clamp(0., 1.)).powi(5);
                let weight = Vec2::new(1. - rim, rim) * lobe.visibility(view, light)
                    / (STEPS * STEPS) as f32;
                let place = nl.min(1.) * (SIZE - 1) as f32;
                let i = place as usize;
                weights[i] += weight * (1. - place.fract());
                weights[(i + 1).min(SIZE - 1)] += weight * place.fract();
            }
        }
        weights
    })
}

static REFLECTED: LazyLock<Vec<Row>> = LazyLock::new(|| {
    let kernels: Vec<_> = (0..SIZE)
        .map(|r| kernel(r as f32 / (SIZE - 1) as f32))
        .collect();
    let splits: Vec<Split> = kernels
        .iter()
        .map(|k| k.map(|w| w.into_iter().sum()))
        .collect();
    kernels
        .iter()
        .zip(&splits)
        .map(|(k, &split)| {
            let coats = splits
                .iter()
                .map(|coat| {
                    let mask = coat.map(|v| COAT_F0.x * v.x + v.y);
                    let exit: Split =
                        std::array::from_fn(|i| k[i].iter().zip(mask).map(|(w, m)| *w * m).sum());
                    // (1 - c * entry) (1 - c * exit) is quadratic in the
                    // coat amount c. Tabulate both non-constant coefficients.
                    let once = average(&std::array::from_fn(|i| exit[i] + split[i] * mask[i]));
                    let twice = average(&std::array::from_fn(|i| exit[i] * mask[i]));
                    Coat { exit, once, twice }
                })
                .collect();
            Row {
                split,
                average: average(&split),
                coats,
            }
        })
        .collect()
});

/// All of the table in the order of gpu/path/bsdf.wgsl: single surfaces and their averages,
/// then what a coat holds back on the way out, and its averages.
#[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
pub(crate) fn energy_tables() -> Vec<[f32; 2]> {
    let rows = &*REFLECTED;
    let coats = || rows.iter().flat_map(|r| &r.coats);
    let splits = rows.iter().flat_map(|r| r.split);
    splits
        .chain(rows.iter().map(|r| r.average))
        .chain(coats().flat_map(|c| c.exit))
        .chain(coats().flat_map(|c| [c.once, c.twice]))
        .chain(stretched::table())
        .map(|v| v.to_array())
        .collect()
}

/// The coefficients of Schlick's approximation for the light that one highlight returns.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn energy_split(cosine: f32, roughness: f32) -> Vec2 {
    split(roughness, Some(cosine))
}

fn split(roughness: f32, cosine: Option<f32>) -> Vec2 {
    interpolate(&REFLECTED, roughness, |r| {
        cosine.map_or(r.average, |v| interpolate(&r.split, v, |x| *x))
    })
}

#[derive(Clone, Copy)]
pub(super) struct Budget {
    pub(super) pass: f32,
    dielectric: Vec3,
    white: f32,
}

impl Budget {
    /// For a direction, which can also be below the surface, or for the mean of all.
    fn new(hit: &Hit, direction: Option<Vec3>) -> Self {
        let cosine = direction.map(|d| hit.normal.dot(d).abs());
        let mut pass = 1.;
        let mut base = match &hit.stretch {
            None => split(hit.roughness, cosine),
            Some(stretch) => stretch.energy(direction.zip(cosine)),
        };
        if hit.coat > 0. {
            let coat = split(hit.coat_roughness, cosine);
            pass -= hit.coat * (COAT_F0.x * coat.x + coat.y);
            let correction = interpolate(&REFLECTED, hit.roughness, |row| {
                interpolate(&row.coats, hit.coat_roughness, |c| match cosine {
                    Some(nv) => interpolate(&c.exit, nv, |x| *x),
                    None => c.once - hit.coat * c.twice,
                })
            });
            base -= hit.coat * correction;
            if cosine.is_none() {
                base /= pass;
            }
        }
        Self {
            pass: pass.clamp(0., 1.),
            dielectric: hit.table_f0(false, cosine) * base.x + base.y,
            white: (base.x + base.y).min(1.),
        }
    }

    pub(super) fn coat_share(self, hit: &Hit) -> f32 {
        let coat = 1. - self.pass;
        let metal = hit.table_f0(true, None) * self.white;
        let base = self.dielectric.lerp(metal, hit.metallic);
        coat / (coat + self.pass * base.element_sum() / 3.).max(1e-6)
    }

    pub(super) fn specular(self, metal: bool) -> f32 {
        let reflected = if metal {
            self.white
        } else {
            self.dielectric.max_element()
        };
        reflected.clamp(0.02, 0.995)
    }

    fn body(self) -> Vec3 {
        (Vec3::ONE - self.dielectric).max(Vec3::ZERO) * self.pass
    }
    fn metal(self) -> f32 {
        (1. - self.white) * self.pass
    }
}

impl Hit {
    pub(super) fn budget(&self, direction: Vec3) -> Budget {
        Budget::new(self, Some(direction))
    }

    pub(super) fn matte_energy(&self, v: Budget, l: Budget) -> Vec3 {
        v.body() * l.body() / Budget::new(self, None).body().max(Vec3::splat(1e-6))
    }

    pub(super) fn metal_energy(&self, v: Budget, l: Budget) -> Vec3 {
        let avg = Budget::new(self, None);
        let missing = v.metal() * l.metal() / avg.metal().max(1e-6);
        // Schlick's cosine-weighted average and the geometric series of
        // subsequent inter-facet reflections, including absorption.
        let f = self.table_f0(true, None).min(Vec3::ONE) * (20. / 21.) + (1. / 21.);
        let multiple = f * f * avg.white / (Vec3::ONE - f * (1. - avg.white));
        multiple * missing
    }

    pub(crate) fn guide_color(&self, view: Vec3) -> Vec3 {
        if self.hair.is_some() {
            return self.color;
        }
        let bare = self.bare_color(view) * self.share;
        match &self.fuzz {
            Some(fuzz) if !self.unlit => {
                let nv = self.normal.dot(view).max(0.);
                bare * fuzz.open(nv) + fuzz.guide(nv) * self.share
            }
            _ => bare,
        }
    }

    fn bare_color(&self, view: Vec3) -> Vec3 {
        if self.unlit || self.diffuse_only() {
            return self.color.lerp(self.sheet.1, self.sheet.0);
        }
        let v = self.budget(view);
        let body = self.color.lerp(self.sheet.1, self.sheet.0);
        let glass = self
            .transmission_color
            .lerp(Vec3::ONE, self.dielectric_f0.max_element());
        let matte = v.dielectric * v.pass + v.body() * body;
        let base = matte
            .lerp(glass * v.pass, self.glass)
            .lerp(self.table_f0(true, None) * v.pass, self.metallic);
        base + (1. - v.pass)
    }
}
