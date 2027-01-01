//! Spatial kernels for MaterialX images and heightfields.
use super::*;

impl Ports<'_, '_> {
    pub(super) fn blur(&mut self, t: &str) -> Result<Op> {
        let input = self.value("in", t, 0.)?;
        let size = self.value("size", "float", 0.)?;
        let gaussian = match self.text("filtertype", "string", "box")? {
            "gaussian" => true,
            "box" => false,
            _ => return Err("expected box or gaussian filtertype".into()),
        };
        match self.c.code[input].op {
            Op::Image(..) => Ok(Op::Blur(input, size, gaussian)),
            // Every tap on a constant field has the same value.
            Op::Literal(_) | Op::Color(..) => Ok(Op::Unary(input, one(|x| x, "a"))),
            _ => Err("blur requires an image or a constant field".into()),
        }
    }

    // An unrelated, higher-resolution texture elsewhere on this material
    // must never shrink the heightfield's difference step. Resolve the
    // actual image inputs once while node and interface bindings are live.
    fn height_images(&self, id: &str) -> Result<Box<[Slot]>> {
        let mut pending = self.inputs.get(id).copied().into_iter().collect::<Vec<_>>();
        let mut visited = HashSet::new();
        let mut images = Vec::new();
        while let Some(port) = pending.pop() {
            let (source, end) = self.c.source(port)?;
            if source == end || !visited.insert(source.id()) {
                continue;
            }
            if let Some(&i) = self.c.slots.get(&source.id())
                && matches!(self.c.code[i].op, Op::Image(..))
            {
                images.push(i);
            } else {
                pending.extend(
                    source
                        .children()
                        .filter(|n| n.is_element() && tag(*n) == "input"),
                );
            }
        }
        Ok(images.into_boxed_slice())
    }

    pub(super) fn height(&mut self, bump: bool) -> Result<Op> {
        if self.c.code.iter().any(|i| matches!(i.op, Op::Height(..))) {
            return Err(
                "only one bump or heighttonormal operation per surface is supported".into(),
            );
        }
        let id = if bump { "height" } else { "in" };
        let images = self.height_images(id)?;
        let input = self.value(id, "float", 0.)?;
        let uv = if bump {
            self.c.emit(Op::Uv)?
        } else {
            self.input("texcoord", "vector2", Op::Uv)?
        };
        let scale = self.value("scale", "float", 1.)?;
        if !bump {
            return Ok(Op::Height(input, uv, scale, images));
        }
        let unit = self.c.emit(Op::Literal(Vec4::ONE))?;
        let encoded = self.c.emit(Op::Height(input, uv, unit, images))?;
        self.normal_map(encoded, scale)
    }

    pub(super) fn basis(&mut self) -> Result<[Slot; 3]> {
        Ok([
            self.input("normal", "vector3", Op::Normal { world: true })?,
            self.input(
                "tangent",
                "vector3",
                Op::Tangent {
                    world: true,
                    bitangent: false,
                },
            )?,
            self.input(
                "bitangent",
                "vector3",
                Op::Tangent {
                    world: true,
                    bitangent: true,
                },
            )?,
        ])
    }

    pub(super) fn normal_map(&mut self, input: Slot, scale: Slot) -> Result<Op> {
        if ["normal", "tangent", "bitangent"]
            .iter()
            .all(|key| !self.inputs.contains_key(key))
        {
            return Ok(Op::NormalMap(input, scale));
        }
        let [n, t, b] = self.basis()?;
        let value = self.c.emit(Op::Binary(
            input,
            scale,
            two(
                |v, s| {
                    let v = decode_normal(v, s);
                    v.extend(0.)
                },
                "vec4f(decode_normal(a, b), 0.0)",
            ),
        ))?;
        let xy = self.c.emit(Op::Ternary(
            t,
            b,
            value,
            three(|t, b, v| t * v.x + b * v.y, "a * c.x + b * c.y"),
        ))?;
        Ok(Op::Ternary(
            n,
            xy,
            value,
            three(
                |n, xy, v| (n * v.z + xy).truncate().normalize_or_zero().extend(0.),
                "vec4f(unit_or_zero((a * c.z + b).xyz), 0.0)",
            ),
        ))
    }
}

