//! MaterialX standard node signatures and lowering to register operations.
use super::*;
use texture::{Address, Texture};

fn pow(a: Vec4, b: Vec4) -> Vec4 {
    Vec4::from_array(std::array::from_fn(|i| a[i].powf(b[i])))
}

// Hue is in turns. Preserve scene-linear intensity and alpha, including
// highlights outside the display range.
fn rgb_to_hsv(rgb: Vec4) -> Vec4 {
    let v = rgb.truncate().max_element();
    let d = v - rgb.truncate().min_element();
    if d <= 0. || v <= 0. {
        return Vec4::new(0., 0., v, rgb.w);
    }
    let h = if v == rgb.x {
        (rgb.y - rgb.z) / d
    } else if v == rgb.y {
        2. + (rgb.z - rgb.x) / d
    } else {
        4. + (rgb.x - rgb.y) / d
    };
    Vec4::new((h / 6.).rem_euclid(1.), d / v, v, rgb.w)
}

pub(super) fn hsv_to_rgb(hsv: Vec4) -> Vec4 {
    let h = hsv.x.rem_euclid(1.) * 6.;
    let rgb = (Vec3::new(h - 3., h - 2., h - 4.).abs() * Vec3::new(1., -1., -1.)
        + Vec3::new(-1., 2., 2.))
    .clamp(Vec3::ZERO, Vec3::ONE);
    (hsv.z * Vec3::ONE.lerp(rgb, hsv.y)).extend(hsv.w)
}

