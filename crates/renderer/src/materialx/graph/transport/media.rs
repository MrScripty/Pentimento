use super::*;
use crate::volume::Medium;

#[derive(Clone, Copy)]
pub(in crate::materialx::graph) struct Coefficients {
    absorption: Slot,
    scattering: Slot,
    emission: Slot,
    phase: Option<Slot>,
}

pub(in crate::materialx) struct MediumGraph {
    code: Vec<Instruction>,
    coefficients: Coefficients,
}

impl MediumGraph {
    pub(in crate::materialx) fn evaluate(&self, space: ColorSpace) -> Result<Medium> {
        let r = Program::uniform(&self.code, space)?;
        let c = self.coefficients;
        let medium = Medium {
            absorption: r[c.absorption].truncate(),
            scattering: r[c.scattering].truncate(),
            emission: r[c.emission].truncate(),
            anisotropy: c.phase.map_or(0., |i| r[i].x),
        };
        medium.validate()?;
        Ok(medium)
    }
}

impl<'a> Compiler<'a> {
    pub(in crate::materialx::graph) fn compile_medium(
        mut self,
        selected: Element<'a>,
    ) -> Result<Program> {
        let node = if tag(selected) == "volumematerial" {
            if ty(selected)? != "material" {
                return Err("expected volume material".into());
            }
            let mut ports = Ports::new(&mut self, selected)?;
            ports.definition("ND_volumematerial")?;
            let port = ports
                .inputs
                .remove("volumeshader")
                .ok_or("missing volume shader")?;
            ports.finish()?;
            let (source, end) = self.source(port)?;
            if ty(port)? != "volumeshader"
                || ty(source)? != "volumeshader"
                || end.has_attribute("channels")
            {
                return Err("expected a volumeshader".into());
            }
            source
        } else {
            selected
        };
        let Compiled::Closure(Closure::Medium(coefficients)) = self.lower(node)? else {
            return Err("expected a volume shader".into());
        };
        // Reject spatial or animated dependencies at compile time. Optical
        // coefficients are checked again in the actual working space at bind.
        Program::uniform(&self.code, ColorSpace::Rec709)?;
        let medium = MediumGraph {
            code: self.code,
            coefficients,
        };
        // The boundary itself has zero coverage and zero surface emission.
        // Its optical properties are evaluated only by volume transport.
        Ok(Program {
            code: vec![Instruction {
                op: Op::Literal(Vec4::ZERO),
                width: 4,
            }],
            sides: Surface {
                unlit: true,
                ..Default::default()
            }
            .into(),
            patchy: false,
            displacement: None,
            medium: Some(medium),
        })
    }
}

impl Ports<'_, '_> {
    fn medium_input(&mut self, id: &str, t: &str) -> Result<Coefficients> {
        let Closure::Medium(c) = self.closure_input(id, t)? else {
            return Err("expected volume coefficients".into());
        };
        Ok(c)
    }

    pub(super) fn coefficients(&mut self, kind: &str, t: &str) -> Result<Coefficients> {
        let zero = self.c.emit(Op::Literal(Vec4::ZERO))?;
        let empty = Coefficients {
            absorption: zero,
            scattering: zero,
            emission: zero,
            phase: None,
        };
        match (kind, t) {
            ("absorption_vdf" | "anisotropic_vdf", "VDF") => {
                self.definition(&format!("ND_{kind}"))?;
                let absorption = self.value("absorption", "vector3", 0.)?;
                let mut c = Coefficients {
                    absorption,
                    ..empty
                };
                if kind == "anisotropic_vdf" {
                    c.scattering = self.value("scattering", "vector3", 0.)?;
                    c.phase = Some(self.value("anisotropy", "float", 0.)?);
                }
                Ok(c)
            }
            ("volume", "volumeshader") => {
                self.definition("ND_volume")?;
                let mut c = if self.optional_closure("vdf", "VDF")? {
                    self.medium_input("vdf", "VDF")?
                } else {
                    empty
                };
                if self.optional_closure("edf", "EDF")? {
                    c.emission = self.edf("edf")?;
                }
                Ok(c)
            }
            ("mix", "volumeshader" | "VDF") | ("add", "VDF") => {
                let group = if t == "VDF" { "vdf" } else { "volumeshader" };
                self.definition(&format!("ND_{kind}_{group}"))?;
                let (a, b) = if kind == "add" {
                    ("in1", "in2")
                } else {
                    ("bg", "fg")
                };
                let a = self.medium_input(a, t)?;
                let b = self.medium_input(b, t)?;
                let phase = match (a.phase, b.phase) {
                    (Some(i), Some(j)) if i != j => {
                        let values = (&self.c.code[i].op, &self.c.code[j].op);
                        if !matches!(values, (Op::Literal(a), Op::Literal(b)) if a.x == b.x) {
                            return Err(
                                "mixing distinct volume phase functions is unsupported".into()
                            );
                        }
                        Some(i)
                    }
                    (a, b) => a.or(b),
                };
                let weight = if kind == "mix" {
                    Some(self.value("mix", "float", 0.)?)
                } else {
                    None
                };
                let mut combine = |x, y| {
                    self.c.emit(if let Some(w) = weight {
                        Op::Ternary(x, y, w, three(|x, y, w| x.lerp(y, w.x), "mix(a, b, c.x)"))
                    } else {
                        Op::Binary(x, y, two(|x, y| x + y, "a + b"))
                    })
                };
                Ok(Coefficients {
                    absorption: combine(a.absorption, b.absorption)?,
                    scattering: combine(a.scattering, b.scattering)?,
                    emission: combine(a.emission, b.emission)?,
                    phase,
                })
            }
            ("multiply", "VDF") => {
                let c = self.medium_input("in1", "VDF")?;
                let w = self.factor_for("vdf")?;
                let mut scale = |s| self.c.emit(Op::Binary(s, w, two(|v, w| v * w, "a * b")));
                Ok(Coefficients {
                    absorption: scale(c.absorption)?,
                    scattering: scale(c.scattering)?,
                    ..c
                })
            }
            _ => Err("unsupported volume operator".into()),
        }
    }
}
