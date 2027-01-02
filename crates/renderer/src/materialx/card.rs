//! Write compiled graphs in the language of the graphics card. Each register becomes one
//! value with the same rules as in [`Program::run`]. The functions that the text calls are
//! in `gpu/path/graph.wgsl`.
use super::graph::hex::{Hex, Mode};
use super::graph::matrix::Matrix;
use super::patterns::Pattern;
use super::texture::{Address, Source, Texture};
use super::*;
use std::collections::HashMap;
use std::fmt::Write;

/// A picture with the meaning of its numbers.
pub(crate) type Bound<'a> = (&'a Arc<DynamicImage>, Encoding);

/// The text of some graphs, and the pictures that they read.
pub(crate) struct Writer<'a> {
    space: ColorSpace,
    /// The first picture of graphs on the card.
    first: usize,
    pictures: Vec<Bound<'a>>,
    text: String,
    graphs: Vec<&'a MaterialX>,
    /// Numbers that the text reads, so that another number does not change the text, which
    /// takes seconds to compile. With the graph and the register of each.
    numbers: Vec<Vec4>,
    places: HashMap<(usize, Slot), usize>,
}

/// What [`Writer::finish`] returns.
pub(crate) struct Written<'a> {
    pub text: String,
    pub pictures: Vec<Bound<'a>>,
    /// The values behind group 1, binding 4, which is missing without any.
    pub numbers: Vec<Vec4>,
}

/// As many as every card can bind at once. Further ones stay in the text.
const MOST_NUMBERS: usize = 4096;

/// Texels as the card keeps them.
pub(crate) enum Texels {
    /// Bytes, which may be encoded as sRGB, and may still be colors of Rec. 709.
    Bytes {
        rgba: Vec<u8>,
        srgb: bool,
        rec709: bool,
    },
    Numbers(Vec<Vec4>),
}

pub(crate) fn texels(&(image, encoding): &Bound, space: ColorSpace) -> Texels {
    use rayon::prelude::*;
    let bytes = match &**image {
        DynamicImage::ImageLuma8(_)
        | DynamicImage::ImageLumaA8(_)
        | DynamicImage::ImageRgb8(_)
        | DynamicImage::ImageRgba8(_) => match encoding {
            Encoding::Raw => Some((false, false)),
            Encoding::Srgb => Some((true, true)),
            Encoding::Linear(from) if from == space => Some((false, false)),
            Encoding::Linear(ColorSpace::Rec709) => Some((false, true)),
            _ => None,
        },
        _ => None,
    };
    if let Some((srgb, rec709)) = bytes {
        return Texels::Bytes {
            rgba: image.to_rgba8().into_raw(),
            srgb,
            rec709,
        };
    }
    let (w, h) = (image.width(), image.height());
    let texel = |i: u32| Texture::linear_texel(encoding, image, i % w, i / w, space);
    Texels::Numbers((0..w * h).into_par_iter().map(texel).collect())
}

fn number(v: f32) -> String {
    // Bits keep every number, also those that the language has no spelling for.
    if v.is_finite() {
        format!("{v:?}f")
    } else {
        "0.0f".into()
    }
}

fn literal(v: Vec4) -> String {
    let [x, y, z, w] = v.to_array().map(number);
    format!("vec4f({x}, {y}, {z}, {w})")
}

fn mode(address: &Address) -> u32 {
    match address {
        Address::Periodic => 0,
        Address::Constant => 1,
        Address::Clamp => 2,
        Address::Mirror => 3,
    }
}

fn matrix(i: Slot) -> String {
    format!("mat4x4f(r{i}, r{}, r{}, r{})", i + 1, i + 2, i + 3)
}

impl MaterialX {
    /// Whether nothing shines through at any place.
    pub(crate) fn solid(&self) -> bool {
        let program = &self.0;
        let of = |slot: Slot| &program.code[slot].op;
        program.surfaces().all(|s| {
            matches!(of(s.opacity), Op::Literal(v) | Op::Color(v, _) if v.truncate().min_element() >= 1.)
                && matches!(of(s.transmission), Op::Literal(v) if v.x <= 0.)
        })
    }
}

