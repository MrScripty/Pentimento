//! Lower supported closure combinations to the renderer's diffuse and GGX
//! lobes. Keep slots, so all linked parameters still vary per intersection.
use super::*;

#[derive(Clone, Copy)]
struct Matte {
    color: Slot,
    model: Diffuse,
}

#[derive(Clone, Copy, PartialEq)]
enum Passing {
    /// Only a reflection.
    None,
    /// Only what it does not reflect.
    Alone,
    All,
}

#[derive(Clone, Copy)]
enum Reflection {
    Dielectric { ior: Slot, passing: Passing },
    Schlick(Slot),
    Conductor(Slot),
}

#[derive(Clone, Copy)]
struct Gloss {
    reflection: Reflection,
    roughness: Slot,
    stretch: Option<[Slot; 2]>,
    film: Option<[Slot; 3]>,
}

/// What one surface can show, with the color of what passes through its glass.
#[derive(Clone, Copy, Default)]
struct Lobe {
    matte: Option<Matte>,
    gloss: Option<Gloss>,
    tint: Option<Slot>,
    leaf: Option<Slot>,
    below: Option<[Slot; 2]>,
    fuzz: Option<Fuzz>,
    normal: Option<Slot>,
    weight: Option<Slot>,
}

/// The light that reaches what lies below. It is only worked out for a layer that needs it.
#[derive(Clone)]
enum Open {
    Nothing,
    /// The reflection of this lobe, its amount and its normal are missing.
    Gloss(Gloss, Option<Slot>, Option<Slot>),
    Fuzz(Fuzz, Option<Slot>),
    Mix(Box<Open>, Box<Open>, Slot),
    Sum(Box<Open>, Box<Open>),
    Both(Box<Open>, Box<Open>),
    Part(Box<Open>, Slot),
    /// Light that passes refracts, so nothing can lie directly below.
    Glass,
}

#[derive(Clone)]
pub(in crate::materialx::graph) struct Bsdf {
    lobes: Vec<Lobe>,
    open: Open,
}

impl Lobe {
    /// Of one color alone, which a product or sum of colors can change.
    fn plain_matte(&self) -> Option<Matte> {
        let plain = self.gloss.is_none()
            && self.leaf.is_none()
            && self.below.is_none()
            && self.fuzz.is_none()
            && self.weight.is_none();
        self.matte.filter(|_| plain)
    }

    fn plain_gloss(&self) -> Option<Gloss> {
        let plain = self.matte.is_none() && self.fuzz.is_none() && self.weight.is_none();
        self.gloss.filter(|_| plain)
    }
}

