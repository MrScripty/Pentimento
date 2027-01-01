//! MaterialX standard graph expansions for ramps, unified noise and random ranges.
use super::nodes::hsv_to_rgb;
use super::*;

pub(in crate::materialx) struct Gradient {
    pub(in crate::materialx) x: Slot,
    pub(in crate::materialx) bounds: [Slot; 2],
    pub(in crate::materialx) colors: [Slot; 2],
    pub(in crate::materialx) previous: Slot,
    pub(in crate::materialx) method: Slot,
    pub(in crate::materialx) index: Slot,
    pub(in crate::materialx) count: Slot,
}

impl Gradient {
    pub(in crate::materialx) fn eval(&self, r: &[Vec4]) -> Vec4 {
        let [start, end] = self.bounds.map(|i| r[i].x);
        let x = r[self.x].x;
        if r[self.index].x > r[self.count].x || x <= start {
            return r[self.previous];
        }
        let [a, b] = self.colors.map(|i| r[i]);
        let t = if x >= end {
            1.
        } else {
            (x - start) / (end - start)
        };
        match r[self.method].x as usize {
            0 => a.lerp(b, t),
            1 => a.lerp(b, t * t * (3. - 2. * t)),
            2 => {
                if x < end {
                    a
                } else {
                    b
                }
            }
            _ => Vec4::ZERO,
        }
    }
}

pub(in crate::materialx) struct Unified {
    pub(in crate::materialx) coordinates: Slot,
    pub(in crate::materialx) volume: bool,
    pub(in crate::materialx) jitter: Slot,
    pub(in crate::materialx) mode: Slot,
    pub(in crate::materialx) style: Slot,
    pub(in crate::materialx) octaves: usize,
    pub(in crate::materialx) lacunarity: Slot,
    pub(in crate::materialx) diminish: Slot,
}

impl Unified {
    pub(in crate::materialx) fn eval(&self, r: &[Vec4]) -> Vec4 {
        let p = r[self.coordinates].truncate();
        let jitter = r[self.jitter].x;
        let mode = r[self.mode].x as usize;
        if mode == 2 {
            return Vec4::splat(
                patterns::worley(p, jitter, self.volume, r[self.style].x == 1., true).x,
            );
        }
        let angle = (jitter - 1.) * 90_000.;
        let p = if self.volume {
            let axis = Vec3::new(0.1, 1., 0.).normalize();
            glam::Quat::from_axis_angle(axis, -angle.to_radians()) * p
        } else if mode == 3 {
            // The 2D definition uses a Z slice of the 3D fractal.
            p.with_z(angle)
        } else {
            p.truncate().rotate_angle(-angle.to_radians()).extend(0.)
        };
        let x = match mode {
            0 => 0.5 * noise::field(p, self.volume, 1, 1, 1., 1., false).x + 0.5,
            1 => noise::cell(p, self.volume),
            3 => {
                noise::field(
                    p,
                    true,
                    1,
                    self.octaves,
                    r[self.lacunarity].x,
                    r[self.diminish].x,
                    true,
                )
                .x
            }
            _ => 0.,
        };
        Vec4::splat(x)
    }
}

impl Ports<'_, '_> {
    pub(super) fn octaves(&mut self) -> Result<usize> {
        self.text("octaves", "integer", "3")?
            .parse::<usize>()
            .ok()
            .filter(|n| (1..=16).contains(n))
            .ok_or_else(|| "expected 1 to 16 octaves".into())
    }

    pub(super) fn unified(&mut self, volume: bool) -> Result<Op> {
        let (coords, t) = if volume {
            (
                self.input("position", "vector3", Op::Position { world: false })?,
                "vector3",
            )
        } else {
            (self.input("texcoord", "vector2", Op::Uv)?, "vector2")
        };
        let freq = self.value("freq", t, 1.)?;
        let offset = self.value("offset", t, 0.)?;
        let coordinates = self.c.emit(Op::Ternary(
            coords,
            freq,
            offset,
            three(|p, f, o| p * f + o, "a * b + c"),
        ))?;
        let field = Unified {
            coordinates,
            volume,
            jitter: self.value("jitter", "float", 1.)?,
            mode: self.value("type", "integer", 0.)?,
            style: self.value("style", "integer", 0.)?,
            octaves: self.octaves()?,
            lacunarity: self.value("lacunarity", "float", 2.)?,
            diminish: self.value("diminish", "float", 0.5)?,
        };
        let value = self.c.emit(Op::Unified(field))?;
        let lo = self.value("outmin", "float", 0.)?;
        let hi = self.value("outmax", "float", 1.)?;
        let clamp = self.value("clampoutput", "boolean", 1.)?;
        let mapped = self.c.emit(Op::Ternary(
            value,
            lo,
            hi,
            three(|v, a, b| a + (b - a) * v, "b + (c - b) * a"),
        ))?;
        let bounded = self.c.emit(Op::Ternary(
            mapped,
            lo,
            hi,
            three(|v, a, b| v.max(a).min(b), "min(max(a, b), c)"),
        ))?;
        Ok(Op::Select(
            clamp,
            clamp,
            bounded,
            mapped,
            test(|x, _| x.x != 0., "a.x != 0.0"),
        ))
    }

