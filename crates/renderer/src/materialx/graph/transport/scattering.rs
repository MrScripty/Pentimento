//! Lower supported closure combinations to the renderer's diffuse and GGX
//! lobes. Keep slots, so all linked parameters still vary per intersection.
use super::*;

#[derive(Clone, Copy)]
struct Matte {
    color: Slot,
    model: Diffuse,
}

#[derive(Clone, Copy)]
enum Reflection {
    Dielectric { ior: Slot, glass: bool },
    Schlick(Slot),
    Conductor(Slot),
}

#[derive(Clone, Copy)]
pub(in crate::materialx::graph) struct Bsdf {
    matte: Option<Matte>,
    gloss: Option<(Reflection, Slot)>,
    normal: Option<Slot>,
}

impl Ports<'_, '_> {
    pub(in crate::materialx::graph) fn disney(&mut self) -> Result<Surface> {
        self.definition("ND_disney_principled")?;
        self.defaults_only(
            &["anisotropic", "subsurface", "sheen", "specTrans"],
            "float",
            &[0.],
        )?;
        self.defaults_only(&["sheenTint"], "float", &[0.5])?;
        self.defaults_only(&["subsurfaceDistance"], "color3", &[1.; 3])?;

        let zero = self.constant(0.)?;
        let one = self.constant(1.)?;
        let color = self.value("baseColor", "color3", 0.16)?;
        let specular = self.scalar("specular", 0.5)?;
        let tint = self.scalar("specularTint", 0.)?;
        // Disney Principled's dielectric intensity and tint are independent of
        // the IOR of its separate transmission node.
        let f0 = self.c.emit(Op::Ternary(
            color,
            specular,
            tint,
            three(
                |c, s, t| Vec4::ONE.lerp(c, t.x) * (0.08 * s.x),
                "mix(vec4f(1.0), a, c.x) * (0.08 * b.x)",
            ),
        ))?;
        let gloss = self.scalar("clearcoatGloss", 1.)?;
        let roughness = self.scalar("roughness", 0.5)?;
        Ok(Surface {
            diffuse: Some(Diffuse {
                burley: true,
                roughness,
                standalone: false,
            }),
            specular_f0: Some(f0),
            unlit: false,
            base: one,
            color,
            metalness: self.scalar("metallic", 0.)?,
            specular,
            specular_color: one,
            roughness,
            ior: self.scalar("ior", 1.5)?,
            transmission: zero,
            transmission_color: color,
            coat: self.scalar("clearcoat", 0.)?,
            coat_roughness: self.c.emit(Op::Unary(
                gloss,
                crate::materialx::one(|v| Vec4::ONE - v, "1.0 - a"),
            ))?,
            sheen: zero,
            emission: zero,
            emission_color: zero,
            opacity: one,
            occlusion: None,
            normal: None,
        })
    }

    pub(in crate::materialx::graph) fn generic_surface(&mut self) -> Result<Surface> {
        self.definition("ND_surface")?;
        if self.text("thin_walled", "boolean", "false")? != "false" {
            return Err("thin-walled surfaces are unsupported".into());
        }
        let zero = self.constant(0.)?;
        let one = self.constant(1.)?;
        let mut s = Surface {
            unlit: true,
            base: one,
            color: zero,
            metalness: zero,
            specular: zero,
            specular_color: one,
            roughness: zero,
            ior: self.constant(1.5)?,
            transmission: zero,
            transmission_color: one,
            coat: zero,
            coat_roughness: zero,
            sheen: zero,
            emission: zero,
            emission_color: zero,
            opacity: self.scalar("opacity", 1.)?,
            ..Surface::default()
        };
        if self.optional_closure("edf", "EDF")? {
            s.emission = one;
            s.emission_color = self.edf("edf")?;
        }
        if self.optional_closure("bsdf", "BSDF")? {
            let bsdf = self.bsdf_input("bsdf")?;
            s.unlit = false;
            s.normal = bsdf.normal;
            if let Some(matte) = bsdf.matte {
                s.diffuse = Some(Diffuse {
                    standalone: bsdf.gloss.is_none(),
                    ..matte.model
                });
                s.color = matte.color;
                s.roughness = matte.model.roughness;
            }
            if let Some((reflection, roughness)) = bsdf.gloss {
                s.roughness = roughness;
                match reflection {
                    Reflection::Dielectric { ior, glass } => {
                        s.ior = ior;
                        s.specular = one;
                        if glass {
                            s.transmission = one;
                        }
                    }
                    Reflection::Schlick(f0) => s.specular_f0 = Some(f0),
                    Reflection::Conductor(f0) => {
                        s.color = f0;
                        s.metalness = one;
                    }
                }
            }
        }
        Ok(s)
    }