impl<'a> Writer<'a> {
    pub(crate) fn new(space: ColorSpace, first: usize) -> Self {
        Self {
            space,
            first,
            pictures: Vec::new(),
            text: String::new(),
            graphs: Vec::new(),
            numbers: Vec::new(),
            places: HashMap::new(),
        }
    }

    /// Number of a graph in the text. Objects with the same graph share it.
    pub(crate) fn add(&mut self, graph: &'a MaterialX) -> Result<u32, String> {
        if let Some(i) = self.graphs.iter().position(|g| Arc::ptr_eq(&g.0, &graph.0)) {
            return Ok(i as u32);
        }
        let number = self.graphs.len();
        self.graphs.push(graph);
        self.graph(number, &graph.0)
            .map_err(|e| format!("Cannot write a material graph for the GPU: {e}"))?;
        Ok(number as u32)
    }

    /// The functions of all graphs with the one that chooses, and their pictures.
    pub(crate) fn finish(mut self) -> Written<'a> {
        self.text += "\nfn graph_hit(number: u32, p: Site, hit: ptr<function, Hit>) {\n";
        self.text += "    switch number {\n";
        for i in 0..self.graphs.len() {
            let _ = writeln!(
                self.text,
                "        case {i}u: {{ graph_{i}(p, hit); return; }}"
            );
        }
        self.text += "        default: { return; }\n    }\n}\n";
        if !self.numbers.is_empty() {
            let _ = writeln!(
                self.text,
                "\n@group(1) @binding(4) var<uniform> numbers: array<vec4f, {}>;",
                self.numbers.len()
            );
        }
        Written {
            text: self.text,
            pictures: self.pictures,
            numbers: self.numbers,
        }
    }

    /// A function that writes all registers of the graph to `results`.
    #[cfg(test)]
    pub(crate) fn probe(&mut self, number: u32) -> usize {
        let code = &self.graphs[number as usize].0.code;
        let steps = self
            .steps(number as usize, code)
            .expect("strings take any text");
        self.text += &format!("\nfn probe_{number}(p: Site, at: u32) {{\n{steps}");
        for i in 0..code.len() {
            self.text += &format!("    results[at + {i}u] = r{i};\n");
        }
        self.text += "}\n";
        code.len()
    }

    /// A number of a graph. Zeros and ones often switch a part of a surface off, so they stay
    /// in the text, where the compiler sees them.
    fn constant(&mut self, place: (usize, Slot), v: Vec4) -> String {
        if v.to_array().iter().all(|x| *x == 0. || *x == 1.) {
            return literal(v);
        }
        let next = self.numbers.len();
        if next == MOST_NUMBERS && !self.places.contains_key(&place) {
            return literal(v);
        }
        let at = *self.places.entry(place).or_insert(next);
        if at == next {
            self.numbers.push(v);
        }
        format!("numbers[{at}]")
    }

    fn picture(&mut self, (image, encoding): Bound<'a>) -> usize {
        let same = |p: &Bound| Arc::ptr_eq(p.0, image) && p.1 == encoding;
        let at = self.pictures.iter().position(same).unwrap_or_else(|| {
            self.pictures.push((image, encoding));
            self.pictures.len() - 1
        });
        self.first + at
    }

    /// `name(uv, otherwise)` reads the picture, and `name_texel(uv)` tells the size of a
    /// texel there, or zero where there is none.
    fn texture(&mut self, name: &str, texture: &'a Texture) -> std::fmt::Result {
        let [u, v] = texture.address.each_ref().map(mode);
        let read = format!("vec2u({u}u, {v}u), {}, otherwise", texture.nearest);
        match &texture.image {
            Source::Single((image, encoding)) => {
                let i = self.picture((image, *encoding));
                writeln!(
                    self.text,
                    "\nfn {name}(uv: vec2f, otherwise: vec4f) -> vec4f {{
    return graph_picture({i}u, uv, {read});
}}

fn {name}_texel(uv: vec2f) -> vec2f {{
    return texel_of({i}u);
}}"
                )
            }
            Source::Tiles(tiles) => {
                let mut tiles: Vec<_> = tiles.iter().collect();
                tiles.sort_by_key(|(place, _)| (place.1, place.0));
                let mut cases = String::new();
                for (&(x, y), (image, encoding)) in tiles {
                    let i = self.picture((image, *encoding));
                    writeln!(
                        cases,
                        "        case {}u: {{ return {i}u; }}",
                        10 * y + x + 1
                    )?;
                }
                writeln!(
                    self.text,
                    "\nfn {name}_tile(at: vec2f) -> u32 {{
    if any(at < vec2f(0.0)) || any(at >= vec2f(10.0, 900.0)) {{ return NONE; }}
    switch 10u * u32(at.y) + u32(at.x) + 1u {{
{cases}        default: {{ return NONE; }}
    }}
}}

