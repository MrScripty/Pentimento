//! Typed scalar operations in the same bounded register file as color graphs.
use super::*;

// x is the numeric conversion for selectors and explicit float casts. Preserve
// both signed high and unsigned low words so comparisons and arithmetic stay
// exact beyond 24 bits. All components remain finite under register cleanup.
pub(super) fn integer(value: i32) -> Vec4 {
    Vec4::new(
        value as f32,
        (value >> 16) as f32,
        (value & 0xffff) as f32,
        0.,
    )
}

fn unpack(value: Vec4) -> i32 {
    ((value.y as i32) << 16) | (value.z as i32)
}

impl Ports<'_, '_> {
    pub(super) fn typed_scalar(&mut self, kind: &str, t: &str) -> Result<Op> {
        use Op::*;
        Ok(match (kind, t) {
            ("add" | "subtract", "integer") => Binary(
                self.value("in1", t, 0.)?,
                self.value("in2", t, 0.)?,
                if kind == "add" {
                    two(
                        |a, b| integer(unpack(a).wrapping_add(unpack(b))),
                        "packed(whole(a) + whole(b))",
                    )
                } else {
                    two(
                        |a, b| integer(unpack(a).wrapping_sub(unpack(b))),
                        "packed(whole(a) - whole(b))",
                    )
                },
            ),
            ("floor" | "ceil" | "round", "integer") => Unary(
                self.value("in", "float", 0.)?,
                match kind {
                    "floor" => one(|v| integer(v.x.floor() as i32), "packed(i32(floor(a.x)))"),
                    "ceil" => one(|v| integer(v.x.ceil() as i32), "packed(i32(ceil(a.x)))"),
                    _ => one(|v| integer(v.x.round() as i32), "packed(i32(rounded(a).x))"),
                },
            ),
            ("and" | "or" | "xor", "boolean") => Binary(
                self.value("in1", t, 0.)?,
                self.value("in2", t, 0.)?,
                match kind {
                    "and" => two(Vec4::min, "min(a, b)"),
                    "or" => two(Vec4::max, "max(a, b)"),
                    _ => two(|a, b| (a - b).abs(), "abs(a - b)"),
                },
            ),
            ("not", "boolean") => {
                Unary(self.value("in", t, 0.)?, one(|v| Vec4::ONE - v, "1.0 - a"))
            }
            ("convert", "boolean") => Unary(
                self.value("in", "integer", 0.)?,
                one(
                    |v| {
                        if unpack(v) == 0 {
                            Vec4::ZERO
                        } else {
                            Vec4::ONE
                        }
                    },
                    "vec4f(select(1.0, 0.0, whole(a) == 0))",
                ),
            ),
            ("convert", "integer") => Unary(
                self.value("in", "boolean", 0.)?,
                one(|v| integer(v.x as i32), "packed(i32(a.x))"),
            ),
            _ => return Err(format!("unsupported {t} operation '{kind}'")),
        })
    }

    pub(super) fn conditional(&mut self, kind: &str, result: &str) -> Result<Op> {
        // A typed overload may omit one or both default comparison values.
        let category = self.node.attribute("nodedef").unwrap_or_default();
        let comparison = if let Some(input) = self
            .inputs
            .get("value1")
            .or_else(|| self.inputs.get("value2"))
        {
            ty(*input)?
        } else if category.ends_with('I') {
            "integer"
        } else if category.ends_with('B') {
            "boolean"
        } else {
            "float"
        };
        let default = if kind == "ifequal" && (result != "boolean" || comparison == "boolean") {
            0.
        } else {
            1.
        };
        let a = self.value("value1", comparison, default)?;
        let b = self.value("value2", comparison, 0.)?;
        let (yes, no) = if result == "boolean" {
            // Boolean comparisons return the predicate itself.
            (
                self.c.emit(Op::Literal(Vec4::ONE))?,
                self.c.emit(Op::Literal(Vec4::ZERO))?,
            )
        } else {
            (
                self.value("in1", result, 0.)?,
                self.value("in2", result, 0.)?,
            )
        };
        Ok(Op::Select(
            a,
            b,
            yes,
            no,
            match (kind, comparison) {
                ("ifgreater", "integer") => {
                    test(|a, b| unpack(a) > unpack(b), "whole(a) > whole(b)")
                }
                ("ifgreatereq", "integer") => {
                    test(|a, b| unpack(a) >= unpack(b), "whole(a) >= whole(b)")
                }
                ("ifequal", "integer") => {
                    test(|a, b| unpack(a) == unpack(b), "whole(a) == whole(b)")
                }
                ("ifgreater", "float") => test(|a, b| a.x > b.x, "a.x > b.x"),
                ("ifgreatereq", "float") => test(|a, b| a.x >= b.x, "a.x >= b.x"),
                ("ifequal", "float" | "boolean") => test(|a, b| a.x == b.x, "a.x == b.x"),
                _ => return Err("unsupported comparison operand type".into()),
            },
        ))
    }

    pub(super) fn switch(&mut self, t: &str) -> Result<Op> {
        let selector = self
            .inputs
            .get("which")
            .map(|p| ty(*p))
            .transpose()?
            .unwrap_or("float");
        if !matches!(selector, "float" | "integer") {
            return Err("switch requires a float or integer selector".into());
        }
        let which = self.value("which", selector, 0.)?;
        let mut choices = [0; 10];
        for (index, slot) in choices.iter_mut().enumerate() {
            *slot = self.value(&format!("in{}", index + 1), t, 0.)?;
        }
        Ok(Op::Switch(which, Box::new(choices)))
    }
}
