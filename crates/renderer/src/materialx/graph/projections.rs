//! Typed per-object inputs and the coordinate graphs used by projected images.
use super::*;
use texture::{Address, Texture};

impl Ports<'_, '_> {
    pub(super) fn property(&mut self, t: &str) -> Result<Slot> {
        let name = self.text("geomprop", "string", "")?;
        let default = self.value("default", t, 0.)?;
        let Some(value) = self.c.properties.get(name) else {
            return Ok(default);
        };
        use GeometryProperty::*;
        let v = match (t, value) {
            ("integer", Integer(i)) => scalar::integer(*i),
            ("boolean", Boolean(b)) => {
                if *b {
                    Vec4::ONE
                } else {
                    Vec4::ZERO
                }
            }
            ("float", Float(x)) => Vec4::splat(*x),
            ("vector2", Vector2(a)) => pair(Vec2::from(*a)),
            ("vector3", Vector3(a)) | ("color3", Color3(a)) => Vec3::from(*a).extend(0.),
            ("vector4", Vector4(a)) | ("color4", Color4(a)) => Vec4::from(*a),
            _ => return Err(format!("expected {t} geometry property '{}'", label(name))),
        };
        if !v.is_finite() {
            return Err(format!("non-finite geometry property '{}'", label(name)));
        }
        self.c.emit(if t.starts_with("color") {
            Op::Color(v, ColorSpace::Rec709)
        } else {
            Op::Literal(v)
        })
    }

    pub(super) fn latlong(&mut self) -> Result<Op> {
        let image = self.texture_source("file", "color3")?;
        let default = self.value("default", "color3", 0.)?;
        let direction = self.input("viewdir", "vector3", Op::Literal(Vec4::Z))?;
        let rotation = self.value("rotation", "float", 0.)?;
        let uv = self.c.emit(Op::Binary(
            direction,
            rotation,
            two(
                |d, r| {
                    use std::f32::consts::{PI, TAU};
                    let longitude = 0.5 - d.x.atan2(d.z) / TAU + r.x / 360.;
                    let latitude = 0.5 + d.y.clamp(-1., 1.).asin() / PI;
                    Vec4::new(longitude, latitude, 0., 0.)
                },
                "around_globe(a.xyz, b.x)",
            ),
        ))?;
        Ok(Op::Image(
            Texture {
                image,
                nearest: false,
                address: [Address::Periodic, Address::Mirror],
            },
            uv,
            default,
        ))
    }

    pub(super) fn triplanar(&mut self, t: &str) -> Result<Op> {
        let default = self.value("default", t, 0.)?;
        let nearest = self.texture_options()?;
        let position = self.input("position", "vector3", Op::Position { world: false })?;
        let normal = self.input("normal", "vector3", Op::Normal { world: false })?;
        let blend = self.value("blend", "float", 1.)?;
        let weights = self.c.emit(Op::Binary(
            normal,
            blend,
            two(
                |normal, blend| {
                    let n = normal.truncate().abs();
                    let sum = n.element_sum();
                    if sum == 0. {
                        return Vec4::ZERO;
                    }
                    let power = (n / sum).powf(1. / blend.x.clamp(0.03, 1.));
                    (power / power.element_sum()).extend(0.)
                },
                "three_sides(a.xyz, b.x)",
            ),
        ))?;
        // The 1.39 graph reorders each projection for X, Y or Z up.
        let axes = match self.text("upaxis", "integer", "2")? {
            "0" => [[2, 1], [2, 0], [1, 0]],
            "1" => [[2, 1], [0, 2], [0, 1]],
            "2" => [[1, 2], [0, 2], [0, 1]],
            _ => return Err("expected triplanar upaxis 0, 1 or 2".into()),
        };
        let mut values = [0; 3];
        for (index, axis) in ["x", "y", "z"].into_iter().enumerate() {
            if !self.text(&format!("layer{axis}"), "string", "")?.is_empty() {
                return Err("unsupported projection image layer".into());
            }
            let file = format!("file{axis}");
            let pixel = if self.inputs.contains_key(file.as_str()) {
                let image = self.texture_source(&file, t)?;
                let [u, v] = axes[index];
                let mut uv = self.c.emit(Op::Swizzle(position, [u, v, 4, 4]))?;
                if index == 2 && u == 1 {
                    uv = self
                        .c
                        .emit(Op::Unary(uv, one(|v| v.with_x(-v.x), "vec4f(-a.x, a.yzw)")))?;
                }
                let tex = Texture {
                    image,
                    nearest,
                    address: [Address::Periodic, Address::Periodic],
                };
                self.c.emit(Op::Image(tex, uv, default))?
            } else {
                default
            };
            let factor = self.c.emit(Op::Swizzle(weights, [index; 4]))?;
            values[index] = self
                .c
                .emit(Op::Binary(pixel, factor, two(|x, w| x * w, "a * b")))?;
        }
        let [x, y, z] = values;
        Ok(Op::Ternary(
            x,
            y,
            z,
            three(|x, y, z| x + y + z, "a + b + c"),
        ))
    }
}