impl<'a> Ports<'a, '_> {
    fn uv(&mut self) -> Result<Slot> {
        self.input("texcoord", "vector2", Op::Uv)
    }

    pub(super) fn dynamic(&mut self, id: &str) -> Result<(&'a str, Slot)> {
        let el = self
            .inputs
            .get(id)
            .ok_or_else(|| format!("missing input {id}"))?;
        let t = ty(*el)?;
        width(t)?;
        Ok((t, self.value(id, t, 0.)?))
    }

    fn scalar_or(&mut self, id: &str, t: &str, default: f32) -> Result<Slot> {
        let scalar = self
            .inputs
            .get(id)
            .is_some_and(|e| e.attribute("type") == Some("float"));
        self.value(id, if scalar { "float" } else { t }, default)
    }

    pub(super) fn texture_options(&mut self) -> Result<bool> {
        // Static images often carry the SDK defaults for sequence and layer
        // selection. Refuse non-defaults until those resources are available.
        for (id, kind, default) in [
            ("framerange", "string", ""),
            ("frameoffset", "integer", "0"),
            ("frameendaction", "string", "constant"),
        ] {
            if self.text(id, kind, default)? != default {
                return Err(format!("unsupported image {id}"));
            }
        }
        Ok(match self.text("filtertype", "string", "linear")? {
            "closest" => true,
            "linear" => false,
            _ => return Err("unsupported filter type".into()),
        })
    }

    pub(super) fn texture_source(&mut self, key: &str, t: &str) -> Result<texture::Source> {
        let input = *self.inputs.get(key).ok_or("missing image filename")?;
        let Uniform {
            value: file,
            source,
        } = self.uniform(key, "filename", "")?;
        if file.is_empty() {
            return Err("missing image filename".into());
        }
        let prefix = source
            .ancestors()
            .find_map(|n| n.attribute("fileprefix"))
            .unwrap_or_default();
        let key = format!("{prefix}{file}");
        let source = if input.has_attribute("colorspace") || self.node.has_attribute("colorspace") {
            input
        } else {
            source
        };
        let explicit = if t.starts_with("color")
            && !source.ancestors().any(|n| n.has_attribute("colorspace"))
        {
            None
        } else {
            Some(encoding(source, t)?)
        };
        let image = texture::Source::bind(self.c.images, &key, explicit)
            .map_err(|e| format!("{e} '{}'", label(&key)))?;
        Ok(image)
    }

    fn image(&mut self, t: &str) -> Result<Op> {
        if !self.text("layer", "string", "")?.is_empty() {
            return Err("unsupported image layer".into());
        }
        let image = self.texture_source("file", t)?;
        let nearest = self.texture_options()?;
        let default = self.value("default", t, 0.)?;
        let address = [
            Address::parse(self.text("uaddressmode", "string", "periodic")?)?,
            Address::parse(self.text("vaddressmode", "string", "periodic")?)?,
        ];
        let texture = Texture {
            image,
            nearest,
            address,
        };
        let mut uv = self.uv()?;
        if tag(self.node) == "tiledimage" {
            let tiling = self.value("uvtiling", "vector2", 1.)?;
            let offset = self.value("uvoffset", "vector2", 0.)?;
            uv = self.c.emit(Op::Ternary(
                uv,
                tiling,
                offset,
                three(|p, s, o| p * s - o, "a * b - c"),
            ))?;
            if self.inputs.contains_key("realworldimagesize")
                || self.inputs.contains_key("realworldtilesize")
            {
                let size = self.value("realworldimagesize", "vector2", 1.)?;
                let tile = self.value("realworldtilesize", "vector2", 1.)?;
                uv = self.c.emit(Op::Ternary(
                    uv,
                    size,
                    tile,
                    three(|p, s, t| p / s * t, "over(a, b) * c"),
                ))?;
            }
        }
        Ok(Op::Image(texture, uv, default))
    }

    fn pattern(&mut self, kind: &str) -> Result<Op> {
        use Op::{Binary, Ternary};
        use patterns::Pattern;
        let uv = self.uv()?;
        let grid = matches!(kind, "grid" | "crosshatch");
        let tiled = grid || kind.starts_with("tiled");
        let coords = if tiled {
            let scale = self.value("uvtiling", "vector2", 1.)?;
            let bias = self.value("uvoffset", "vector2", 0.)?;
            self.c.emit(Ternary(
                uv,
                scale,
                bias,
                three(|p, s, o| p * s - o, "a * b - c"),
            ))?
        } else {
            let center = self.value("center", "vector2", 0.)?;
            self.c
                .emit(Binary(uv, center, two(|p, c| p - c, "a - b")))?
        };
        if kind == "line" {
            let a = self.value("point1", "vector2", 0.25)?;
            let b = self.value("point2", "vector2", 0.75)?;
            let p = self.c.emit(Binary(coords, a, two(|p, a| p - a, "a - b")))?;
            let line = self.c.emit(Binary(b, a, two(|b, a| b - a, "a - b")))?;
            return Ok(Ternary(
                p,
                line,
                self.value("radius", "float", 0.1)?,
                three(patterns::line, "near_line(a, b, c)"),
            ));
        }
        let shape = match kind {
            "circle" | "tiledcircles" => Pattern::Circle,
            "hexagon" | "tiledhexagons" => Pattern::Hexagon,
            "cloverleaf" | "tiledcloverleafs" => Pattern::Cloverleaf,
            "grid" => Pattern::Grid,
            _ => Pattern::Crosshatch,
        };
        let size = if grid {
            self.value("thickness", "float", 0.05)?
        } else {
            self.value(if tiled { "size" } else { "radius" }, "float", 0.5)?
        };
        let staggered = tiled
            && match self.text("staggered", "boolean", "false")? {
                "true" => true,
                "false" => false,
                _ => return Err("invalid staggered flag".into()),
            };
        Ok(Op::Pattern {
            shape,
            coords,
            size,
            tiled,
            staggered,
        })
    }

    fn color_correct(&mut self, t: &str) -> Result<Op> {
        use Op::{Binary, Ternary};
        let rgb = self.input("in", t, Op::Literal(Vec4::ONE.with_w(0.)))?;
        let hue = self.value("hue", "float", 0.)?;
        let saturation = self.value("saturation", "float", 1.)?;
        let adjusted = self.c.emit(Ternary(
            rgb,
            hue,
            saturation,
            three(
                |rgb, h, s| {
                    let mut hsv = rgb_to_hsv(rgb);
                    hsv.x += h.x;
                    let color = hsv_to_rgb(hsv).truncate();
                    Vec3::splat(color.dot(LUMINANCE))
                        .lerp(color, s.x)
                        .extend(rgb.w)
                },
                "adjust_hue(a, b.x, c.x)",
            ),
        ))?;
        let gamma = self.value("gamma", "float", 1.)?;
        let gamma = self.c.emit(Binary(
            adjusted,
            gamma,
            two(
                |c, g| (pow(c.abs(), g.recip()) * c.signum()).with_w(c.w),
                "vec4f((root(abs(a), b) * signum(a)).xyz, a.w)",
            ),
        ))?;
        let lift = self.value("lift", "float", 0.)?;
        let gain = self.value("gain", "float", 1.)?;
        let corrected = self.c.emit(Ternary(
            gamma,
            lift,
            gain,
            three(
                |c, l, g| ((c * (1. - l) + l) * g).with_w(c.w),
                "vec4f(((a * (1.0 - b) + b) * c).xyz, a.w)",
            ),
        ))?;
        let contrast = self.value("contrast", "float", 1.)?;
        let pivot = self.value("contrastpivot", "float", 0.5)?;
        let contrast = self.c.emit(Ternary(
            corrected,
            contrast,
            pivot,
            three(
                |c, k, p| ((c - p) * k + p).with_w(c.w),
                "vec4f(((a - c) * b + c).xyz, a.w)",
            ),
        ))?;
        Ok(Binary(
            contrast,
            self.value("exposure", "float", 0.)?,
            two(
                |c, e| (c * e.x.exp2()).with_w(c.w),
                "vec4f((a * exp2(b.x)).xyz, a.w)",
            ),
        ))
    }

    pub(super) fn node(&mut self) -> Result<Slot> {
        use Op::*;
        let kind = tag(self.node);
        let t = ty(self.node)?;
        if matches!(kind, "separate2" | "separate3" | "separate4") && t == "multioutput" {
            let (source, reg) = self.dynamic("in")?;
            if width(source)? != usize::from(kind.as_bytes()[8] - b'0') {
                return Err("separate width mismatch".into());
            }
            return Ok(reg);
        }
        if matches!(t, "matrix33" | "matrix44") {
            return self.matrix_node(kind, t);
        }
        let n = width(t)?;
        let op = match kind {
            "transformmatrix" | "determinant" => self.matrix_result(kind, t)?,
            "constant" => return self.value("value", t, 0.),
            "ramp" | "ramp_gradient" if t == "color4" => return self.ramp(kind == "ramp_gradient"),
            "randomfloat" if t == "float" => self.random(false)?,
            "randomcolor" if t == "color3" => self.random(true)?,
            "unifiednoise2d" | "unifiednoise3d" if t == "float" => {
                self.unified(kind == "unifiednoise3d")?
            }
            "geompropvalue" => return self.property(t),
            "latlongimage" if t == "color3" => self.latlong()?,
            "triplanarprojection" if !matches!(t, "integer" | "boolean") => self.triplanar(t)?,
            "dot" => {
                self.text("note", "string", "")?;
                return self.value("in", t, 0.);
            }
            "ifgreater" | "ifgreatereq" | "ifequal" => self.conditional(kind, t)?,
            _ if matches!(t, "integer" | "boolean") => self.typed_scalar(kind, t)?,
            "switch" => self.switch(t)?,
            "texcoord" | "geomcolor"
                if (kind == "texcoord" && matches!(t, "vector2" | "vector3"))
                    || (kind == "geomcolor" && (t.starts_with("color") || t == "float")) =>
            {
                if self.text("index", "integer", "0")? != "0" {
                    return Err("only geometry set 0 is available".into());
                }
                if kind == "texcoord" { Uv } else { VertexColor }
            }
            "frame" if t == "float" => {
                let frame = match self.c.properties.get("pentimento:frame") {
                    Some(GeometryProperty::Float(v)) if v.is_finite() => *v,
                    Some(_) => return Err("expected finite float for pentimento:frame".into()),
                    None => 1.,
                };
                Literal(Vec4::splat(frame))
            }
            "time" if t == "float" => {
                // fps is explicitly unused by the 1.39 time definition.
                self.value("fps", "float", 24.)?;
                Time
            }
            "tangent" | "bitangent" if t == "vector3" => {
                if self.text("index", "integer", "0")? != "0" {
                    return Err("only tangent set 0 is available".into());
                }
                let world = match self.text("space", "string", "object")? {
                    "world" => true,
                    "object" => false,
                    _ => return Err("unsupported coordinate space".into()),
                };
                Tangent {
                    world,
                    bitangent: kind == "bitangent",
                }
            }
            "viewdirection" if t == "vector3" => {
                // From the viewer to the surface, unlike the directions of light here.
                let view = self.c.emit(View)?;
                let away = self.c.emit(Unary(view, one(|v| -v, "-a")))?;
                match self.text("space", "string", "world")? {
                    "world" => Swizzle(away, [0, 1, 2, 3]),
                    "object" | "model" => Transform(away, TransformKind::Vector, false),
                    _ => return Err("unsupported coordinate space".into()),
                }
            }
            "facingratio" if t == "float" => {
                let view = if self.inputs.contains_key("viewdirection") {
                    self.value("viewdirection", "vector3", 0.)?
                } else {
                    let view = self.c.emit(View)?;
                    self.c.emit(Unary(view, one(|v| -v, "-a")))?
                };
                let normal = self.input("normal", "vector3", Normal { world: true })?;
                let forward = self.text("faceforward", "boolean", "true")? == "true";
                let facing = self.c.emit(Binary(
                    view,
                    normal,
                    if forward {
                        two(
                            |v, n| Vec4::splat(v.truncate().dot(n.truncate()).abs()),
                            "vec4f(abs(dot(a.xyz, b.xyz)))",
                        )
                    } else {
                        two(
                            |v, n| Vec4::splat(-v.truncate().dot(n.truncate())),
                            "vec4f(-dot(a.xyz, b.xyz))",
                        )
                    },
                ))?;
                if self.text("invert", "boolean", "false")? == "true" {
                    Unary(facing, one(|v| 1. - v, "1.0 - a"))
                } else {
                    Swizzle(facing, [0; 4])
                }
            }
            "normal" | "position" if t == "vector3" => {
                let world = match self.text("space", "string", "object")? {
                    "world" => true,
                    "object" => false,
                    _ => return Err("unsupported coordinate space".into()),
                };
                if kind == "position" {
                    Position { world }
                } else {
                    Normal { world }
                }
            }
            "transformpoint" | "transformvector" | "transformnormal" if t == "vector3" => {
                let from = self.text("fromspace", "string", "")?;
                let to = self.text("tospace", "string", "")?;
                let (op, initial) = match kind {
                    "transformpoint" => (TransformKind::Point, Vec4::ZERO),
                    "transformvector" => (TransformKind::Vector, Vec4::ZERO),
                    _ => (TransformKind::Normal, Vec4::Z),
                };
                let value = self.input("in", t, Literal(initial))?;
                match (from, to) {
                    ("world", "object") => Transform(value, op, false),
                    ("object", "world") => Transform(value, op, true),
                    ("world", "world") | ("object", "object") => return Ok(value),
                    _ => return Err("expected explicit object or world transform spaces".into()),
                }
            }
            "hextiledimage" if matches!(t, "color3" | "color4") => self.hex(t)?,
            "hextilednormalmap" if t == "vector3" => self.hex(t)?,
            "blur" => self.blur(t)?,
            "bump" | "heighttonormal" if t == "vector3" => self.height(kind == "bump")?,
            "normalmap" if t == "vector3" => {
                if self.text("space", "string", "tangent")? != "tangent" {
                    return Err("expected tangent space".into());
                }
                let input = self.input("in", "vector3", Literal(Vec4::new(0.5, 0.5, 1., 0.)))?;
                let scale = self.scalar_or("scale", "vector2", 1.)?;
                self.normal_map(input, scale)?
            }
            "image" | "tiledimage" => self.image(t)?,
            "colorcorrect" if t.starts_with("color") => self.color_correct(t)?,
            "line" | "circle" | "hexagon" | "cloverleaf" if t == "float" => self.pattern(kind)?,
            "grid" | "crosshatch" | "tiledcircles" | "tiledcloverleafs" | "tiledhexagons"
                if t == "color3" =>
            {
                self.pattern(kind)?
            }
            "cellnoise2d" | "cellnoise3d" if t == "float" => {
                let coords = if kind == "cellnoise2d" {
                    self.uv()?
                } else {
                    self.input("position", "vector3", Position { world: false })?
                };
                Unary(
                    coords,
                    if kind == "cellnoise2d" {
                        one(
                            |p| Vec4::splat(noise::cell(p.truncate(), false)),
                            "vec4f(cell(a.xyz, false))",
                        )
                    } else {
                        one(
                            |p| Vec4::splat(noise::cell(p.truncate(), true)),
                            "vec4f(cell(a.xyz, true))",
                        )
                    },
                )
            }
            "worleynoise2d" | "worleynoise3d" if matches!(t, "float" | "vector2" | "vector3") => {
                let volume = kind == "worleynoise3d";
                let coords = if volume {
                    self.input("position", "vector3", Position { world: false })?
                } else {
                    self.uv()?
                };
                let jitter = self.value("jitter", "float", 1.)?;
                let solid = match self.text("style", "integer", "0")? {
                    "0" => false,
                    "1" => true,
                    _ => return Err("invalid Worley noise style".into()),
                };
                Worley {
                    coords,
                    jitter,
                    volume,
                    solid,
                    scalar: t == "float",
                }
            }
            "checkerboard" if t == "color3" => Checker(
                self.uv()?,
                self.value("uvtiling", "vector2", 8.)?,
                self.value("uvoffset", "vector2", 0.)?,
                self.value("color1", t, 1.)?,
                self.value("color2", t, 0.)?,
            ),
            "place2d" if t == "vector2" => {
                let trs = match self.text("operationorder", "integer", "0")? {
                    "0" => false,
                    "1" => true,
                    _ => return Err("invalid place2d order".into()),
                };
                Place(
                    self.value("texcoord", t, 0.)?,
                    self.value("pivot", t, 0.)?,
                    self.value("scale", t, 1.)?,
                    self.value("rotate", "float", 0.)?,
                    self.value("offset", t, 0.)?,
                    trs,
                )
            }
            "rotate3d" if t == "vector3" => Ternary(
                self.value("in", t, 0.)?,
                self.value("amount", "float", 0.)?,
                self.input("axis", t, Literal(Vec4::Y))?,
                finish::turning(),
            ),
            "reflect" if t == "vector3" => Binary(
                self.input("in", t, Literal(Vec4::X))?,
                self.input("normal", t, Normal { world: true })?,
                two(|v, n| v - 2. * v.dot(n) * n, "a - 2.0 * dot(a, b) * b"),
            ),
            "rotate2d" if t == "vector2" => Binary(
                self.value("in", t, 0.)?,
                self.value("amount", "float", 0.)?,
                two(
                    |p, a| pair(xy(p).rotate_angle(-a.x.to_radians())),
                    "vec4f(spun(a.xy, -radians(b.x)), 0.0, 0.0)",
                ),
            ),
            "ramplr" | "ramptb" | "splitlr" | "splittb" => {
                let horizontal = kind.ends_with("lr");
                let uv = self.uv()?;
                let mut channel = self.c.emit(Unary(
                    uv,
                    if horizontal {
                        one(|p| Vec4::splat(p.x), "vec4f(a.x)")
                    } else {
                        one(|p| Vec4::splat(p.y), "vec4f(a.y)")
                    },
                ))?;
                if kind.starts_with("split") {
                    let center = self.value("center", "float", 0.5)?;
                    channel = self.c.emit(Binary(
                        channel,
                        center,
                        two(
                            |x, c| {
                                if x.x < c.x { Vec4::ZERO } else { Vec4::ONE }
                            },
                            "vec4f(select(1.0, 0.0, a.x < b.x))",
                        ),
                    ))?;
                }
                let a = self.value(if horizontal { "valuel" } else { "valuet" }, t, 0.)?;
                let b = self.value(if horizontal { "valuer" } else { "valueb" }, t, 0.)?;
                Ternary(
                    a,
                    b,
                    channel,
                    three(
                        |a, b, p| a.lerp(b, p.x.clamp(0., 1.)),
                        "mix(a, b, clamp(c.x, 0.0, 1.0))",
                    ),
                )
            }
            "ramp4" => {
                let uv = self.uv()?;
                let mut row = |left, right| -> Result<Slot> {
                    let a = self.value(left, t, 0.)?;
                    let b = self.value(right, t, 0.)?;
                    self.c.emit(Ternary(
                        a,
                        b,
                        uv,
                        three(
                            |a, b, p| a.lerp(b, p.x.clamp(0., 1.)),
                            "mix(a, b, clamp(c.x, 0.0, 1.0))",
                        ),
                    ))
                };
                Ternary(
                    row("valuetl", "valuetr")?,
                    row("valuebl", "valuebr")?,
                    uv,
                    three(
                        |a, b, p| a.lerp(b, p.y.clamp(0., 1.)),
                        "mix(a, b, clamp(c.y, 0.0, 1.0))",
                    ),
                )
            }
            "noise2d" | "noise3d" | "fractal2d" | "fractal3d" => {
                let volume = kind.ends_with("3d");
                let fractal = kind.starts_with("fractal");
                let coords = if !volume {
                    self.uv()?
                } else {
                    self.input("position", "vector3", Position { world: false })?
                };
                let amplitude = self.scalar_or(
                    "amplitude",
                    match t {
                        "color3" => "vector3",
                        "color4" => "vector4",
                        _ => t,
                    },
                    1.,
                )?;
                let (pivot, octaves, lacunarity, diminish) = if fractal {
                    let octaves = self.octaves()?;
                    (
                        self.c.emit(Literal(Vec4::ZERO))?,
                        octaves,
                        self.value("lacunarity", "float", 2.)?,
                        self.value("diminish", "float", 0.5)?,
                    )
                } else {
                    let pivot = self.value("pivot", "float", 0.)?;
                    (pivot, 1, pivot, pivot)
                };
                Noise {
                    volume,
                    fractal,
                    channels: n,
                    coords,
                    amplitude,
                    pivot,
                    octaves,
                    lacunarity,
                    diminish,
                }
            }
            "add" | "subtract" | "multiply" | "divide" | "modulo" | "min" | "max" | "power"
            | "safepower" | "atan2" => {
                let modern_atan =
                    kind == "atan2" && self.c.root.attribute("version") == Some("1.39");
                let a = self.value(if modern_atan { "iny" } else { "in1" }, t, 0.)?;
                let default = if matches!(kind, "add" | "subtract" | "min" | "max") {
                    0.
                } else {
                    1.
                };
                let b = self.scalar_or(if modern_atan { "inx" } else { "in2" }, t, default)?;
                Binary(
                    a,
                    b,
                    match kind {
                        "add" => two(|a, b| a + b, "a + b"),
                        "subtract" => two(|a, b| a - b, "a - b"),
                        "multiply" => two(|a, b| a * b, "a * b"),
                        "divide" => two(|a, b| a / b, "over(a, b)"),
                        "min" => two(Vec4::min, "min(a, b)"),
                        "max" => two(Vec4::max, "max(a, b)"),
                        "modulo" => {
                            two(|a, b| a - b * (a / b).floor(), "a - b * floor(over(a, b))")
                        }
                        "power" => two(pow, "power(a, b)"),
                        "safepower" => two(
                            |a, b| pow(a.abs(), b) * a.signum(),
                            "power(abs(a), b) * signum(a)",
                        ),
                        _ => two(
                            |a, b| Vec4::from_array(std::array::from_fn(|i| a[i].atan2(b[i]))),
                            "angle_of(a, b)",
                        ),
                    },
                )
            }
            "refract" if t == "vector3" => Ternary(
                self.input("in", t, Literal(Vec4::X))?,
                self.input("normal", t, Normal { world: true })?,
                self.value("ior", "float", 1.)?,
                three(
                    |i, n, eta| {
                        let d = i.dot(n);
                        let k = 1. - eta.x * eta.x * (1. - d * d);
                        if k < 0. {
                            Vec4::ZERO
                        } else {
                            i * eta.x - n * (eta.x * d + k.sqrt())
                        }
                    },
                    "bend(a, b, c.x)",
                ),
            ),
            "fract" => Unary(
                self.value("in", t, 0.)?,
                one(|v| v - v.floor(), "a - floor(a)"),
            ),
            "trianglewave" if t == "float" => Unary(
                self.value("in", t, 0.)?,
                one(
                    |v| Vec4::splat(0.5) - (v.abs().fract() - 0.5).abs(),
                    "vec4f(0.5) - abs(abs(a) - floor(abs(a)) - 0.5)",
                ),
            ),
            "invert" => Binary(
                self.scalar_or("amount", t, 1.)?,
                self.value("in", t, 0.)?,
                two(|x, y| x - y, "a - b"),
            ),
            "absval" | "floor" | "ceil" | "round" | "sin" | "cos" | "tan" | "asin" | "acos"
            | "sqrt" | "ln" | "exp" | "sign" | "normalize" => {
                let v = self.value("in", t, if kind == "ln" { 1. } else { 0. })?;
                Unary(
                    v,
                    match kind {
                        "absval" => one(Vec4::abs, "abs(a)"),
                        "floor" => one(Vec4::floor, "floor(a)"),
                        "ceil" => one(Vec4::ceil, "ceil(a)"),
                        "round" => one(Vec4::round, "rounded(a)"),
                        "sin" => one(|v| v.map(f32::sin), "sin(a)"),
                        "cos" => one(|v| v.map(f32::cos), "cos(a)"),
                        "tan" => one(|v| v.map(f32::tan), "tan(a)"),
                        "asin" => one(
                            |v| v.map(f32::asin),
                            "select(vec4f(0.0), asin(clamp(a, vec4f(-1.0), vec4f(1.0))), abs(a) <= vec4f(1.0))",
                        ),
                        "acos" => one(
                            |v| v.map(f32::acos),
                            "select(vec4f(0.0), acos(clamp(a, vec4f(-1.0), vec4f(1.0))), abs(a) <= vec4f(1.0))",
                        ),
                        "sqrt" => one(|v| v.map(f32::sqrt), "sqrt(max(a, vec4f(0.0)))"),
                        "ln" => one(
                            |v| v.map(f32::ln),
                            "select(vec4f(0.0), log(max(a, vec4f(1e-38))), a > vec4f(0.0))",
                        ),
                        "exp" => one(
                            |v| v.map(f32::exp),
                            "select(exp(min(a, vec4f(88.0))), vec4f(0.0), a > vec4f(88.722))",
                        ),
                        "sign" => one(
                            |v| v.map(|x| if x == 0. { 0. } else { x.signum() }),
                            "sign(a)",
                        ),
                        _ => one(Vec4::normalize_or_zero, "unit4(a)"),
                    },
                )
            }
            "clamp" | "smoothstep" => {
                let v = self.value("in", t, 0.)?;
                let low = self.scalar_or("low", t, 0.)?;
                let high = self.scalar_or("high", t, 1.)?;
                Ternary(
                    v,
                    low,
                    high,
                    if kind == "clamp" {
                        three(|x, a, b| x.max(a).min(b), "min(max(a, b), c)")
                    } else {
                        three(
                            |x, a, b| {
                                let p = ((x - a) / (b - a)).clamp(Vec4::ZERO, Vec4::ONE);
                                p * p * (3. - 2. * p)
                            },
                            "ease(a, b, c)",
                        )
                    },
                )
            }
            "remap" | "range" => {
                let value = self.value("in", t, 0.)?;
                let lo = self.scalar_or("inlow", t, 0.)?;
                let hi = self.scalar_or("inhigh", t, 1.)?;
                let mut p = self.c.emit(Ternary(
                    value,
                    lo,
                    hi,
                    three(|x, a, b| (x - a) / (b - a), "over(a - b, c - b)"),
                ))?;
                let clamp = if kind == "range" {
                    let gamma = self.scalar_or("gamma", t, 1.)?;
                    p = self.c.emit(Binary(
                        p,
                        gamma,
                        two(
                            |x, g| pow(x.abs(), g.recip()) * x.signum(),
                            "root(abs(a), b) * signum(a)",
                        ),
                    ))?;
                    Some(self.value("doclamp", "boolean", 0.)?)
                } else {
                    None
                };
                let a = self.scalar_or("outlow", t, 0.)?;
                let b = self.scalar_or("outhigh", t, 1.)?;
                let remap = Ternary(p, a, b, three(|p, a, b| a + (b - a) * p, "b + (c - b) * a"));
                if let Some(clamp) = clamp {
                    let value = self.c.emit(remap)?;
                    let bounded = self.c.emit(Ternary(
                        value,
                        a,
                        b,
                        three(|v, a, b| v.max(a).min(b), "min(max(a, b), c)"),
                    ))?;
                    Ternary(
                        clamp,
                        value,
                        bounded,
                        three(
                            |c, v, b| if c.x != 0. { b } else { v },
                            "select(b, c, a.x != 0.0)",
                        ),
                    )
                } else {
                    remap
                }
            }
            "contrast" => Ternary(
                self.value("in", t, 0.)?,
                self.scalar_or("amount", t, 1.)?,
                self.scalar_or("pivot", t, 0.5)?,
                three(|x, a, p| (x - p) * a + p, "(a - c) * b + c"),
            ),
            "luminance" | "saturate" if t.starts_with("color") => {
                let input = self.value("in", t, 0.)?;
                let coeffs = self.input("lumacoeffs", "color3", Literal(LUMINANCE.extend(0.)))?;
                let grey = Binary(
                    input,
                    coeffs,
                    two(
                        |x, c| Vec4::splat(x.truncate().dot(c.truncate())).with_w(x.w),
                        "vec4f(vec3f(dot(a.xyz, b.xyz)), a.w)",
                    ),
                );
                if kind == "luminance" {
                    grey
                } else {
                    Ternary(
                        self.c.emit(grey)?,
                        input,
                        self.value("amount", "float", 1.)?,
                        three(|g, x, a| g.lerp(x, a.x), "mix(a, b, c.x)"),
                    )
                }
            }
            "rgbtohsv" | "hsvtorgb" if t.starts_with("color") => Unary(
                self.value("in", t, 0.)?,
                if kind == "rgbtohsv" {
                    one(rgb_to_hsv, "rgb_to_hsv(a)")
                } else {
                    one(hsv_to_rgb, "hsv_to_rgb(a)")
                },
            ),
            "hsvadjust" if t.starts_with("color") => Binary(
                self.value("in", t, 0.)?,
                self.input("amount", "vector3", Literal(Vec4::new(0., 1., 1., 0.)))?,
                two(
                    |rgb, a| {
                        let h = rgb_to_hsv(rgb);
                        hsv_to_rgb(Vec4::new(h.x + a.x, h.y * a.y, h.z * a.z, h.w))
                    },
                    "adjust_hsv(a, b)",
                ),
            ),
            "premult" | "unpremult" if t == "color4" => Unary(
                self.input("in", t, Literal(Vec4::W))?,
                if kind == "premult" {
                    one(|c| (c * c.w).with_w(c.w), "vec4f(a.xyz * a.w, a.w)")
                } else {
                    one(
                        |c| (c / c.w).with_w(c.w),
                        "vec4f(over(a, vec4f(a.w)).xyz, a.w)",
                    )
                },
            ),
            "inside" | "outside" => Binary(
                self.value("in", t, 0.)?,
                self.value("mask", "float", if kind == "inside" { 1. } else { 0. })?,
                if kind == "inside" {
                    two(|x, m| x * m, "a * b")
                } else {
                    two(|x, m| x * (1. - m), "a * (1.0 - b)")
                },
            ),
            "over" | "in" | "out" | "mask" | "matte" | "disjointover" if t == "color4" => Ternary(
                self.value("fg", t, 0.)?,
                self.value("bg", t, 0.)?,
                self.value("mix", "float", 1.)?,
                match kind {
                    "over" => three(
                        |f, b, m| b.lerp(f + b * (1. - f.w), m.x),
                        "mix(b, a + b * (1.0 - a.w), c.x)",
                    ),
                    "in" => three(|f, b, m| b.lerp(f * b.w, m.x), "mix(b, a * b.w, c.x)"),
                    "mask" => three(|f, b, m| b.lerp(b * f.w, m.x), "mix(b, b * a.w, c.x)"),
                    "matte" => three(
                        |f, b, m| b.lerp((f * f.w).with_w(f.w) + b * (1. - f.w), m.x),
                        "mix(b, vec4f(a.xyz * a.w, a.w) + b * (1.0 - a.w), c.x)",
                    ),
                    "disjointover" => three(
                        |f, b, m| {
                            let sum = f.w + b.w;
                            let combined = if sum <= 1. {
                                f + b
                            } else if b.w.abs() < f32::EPSILON {
                                Vec4::W
                            } else {
                                (f + b * ((1. - f.w) / b.w)).with_w(1.)
                            };
                            b.lerp(combined, m.x)
                        },
                        "over_disjoint(a, b, c.x)",
                    ),
                    _ => three(
                        |f, b, m| b.lerp(f * (1. - b.w), m.x),
                        "mix(b, a * (1.0 - b.w), c.x)",
                    ),
                },
            ),
            "burn" | "dodge" if t == "float" || t.starts_with("color") => Ternary(
                self.value("fg", t, 0.)?,
                self.value("bg", t, 0.)?,
                self.value("mix", "float", 1.)?,
                if kind == "burn" {
                    three(
                        |f, b, m| {
                            Vec4::select(
                                f.abs().cmplt(Vec4::splat(f32::EPSILON)),
                                Vec4::ZERO,
                                b.lerp(1. - (1. - b) / f, m.x),
                            )
                        },
                        "select(mix(b, 1.0 - over(1.0 - b, a), c.x), vec4f(0.0), abs(a) < vec4f(EPSILON))",
                    )
                } else {
                    three(
                        |f, b, m| {
                            Vec4::select(
                                (Vec4::ONE - f).abs().cmplt(Vec4::splat(f32::EPSILON)),
                                Vec4::ZERO,
                                b.lerp(b / (1. - f), m.x),
                            )
                        },
                        "select(mix(b, over(b, 1.0 - a), c.x), vec4f(0.0), abs(1.0 - a) < vec4f(EPSILON))",
                    )
                },
            ),
            "mix" | "plus" | "minus" | "difference" | "screen" | "overlay" => {
                let fg = self.value("fg", t, 0.)?;
                let bg = self.value("bg", t, 0.)?;
                let mix = self.scalar_or("mix", t, if kind == "mix" { 0. } else { 1. })?;
                let value = if kind == "mix" {
                    fg
                } else {
                    self.c.emit(Binary(
                        fg,
                        bg,
                        match kind {
                            "plus" => two(|a, b| a + b, "a + b"),
                            "minus" => two(|a, b| b - a, "b - a"),
                            "difference" => two(|a, b| (a - b).abs(), "abs(a - b)"),
                            "screen" => two(|a, b| a + b - a * b, "a + b - a * b"),
                            _ => two(|a, b| {
                                Vec4::select(
                                    b.cmplt(Vec4::splat(0.5)),
                                    2. * a * b,
                                    1. - 2. * (1. - a) * (1. - b),
                                )
                            }, "select(1.0 - 2.0 * (1.0 - a) * (1.0 - b), 2.0 * a * b, b < vec4f(0.5))"),
                        },
                    ))?
                };
                Ternary(
                    bg,
                    value,
                    mix,
                    three(|a, b, f| a + (b - a) * f, "a + (b - a) * c"),
                )
            }
            "dotproduct" | "distance" if t == "float" => {
                let (source, reg) = self.dynamic("in1")?;
                if !source.starts_with("vector") {
                    return Err("expected vector".into());
                }
                Binary(
                    reg,
                    self.value("in2", source, 0.)?,
                    if kind == "distance" {
                        two(|a, b| Vec4::splat(a.distance(b)), "vec4f(distance(a, b))")
                    } else {
                        two(|a, b| Vec4::splat(a.dot(b)), "vec4f(dot(a, b))")
                    },
                )
            }
            "crossproduct" if t == "vector3" => Binary(
                self.value("in1", t, 0.)?,
                self.value("in2", t, 0.)?,
                two(
                    |a, b| a.truncate().cross(b.truncate()).extend(0.),
                    "vec4f(cross(a.xyz, b.xyz), 0.0)",
                ),
            ),
            "magnitude" if t == "float" => {
                let (source, reg) = self.dynamic("in")?;
                if !source.starts_with("vector") {
                    return Err("expected vector".into());
                }
                Unary(reg, one(|v| Vec4::splat(v.length()), "vec4f(length(a))"))
            }
            "convert" => {
                let (source, reg) = self.dynamic("in")?;
                if matches!(source, "integer" | "boolean") {
                    return self
                        .c
                        .emit(Unary(reg, one(|v| Vec4::splat(v.x), "vec4f(a.x)")));
                }
                if n == 1 && source != "float" {
                    return Err("use extract to select a scalar channel".into());
                }
                if source == "float" {
                    Swizzle(reg, [0; 4])
                } else if n == 4 && matches!(width(source)?, 2 | 3) {
                    Unary(reg, one(|v| v.with_w(1.), "vec4f(a.xyz, 1.0)"))
                } else {
                    Unary(reg, one(|v| v, "a"))
                }
            }
            "swizzle" => {
                let (source, reg) = self.dynamic("in")?;
                let channels = self.text("channels", "string", "")?;
                return self.swizzle(reg, source, channels, t);
            }
            "extract" if t == "float" => {
                let (source, reg) = self.dynamic("in")?;
                let idx = self
                    .text("index", "integer", "0")?
                    .parse::<usize>()
                    .map_err(|_| "invalid channel index")?;
                if idx >= width(source)? {
                    return Err("channel outside input".into());
                }
                Swizzle(reg, [idx; 4])
            }
            "combine2" if n == 4 => {
                let (first, a) = self.dynamic("in1")?;
                match (first, t) {
                    ("color3", "color4") | ("vector3", "vector4") => Binary(
                        a,
                        self.value("in2", "float", 0.)?,
                        two(|a, b| a.with_w(b.x), "vec4f(a.xyz, b.x)"),
                    ),
                    ("vector2", "vector4") => Binary(
                        a,
                        self.value("in2", "vector2", 0.)?,
                        two(|a, b| Vec4::new(a.x, a.y, b.x, b.y), "vec4f(a.xy, b.xy)"),
                    ),
                    _ => return Err("invalid combine2 inputs".into()),
                }
            }
            "combine2" | "combine3" | "combine4" if n == usize::from(kind.as_bytes()[7] - b'0') => {
                let mut slots = [0; 4];
                for (i, id) in ["in1", "in2", "in3", "in4"].iter().take(n).enumerate() {
                    slots[i] = self.value(id, "float", 0.)?;
                }
                Combine(slots)
            }
            _ => return Err(format!("unsupported node or result type '{}'", label(kind))),
        };
        self.c.emit(op)
    }
}