pub(in crate::materialx) fn decode_normal(value: Vec4, scale: Vec4) -> Vec3 {
    let normal = value.truncate();
    if normal == Vec3::ZERO {
        return Vec3::Z;
    }
    (normal * 2. - 1.) * xy(scale).extend(1.)
}

pub(in crate::materialx) fn blur(
    image: &Instruction,
    r: &[Vec4],
    size: f32,
    gaussian: bool,
    space: ColorSpace,
) -> Vec4 {
    let Op::Image(texture, uv, default) = &image.op else {
        unreachable!("blur input validated while compiling")
    };
    let uv = xy(r[*uv]);
    let default = r[*default];
    let Some(pixel) = texture.texel_size(uv) else {
        return default;
    };
    // Seven taps per axis. Size 1 gives a three-texel radius.
    let step = pixel * size.clamp(0., 1.);
    let weights = if gaussian {
        [20., 15., 6., 1.]
    } else {
        [1.; 4]
    };
    let mut sum = Vec4::ZERO;
    let mut total = 0.;
    for y in -3i32..=3 {
        for x in -3i32..=3 {
            let tap = Vec2::new(x as f32, y as f32) * step;
            let weight = weights[x.unsigned_abs() as usize] * weights[y.unsigned_abs() as usize];
            sum += texture.sample(uv + tap, default, space) * weight;
            total += weight;
        }
    }
    sum / total
}

// A texture-aware central difference replaces raster derivatives. Re-evaluate
// only the prefix before the height operation at nearby points on this face.
// A second derivative node would allow exponential work and is rejected.
#[inline(never)]
pub(in crate::materialx) fn height(
    code: &[Instruction],
    sample: &Sample,
    r: &[Vec4],
    input: Slot,
    uv: Slot,
    scale: Slot,
    images: &[Slot],
) -> Vec4 {
    let neutral = Vec4::new(0.5, 0.5, 1., 0.);
    if matches!(code[input].op, Op::Literal(_)) || r[scale].x == 0. {
        return neutral;
    }
    let point = sample.point;
    let [a, b, c] = (sample.object.surface).face_positions_at(point.face, sample.moment);
    let mut registers = [Vec4::ZERO; MAX_REGISTERS];
    let mut derivative = |axis: Vec2| {
        let at = |distance: f32, registers: &mut [Vec4]| {
            let d = axis * distance;
            let p = SurfacePoint {
                face: point.face,
                position: point.position + (b - a) * d.x + (c - a) * d.y,
                barycentric: point.barycentric + Vec3::new(-d.x - d.y, d.x, d.y),
            };
            let normal = (sample.object.normal(&p, sample.moment)).unwrap_or(sample.normal);
            let nearby = Sample {
                point: &p,
                normal,
                ..*sample
            };
            Program::evaluate(code, &nearby, registers);
            xy(registers[uv]).extend(registers[input].x)
        };
        // Estimate the texel footprint of a barycentric step from the image
        // coordinates actually computed by the graph, including tiling.
        let delta = 1. / 4096.;
        if !images.is_empty() {
            at(delta, &mut registers);
        }
        let samples_per_step = images
            .iter()
            .filter_map(|&slot| {
                let Op::Image(texture, i, _) = &code[slot].op else {
                    return None;
                };
                let p = xy(r[*i]);
                let q = xy(registers[*i]);
                Some(((q - p) / texture.texel_size(p)?).length())
            })
            .fold(0.0f32, f32::max);
        let h = if samples_per_step > 0. {
            (delta / samples_per_step).clamp(1e-7, 1.)
        } else {
            delta
        };
        (at(h, &mut registers) - at(-h, &mut registers)) / (2. * h)
    };
    let slope = Vec3::new(1., 1., r[scale].x / 16.);
    let dx = derivative(Vec2::X) * slope;
    let dy = derivative(Vec2::Y) * slope;
    let mut n = dx.cross(dy);
    if n.z < 0. {
        n = -n;
    }
    let n = n.try_normalize().unwrap_or(Vec3::Z);
    (n * 0.5 + 0.5).extend(0.)
}