    fn bsdf_input(&mut self, id: &str) -> Result<Bsdf> {
        let Closure::Bsdf(bsdf) = self.closure_input(id, "BSDF")? else {
            return Err("expected BSDF".into());
        };
        Ok(bsdf)
    }

    pub(super) fn scattering(&mut self, kind: &str) -> Result<Bsdf> {
        match kind {
            "oren_nayar_diffuse_bsdf" | "burley_diffuse_bsdf" => {
                self.definition(&format!("ND_{kind}"))?;
                let burley = kind == "burley_diffuse_bsdf";
                if !burley && self.text("energy_compensation", "boolean", "false")? != "false" {
                    return Err("energy compensated diffuse is unsupported".into());
                }
                let c = self.value("color", "color3", 0.18)?;
                let w = self.scalar("weight", 1.)?;
                let color = self
                    .c
                    .emit(Op::Binary(c, w, two(|c, w| c * w.x, "a * b.x")))?;
                let model = Diffuse {
                    burley,
                    roughness: self.scalar("roughness", 0.)?,
                    standalone: true,
                };
                Ok(Bsdf {
                    matte: Some(Matte { color, model }),
                    gloss: None,
                    normal: self.optional_normal("normal")?,
                })
            }
            "dielectric_bsdf" | "generalized_schlick_bsdf" | "conductor_bsdf" => self.gloss(kind),
            "layer" => {
                self.definition("ND_layer_bsdf")?;
                let top = self.bsdf_input("top")?;
                let base = self.bsdf_input("base")?;
                if top.matte.is_some()
                    || base.gloss.is_some()
                    || !matches!(
                        top.gloss,
                        Some((
                            Reflection::Schlick(_) | Reflection::Dielectric { glass: false, .. },
                            _
                        ))
                    )
                    || top.normal != base.normal
                {
                    return Err("layer needs reflective dielectric or Schlick over diffuse with a shared normal".into());
                }
                Ok(Bsdf {
                    gloss: top.gloss,
                    ..base
                })
            }
            "add" | "mix" | "multiply" => self.combine_diffuse(kind),
            _ => Err(format!("unsupported BSDF '{}'", label(kind))),
        }
    }

    fn combine_diffuse(&mut self, kind: &str) -> Result<Bsdf> {
        // Adding or mixing only the albedo is valid for identical angular responses.
        let mut base = self.bsdf_input(if kind == "mix" { "bg" } else { "in1" })?;
        let Some(ref mut a) = base.matte else {
            return Err("expected diffuse BSDF".into());
        };
        if base.gloss.is_some() {
            return Err("only diffuse combinations are supported".into());
        }
        if kind == "multiply" {
            let w = self.factor_for("bsdf")?;
            a.color = self
                .c
                .emit(Op::Binary(a.color, w, two(|c, w| c * w, "a * b")))?;
        } else {
            self.definition(&format!("ND_{kind}_bsdf"))?;
            let other = self.bsdf_input(if kind == "mix" { "fg" } else { "in2" })?;
            let b = other.matte.ok_or("expected diffuse BSDF")?;
            let same_roughness = a.model.roughness == b.model.roughness
                || matches!(
                    (&self.c.code[a.model.roughness].op,&self.c.code[b.model.roughness].op),
                    (Op::Literal(x),Op::Literal(y)) if x.x == y.x
                );
            if other.gloss.is_some()
                || other.normal != base.normal
                || a.model.burley != b.model.burley
                || !same_roughness
            {
                return Err(
                    "diffuse combinations require the same model, normal and roughness".into(),
                );
            }
            a.color = if kind == "mix" {
                let w = self.scalar("mix", 0.)?;
                self.c.emit(Op::Ternary(
                    a.color,
                    b.color,
                    w,
                    three(|a, b, w| a.lerp(b, w.x), "mix(a, b, c.x)"),
                ))?
            } else {
                self.c
                    .emit(Op::Binary(a.color, b.color, two(|a, b| a + b, "a + b")))?
            };
        }
        Ok(base)
    }

