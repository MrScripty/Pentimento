//! Three-site hex tiling (Mikkelsen, JCGT 2022) and surface-gradient
//! normal blending (Mikkelsen, JCGT 2020). Match MaterialX's site seed,
//! rotation convention, luminance contrast and Schlick gain.
use super::*;
use texture::{Address, Texture};

pub(in crate::materialx) struct Hex {
    pub(in crate::materialx) image: Texture,
    pub(in crate::materialx) fallback: Slot,
    pub(in crate::materialx) coordinates: Slot,
    pub(in crate::materialx) rotation: [Slot; 2],
    pub(in crate::materialx) scale: [Slot; 2],
    pub(in crate::materialx) offset: [Slot; 2],
    pub(in crate::materialx) falloff: Slot,
    pub(in crate::materialx) mode: Mode,
}

pub(in crate::materialx) enum Mode {
    Color {
        luma: Slot,
        contrast: Slot,
    },
    Normal {
        basis: [Slot; 3],
        strength: Slot,
        flip: Slot,
    },
}

impl Ports<'_, '_> {
    pub(super) fn hex(&mut self, t: &str) -> Result<Op> {
        let image = Texture {
            image: self.texture_source("file", t)?,
            nearest: false,
            address: [Address::Periodic, Address::Periodic],
        };
        let normal = t == "vector3";
        let default = if normal {
            Vec4::new(0.5, 0.5, 1., 0.)
        } else {
            Vec4::ZERO
        };
        let fallback = self.input("default", t, Op::Literal(default))?;
        let uv = self.input("texcoord", "vector2", Op::Uv)?;
        let tiling = self.value("tiling", "vector2", 1.)?;
        let coordinates = self
            .c
            .emit(Op::Binary(uv, tiling, two(|a, b| a * b, "a * b")))?;
        let mode = if normal {
            Mode::Normal {
                basis: self.basis()?,
                strength: self.value("strength", "float", 1.)?,
                flip: self.value("flip_g", "boolean", 0.)?,
            }
        } else {
            Mode::Color {
                luma: self.input("lumacoeffs", "color3", Op::Literal(LUMINANCE.extend(0.)))?,
                contrast: self.value("falloffcontrast", "float", 0.5)?,
            }
        };
        let mut range = |id: &str, lo: f32, hi: f32| -> Result<[Slot; 2]> {
            let amount = self.value(id, "float", 1.)?;
            let limits = self.input(
                &format!("{id}range"),
                "vector2",
                Op::Literal(pair(Vec2::new(lo, hi))),
            )?;
            Ok([amount, limits])
        };
        Ok(Op::Hex(Box::new(Hex {
            image,
            fallback,
            coordinates,
            mode,
            rotation: range("rotation", 0., 360.)?,
            scale: range("scale", 0.5, 2.)?,
            offset: range("offset", 0., 1.)?,
            falloff: self.value("falloff", "float", 0.5)?,
        })))
    }
}

fn seed(id: Vec2) -> Vec2 {
    let v = id + 0.12345;
    let p = Vec3::new(v.x * 0.1031, v.y * 0.1030, v.x * 0.0973);
    let p = p - p.floor();
    let p = p + p.dot(Vec3::new(p.y, p.z, p.x) + 33.33);
    let h = Vec2::new((p.x + p.y) * p.z, (p.x + p.z) * p.y);
    h - h.floor()
}

// Express the point in a triangular lattice. Each face uses the three
// nearest hexagon centers with barycentric weights summing to one.
fn sites(p: Vec2) -> ([Vec2; 3], Vec3) {
    let grid = Vec2::new(2. * (3f32.sqrt() * p.x - p.y), 4. * p.y);
    let base = grid.floor();
    let f = grid - base;
    let (a, b, c) = if f.element_sum() >= 1. {
        (base + Vec2::ONE, -Vec2::Y, -Vec2::X)
    } else {
        (base, Vec2::Y, Vec2::X)
    };
    let delta = grid - a;
    let wb = delta.dot(b);
    let wc = delta.dot(c);
    ([a, a + b, a + c], Vec3::new(1. - wb - wc, wb, wc))
}

fn gain(x: f32, falloff: f32) -> f32 {
    if falloff == 0.5 {
        return x;
    }
    let a = (1. / falloff.clamp(0.001, 0.999) - 2.) * (1. - 2. * x);
    if x < 0.5 {
        x / (1. + a)
    } else {
        (a - x) / (a - 1.)
    }
}

fn weights(mut w: Vec3, falloff: f32) -> Vec3 {
    if w.element_sum() == 0. {
        return Vec3::splat(1. / 3.);
    }
    w /= w.element_sum();
    let w = w.map(|x| gain(x, falloff));
    w / w.element_sum()
}

impl Hex {
    fn tap(&self, id: Vec2, uv: Vec2, r: &[Vec4], space: ColorSpace) -> (Vec4, f32) {
        let rand = seed(id);
        let center = Vec2::new((id.x + id.y * 0.5) / (2. * 3f32.sqrt()), id.y * 0.25);
        let [rotation, limits] = self.rotation.map(|i| r[i]);
        let angle = (limits.x + (limits.y - limits.x) * rand.x * rotation.x).to_radians();
        let [scale, limits] = self.scale.map(|i| r[i]);
        let factor = 1. + (limits.x + (limits.y - limits.x) * rand.y - 1.) * scale.x;
        let [offset, limits] = self.offset.map(|i| r[i]);
        let shift = Vec2::splat(limits.x) + rand * (limits.y - limits.x) * offset.x;
        let coord = (uv - center).rotate_angle(angle) / factor + center + shift;
        let value = if coord.is_finite() {
            self.image.sample(coord, r[self.fallback], space)
        } else {
            r[self.fallback]
        };
        (value, angle)
    }

    pub(in crate::materialx) fn eval(&self, r: &[Vec4], space: ColorSpace) -> Vec4 {
        let uv = xy(r[self.coordinates]);
        let (ids, barycentric) = sites(uv);
        let samples = ids.map(|id| self.tap(id, uv, r, space));
        let falloff = r[self.falloff].x;
        let w = barycentric.max(Vec3::ZERO).powf(7.);
        match self.mode {
            Mode::Color { luma, contrast } => {
                let colors = samples.map(|x| x.0);
                let levels = Vec3::from_array(colors.map(|v| v.truncate().dot(r[luma].truncate())));
                let blend = weights(w * Vec3::ONE.lerp(levels, r[contrast].x), falloff);
                let [a, b, c] = colors;
                let rgb = a * blend.x + b * blend.y + c * blend.z;
                rgb.with_w(gain((a.w + b.w + c.w) / 3., falloff))
            }
            Mode::Normal {
                basis,
                strength,
                flip,
            } => {
                let [n, t, b] = basis.map(|i| r[i].truncate());
                let blend = weights(w, falloff);
                let mut normal = n;
                for ((texel, angle), weight) in samples.into_iter().zip(blend.to_array()) {
                    let mut v = texel.truncate() * 2. - 1.;
                    if r[flip].x != 0. {
                        v.y = -v.y;
                    }
                    let axis = (t * v.x + b * v.y) * r[strength].x;
                    let (sin, cos) = angle.sin_cos();
                    let rotated = axis * cos + n.cross(axis) * sin + n * n.dot(axis) * (1. - cos);
                    let mapped = (rotated + n * v.z).normalize_or_zero();
                    let dot = n.dot(mapped);
                    normal += (mapped - n * dot) * (weight / dot.abs().max(f32::EPSILON));
                }
                normal.normalize_or_zero().extend(0.)
            }
        }
    }
}
