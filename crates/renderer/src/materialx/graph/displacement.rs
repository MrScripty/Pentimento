//! Displacement closures lower to offsets in the tangent frame. Scalar heights
//! occupy the normal component so scalar and vector branches compose directly.
use super::*;

impl Ports<'_, '_> {
    fn displacement_input(&mut self, id: &str) -> Result<Slot> {
        let input = self.inputs.remove(id).ok_or("missing displacement input")?;
        let (source, end) = self.c.source(input)?;
        if ty(input)? != "displacementshader"
            || ty(source)? != "displacementshader"
            || end.has_attribute("channels")
        {
            return Err("expected a connected displacement shader".into());
        }
        self.c
            .slots
            .get(&source.id())
            .copied()
            .ok_or_else(|| "missing displacement shader".into())
    }

    pub(super) fn displacement(&mut self) -> Result<Slot> {
        let definition = self.node.attribute("nodedef");
        let kind = tag(self.node);
        let signature = match kind {
            "displacement" => {
                let default = if definition == Some("ND_displacement_vector3") {
                    "vector3"
                } else {
                    "float"
                };
                let t = self
                    .inputs
                    .get("displacement")
                    .map(|n| ty(*n))
                    .transpose()?
                    .unwrap_or(default);
                if !matches!(t, "float" | "vector3") {
                    return Err("displacement requires a float or vector3".into());
                }
                t
            }
            "dot" | "mix" => "displacementshader",
            _ => return Err("unsupported displacement shader".into()),
        };
        if definition.is_some_and(|d| d != format!("ND_{kind}_{signature}"))
            || self.node.has_attribute("version")
        {
            return Err("unsupported displacement definition or version".into());
        }
        match kind {
            "dot" => {
                self.text("note", "string", "")?;
                self.displacement_input("in")
            }
            "mix" => {
                let fg = self.displacement_input("fg")?;
                let bg = self.displacement_input("bg")?;
                let mix = self.value("mix", "float", 0.)?;
                self.c.emit(Op::Ternary(
                    bg,
                    fg,
                    mix,
                    three(|a, b, w| a.lerp(b, w.x), "mix(a, b, c.x)"),
                ))
            }
            _ => {
                let value = self.value("displacement", signature, 0.)?;
                let scale = self.value("scale", "float", 1.)?;
                self.c.emit(Op::Binary(
                    value,
                    scale,
                    if signature == "float" {
                        two(
                            |value, k| Vec4::Z * value.x * k.x,
                            "vec4f(0.0, 0.0, a.x * b.x, 0.0)",
                        )
                    } else {
                        two(|value, k| value * k.x, "a * b.x")
                    },
                ))
            }
        }
    }
}