    pub(super) fn random(&mut self, color: bool) -> Result<Op> {
        let t = self
            .inputs
            .get("in")
            .map(|port| ty(*port))
            .transpose()?
            .unwrap_or("float");
        let key = self.value("in", t, 0.)?;
        let key = match t {
            "float" => self
                .c
                .emit(Op::Unary(key, one(|x| x * 4096., "a * 4096.0")))?,
            "integer" => key,
            _ => return Err("random input must be integer or float".into()),
        };
        let seed = self.value("seed", "integer", 0.)?;
        let random = two(
            |key, s| Vec4::splat(noise::cell(Vec3::new(key.x, s.x, 0.), false)),
            "vec4f(cell(vec3f(a.x, b.x, 0.0), false))",
        );
        if !color {
            let x = self.c.emit(Op::Binary(key, seed, random))?;
            let low = self.value("min", "float", 0.)?;
            let high = self.value("max", "float", 1.)?;
            return Ok(Op::Ternary(
                x,
                low,
                high,
                three(
                    |x, a, b| a.lerp(b, x.x).max(a).min(b),
                    "min(max(mix(b, c, a.x), b), c)",
                ),
            ));
        }
        let mut hsv = [0; 3];
        for (i, (name, offset, low)) in [
            ("hue", 413.3, 0.),
            ("saturation", 1522.4, 0.825),
            ("brightness", 1813.8, 1.),
        ]
        .into_iter()
        .enumerate()
        {
            let offset = self.c.emit(Op::Literal(Vec4::splat(offset)))?;
            let s = self.c.emit(Op::Binary(
                seed,
                offset,
                two(|s, d| (s + d).ceil(), "ceil(a + b)"),
            ))?;
            let x = self.c.emit(Op::Binary(key, s, random))?;
            let a = self.value(&format!("{name}low"), "float", low)?;
            let b = self.value(&format!("{name}high"), "float", 1.)?;
            hsv[i] = self.c.emit(Op::Ternary(
                x,
                a,
                b,
                three(|x, a, b| a.lerp(b, x.x), "mix(b, c, a.x)"),
            ))?;
        }
        Ok(Op::Ternary(
            hsv[0],
            hsv[1],
            hsv[2],
            three(
                |h, s, v| hsv_to_rgb(Vec4::new(h.x, s.x, v.x, 0.)),
                "hsv_to_rgb(vec4f(a.x, b.x, c.x, 0.0))",
            ),
        ))
    }

    pub(super) fn ramp(&mut self, single: bool) -> Result<Slot> {
        let method = self.value("interpolation", "integer", 1.)?;
        let count = self.value("num_intervals", "integer", 2.)?;
        let mut a = self.value("interval1", "float", 0.)?;
        let mut color = self.input("color1", "color4", Op::Literal(Vec4::W))?;
        let mut previous = if single {
            self.input("prev_color", "color4", Op::Literal(Vec4::W))?
        } else {
            color
        };
        let x = if single {
            self.value("x", "float", 0.)?
        } else {
            let uv = self.input("texcoord", "vector2", Op::Uv)?;
            let mode = self.value("type", "integer", 0.)?;
            self.c.emit(Op::Binary(
                uv,
                mode,
                two(
                    |p, m| {
                        let v = xy(p) - 0.5;
                        Vec4::splat(match m.x as usize {
                            0 => p.x,
                            1 => v.y.atan2(v.x) / std::f32::consts::TAU + 0.5,
                            // Match the rounded factor in the SDK ramp graph.
                            2 => v.length() * (1414. / 1000.),
                            3 => v.abs().max_element() * 2.,
                            _ => 0.,
                        })
                    },
                    "vec4f(ramp_place(a.xy, b.x))",
                ),
            ))?
        };
        for i in 1..=if single { 1 } else { 9 } {
            let index = if single {
                self.value("interval_num", "integer", 1.)?
            } else {
                self.c.emit(Op::Literal(scalar::integer(i)))?
            };
            let b = self.value(&format!("interval{}", i + 1), "float", 1.)?;
            let next = self.value(&format!("color{}", i + 1), "color4", 1.)?;
            previous = self.c.emit(Op::Gradient(Gradient {
                x,
                bounds: [a, b],
                colors: [color, next],
                previous,
                method,
                index,
                count,
            }))?;
            (a, color) = (b, next);
        }
        Ok(previous)
    }
}
