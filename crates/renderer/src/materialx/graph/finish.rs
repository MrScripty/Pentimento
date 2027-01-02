//! Parts that several surface models share: brushed highlights, thin films, light that spreads
//! below the surface, fibers, and the color of a coat. All but the simplest values are `None`
//! where a document leaves them out, so nothing is computed for them.
use super::*;

/// Right-handed by the negative angle, as in `mx_rotate_vector3` of the MaterialX library.
pub(super) fn turning() -> Twin<fn(Vec4, Vec4, Vec4) -> Vec4> {
    three(
        |v, a, axis| {
            let Some(axis) = axis.truncate().try_normalize() else {
                return v;
            };
            let (s, c) = (-a.x.to_radians()).sin_cos();
            let p = v.truncate();
            (p * c + axis.cross(p) * s + axis * axis.dot(p) * (1. - c)).extend(0.)
        },
        "turn_around(a, c.xyz, -radians(b.x))",
    )
}

impl Ports<'_, '_> {
    pub(super) fn is_nothing(&self, slot: Slot) -> bool {
        matches!(self.c.code[slot].op, Op::Literal(v) if v.x <= 0.)
    }

    pub(super) fn product(&mut self, a: Slot, b: Slot) -> Result<Slot> {
        self.c.emit(Op::Binary(a, b, two(|a, b| a * b, "a * b")))
    }

    fn scaled(&mut self, v: Slot, factor: f32) -> Result<Slot> {
        let factor = self.constant(factor)?;
        self.product(v, factor)
    }

    /// Where a highlight is stretched to. `turn` is an input with its factor to degrees.
    pub(super) fn grain(
        &mut self,
        tangent: &str,
        turn: Option<(&str, f32)>,
        normal: Option<Slot>,
    ) -> Result<Slot> {
        let along = self.input(tangent, "vector3", Op::Grain)?;
        let turned = match turn {
            Some((id, factor)) => {
                let turn = self.scalar(id, 0.)?;
                if self.is_nothing(turn) {
                    along
                } else {
                    let degrees = self.scaled(turn, factor)?;
                    let axis = match normal {
                        Some(n) => n,
                        None => self.c.emit(Op::Normal { world: true })?,
                    };
                    self.c.emit(Op::Ternary(along, degrees, axis, turning()))?
                }
            }
            None => along,
        };
        self.c.emit(Op::Unary(
            turned,
            one(
                |v| v.truncate().normalize_or_zero().extend(0.),
                "vec4f(a.xyz / max(length(a.xyz), 1e-20), 0.0)",
            ),
        ))
    }

    /// Both widths by the formula of a model, and their direction.
    pub(super) fn stretch(
        &mut self,
        [amount, tangent]: [&str; 2],
        turn: Option<(&str, f32)>,
        roughness: Slot,
        normal: Option<Slot>,
        widths: Twin<fn(Vec4, Vec4) -> Vec4>,
    ) -> Result<Option<[Slot; 2]>> {
        let amount = self.scalar(amount, 0.)?;
        let along = self.grain(tangent, turn, normal)?;
        if self.is_nothing(amount) {
            return Ok(None);
        }
        let widths = self.c.emit(Op::Binary(roughness, amount, widths))?;
        Ok(Some([widths, along]))
    }

    /// `unit` is that of the thickness in nanometres.
    pub(super) fn film(
        &mut self,
        share: Option<&str>,
        (thickness, usual, unit): (&str, f32, f32),
        (ior, usual_ior): (&str, f32),
    ) -> Result<Option<[Slot; 3]>> {
        let share = match share {
            Some(id) => self.scalar(id, 0.)?,
            None => self.constant(1.)?,
        };
        let thickness = self.scalar(thickness, usual)?;
        let ior = self.scalar(ior, usual_ior)?;
        if self.is_nothing(share) || self.is_nothing(thickness) {
            return Ok(None);
        }
        let thickness = if unit == 1. {
            thickness
        } else {
            self.scaled(thickness, unit)?
        };
        Ok(Some([thickness, ior, share]))
    }

    /// The color of light below the surface and how it spreads. `reach` is the mean free path
    /// in metres. The width of the profile follows equation 6 of Christensen and Burley 2015.
    pub(super) fn spread(
        &mut self,
        share: Slot,
        color: Slot,
        reach: [Slot; 2],
    ) -> Result<Option<[Slot; 2]>> {
        if self.is_nothing(share) {
            return Ok(None);
        }
        let reach = self.product(reach[0], reach[1])?;
        let width = self.c.emit(Op::Binary(
            reach,
            color,
            two(
                |reach, color| {
                    let color = color.clamp(Vec4::ZERO, Vec4::ONE);
                    let bend = (color - 0.8).abs();
                    reach.max(Vec4::ZERO) / (1.85 - color + 7. * bend * bend * bend)
                },
                "below_width(a, b)",
            ),
        ))?;
        Ok(Some([share, width]))
    }

    pub(super) fn fuzz(
        &mut self,
        amount: Slot,
        color: Slot,
        roughness: Slot,
        zeltner: bool,
    ) -> Option<Fuzz> {
        (!self.is_nothing(amount)).then_some(Fuzz {
            amount,
            color,
            roughness,
            zeltner,
        })
    }

    /// What a colored coat leaves of the light from below, or nothing if it is clear.
    pub(super) fn coat_tint(&mut self, color: &str, coat: Slot) -> Result<Option<Slot>> {
        let white = self.constant(1.)?;
        let color = self.input(color, "color3", Op::Literal(Vec4::ONE))?;
        if self.is_nothing(coat)
            || matches!(self.c.code[color].op, Op::Literal(v) if v.truncate() == Vec3::ONE)
        {
            return Ok(None);
        }
        self.c
            .emit(Op::Ternary(
                white,
                color,
                coat,
                three(|a, b, t| a.lerp(b, t.x), "mix(a, b, c.x)"),
            ))
            .map(Some)
    }

    /// Everything that shines through a colored coat takes on its color.
    pub(super) fn cover(&mut self, surface: &mut Surface, tint: Option<Slot>) -> Result<()> {
        let Some(tint) = tint else {
            return Ok(());
        };
        surface.color = self.product(surface.color, tint)?;
        surface.specular_color = self.product(surface.specular_color, tint)?;
        surface.transmission_color = self.product(surface.transmission_color, tint)?;
        surface.emission_color = self.product(surface.emission_color, tint)?;
        Ok(())
    }
}