    fn gloss(&mut self, kind: &str) -> Result<Bsdf> {
        self.definition(&format!("ND_{kind}"))?;
        self.defaults_only(&["thinfilm_thickness"], "float", &[0.])?;
        self.defaults_only(&["thinfilm_ior"], "float", &[1.5])?;
        self.defaults_only(&["weight"], "float", &[1.])?;
        if self.text("distribution", "string", "ggx")? != "ggx" {
            return Err("only GGX distribution is supported".into());
        }
        let reflection = match kind {
            "dielectric_bsdf" => {
                self.defaults_only(&["tint"], "color3", &[1.; 3])?;
                let glass = match self.text("scatter_mode", "string", "R")? {
                    "R" => false,
                    "RT" => true,
                    _ => return Err("dielectric BSDF requires R or RT".into()),
                };
                Reflection::Dielectric {
                    ior: self.scalar("ior", 1.5)?,
                    glass,
                }
            }
            "generalized_schlick_bsdf" => {
                if self.text("scatter_mode", "string", "R")? != "R" {
                    return Err("Schlick BSDF requires reflective mode".into());
                }
                self.defaults_only(&["color82", "color90"], "color3", &[1.; 3])?;
                self.defaults_only(&["exponent"], "float", &[5.])?;
                Reflection::Schlick(self.value("color0", "color3", 1.)?)
            }
            _ => {
                let eta = self.input(
                    "ior",
                    "color3",
                    Op::Literal(Vec4::new(0.183, 0.421, 1.373, 0.)),
                )?;
                let k = self.input(
                    "extinction",
                    "color3",
                    Op::Literal(Vec4::new(3.424, 2.346, 1.770, 0.)),
                )?;
                Reflection::Conductor(self.c.emit(Op::Binary(
                    eta,
                    k,
                    two(
                        |n, k| {
                            let a = n - 1.;
                            let b = n + 1.;
                            (a * a + k * k) / (b * b + k * k)
                        },
                        "over((a - 1.0) * (a - 1.0) + b * b, (a + 1.0) * (a + 1.0) + b * b)",
                    ),
                ))?)
            }
        };
        let alpha = self.isotropic_input(0.05, false)?;
        let roughness = self.c.emit(Op::Unary(
            alpha,
            one(
                |v| Vec4::splat(v.x.max(0.).sqrt()),
                "vec4f(sqrt(max(a.x, 0.0)))",
            ),
        ))?;
        Ok(Bsdf {
            gloss: Some((reflection, roughness)),
            matte: None,
            normal: self.optional_normal("normal")?,
        })
    }

    fn isotropic_input(&mut self, default: f32, dual: bool) -> Result<Slot> {
        let slot = self.value("roughness", "vector2", default)?;
        match self.c.code[slot].op {
            Op::Literal(v) if v.x == v.y || dual && v.y < 0. => Ok(slot),
            Op::Swizzle(_, [a, b, _, _]) if a == b => Ok(slot),
            _ => Err("expected isotropic roughness (equal literals or a scalar broadcast)".into()),
        }
    }

    pub(in crate::materialx::graph) fn alpha(&mut self) -> Result<Slot> {
        let kind = tag(self.node);
        self.definition(&format!("ND_{kind}"))?;
        let r = if kind == "roughness_dual" {
            self.isotropic_input(0., true)?
        } else {
            self.defaults_only(&["anisotropy"], "float", &[0.])?;
            self.scalar("roughness", 0.)?
        };
        let alpha = self.c.emit(Op::Unary(
            r,
            one(
                |v| Vec4::splat((v.x * v.x).clamp(f32::EPSILON, 1.)),
                "vec4f(clamp(a.x * a.x, EPSILON, 1.0))",
            ),
        ))?;
        self.c.emit(Op::Swizzle(alpha, [0; 4]))
    }
}