impl Ports<'_, '_> {
    pub(in crate::materialx::graph) fn disney(&mut self) -> Result<Surface> {
        self.definition("ND_disney_principled")?;
        self.defaults_only(&["specTrans"], "float", &[0.])?;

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
        let stretch = self.stretch(
            ["anisotropic", "tangent"],
            None,
            roughness,
            None,
            crate::materialx::graph::standard_widths(),
        )?;
        let share = self.scalar("subsurface", 0.)?;
        let reach = self.value("subsurfaceDistance", "color3", 1.)?;
        let below = self.spread(share, color, [reach, one])?;
        let fibers = self.scalar("sheen", 0.)?;
        let fiber_tint = self.scalar("sheenTint", 0.5)?;
        let fiber_color = self.c.emit(Op::Binary(
            color,
            fiber_tint,
            two(|c, t| Vec4::ONE.lerp(c, t.x), "mix(vec4f(1.0), a, b.x)"),
        ))?;
        let fiber_roughness = self.constant(0.3)?;
        Ok(Surface {
            stretch,
            below,
            fuzz: self.fuzz(fibers, fiber_color, fiber_roughness, false),
            diffuse: Some(Diffuse {
                model: Rough::Burley,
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
            emission: zero,
            emission_color: zero,
            opacity: one,
            ..Surface::default()
        })
    }

    pub(in crate::materialx::graph) fn generic_surface(&mut self) -> Result<Vec<Side>> {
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
            emission: zero,
            emission_color: zero,
            opacity: self.scalar("opacity", 1.)?,
            ..Surface::default()
        };
        if self.optional_closure("edf", "EDF")? {
            s.emission = one;
            s.emission_color = self.edf("edf")?;
        }
        if !self.optional_closure("bsdf", "BSDF")? {
            return Ok(s.into());
        }
        let bsdf = self.bsdf_input("bsdf")?;
        s.unlit = false;
        // Light that leaves glass through a leaf beside it crosses the same solid.
        if let Some(ior) = bsdf.lobes.iter().find_map(|l| match l.gloss?.reflection {
            Reflection::Dielectric { ior, passing } if passing != Passing::None => Some(ior),
            _ => None,
        }) {
            s.ior = ior;
        }
        let parts = bsdf
            .lobes
            .iter()
            .map(|lobe| {
                let mut surface = s.clone();
                self.show(&mut surface, lobe, [zero, one]);
                Part {
                    surface,
                    weight: lobe.weight,
                }
            })
            .collect();
        Ok(vec![Side {
            chance: None,
            parts,
        }])
    }

    fn show(&self, s: &mut Surface, lobe: &Lobe, [zero, one]: [Slot; 2]) {
        s.normal = lobe.normal;
        s.below = lobe.below;
        s.leaf = lobe.leaf;
        s.fuzz = lobe.fuzz;
        // Without any highlight there is no surface layer that holds light back.
        s.diffuse = lobe.gloss.is_none().then_some(Diffuse {
            model: Rough::Oren,
            roughness: zero,
            standalone: true,
        });
        if let Some(matte) = lobe.matte {
            s.diffuse = Some(Diffuse {
                standalone: lobe.gloss.is_none(),
                ..matte.model
            });
            s.color = matte.color;
            s.roughness = matte.model.roughness;
        }
        let Some(gloss) = lobe.gloss else {
            return;
        };
        s.roughness = gloss.roughness;
        s.stretch = gloss.stretch;
        s.film = gloss.film;
        match gloss.reflection {
            Reflection::Dielectric { ior, passing } => {
                s.ior = ior;
                s.specular = one;
                if passing != Passing::None {
                    s.transmission = one;
                    s.transmission_color = lobe.tint.unwrap_or(one);
                }
                s.clear = passing == Passing::Alone;
            }
            Reflection::Schlick(f0) => s.specular_f0 = Some(f0),
            Reflection::Conductor(f0) => {
                s.color = f0;
                s.metalness = one;
            }
        }
    }

    fn bsdf_input(&mut self, id: &str) -> Result<Bsdf> {
        let Closure::Bsdf(bsdf) = self.closure_input(id, "BSDF")? else {
            return Err("expected BSDF".into());
        };
        Ok(bsdf)
    }

    fn colored(&mut self, usual: f32) -> Result<Slot> {
        let color = self.value("color", "color3", usual)?;
        let weight = self.scalar("weight", 1.)?;
        if self.is_one(weight) {
            return Ok(color);
        }
        self.c.emit(Op::Binary(
            color,
            weight,
            two(|c, w| c * w.x.clamp(0., 1.), "a * clamp(b.x, 0.0, 1.0)"),
        ))
    }

    fn is_one(&self, slot: Slot) -> bool {
        matches!(self.c.code[slot].op, Op::Literal(v) if v.truncate() == Vec3::ONE)
    }

    fn same(&self, a: Slot, b: Slot) -> bool {
        a == b
            || matches!(
                (&self.c.code[a].op, &self.c.code[b].op),
                (Op::Literal(a), Op::Literal(b)) if a == b
            )
    }

    pub(super) fn scattering(&mut self, kind: &str) -> Result<Bsdf> {
        let single = |lobe: Lobe, open: Open| Bsdf {
            lobes: vec![lobe],
            open,
        };
        match kind {
            "oren_nayar_diffuse_bsdf" | "burley_diffuse_bsdf" => {
                self.definition(&format!("ND_{kind}"))?;
                let model = if kind == "burley_diffuse_bsdf" {
                    Rough::Burley
                } else if self.text("energy_compensation", "boolean", "false")? == "true" {
                    Rough::Even
                } else {
                    Rough::Oren
                };
                let matte = Matte {
                    color: self.colored(0.18)?,
                    model: Diffuse {
                        model,
                        roughness: self.scalar("roughness", 0.)?,
                        standalone: true,
                    },
                };
                let lobe = Lobe {
                    matte: Some(matte),
                    normal: self.optional_normal("normal")?,
                    ..Lobe::default()
                };
                Ok(single(lobe, Open::Nothing))
            }
            "translucent_bsdf" => {
                self.definition("ND_translucent_bsdf")?;
                let lobe = Lobe {
                    leaf: Some(self.colored(1.)?),
                    normal: self.optional_normal("normal")?,
                    ..Lobe::default()
                };
                Ok(single(lobe, Open::Nothing))
            }
            "subsurface_bsdf" => {
                self.definition("ND_subsurface_bsdf")?;
                self.defaults_only(&["anisotropy"], "float", &[0.])?;
                let color = self.colored(0.18)?;
                let radius = self.value("radius", "color3", 1.)?;
                let one = self.constant(1.)?;
                let lobe = Lobe {
                    matte: Some(Matte {
                        color,
                        model: Diffuse {
                            model: Rough::Oren,
                            roughness: self.constant(0.)?,
                            standalone: true,
                        },
                    }),
                    below: self.spread(one, color, [radius, one])?,
                    normal: self.optional_normal("normal")?,
                    ..Lobe::default()
                };
                Ok(single(lobe, Open::Nothing))
            }
            "sheen_bsdf" => {
                self.definition("ND_sheen_bsdf")?;
                let zeltner = match self.text("mode", "string", "conty_kulla")? {
                    "conty_kulla" => false,
                    "zeltner" => true,
                    _ => return Err("unknown sheen mode".into()),
                };
                let fuzz = Fuzz {
                    amount: self.scalar("weight", 1.)?,
                    color: self.value("color", "color3", 1.)?,
                    roughness: self.scalar("roughness", 0.3)?,
                    zeltner,
                };
                let normal = self.optional_normal("normal")?;
                let lobe = Lobe {
                    fuzz: Some(fuzz),
                    normal,
                    ..Lobe::default()
                };
                Ok(single(lobe, Open::Fuzz(fuzz, normal)))
            }
            "dielectric_bsdf" | "generalized_schlick_bsdf" | "conductor_bsdf" => self.gloss(kind),
            "layer" => {
                self.definition("ND_layer_bsdf")?;
                let top = self.bsdf_input("top")?;
                let base = self.bsdf_input("base")?;
                self.layer(top, base)
            }
            "add" | "mix" | "multiply" => self.combine(kind),
            _ => Err(format!("unsupported BSDF '{}'", label(kind))),
        }
    }

    fn layer(&mut self, top: Bsdf, mut base: Bsdf) -> Result<Bsdf> {
        if let ([over], [under]) = (&top.lobes[..], &mut base.lobes[..])
            && over.normal == under.normal
        {
            // One surface keeps account of the light between its own layers.
            if let Some(gloss) = over.plain_gloss()
                && !matches!(gloss.reflection, Reflection::Conductor(_))
                && under.fuzz.is_none()
            {
                let mirror = matches!(
                    gloss.reflection,
                    Reflection::Schlick(_)
                        | Reflection::Dielectric {
                            passing: Passing::None,
                            ..
                        }
                );
                if mirror && under.gloss.is_none() {
                    under.gloss = Some(gloss);
                    return Ok(base);
                }
                if let Reflection::Dielectric {
                    ior,
                    passing: Passing::None,
                } = gloss.reflection
                    && let Some(Gloss {
                        reflection:
                            Reflection::Dielectric {
                                ior: inner,
                                passing: Passing::Alone,
                            },
                        roughness,
                        stretch,
                        ..
                    }) = under.plain_gloss()
                    && self.same(ior, inner)
                    && self.same(gloss.roughness, roughness)
                    && gloss.stretch.is_none()
                    && stretch.is_none()
                {
                    under.gloss = Some(Gloss {
                        reflection: Reflection::Dielectric {
                            ior,
                            passing: Passing::All,
                        },
                        ..gloss
                    });
                    return Ok(base);
                }
            }
            if over.matte.is_none()
                && over.gloss.is_none()
                && over.leaf.is_none()
                && over.weight.is_none()
                && under.fuzz.is_none()
                && under.weight.is_none()
                && over.fuzz.is_some()
            {
                under.fuzz = over.fuzz;
                base.open = Open::Both(Box::new(top.open), Box::new(base.open));
                return Ok(base);
            }
        }
        let open = self.open(&top.open)?;
        let mut lobes = top.lobes;
        if let Some(open) = open {
            for lobe in &mut base.lobes {
                self.weigh(lobe, open)?;
            }
            lobes.append(&mut base.lobes);
        }
        Self::bounded(Bsdf {
            lobes,
            open: Open::Both(Box::new(top.open), Box::new(base.open)),
        })
    }

    fn bounded(bsdf: Bsdf) -> Result<Bsdf> {
        if bsdf.lobes.len() > MOST_SURFACES {
            return Err(format!("more than {MOST_SURFACES} combined BSDFs"));
        }
        Ok(bsdf)
    }

    fn weigh(&mut self, lobe: &mut Lobe, weight: Slot) -> Result<()> {
        lobe.weight = Some(match lobe.weight {
            Some(own) => self.product(own, weight)?,
            None => weight,
        });
        Ok(())
    }

    /// The part of the light that reaches what is below, or nothing if there is none.
    fn open(&mut self, open: &Open) -> Result<Option<Slot>> {
        let value = match open {
            Open::Nothing => return Ok(None),
            Open::Glass => {
                return Err("a transmitting BSDF cannot be the top of a layer".into());
            }
            Open::Gloss(gloss, amount, normal) => {
                let facing = self.facing(*normal)?;
                let split = self.c.emit(Op::Binary(
                    facing,
                    gloss.roughness,
                    two(
                        |c, r| pair(crate::bsdf::energy_split(c.x, r.x)),
                        "vec4f(energy_split(a.x, b.x), 0.0, 0.0)",
                    ),
                ))?;
                let f0 = match gloss.reflection {
                    Reflection::Schlick(f0) | Reflection::Conductor(f0) => f0,
                    Reflection::Dielectric { ior, .. } => self.c.emit(Op::Unary(
                        ior,
                        one(
                            |n| Vec4::splat(((n.x - 1.) / (n.x + 1.)).powi(2)),
                            "vec4f(contrast(a.x, 1.0))",
                        ),
                    ))?,
                };
                let amount = match amount {
                    Some(amount) => *amount,
                    None => self.constant(1.)?,
                };
                self.c.emit(Op::Ternary(
                    f0,
                    split,
                    amount,
                    three(
                        |f0, e, w| (1. - (f0 * e.x + e.y) * w.x).clamp(Vec4::ZERO, Vec4::ONE),
                        "clamp(1.0 - (a * b.x + b.y) * c.x, vec4f(0.0), vec4f(1.0))",
                    ),
                ))?
            }
            Open::Fuzz(fuzz, normal) => {
                let facing = self.facing(*normal)?;
                let share = if fuzz.zeltner {
                    two(
                        |c, r| Vec4::splat(crate::bsdf::fiber_share(c.x, r.x, true)),
                        "vec4f(fiber_share(a.x, b.x, true))",
                    )
                } else {
                    two(
                        |c, r| Vec4::splat(crate::bsdf::fiber_share(c.x, r.x, false)),
                        "vec4f(fiber_share(a.x, b.x, false))",
                    )
                };
                let share = self.c.emit(Op::Binary(facing, fuzz.roughness, share))?;
                self.c.emit(Op::Binary(
                    share,
                    fuzz.amount,
                    two(
                        |e, w| 1. - e * w.x.clamp(0., 1.),
                        "1.0 - a * clamp(b.x, 0.0, 1.0)",
                    ),
                ))?
            }
            Open::Mix(a, b, amount) => {
                let (a, b) = (self.open(a)?, self.open(b)?);
                if a.is_none() && b.is_none() {
                    return Ok(None);
                }
                let nothing = self.constant(0.)?;
                self.c.emit(Op::Ternary(
                    a.unwrap_or(nothing),
                    b.unwrap_or(nothing),
                    *amount,
                    three(
                        |a, b, t| a.lerp(b, t.x.clamp(0., 1.)),
                        "mix(a, b, clamp(c.x, 0.0, 1.0))",
                    ),
                ))?
            }
            Open::Sum(a, b) => {
                let (Some(a), Some(b)) = (self.open(a)?, self.open(b)?) else {
                    return Ok(None);
                };
                self.c.emit(Op::Binary(
                    a,
                    b,
                    two(
                        |a, b| (a + b - 1.).max(Vec4::ZERO),
                        "max(a + b - 1.0, vec4f(0.0))",
                    ),
                ))?
            }
            Open::Both(a, b) => {
                let (Some(a), Some(b)) = (self.open(a)?, self.open(b)?) else {
                    return Ok(None);
                };
                self.product(a, b)?
            }
            Open::Part(a, amount) => {
                let a = match self.open(a)? {
                    Some(a) => a,
                    None => self.constant(0.)?,
                };
                self.c.emit(Op::Binary(
                    a,
                    *amount,
                    two(|a, w| 1. - (1. - a) * w, "1.0 - (1.0 - a) * b"),
                ))?
            }
        };
        Ok(Some(value))
    }

    /// The cosine between the normal and the direction of view.
    fn facing(&mut self, normal: Option<Slot>) -> Result<Slot> {
        let view = self.c.emit(Op::View)?;
        let normal = match normal {
            Some(n) => n,
            None => self.c.emit(Op::Normal { world: true })?,
        };
        self.c.emit(Op::Binary(
            view,
            normal,
            two(
                |v, n| {
                    let n = n.truncate().normalize_or_zero();
                    Vec4::splat(v.truncate().dot(n).abs().min(1.))
                },
                "vec4f(min(abs(dot(a.xyz, b.xyz / max(length(b.xyz), 1e-20))), 1.0))",
            ),
        ))
    }

    fn combine(&mut self, kind: &str) -> Result<Bsdf> {
        let mut base = self.bsdf_input(if kind == "mix" { "bg" } else { "in1" })?;
        if kind == "multiply" {
            let weight = self.factor_for("bsdf")?;
            let weight = self.c.emit(Op::Unary(
                weight,
                one(
                    |w| w.clamp(Vec4::ZERO, Vec4::ONE),
                    "clamp(a, vec4f(0.0), vec4f(1.0))",
                ),
            ))?;
            if let [lobe] = &mut base.lobes[..]
                && let Some(matte) = lobe.plain_matte()
            {
                lobe.matte = Some(Matte {
                    color: self.product(matte.color, weight)?,
                    ..matte
                });
                return Ok(base);
            }
            for lobe in &mut base.lobes {
                self.weigh(lobe, weight)?;
            }
            base.open = Open::Part(Box::new(base.open), weight);
            return Ok(base);
        }
        self.definition(&format!("ND_{kind}_bsdf"))?;
        let mut other = self.bsdf_input(if kind == "mix" { "fg" } else { "in2" })?;
        let amount = if kind == "mix" {
            let amount = self.scalar("mix", 0.)?;
            Some(self.c.emit(Op::Unary(
                amount,
                one(
                    |w| w.clamp(Vec4::ZERO, Vec4::ONE),
                    "clamp(a, vec4f(0.0), vec4f(1.0))",
                ),
            ))?)
        } else {
            None
        };
        // Colors of the same model need only one surface.
        if let ([a], [b]) = (&mut base.lobes[..], &other.lobes[..])
            && let (Some(x), Some(y)) = (a.plain_matte(), b.plain_matte())
            && a.normal == b.normal
            && x.model.model == y.model.model
            && self.same(x.model.roughness, y.model.roughness)
        {
            let color = match amount {
                Some(t) => self.c.emit(Op::Ternary(
                    x.color,
                    y.color,
                    t,
                    three(|a, b, t| a.lerp(b, t.x), "mix(a, b, c.x)"),
                ))?,
                None => self
                    .c
                    .emit(Op::Binary(x.color, y.color, two(|a, b| a + b, "a + b")))?,
            };
            a.matte = Some(Matte { color, ..x });
            return Ok(base);
        }
        let open = match amount {
            Some(t) => {
                let rest = self.c.emit(Op::Unary(t, one(|t| 1. - t, "1.0 - a")))?;
                for lobe in &mut base.lobes {
                    self.weigh(lobe, rest)?;
                }
                for lobe in &mut other.lobes {
                    self.weigh(lobe, t)?;
                }
                Open::Mix(Box::new(base.open), Box::new(other.open), t)
            }
            None => Open::Sum(Box::new(base.open), Box::new(other.open)),
        };
        base.lobes.append(&mut other.lobes);
        Self::bounded(Bsdf {
            lobes: base.lobes,
            open,
        })
    }

    fn gloss(&mut self, kind: &str) -> Result<Bsdf> {
        self.definition(&format!("ND_{kind}"))?;
        if self.text("distribution", "string", "ggx")? != "ggx" {
            return Err("only GGX distribution is supported".into());
        }
        let white = self.constant(1.)?;
        let mut tint = white;
        let reflection = match kind {
            "dielectric_bsdf" => {
                tint = self.value("tint", "color3", 1.)?;
                let passing = match self.text("scatter_mode", "string", "R")? {
                    "R" => Passing::None,
                    "T" => Passing::Alone,
                    "RT" => Passing::All,
                    _ => return Err("dielectric BSDF requires R, T or RT".into()),
                };
                Reflection::Dielectric {
                    ior: self.scalar("ior", 1.5)?,
                    passing,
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
        let normal = self.optional_normal("normal")?;
        let widths = self.value("roughness", "vector2", 0.05)?;
        let along = self.grain("tangent", None, normal)?;
        let roughness = self.c.emit(Op::Unary(
            widths,
            one(
                |v| Vec4::splat((v.x * v.y).max(0.).sqrt().sqrt()),
                "vec4f(sqrt(sqrt(max(a.x * a.y, 0.0))))",
            ),
        ))?;
        let gloss = Gloss {
            reflection,
            roughness,
            stretch: (!self.is_even(widths)).then_some([widths, along]),
            film: self.film(None, ("thinfilm_thickness", 0., 1.), ("thinfilm_ior", 1.5))?,
        };
        let amount = self.scalar("weight", 1.)?;
        let amount = (!self.is_one(amount)).then_some(amount);
        let mut lobe = Lobe {
            gloss: Some(gloss),
            normal,
            weight: amount,
            ..Lobe::default()
        };
        let open = match reflection {
            Reflection::Conductor(_) => Open::Nothing,
            Reflection::Dielectric {
                passing: Passing::Alone | Passing::All,
                ..
            } => Open::Glass,
            _ => Open::Gloss(gloss, amount, normal),
        };
        if !self.is_one(tint) {
            match reflection {
                Reflection::Dielectric {
                    passing: Passing::Alone,
                    ..
                } => lobe.tint = Some(tint),
                _ => self.weigh(&mut lobe, tint)?,
            }
        }
        Ok(Bsdf {
            lobes: vec![lobe],
            open,
        })
    }

    /// Whether both widths come from the same number.
    fn is_even(&self, slot: Slot) -> bool {
        match self.c.code[slot].op {
            Op::Literal(v) => v.x == v.y,
            Op::Swizzle(_, [a, b, _, _]) => a == b,
            _ => false,
        }
    }

    pub(in crate::materialx::graph) fn alpha(&mut self) -> Result<Slot> {
        let kind = tag(self.node);
        self.definition(&format!("ND_{kind}"))?;
        if kind == "roughness_dual" {
            let widths = self.value("roughness", "vector2", 0.)?;
            let even = self.is_even(widths)
                || matches!(self.c.code[widths].op, Op::Literal(v) if v.y < 0.);
            let squares = self.c.emit(Op::Unary(
                widths,
                one(
                    |v| {
                        let y = if v.y < 0. { v.x } else { v.y };
                        pair((Vec2::new(v.x * v.x, y * y)).clamp(Vec2::splat(f32::EPSILON), Vec2::ONE))
                    },
                    "vec4f(clamp(vec2f(a.x * a.x, select(a.y * a.y, a.x * a.x, a.y < 0.0)), vec2f(EPSILON), vec2f(1.0)), 0.0, 0.0)",
                ),
            ))?;
            let [x, y] = if even { [0, 0] } else { [0, 1] };
            return self.c.emit(Op::Swizzle(squares, [x, y, 4, 4]));
        }
        let roughness = self.scalar("roughness", 0.)?;
        let amount = self.scalar("anisotropy", 0.)?;
        let even = self.is_nothing(amount);
        let widths = self.c.emit(Op::Binary(
            roughness,
            amount,
            crate::materialx::graph::standard_widths(),
        ))?;
        let [x, y] = if even { [0, 0] } else { [0, 1] };
        self.c.emit(Op::Swizzle(widths, [x, y, 4, 4]))
    }
}
