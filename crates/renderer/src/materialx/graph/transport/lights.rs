//! MaterialX hardware-library light conventions. Unlike a physical point
//! source, its point and spot nodes use a shifted decay distance. Spot cone
//! inputs are cosine cutoffs as in the 1.39 GLSL implementation.
use super::*;
use crate::LightSample;

/// A finite, static analytic light compiled from a MaterialX lightshader.
/// Geometric sampling and clock inputs are unavailable during compilation.
#[derive(Clone, Copy, Debug)]
pub struct MaterialXLight {
    output: Vec3,
    source: Source,
}

#[derive(Clone, Copy, Debug)]
enum Source {
    Directional(Vec3),
    Local {
        position: Vec3,
        decay: f32,
        spot: Option<Cone>,
    },
    Isotropic(Vec3),
}

#[derive(Clone, Copy, Debug)]
struct Cone {
    axis: Vec3,
    inner: f32,
    outer: f32,
}

#[derive(Clone, Copy)]
pub(in crate::materialx::graph) struct Lamp {
    color: Slot,
    intensity: Slot,
    kind: Kind,
}

#[derive(Clone, Copy)]
enum Kind {
    Generic {
        position: Vec3,
        exposure: Slot,
    },
    Directional(Slot),
    Local {
        position: Slot,
        decay: Slot,
        spot: Option<[Slot; 3]>,
    },
}

impl MaterialXLight {
    /// Compile a single light, or choose a top-level lightshader by name.
    pub fn parse(xml: &str, name: Option<&str>) -> Result<Self> {
        Self::with_bindings(xml, name, &HashMap::new(), &HashMap::new())
    }

    /// Resolve named images and uniform properties. For a generic PBR
    /// `light` with a uniform EDF, `pentimento:position` sets the world
    /// position of the isotropic point emitter and defaults to the origin.
    pub fn with_bindings(
        xml: &str,
        name: Option<&str>,
        images: &HashMap<String, MaterialImage>,
        properties: &HashMap<String, GeometryProperty>,
    ) -> Result<Self> {
        with_document(xml, name, images, properties, Self::compile)
            .map_err(|e| format!("MaterialX light: {e}"))
    }

    fn compile<'a>(mut c: Compiler<'a>, name: Option<&'a str>) -> Result<Self> {
        let node = if let Some(id) = name {
            c.lookup(c.root, id)?
        } else {
            let mut lights = c
                .root
                .children()
                .filter(|n| n.attribute("type") == Some("lightshader"));
            let first = lights.next().ok_or("missing light shader")?;
            if lights.next().is_some() {
                return Err("select one of multiple lights by name".into());
            }
            first
        };
        if ty(node)? != "lightshader" {
            return Err("expected a light shader".into());
        }
        let Compiled::Closure(Closure::Light(lamp)) = c.lower(node)? else {
            return Err("expected a light shader".into());
        };
        let r = Program::uniform(&c.code, ColorSpace::Rec709)?;
        let raw = |i: Slot| r[i].truncate();
        let axis = |i: Slot| raw(i).try_normalize().ok_or("invalid light direction");
        let color = raw(lamp.color);
        let intensity = r[lamp.intensity].x;
        if color.min_element() < 0. || intensity < 0. {
            return Err("negative light energy".into());
        }
        let mut output = color * intensity;
        let source = match lamp.kind {
            Kind::Directional(direction) => Source::Directional(axis(direction)?),
            Kind::Generic { position, exposure } => {
                output *= r[exposure].x.exp2();
                Source::Isotropic(position)
            }
            Kind::Local {
                position,
                decay,
                spot,
            } => {
                let decay = r[decay].x;
                if decay < 0. {
                    return Err("negative decay rate".into());
                }
                let spot = if let Some([direction, inner, outer]) = spot {
                    let inner = r[inner].x;
                    let outer = r[outer].x;
                    if outer < -1. || outer > inner || inner > 1. {
                        return Err(
                            "expected -1 <= outer_angle <= inner_angle <= 1 in cosine units".into(),
                        );
                    }
                    Some(Cone {
                        axis: axis(direction)?,
                        inner,
                        outer,
                    })
                } else {
                    None
                };
                Source::Local {
                    position: raw(position),
                    decay,
                    spot,
                }
            }
        };
        if !output.is_finite() {
            return Err("non-finite light output".into());
        }
        Ok(Self { source, output })
    }

    /// Return a delta sample pointing from the receiver toward the source.
    /// Irradiance is linear Rec.709 before multiplication by the surface cosine.
    pub fn sample(&self, at: Vec3, shadows: bool) -> Option<LightSample> {
        let (direction, distance, weight) = match self.source {
            Source::Directional(axis) => (-axis, f32::INFINITY, 1.),
            Source::Isotropic(position) => {
                let delta = position - at;
                (
                    delta.try_normalize()?,
                    delta.length(),
                    delta.length_squared().recip(),
                )
            }
            Source::Local {
                position,
                decay,
                spot,
            } => {
                let delta = position - at;
                let direction = delta.try_normalize()?;
                let distance = delta.length();
                let mut weight = (1. + distance).powf(-decay);
                if let Some(cone) = spot {
                    let cosine = -direction.dot(cone.axis);
                    if cosine < cone.outer {
                        return None;
                    }
                    if cosine < cone.inner {
                        let x = (cosine - cone.outer) / (cone.inner - cone.outer);
                        weight *= x * x * (3. - 2. * x);
                    }
                }
                (direction, distance, weight)
            }
        };
        let irradiance = self.output * weight;
        irradiance.is_finite().then_some(LightSample {
            direction,
            distance,
            irradiance,
            shadows,
        })
    }
}

impl Ports<'_, '_> {
    fn required(&mut self, id: &str, t: &str) -> Result<Slot> {
        if !self.inputs.contains_key(id) {
            return Err(format!("missing required {id} input"));
        }
        self.value(id, t, 0.)
    }

    pub(super) fn lamp(&mut self, kind: &str) -> Result<Lamp> {
        self.definition(&format!("ND_{kind}"))?;
        if kind == "light" {
            let position = match self.c.properties.get("pentimento:position") {
                None => Vec3::ZERO,
                Some(GeometryProperty::Vector3(v)) if Vec3::from(*v).is_finite() => Vec3::from(*v),
                _ => return Err("expected finite vector3 for pentimento:position".into()),
            };
            return Ok(Lamp {
                color: if self.optional_closure("edf", "EDF")? {
                    self.edf("edf")?
                } else {
                    self.c.emit(Op::Literal(Vec4::ZERO))?
                },
                intensity: self.value("intensity", "float", 1.)?,
                kind: Kind::Generic {
                    position,
                    exposure: self.value("exposure", "float", 0.)?,
                },
            });
        }
        let source = match kind {
            "directional_light" => Kind::Directional(self.required("direction", "vector3")?),
            "point_light" | "spot_light" => Kind::Local {
                position: self.required("position", "vector3")?,
                decay: self.value("decay_rate", "float", 2.)?,
                spot: if kind == "spot_light" {
                    Some([
                        self.required("direction", "vector3")?,
                        self.required("inner_angle", "float")?,
                        self.required("outer_angle", "float")?,
                    ])
                } else {
                    None
                },
            },
            _ => return Err("unsupported light shader".into()),
        };
        Ok(Lamp {
            color: self.required("color", "color3")?,
            intensity: self.required("intensity", "float")?,
            kind: source,
        })
    }
}
