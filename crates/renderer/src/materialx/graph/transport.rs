//! Uniform lighting and bounded medium graphs share typed numeric producers
//! with surface shaders. Compile the producers once and evaluate them without
//! any geometry inputs at bind time.
use super::*;
mod lights;
mod media;
mod scattering;
pub use lights::MaterialXLight;
pub(in crate::materialx) use media::MediumGraph;

#[derive(Clone, Copy)]
pub(super) enum Closure {
    Edf(Slot),
    Bsdf(scattering::Bsdf),
    Light(lights::Lamp),
    Medium(media::Coefficients),
}

impl Ports<'_, '_> {
    pub(super) fn closure(&mut self) -> Result<Closure> {
        let kind = tag(self.node);
        let t = ty(self.node)?;
        if kind == "dot" && matches!(t, "volumeshader" | "lightshader") {
            self.definition(&format!("ND_dot_{t}"))?;
            self.text("note", "string", "")?;
            return self.closure_input("in", t);
        }
        match t {
            "lightshader" => self.lamp(kind).map(Closure::Light),
            "VDF" | "volumeshader" => self.coefficients(kind, t).map(Closure::Medium),
            "EDF" => self.emission(kind).map(Closure::Edf),
            "BSDF" => self.scattering(kind).map(Closure::Bsdf),
            _ => Err("unsupported lighting or volume node".into()),
        }
    }

    fn definition(&self, expected: &str) -> Result<()> {
        if self
            .node
            .attribute("nodedef")
            .is_some_and(|n| n != expected)
            || self.node.has_attribute("version")
        {
            return Err(format!("expected {expected} without version"));
        }
        Ok(())
    }

    fn closure_input(&mut self, id: &str, t: &str) -> Result<Closure> {
        let input = self
            .inputs
            .remove(id)
            .ok_or_else(|| format!("missing {id} connection"))?;
        let (source, port) = self.c.source(input)?;
        if ty(input)? != t || ty(source)? != t || port.has_attribute("channels") {
            return Err(format!("expected {t} connection for {id}"));
        }
        self.c
            .closures
            .get(&source.id())
            .copied()
            .ok_or_else(|| format!("missing {id} producer"))
    }

    fn optional_closure(&mut self, id: &str, t: &str) -> Result<bool> {
        let Some(&port) = self.inputs.get(id) else {
            return Ok(false);
        };
        let (source, end) = self.c.source(port)?;
        if source == end && ty(port)? == t && source.attribute("value") == Some("") {
            self.inputs.remove(id);
            return Ok(false);
        }
        Ok(true)
    }

    fn edf(&mut self, id: &str) -> Result<Slot> {
        let Closure::Edf(slot) = self.closure_input(id, "EDF")? else {
            return Err("expected EDF".into());
        };
        Ok(slot)
    }

    fn emission(&mut self, kind: &str) -> Result<Slot> {
        match kind {
            "uniform_edf" => {
                self.definition("ND_uniform_edf")?;
                self.value("color", "color3", 1.)
            }
            "add" | "mix" => {
                self.definition(&format!("ND_{kind}_edf"))?;
                let (a, b) = if kind == "add" {
                    ("in1", "in2")
                } else {
                    ("bg", "fg")
                };
                let a = self.edf(a)?;
                let b = self.edf(b)?;
                if kind == "add" {
                    self.c.emit(Op::Binary(a, b, two(|a, b| a + b, "a + b")))
                } else {
                    let t = self.value("mix", "float", 0.)?;
                    self.c.emit(Op::Ternary(
                        a,
                        b,
                        t,
                        three(|a, b, t| a.lerp(b, t.x), "mix(a, b, c.x)"),
                    ))
                }
            }
            "multiply" => {
                let source = self.edf("in1")?;
                let weight = self.factor_for("edf")?;
                self.c
                    .emit(Op::Binary(source, weight, two(|a, b| a * b, "a * b")))
            }
            _ => Err("only uniform EDFs and their numeric combinations are supported".into()),
        }
    }

    fn factor_for(&mut self, kind: &str) -> Result<Slot> {
        let t = self
            .inputs
            .get("in2")
            .map(|p| ty(*p))
            .transpose()?
            .unwrap_or_else(|| {
                if self
                    .node
                    .attribute("nodedef")
                    .is_some_and(|n| n.ends_with('C'))
                {
                    "color3"
                } else {
                    "float"
                }
            });
        let suffix = match t {
            "float" => "F",
            "color3" => "C",
            _ => return Err("expected float or color3 multiplier".into()),
        };
        self.definition(&format!("ND_multiply_{kind}{suffix}"))?;
        self.value("in2", t, 1.)
    }
}