fn {name}(uv: vec2f, otherwise: vec4f) -> vec4f {{
    let tile = {name}_tile(floor(uv));
    if tile == NONE {{ return otherwise; }}
    return graph_picture(tile, uv - floor(uv), {read});
}}

fn {name}_texel(uv: vec2f) -> vec2f {{
    let tile = {name}_tile(floor(uv));
    if tile == NONE {{ return vec2f(0.0); }}
    return texel_of(tile);
}}"
                )
            }
        }
    }

    fn graph(&mut self, number: usize, program: &'a Program) -> std::fmt::Result {
        let code = &program.code;
        let name = |i: Slot| format!("graph_{number}_{i}");
        for (i, step) in code.iter().enumerate() {
            match &step.op {
                Op::Image(texture, ..) => self.texture(&name(i), texture)?,
                Op::Hex(hex) => {
                    self.texture(&format!("{}_picture", name(i)), &hex.image)?;
                    self.hexagons(&name(i), hex)?;
                }
                Op::Blur(input, _, gaussian) => {
                    self.blur(&name(i), &name(*input), *gaussian)?;
                }
                Op::Height(input, uv, _, images) => {
                    self.height(number, i, program, *input, *uv, images)?;
                }
                _ => {}
            }
        }
        let steps = self.steps(number, code)?;
        let mut out = self.sides(&program.sides)?;
        if program.patchy {
            out += "    (*hit).patchy = true;\n";
        }
        writeln!(
            self.text,
            "\nfn graph_{number}(p: Site, hit: ptr<function, Hit>) {{\n{steps}{out}}}"
        )
    }

    /// The choice of one of all surfaces, as in `Program::pick`.
    fn sides(&self, sides: &[Side]) -> Result<String, std::fmt::Error> {
        if let [Side { parts, .. }] = sides
            && let [
                Part {
                    surface,
                    weight: None,
                },
            ] = &parts[..]
        {
            return self.surface(surface);
        }
        // Constants in variables, as naga 30 names parts of those in `let` twice when it fills in
        // the overrides of a pipeline.
        let mut out = String::from("    var left = chance_of(p);\n");
        for (i, side) in sides.iter().enumerate() {
            let chance = side
                .chance
                .map_or("1.0".into(), |c| format!("max(r{c}.x, 0.0)"));
            writeln!(out, "    var c{i} = {chance};")?;
        }
        let branches = sides
            .iter()
            .enumerate()
            .map(|(i, side)| {
                let mut out = String::new();
                for (k, part) in side.parts.iter().enumerate() {
                    let weight = part
                        .weight
                        .map_or("vec3f(1.0)".into(), |w| format!("max(r{w}.xyz, vec3f(0.0))"));
                    writeln!(out, "    var w{i}_{k} = {weight};")?;
                    writeln!(out, "    var o{i}_{k} = max(w{i}_{k}.x, max(w{i}_{k}.y, w{i}_{k}.z));")?;
                }
                let branches = side
                    .parts
                    .iter()
                    .enumerate()
                    .map(|(k, part)| {
                        Ok(format!(
                            "    (*hit).share = w{i}_{k} * (total{i} / max(o{i}_{k}, 1.1754944e-38));\n{}",
                            self.surface(&part.surface)?
                        ))
                    })
                    .collect::<Result<Vec<_>, std::fmt::Error>>()?;
                let names: Vec<_> = (0..side.parts.len()).map(|k| format!("o{i}_{k}")).collect();
                write!(out, "    var total{i} = {};\n{}", names.join(" + "), choice(&names, &branches))?;
                Ok(out)
            })
            .collect::<Result<Vec<_>, std::fmt::Error>>()?;
        let names: Vec<_> = (0..sides.len()).map(|i| format!("c{i}")).collect();
        out += &choice(&names, &branches);
        Ok(out)
    }

    fn surface(&self, s: &Surface) -> Result<String, std::fmt::Error> {
        let mut out = String::new();
        let mut set = |field: &str, value: String| {
            let _ = writeln!(out, "    (*hit).{field} = {value};");
        };
        set("unlit", s.unlit.to_string());
        set(
            "opacity",
            format!("clamp(dot(color_of(r{}), LUMINANCE), 0.0, 1.0)", s.opacity),
        );
        set(
            "occlusion",
            s.occlusion
                .map_or("1.0".into(), |i| format!("factor_of(r{i})")),
        );
        set("ior", format!("max(r{}.x, 1.0)", s.ior));
        set(
            "f0",
            match s.specular_f0 {
                Some(i) => format!("color_of(r{i})"),
                None => format!(
                    "color_of(r{}) * (factor_of(r{}) * contrast(max(r{}.x, 1.0), 1.0))",
                    s.specular_color, s.specular, s.ior
                ),
            },
        );
        set("glass", format!("factor_of(r{})", s.transmission));
        if s.clear {
            set("clear", "true".into());
        }
        if let Some(i) = s.leaf {
            set("sheet", "1.0".into());
            set("sheet_color", format!("color_of(r{i})"));
        }
        set("tint", format!("color_of(r{})", s.transmission_color));
        set("coat", format!("factor_of(r{})", s.coat));
        set(
            "coat_roughness",
            format!("factor_of(r{})", s.coat_roughness),
        );
        if let Some(f) = s.fuzz {
            set("fuzz", format!("factor_of(r{})", f.amount));
            set("fuzz_color", format!("color_of(r{})", f.color));
            set("fuzz_roughness", format!("factor_of(r{})", f.roughness));
            set("fuzz_zeltner", f.zeltner.to_string());
        }
        set(
            "color",
            format!("color_of(r{}) * factor_of(r{})", s.color, s.base),
        );
        set(
            "emission",
            format!("r{}.xyz * max(r{}.x, 0.0)", s.emission_color, s.emission),
        );
        set("metallic", format!("factor_of(r{})", s.metalness));
        match s.stretch {
            None => set("roughness", format!("factor_of(r{})", s.roughness)),
            Some([widths, along]) => {
                set(
                    "widths",
                    format!("clamp(r{widths}.xy, vec2f(0.001), vec2f(1.0))"),
                );
                set("along", format!("r{along}.xyz"));
                set(
                    "roughness",
                    "min(sqrt(sqrt((*hit).widths.x * (*hit).widths.y)), 1.0)".into(),
                );
            }
        }
        if let Some([thickness, ior, share]) = s.film {
            set("film", format!("max(r{thickness}.x, 0.0)"));
            set("film_ior", format!("max(r{ior}.x, 1.0)"));
            set("film_share", format!("factor_of(r{share})"));
        }
        if let Some(i) = s.dispersion {
            set("dispersion", format!("max(r{i}.x, 0.0)"));
        }
        if let Some([share, width]) = s.below {
            set("width", format!("max(r{width}.xyz, vec3f(1e-7))"));
            set("below_glow", "1.0".into());
            set(
                "below",
                format!(
                    "select(0.0, factor_of(r{share}) * (1.0 - factor_of(r{})), (*hit).opacity >= 1.0 && any(r{width}.xyz > vec3f(1e-7)))",
                    s.transmission
                ),
            );
        }
        if let Some(d) = s.diffuse {
            let model = match d.model {
                Rough::Oren => "OREN",
                Rough::Burley => "BURLEY",
                Rough::Even => "EVEN",
            };
            let alone = if d.standalone { " | ONLY_DIFFUSE" } else { "" };
            set("diffuse", format!("{model}{alone}"));
            set("diffuse_roughness", format!("factor_of(r{})", d.roughness));
        }
        set(
            "normal",
            s.normal
                .map_or("p.normal".into(), |i| format!("graph_normal(p, r{i}.xyz)")),
        );
        Ok(out)
    }

    /// The registers of a part of the code.
    fn steps(&mut self, number: usize, code: &[Instruction]) -> Result<String, std::fmt::Error> {
        let mut out = String::new();
        for (i, step) in code.iter().enumerate() {
            let call = format!("graph_{number}_{i}");
            // A formula with names for its inputs, or a plain expression.
            let (names, value): (&[Slot], String) = match &step.op {
                Op::Reserved => continue,
                Op::Matrix(expression, small) => {
                    let of = |i: &Slot| matrix(*i);
                    let value = match expression {
                        Matrix::Create([x, y, z, w], extend) => {
                            let w = if *extend {
                                format!("vec4f(r{w}.xyz, 1.0)")
                            } else {
                                format!("r{w}")
                            };
                            format!("mat4x4f(r{x}, r{y}, r{z}, {w})")
                        }
                        Matrix::Add(a, b) => format!("{} + {}", of(a), of(b)),
                        Matrix::Subtract(a, b) => format!("{} - {}", of(a), of(b)),
                        Matrix::Multiply(a, b) => format!("{} * {}", of(b), of(a)),
                        Matrix::Divide(a, b) => {
                            format!("inverse_of({}) * {}", of(b), of(a))
                        }
                        Matrix::Transpose(a) => format!("transpose({})", of(a)),
                        Matrix::Invert(a) => format!("inverse_of({})", of(a)),
                    };
                    writeln!(out, "    let m{i} = {value};")?;
                    for c in 0..4 {
                        let column = if *small && c == 3 {
                            "vec4f(0.0, 0.0, 0.0, 1.0)".into()
                        } else {
                            format!("finite(m{i}[{c}])")
                        };
                        writeln!(out, "    let r{} = {column};", i + c)?;
                    }
                    continue;
                }
                Op::Unary(a, f) => (&[*a], f.card.into()),
                Op::Binary(a, b, f) => (&[*a, *b], f.card.into()),
                Op::Ternary(a, b, c, f) => (&[*a, *b, *c], f.card.into()),
                Op::Select(a, b, yes, no, f) => {
                    (&[*a, *b], format!("select(r{no}, r{yes}, {})", f.card))
                }
                Op::Literal(v) => (&[], self.constant((number, i), *v)),
                Op::Color(v, from) => {
                    let v = convert_color(*v, *from, self.space);
                    (&[], self.constant((number, i), v))
                }
                op => (&[], Self::plain(op, &call, code)),
            };
            let shape = |value: &str| match step.width {
                1 => format!("vec4f(({value}).x)"),
                2 => format!("vec4f(({value}).xy, 0.0, 0.0)"),
                3 => format!("vec4f(({value}).xyz, 0.0)"),
                _ => value.to_owned(),
            };
            if names.is_empty() {
                writeln!(out, "    let r{i} = finite({});", shape(&value))?;
                continue;
            }
            write!(out, "    var r{i}: vec4f;\n    {{")?;
            for (name, slot) in ["a", "b", "c"].iter().zip(names) {
                write!(out, " let {name} = r{slot};")?;
            }
            writeln!(out, " r{i} = finite({}); }}", shape(&value))?;
        }
        Ok(out)
    }

    fn plain(op: &Op, call: &str, code: &[Instruction]) -> String {
        match op {
            Op::Uv => "vec4f(p.uv, 0.0, 0.0)".into(),
            Op::Position { world: true } => "vec4f(p.position, 0.0)".into(),
            Op::Position { world: false } => "vec4f(moved_point(p, p.position, false), 0.0)".into(),
            Op::Normal { world: true } => "vec4f(p.normal, 0.0)".into(),
            Op::Normal { world: false } => "vec4f(moved_normal(p, p.normal, false), 0.0)".into(),
            Op::Transform(v, kind, to_world) => {
                let kind = match kind {
                    TransformKind::Point => "point",
                    TransformKind::Vector => "vector",
                    TransformKind::Normal => "normal",
                };
                format!("vec4f(moved_{kind}(p, r{v}.xyz, {to_world}), 0.0)")
            }
            Op::NormalMap(v, scale) => {
                format!("vec4f(along_texture(p, decode_normal(r{v}, r{scale}), p.normal), 0.0)")
            }
            Op::Tangent { world, bitangent } => {
                let axis = if *bitangent { "0.0, 1.0" } else { "1.0, 0.0" };
                format!("tangent_of(p, vec3f({axis}, 0.0), {world})")
            }
            Op::Determinant(i) => format!("vec4f(determinant({}))", matrix(*i)),
            Op::TransformMatrix(m, v, axis) => {
                format!("{} * (r{v} + {})", matrix(*m), literal(*axis))
            }
            Op::VertexColor => "p.color".into(),
            Op::View => "vec4f(p.view, 0.0)".into(),
            Op::Grain => "vec4f(grain_of(p), 0.0)".into(),
            Op::Time => "vec4f(seconds_of(p))".into(),
            Op::Image(_, uv, default) => format!("{call}(r{uv}.xy, r{default})"),
            Op::Hex(hex) => {
                let mut slots = vec![hex.fallback, hex.coordinates, hex.falloff];
                slots.extend(hex.rotation.iter().chain(&hex.scale).chain(&hex.offset));
                match hex.mode {
                    Mode::Color { luma, contrast } => slots.extend([luma, contrast]),
                    Mode::Normal {
                        basis,
                        strength,
                        flip,
                    } => slots.extend(basis.into_iter().chain([strength, flip])),
                }
                let inputs: Vec<_> = slots.iter().map(|i| format!("r{i}")).collect();
                format!("{call}({})", inputs.join(", "))
            }
            Op::Blur(input, size, _) => {
                let Op::Image(_, uv, default) = code[*input].op else {
                    unreachable!("blur input validated while compiling")
                };
                format!("{call}(r{size}.x, r{input}, r{uv}.xy, r{default})")
            }
            Op::Height(_, _, scale, _) => format!("{call}(p, r{scale}.x)"),
            Op::Gradient(g) => format!(
                "gradient(r{}.x, r{}.x, r{}.x, r{}, r{}, r{}, r{}.x, r{}.x > r{}.x)",
                g.x,
                g.bounds[0],
                g.bounds[1],
                g.colors[0],
                g.colors[1],
                g.previous,
                g.method,
                g.index,
                g.count
            ),
            Op::Unified(u) => format!(
                "unified_noise(r{}.xyz, {}, r{}.x, r{}.x, r{}.x, {}u, r{}.x, r{}.x)",
                u.coordinates,
                u.volume,
                u.jitter,
                u.mode,
                u.style,
                u.octaves,
                u.lacunarity,
                u.diminish
            ),
            Op::Switch(which, choices) => {
                let all: Vec<_> = choices.iter().map(|i| format!("r{i}")).collect();
                format!(
                    "array<vec4f, 11>({}, vec4f(0.0))[u32(clamp(r{which}.x, 0.0, 10.0))]",
                    all.join(", ")
                )
            }
            Op::Combine([x, y, z, w]) => format!("vec4f(r{x}.x, r{y}.x, r{z}.x, r{w}.x)"),
            Op::Swizzle(i, channels) => {
                let parts = channels.map(|c| match c {
                    0..4 => format!("r{i}.{}", ["x", "y", "z", "w"][c]),
                    4 => "0.0".into(),
                    _ => "1.0".into(),
                });
                format!("vec4f({})", parts.join(", "))
            }
            Op::Checker(uv, tiling, offset, a, b) => {
                format!("select(r{b}, r{a}, is_odd_square((r{uv} * r{tiling} - r{offset}).xy))")
            }
            Op::Place(uv, pivot, scale, rotate, offset, last) => format!(
                "place(r{uv}.xy, r{pivot}.xy, r{scale}.xy, r{rotate}.x, r{offset}.xy, {last})"
            ),
            Op::Pattern {
                shape,
                coords,
                size,
                tiled,
                staggered,
            } => {
                let shape = match shape {
                    Pattern::Circle => 0,
                    Pattern::Cloverleaf => 1,
                    Pattern::Hexagon => 2,
                    Pattern::Grid => 3,
                    Pattern::Crosshatch => 4,
                };
                format!("pattern({shape}u, r{coords}.xy, r{size}.x, {tiled}, {staggered})")
            }
            Op::Worley {
                coords,
                jitter,
                volume,
                solid,
                scalar,
            } => format!("worley(r{coords}.xyz, r{jitter}.x, {volume}, {solid}, {scalar})"),
            Op::Noise {
                volume,
                channels,
                fractal,
                coords,
                amplitude,
                pivot,
                octaves,
                lacunarity,
                diminish,
            } => format!(
                "noise_field(r{coords}.xyz, {volume}, {channels}u, {octaves}u, r{lacunarity}.x, \
                 r{diminish}.x, {fractal}) * r{amplitude} + r{pivot}"
            ),
            Op::Literal(_)
            | Op::Color(..)
            | Op::Unary(..)
            | Op::Binary(..)
            | Op::Ternary(..)
            | Op::Select(..)
            | Op::Matrix(..)
            | Op::Reserved => unreachable!("written by the caller"),
        }
    }

    fn hexagons(&mut self, name: &str, hex: &Hex) -> std::fmt::Result {
        let (inputs, result) = match hex.mode {
            Mode::Color { .. } => (
                "luma: vec4f, contrast_share: vec4f",
                "hexagon_color(h.shares, taps, luma.xyz, contrast_share.x, falloff.x)",
            ),
            Mode::Normal { .. } => (
                "n: vec4f, t: vec4f, b: vec4f, strength: vec4f, flip: vec4f",
                "hexagon_normal(h.shares, taps, angles, n.xyz, t.xyz, b.xyz, strength.x, flip.x != 0.0, falloff.x)",
            ),
        };
        writeln!(
            self.text,
            "
fn {name}(otherwise: vec4f, uv: vec4f, falloff: vec4f, turn: vec4f, turns: vec4f, size: vec4f, sizes: vec4f, shift: vec4f, shifts: vec4f, {inputs}) -> vec4f {{
    var h = hexagons(uv.xy);
    var taps: array<vec4f, 3>;
    var angles = vec3f(0.0);
    for (var i = 0u; i < 3u; i++) {{
        let tap = hexagon_tap(h.ids[i], uv.xy, vec3f(turn.x, turns.xy), vec3f(size.x, sizes.xy), vec3f(shift.x, shifts.xy));
        taps[i] = {name}_picture(tap.xy, otherwise);
        angles[i] = tap.z;
    }}
    return {result};
}}"
        )
    }

    fn blur(&mut self, name: &str, picture: &str, gaussian: bool) -> std::fmt::Result {
        let weights = if gaussian {
            "20.0, 15.0, 6.0, 1.0"
        } else {
            "1.0, 1.0, 1.0, 1.0"
        };
        writeln!(
            self.text,
            "
fn {name}(size: f32, sharp: vec4f, uv: vec2f, otherwise: vec4f) -> vec4f {{
    if size <= 0.0 {{ return sharp; }}
    let pixel = {picture}_texel(uv);
    if pixel.x == 0.0 {{ return otherwise; }}
    var weights = array<f32, 4>({weights});
    var sum = vec4f(0.0);
    var total = 0.0;
    for (var i = 0; i < 49; i++) {{
        let tap = vec2i(i % 7 - 3, i / 7 - 3);
        let w = weights[abs(tap.x)] * weights[abs(tap.y)];
        sum += {picture}(uv + vec2f(tap) * pixel * min(size, 1.0), otherwise) * w;
        total += w;
    }}
    return sum / total;
}}"
        )
    }

    /// A central difference over the code before the height, as in [graph::filters::height].
    fn height(
        &mut self,
        number: usize,
        at: Slot,
        program: &Program,
        input: Slot,
        uv: Slot,
        images: &[Slot],
    ) -> std::fmt::Result {
        let name = format!("graph_{number}_{at}");
        if matches!(program.code[input].op, Op::Literal(_)) {
            return writeln!(
                self.text,
                "\nfn {name}(p: Site, scale: f32) -> vec4f {{\n    return vec4f(0.5, 0.5, 1.0, 0.0);\n}}"
            );
        }
        let steps = self.steps(number, &program.code[..at])?;
        let count = images.len() + 1;
        let mut keep = format!("    (*out)[0] = vec4f(r{uv}.xy, r{input}.x, 0.0);\n");
        let mut finest = String::new();
        for (i, &image) in images.iter().enumerate() {
            let Op::Image(_, coordinates, _) = &program.code[image].op else {
                continue;
            };
            writeln!(keep, "    (*out)[{}] = r{coordinates};", i + 1)?;
            writeln!(
                finest,
                "            let size_{i} = graph_{number}_{image}_texel(here[{0}].xy);
            if size_{i}.x > 0.0 {{ most = max(most, length((there[{0}].xy - here[{0}].xy) / size_{i})); }}",
                i + 1
            )?;
        }
        let step = if images.is_empty() {
            String::new()
        } else {
            format!(
                "        {{
            {name}_values(beside_site(p, axis * step), &there);
            var most = 0.0;
{finest}            if most > 0.0 {{ step = clamp(step / most, 1e-7, 1.0); }}
        }}
"
            )
        };
        writeln!(
            self.text,
            "
fn {name}_values(p: Site, out: ptr<function, array<vec4f, {count}>>) {{
{steps}{keep}}}

fn {name}(p: Site, scale: f32) -> vec4f {{
    if scale == 0.0 {{ return vec4f(0.5, 0.5, 1.0, 0.0); }}
    var here: array<vec4f, {count}>;
    var there: array<vec4f, {count}>;
    {name}_values(p, &here);
    var slopes: array<vec3f, 2>;
    for (var i = 0; i < 2; i++) {{
        let axis = select(vec2f(0.0, 1.0), vec2f(1.0, 0.0), i == 0);
        var step = 1.0 / 4096.0;
{step}        {name}_values(beside_site(p, axis * step), &there);
        let ahead = there[0].xyz;
        {name}_values(beside_site(p, axis * -step), &there);
        slopes[i] = (ahead - there[0].xyz) / (2.0 * step);
    }}
    return height_normal(slopes[0], slopes[1], scale);
}}"
        )
    }
}

/// Runs one of the branches by its odds and leaves an even number for the next choice.
fn choice(odds: &[String], branches: &[String]) -> String {
    if let [only] = branches {
        return only.clone();
    }
    let mut out = format!("    left *= {};\n", odds.join(" + "));
    // The last one that can be chosen also takes what rounding leaves over.
    out += "    var chosen = 0u;\n    {\n";
    for (i, odds) in odds.iter().enumerate() {
        let _ = writeln!(
            out,
            "    if {odds} > 0.0 && left >= 0.0 {{ chosen = {i}u; if left < {odds} {{ left = -1.0 - left / {odds}; }} else {{ left -= {odds}; }} }}"
        );
    }
    out += "    }\n    left = select(0.0, -1.0 - left, left < 0.0);\n    switch chosen {\n";
    for (i, branch) in branches.iter().enumerate() {
        let case = if i + 1 == branches.len() {
            "default".into()
        } else {
            format!("case {i}u")
        };
        let _ = writeln!(out, "    {case}: {{\n{branch}    }}");
    }
    out + "    }\n"
}

#[cfg(test)]
mod tests;
