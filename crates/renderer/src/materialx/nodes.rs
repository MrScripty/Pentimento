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
            uv = self
                .c
                .emit(Op::Ternary(uv, tiling, offset, |p, s, o| p * s - o))?;
            if self.inputs.contains_key("realworldimagesize")
                || self.inputs.contains_key("realworldtilesize")
            {
                let size = self.value("realworldimagesize", "vector2", 1.)?;
                let tile = self.value("realworldtilesize", "vector2", 1.)?;
                uv = self
                    .c
                    .emit(Op::Ternary(uv, size, tile, |p, s, t| p / s * t))?;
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
            self.c.emit(Ternary(uv, scale, bias, |p, s, o| p * s - o))?
        } else {
            let center = self.value("center", "vector2", 0.)?;
            self.c.emit(Binary(uv, center, |p, c| p - c))?
        };
        if kind == "line" {
            let a = self.value("point1", "vector2", 0.25)?;
            let b = self.value("point2", "vector2", 0.75)?;
            let p = self.c.emit(Binary(coords, a, |p, a| p - a))?;
            let line = self.c.emit(Binary(b, a, |b, a| b - a))?;
            return Ok(Ternary(
                p,
                line,
                self.value("radius", "float", 0.1)?,
                patterns::line,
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
        let adjusted = self.c.emit(Ternary(rgb, hue, saturation, |rgb, h, s| {
            let mut hsv = rgb_to_hsv(rgb);
            hsv.x += h.x;
            let color = hsv_to_rgb(hsv).truncate();
            Vec3::splat(color.dot(LUMINANCE))
                .lerp(color, s.x)
                .extend(rgb.w)
        }))?;
        let gamma = self.value("gamma", "float", 1.)?;
        let gamma = self.c.emit(Binary(adjusted, gamma, |c, g| {
            (pow(c.abs(), g.recip()) * c.signum()).with_w(c.w)
        }))?;
        let lift = self.value("lift", "float", 0.)?;
        let gain = self.value("gain", "float", 1.)?;
        let corrected = self.c.emit(Ternary(gamma, lift, gain, |c, l, g| {
            ((c * (1. - l) + l) * g).with_w(c.w)
        }))?;
        let contrast = self.value("contrast", "float", 1.)?;
        let pivot = self.value("contrastpivot", "float", 0.5)?;
        let contrast = self.c.emit(Ternary(corrected, contrast, pivot, |c, k, p| {
            ((c - p) * k + p).with_w(c.w)
        }))?;
        Ok(Binary(
            contrast,
            self.value("exposure", "float", 0.)?,
            |c, e| (c * e.x.exp2()).with_w(c.w),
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
                        |p| Vec4::splat(noise::cell(p.truncate(), false))
                    } else {
                        |p| Vec4::splat(noise::cell(p.truncate(), true))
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
                |v, a, axis| {
                    let Some(axis) = axis.truncate().try_normalize() else {
                        return v;
                    };
                    let (s, c) = (-a.x.to_radians()).sin_cos();
                    let p = v.truncate();
                    (p * c + axis.cross(p) * s + axis * axis.dot(p) * (1. - c)).extend(0.)
                },
            ),
            "reflect" if t == "vector3" => Binary(
                self.input("in", t, Literal(Vec4::X))?,
                self.input("normal", t, Normal { world: true })?,
                |v, n| v - 2. * v.dot(n) * n,
            ),
            "rotate2d" if t == "vector2" => Binary(
                self.value("in", t, 0.)?,
                self.value("amount", "float", 0.)?,
                |p, a| pair(xy(p).rotate_angle(-a.x.to_radians())),
            ),
            "ramplr" | "ramptb" | "splitlr" | "splittb" => {
                let horizontal = kind.ends_with("lr");
                let uv = self.uv()?;
                let mut channel = self.c.emit(Unary(
                    uv,
                    if horizontal {
                        |p| Vec4::splat(p.x)
                    } else {
                        |p| Vec4::splat(p.y)
                    },
                ))?;
                if kind.starts_with("split") {
                    let center = self.value("center", "float", 0.5)?;
                    channel = self.c.emit(Binary(channel, center, |x, c| {
                        if x.x < c.x { Vec4::ZERO } else { Vec4::ONE }
                    }))?;
                }
                let a = self.value(if horizontal { "valuel" } else { "valuet" }, t, 0.)?;
                let b = self.value(if horizontal { "valuer" } else { "valueb" }, t, 0.)?;
                Ternary(a, b, channel, |a, b, p| a.lerp(b, p.x.clamp(0., 1.)))
            }
            "ramp4" => {
                let uv = self.uv()?;
                let mut row = |left, right| -> Result<Slot> {
                    let a = self.value(left, t, 0.)?;
                    let b = self.value(right, t, 0.)?;
                    self.c
                        .emit(Ternary(a, b, uv, |a, b, p| a.lerp(b, p.x.clamp(0., 1.))))
                };
                Ternary(
                    row("valuetl", "valuetr")?,
                    row("valuebl", "valuebr")?,
                    uv,
                    |a, b, p| a.lerp(b, p.y.clamp(0., 1.)),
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
                        "add" => |a, b| a + b,
                        "subtract" => |a, b| a - b,
                        "multiply" => |a, b| a * b,
                        "divide" => |a, b| a / b,
                        "min" => Vec4::min,
                        "max" => Vec4::max,
                        "modulo" => |a, b| a - b * (a / b).floor(),
                        "power" => pow,
                        "safepower" => |a, b| pow(a.abs(), b) * a.signum(),
                        _ => |a, b| Vec4::from_array(std::array::from_fn(|i| a[i].atan2(b[i]))),
                    },
                )
            }
            "refract" if t == "vector3" => Ternary(
                self.input("in", t, Literal(Vec4::X))?,
                self.input("normal", t, Normal { world: true })?,
                self.value("ior", "float", 1.)?,
                |i, n, eta| {
                    let d = i.dot(n);
                    let k = 1. - eta.x * eta.x * (1. - d * d);
                    if k < 0. {
                        Vec4::ZERO
                    } else {
                        i * eta.x - n * (eta.x * d + k.sqrt())
                    }
                },
            ),
            "fract" => Unary(self.value("in", t, 0.)?, |v| v - v.floor()),
            "trianglewave" if t == "float" => Unary(self.value("in", t, 0.)?, |v| {
                Vec4::splat(0.5) - (v.abs().fract() - 0.5).abs()
            }),
            "invert" => Binary(
                self.scalar_or("amount", t, 1.)?,
                self.value("in", t, 0.)?,
                |x, y| x - y,
            ),
            "absval" | "floor" | "ceil" | "round" | "sin" | "cos" | "tan" | "asin" | "acos"
            | "sqrt" | "ln" | "exp" | "sign" | "normalize" => {
                let v = self.value("in", t, if kind == "ln" { 1. } else { 0. })?;
                Unary(
                    v,
                    match kind {
                        "absval" => Vec4::abs,
                        "floor" => Vec4::floor,
                        "ceil" => Vec4::ceil,
                        "round" => Vec4::round,
                        "sin" => |v| v.map(f32::sin),
                        "cos" => |v| v.map(f32::cos),
                        "tan" => |v| v.map(f32::tan),
                        "asin" => |v| v.map(f32::asin),
                        "acos" => |v| v.map(f32::acos),
                        "sqrt" => |v| v.map(f32::sqrt),
                        "ln" => |v| v.map(f32::ln),
                        "exp" => |v| v.map(f32::exp),
                        "sign" => |v| v.map(|x| if x == 0. { 0. } else { x.signum() }),
                        _ => Vec4::normalize_or_zero,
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
                        |x, a, b| x.max(a).min(b)
                    } else {
                        |x, a, b| {
                            let p = ((x - a) / (b - a)).clamp(Vec4::ZERO, Vec4::ONE);
                            p * p * (3. - 2. * p)
                        }
                    },
                )
            }
            "remap" | "range" => {
                let value = self.value("in", t, 0.)?;
                let lo = self.scalar_or("inlow", t, 0.)?;
                let hi = self.scalar_or("inhigh", t, 1.)?;
                let mut p = self
                    .c
                    .emit(Ternary(value, lo, hi, |x, a, b| (x - a) / (b - a)))?;
                let clamp = if kind == "range" {
                    let gamma = self.scalar_or("gamma", t, 1.)?;
                    p = self.c.emit(Binary(p, gamma, |x, g| {
                        pow(x.abs(), g.recip()) * x.signum()
                    }))?;
                    Some(self.value("doclamp", "boolean", 0.)?)
                } else {
                    None
                };
                let a = self.scalar_or("outlow", t, 0.)?;
                let b = self.scalar_or("outhigh", t, 1.)?;
                let remap = Ternary(p, a, b, |p, a, b| a + (b - a) * p);
                if let Some(clamp) = clamp {
                    let value = self.c.emit(remap)?;
                    let bounded = self
                        .c
                        .emit(Ternary(value, a, b, |v, a, b| v.max(a).min(b)))?;
                    Ternary(
                        clamp,
                        value,
                        bounded,
                        |c, v, b| if c.x != 0. { b } else { v },
                    )
                } else {
                    remap
                }
            }
            "contrast" => Ternary(
                self.value("in", t, 0.)?,
                self.scalar_or("amount", t, 1.)?,
                self.scalar_or("pivot", t, 0.5)?,
                |x, a, p| (x - p) * a + p,
            ),
            "luminance" | "saturate" if t.starts_with("color") => {
                let input = self.value("in", t, 0.)?;
                let coeffs = self.input("lumacoeffs", "color3", Literal(LUMINANCE.extend(0.)))?;
                let grey = Binary(input, coeffs, |x, c| {
                    Vec4::splat(x.truncate().dot(c.truncate())).with_w(x.w)
                });
                if kind == "luminance" {
                    grey
                } else {
                    Ternary(
                        self.c.emit(grey)?,
                        input,
                        self.value("amount", "float", 1.)?,
                        |g, x, a| g.lerp(x, a.x),
                    )
                }
            }
            "rgbtohsv" | "hsvtorgb" if t.starts_with("color") => Unary(
                self.value("in", t, 0.)?,
                if kind == "rgbtohsv" {
                    rgb_to_hsv
                } else {
                    hsv_to_rgb
                },
            ),
            "hsvadjust" if t.starts_with("color") => Binary(
                self.value("in", t, 0.)?,
                self.input("amount", "vector3", Literal(Vec4::new(0., 1., 1., 0.)))?,
                |rgb, a| {
                    let h = rgb_to_hsv(rgb);
                    hsv_to_rgb(Vec4::new(h.x + a.x, h.y * a.y, h.z * a.z, h.w))
                },
            ),
            "premult" | "unpremult" if t == "color4" => Unary(
                self.input("in", t, Literal(Vec4::W))?,
                if kind == "premult" {
                    |c| (c * c.w).with_w(c.w)
                } else {
                    |c| (c / c.w).with_w(c.w)
                },
            ),
            "inside" | "outside" => Binary(
                self.value("in", t, 0.)?,
                self.value("mask", "float", if kind == "inside" { 1. } else { 0. })?,
                if kind == "inside" {
                    |x, m| x * m
                } else {
                    |x, m| x * (1. - m)
                },
            ),
            "over" | "in" | "out" | "mask" | "matte" | "disjointover" if t == "color4" => Ternary(
                self.value("fg", t, 0.)?,
                self.value("bg", t, 0.)?,
                self.value("mix", "float", 1.)?,
                match kind {
                    "over" => |f, b, m| b.lerp(f + b * (1. - f.w), m.x),
                    "in" => |f, b, m| b.lerp(f * b.w, m.x),
                    "mask" => |f, b, m| b.lerp(b * f.w, m.x),
                    "matte" => |f, b, m| b.lerp((f * f.w).with_w(f.w) + b * (1. - f.w), m.x),
                    "disjointover" => |f, b, m| {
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
                    _ => |f, b, m| b.lerp(f * (1. - b.w), m.x),
                },
            ),
            "burn" | "dodge" if t == "float" || t.starts_with("color") => Ternary(
                self.value("fg", t, 0.)?,
                self.value("bg", t, 0.)?,
                self.value("mix", "float", 1.)?,
                if kind == "burn" {
                    |f, b, m| {
                        Vec4::select(
                            f.abs().cmplt(Vec4::splat(f32::EPSILON)),
                            Vec4::ZERO,
                            b.lerp(1. - (1. - b) / f, m.x),
                        )
                    }
                } else {
                    |f, b, m| {
                        Vec4::select(
                            (Vec4::ONE - f).abs().cmplt(Vec4::splat(f32::EPSILON)),
                            Vec4::ZERO,
                            b.lerp(b / (1. - f), m.x),
                        )
                    }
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
                            "plus" => |a, b| a + b,
                            "minus" => |a, b| b - a,
                            "difference" => |a, b| (a - b).abs(),
                            "screen" => |a, b| a + b - a * b,
                            _ => |a, b| {
                                Vec4::select(
                                    b.cmplt(Vec4::splat(0.5)),
                                    2. * a * b,
                                    1. - 2. * (1. - a) * (1. - b),
                                )
                            },
                        },
                    ))?
                };
                Ternary(bg, value, mix, |a, b, f| a + (b - a) * f)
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
                        |a, b| Vec4::splat(a.distance(b))
                    } else {
                        |a, b| Vec4::splat(a.dot(b))
                    },
                )
            }
            "crossproduct" if t == "vector3" => Binary(
                self.value("in1", t, 0.)?,
                self.value("in2", t, 0.)?,
                |a, b| a.truncate().cross(b.truncate()).extend(0.),
            ),
            "magnitude" if t == "float" => {
                let (source, reg) = self.dynamic("in")?;
                if !source.starts_with("vector") {
                    return Err("expected vector".into());
                }
                Unary(reg, |v| Vec4::splat(v.length()))
            }
            "convert" => {
                let (source, reg) = self.dynamic("in")?;
                if matches!(source, "integer" | "boolean") {
                    return self.c.emit(Unary(reg, |v| Vec4::splat(v.x)));
                }
                if n == 1 && source != "float" {
                    return Err("use extract to select a scalar channel".into());
                }
                if source == "float" {
                    Swizzle(reg, [0; 4])
                } else if n == 4 && matches!(width(source)?, 2 | 3) {
                    Unary(reg, |v| v.with_w(1.))
                } else {
                    Unary(reg, |v| v)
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
                    ("color3", "color4") | ("vector3", "vector4") => {
                        Binary(a, self.value("in2", "float", 0.)?, |a, b| a.with_w(b.x))
                    }
                    ("vector2", "vector4") => {
                        Binary(a, self.value("in2", "vector2", 0.)?, |a, b| {
                            Vec4::new(a.x, a.y, b.x, b.y)
                        })
                    }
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
