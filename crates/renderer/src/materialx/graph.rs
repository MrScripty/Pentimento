//! Resolve only the selected, reachable graph. XML names are local to their
//! parent scope. The evaluator sees a linear list with one slot per result.
use super::*;
use roxmltree::{Document, Node, NodeId, ParsingOptions};
use std::collections::HashSet;

#[path = "definitions.rs"]
mod definitions;
use definitions::{Compiled, Definitions, Instance};
#[path = "nodes.rs"]
mod nodes;

type Element<'a> = Node<'a, 'a>;
type Result<T> = std::result::Result<T, String>;

fn tag(node: Element<'_>) -> &str {
    node.tag_name().name()
}
fn name(node: Element<'_>) -> Result<&str> {
    node.attribute("name")
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "missing name".into())
}
fn ty(node: Element<'_>) -> Result<&str> {
    node.attribute("type").ok_or_else(|| "missing type".into())
}
fn width(t: &str) -> Result<usize> {
    match t {
        "float" => Ok(1),
        "vector2" => Ok(2),
        "vector3" | "color3" => Ok(3),
        "vector4" | "color4" => Ok(4),
        _ => Err("unsupported value type".into()),
    }
}
fn label(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).take(80).collect()
}

pub(super) fn compile(xml: &str, material: Option<&str>, images: &Images) -> Result<Program> {
    if xml.len() > MaterialX::MAX_XML_BYTES {
        return Err("document exceeds 4 MiB".into());
    }
    // The 1.39.4 SDK writes the token literally inside filename attributes.
    // XML parsers require the left angle bracket there to be escaped.
    let escaped;
    let xml = if xml.contains("<UDIM>") {
        escaped = xml.replace("<UDIM>", "&lt;UDIM&gt;");
        escaped.as_str()
    } else {
        xml
    };
    let doc = Document::parse_with_options(
        xml,
        ParsingOptions {
            nodes_limit: 16_384,
            ..Default::default()
        },
    )
    .map_err(|e| format!("invalid XML at {}", e.pos()))?;
    let root = doc.root_element();
    if tag(root) != "materialx" {
        return Err("expected a materialx document".into());
    }
    if !matches!(root.attribute("version"), Some("1.38" | "1.39")) {
        return Err("unsupported document version (expected 1.38 or 1.39)".into());
    }
    let mut c = Compiler {
        root,
        images,
        definitions: Definitions::new(root)?,
        instances: Vec::new(),
        expanded: 0,
        names: HashMap::new(),
        slots: HashMap::new(),
        code: Vec::new(),
    };
    for el in root.descendants().filter(|n| n.is_element()).skip(1) {
        if el.tag_name().namespace().is_some() || tag(el) == "include" {
            return Err("external includes and XML namespaces are unsupported".into());
        }
        if ["unit", "inherit", "target"]
            .iter()
            .any(|a| el.has_attribute(*a))
        {
            return Err("unsupported unit, inheritance or target".into());
        }
        let parent = el.parent_element().ok_or("missing parent")?;
        let key = (parent.id(), name(el)?);
        if c.names.insert(key, el).is_some() {
            return Err(format!("duplicate name '{}'", label(key.1)));
        }
    }

    let mut candidates = root
        .children()
        .filter(|n| n.is_element() && tag(*n) == "surfacematerial");
    let selected = if let Some(id) = material {
        c.lookup(root, id)?
    } else if let Some(first) = candidates.next() {
        if candidates.next().is_some() {
            return Err("select one of multiple materials by name".into());
        }
        first
    } else {
        let mut shaders = root
            .children()
            .filter(|n| n.attribute("type") == Some("surfaceshader"));
        let first = shaders.next().ok_or("no surface material")?;
        if shaders.next().is_some() {
            return Err("select one of multiple surfaces by name".into());
        }
        first
    };
    let surface = if tag(selected) == "surfacematerial" && ty(selected)? == "material" {
        let input = c.lookup(selected, "surfaceshader")?;
        if selected.children().filter(|n| n.is_element()).count() != 1
            || tag(input) != "input"
            || ty(input)? != "surfaceshader"
        {
            return Err("expected only the surfaceshader input on the surface material".into());
        }
        c.source(input)?.0
    } else {
        selected
    };
    if ty(surface)? != "surfaceshader" {
        return Err("expected surface shader".into());
    }
    let Compiled::Shader(surface) = c.lower(surface)? else {
        return Err("expected surface shader".into());
    };
    Ok(Program {
        code: c.code,
        surface,
    })
}

struct Compiler<'a> {
    root: Element<'a>,
    images: &'a Images,
    names: HashMap<(NodeId, &'a str), Element<'a>>,
    definitions: Definitions<'a>,
    instances: Vec<Instance<'a>>,
    expanded: usize,
    slots: HashMap<NodeId, Slot>,
    code: Vec<Instruction>,
}

impl<'a> Compiler<'a> {
    fn lower(&mut self, root: Element<'a>) -> Result<Compiled> {
        let order = self.order(root)?;
        let mut shader = None;
        for &el in &order {
            let result = if let Some(def) = self.definitions.find(el)? {
                self.instantiate(el, def)?
            } else {
                let mut ports = Ports::new(self, el)?;
                let result = if ty(el)? == "surfaceshader" {
                    if !matches!(tag(el), "standard_surface" | "surface_unlit" | "convert") {
                        return Err("unsupported surface shader".into());
                    }
                    Compiled::Shader(ports.surface()?)
                } else {
                    Compiled::Value(ports.node().map_err(|e| {
                        format!(
                            "node '{}': {e}",
                            label(el.attribute("name").unwrap_or_default())
                        )
                    })?)
                };
                ports.finish()?;
                result
            };
            match result {
                Compiled::Shader(s) if el == root => shader = Some(s),
                Compiled::Shader(_) => return Err("unsupported surface composition".into()),
                Compiled::Value(slot) => {
                    if ty(el)? != "multioutput" {
                        self.code[slot].width = width(ty(el)?)?;
                    }
                    self.slots.insert(el.id(), slot);
                }
            }
        }
        let compiled = if let Some(shader) = shader {
            Compiled::Shader(shader)
        } else {
            Compiled::Value(*self.slots.get(&root.id()).ok_or("missing graph result")?)
        };
        // Keep ancestor slots, but never reuse this instance's intermediate
        // results when another instance binds different inputs.
        for el in order {
            self.slots.remove(&el.id());
        }
        Ok(compiled)
    }

    fn emit(&mut self, op: Op) -> Result<Slot> {
        if self.code.len() >= MAX_REGISTERS {
            return Err("surface exceeds 512 registers".into());
        }
        let index = self.code.len();
        self.code.push(Instruction { op, width: 4 });
        Ok(index)
    }

    fn lookup(&self, parent: Element<'a>, id: &'a str) -> Result<Element<'a>> {
        self.names
            .get(&(parent.id(), id))
            .copied()
            .ok_or_else(|| format!("unresolved name '{}'", label(id)))
    }

    // Resolve interface and nodegraph references before checking type agreement
    // on the terminal node. The fixed alias budget also catches alias cycles.
    fn source(&self, mut port: Element<'a>) -> Result<(Element<'a>, Element<'a>)> {
        for _ in 0..32 {
            let scope = port.parent_element().ok_or("port without scope")?;
            let sources = ["value", "nodegraph", "nodename", "interfacename"];
            if sources.iter().filter(|a| port.has_attribute(**a)).count() != 1 {
                return Err("expected exactly one source per input or output".into());
            }
            if let Some(node) = port.attribute("nodename") {
                let parent = if tag(scope) == "nodegraph" {
                    scope
                } else {
                    scope.parent_element().ok_or("missing node scope")?
                };
                let source = self.lookup(parent, node)?;
                if ty(source)? == "multioutput" {
                    if port.attribute("output").is_none() || ty(port)? != "float" {
                        return Err("select a named scalar output".into());
                    }
                } else if port.attribute("output").is_some_and(|s| s != "out") {
                    return Err("unknown node output".into());
                } else if !port.has_attribute("channels") && ty(source)? != ty(port)? {
                    return Err(format!(
                        "type mismatch on connection to '{}'",
                        label(name(port)?)
                    ));
                }
                return Ok((source, port));
            }
            if port.has_attribute("value") {
                if port.has_attribute("output") || port.has_attribute("channels") {
                    return Err("unexpected output or channels on literal".into());
                }
                return Ok((port, port));
            }
            if port.has_attribute("channels") {
                return Err("unsupported channels on graph reference".into());
            }
            let next = if let Some(graph) = port.attribute("nodegraph") {
                let graph = self.lookup(self.root, graph)?;
                if tag(graph) != "nodegraph" {
                    return Err("expected nodegraph".into());
                }
                let output = self.lookup(graph, port.attribute("output").unwrap_or("out"))?;
                if tag(output) != "output" {
                    return Err("expected nodegraph output".into());
                }
                output
            } else {
                let graph = if tag(scope) == "nodegraph" {
                    scope
                } else {
                    scope
                        .parent_element()
                        .filter(|g| tag(*g) == "nodegraph")
                        .ok_or("missing interface scope")?
                };
                let interface = port
                    .attribute("interfacename")
                    .ok_or("missing interface name")?;
                let input = if graph.has_attribute("nodedef") {
                    self.instances
                        .iter()
                        .rev()
                        .find(|i| i.graph == graph)
                        .and_then(|i| i.bindings.get(interface))
                        .copied()
                        .ok_or("missing node definition binding")?
                } else {
                    self.lookup(graph, interface)?
                };
                if tag(input) != "input" {
                    return Err("expected nodegraph input".into());
                }
                input
            };
            if ty(port)? != ty(next)? {
                return Err("type mismatch on graph port".into());
            }
            port = next;
        }
        Err("cyclic or excessively nested graph ports".into())
    }

    // Iterative depth-first postorder. Shared branches are compiled once and
    // depth is bounded by the XML budget instead of the machine stack.
    fn order(&mut self, root: Element<'a>) -> Result<Vec<Element<'a>>> {
        let mut order = Vec::new();
        let mut active = HashSet::new();
        let mut done = HashSet::new();
        let mut pending = vec![(root, false)];
        while let Some((el, visited)) = pending.pop() {
            if done.contains(&el.id()) || self.slots.contains_key(&el.id()) {
                continue;
            }
            if visited {
                active.remove(&el.id());
                done.insert(el.id());
                order.push(el);
                continue;
            }
            if !active.insert(el.id()) {
                return Err(format!("cycle at '{}'", label(name(el)?)));
            }
            self.expanded += 1;
            if self.expanded > 1024 {
                return Err("expanded graph exceeds 1024 nodes".into());
            }
            pending.push((el, true));
            for input in el.children().filter(|n| n.is_element()) {
                if tag(input) != "input" {
                    return Err("unsupported child of shader node".into());
                }
                let (source, port) = self.source(input)?;
                if source != port {
                    pending.push((source, false));
                }
            }
        }
        Ok(order)
    }
}

struct Ports<'a, 'b> {
    c: &'b mut Compiler<'a>,
    node: Element<'a>,
    inputs: HashMap<&'a str, Element<'a>>,
}

impl<'a, 'b> Ports<'a, 'b> {
    fn new(c: &'b mut Compiler<'a>, node: Element<'a>) -> Result<Self> {
        let mut inputs = HashMap::new();
        for el in node.children().filter(|n| n.is_element()) {
            inputs.insert(name(el)?, el);
        }
        Ok(Self { c, node, inputs })
    }

    fn finish(self) -> Result<()> {
        if let Some(id) = self.inputs.keys().min() {
            return Err(format!(
                "unsupported {} input '{}'",
                label(tag(self.node)),
                label(id)
            ));
        }
        Ok(())
    }

    fn text(&mut self, id: &str, t: &str, default: &'a str) -> Result<&'a str> {
        let Some(input) = self.inputs.remove(id) else {
            return Ok(default);
        };
        let (source, _) = self.c.source(input)?;
        if ty(input)? != t {
            return Err(format!("expected {t} for {id}"));
        }
        source
            .attribute("value")
            .ok_or_else(|| format!("expected literal {id}"))
    }

    fn value(&mut self, id: &str, t: &str, default: f32) -> Result<Slot> {
        self.input(id, t, Op::Literal(Vec4::splat(default)))
    }

    fn input(&mut self, id: &str, t: &str, default: Op) -> Result<Slot> {
        let Some(input) = self.inputs.remove(id) else {
            return self.c.emit(default);
        };
        if ty(input)? != t {
            return Err(format!("expected {t} for {id}"));
        }
        let (source, port) = self.c.source(input)?;
        if source == port {
            let raw = source.attribute("value").ok_or("missing literal")?;
            let mut values = raw.split(',');
            let mut v = Vec4::ZERO;
            let size = width(t)?;
            for i in 0..size {
                v[i] = values
                    .next()
                    .and_then(|s| s.trim().parse::<f32>().ok())
                    .filter(|f| f.is_finite())
                    .ok_or("invalid numeric literal")?;
            }
            if values.next().is_some() {
                return Err("wrong number of components".into());
            }
            if size == 1 {
                v = Vec4::splat(v.x);
            }
            // Coefficients and opacity are numeric channels even when
            // their node signature uses color3 storage.
            let encoding = if matches!(id, "lumacoeffs" | "opacity") {
                Encoding::Raw
            } else {
                encoding(source, t)?
            };
            let (linear, space) = encoding.linearize(v);
            return self.c.emit(match space {
                Some(src) => Op::Color(linear, src),
                None => Op::Literal(linear),
            });
        }
        let reg = *self
            .c
            .slots
            .get(&source.id())
            .ok_or("missing compiled input")?;
        if ty(source)? == "multioutput" {
            let input = self.c.lookup(source, "in")?;
            let output = port.attribute("output").ok_or("missing named output")?;
            let channel = output.strip_prefix("out").ok_or("invalid named output")?;
            let source_type = ty(input)?;
            let names = if source_type.starts_with("color") {
                "rgba"
            } else {
                "xyzw"
            };
            if channel.len() != 1 || !names[..width(source_type)?].contains(channel) {
                return Err("invalid named output for separate node".into());
            }
            return self.swizzle(reg, source_type, channel, t);
        }
        if let Some(channels) = port.attribute("channels") {
            return self.swizzle(reg, ty(source)?, channels, t);
        }
        Ok(reg)
    }

    fn swizzle(&mut self, reg: Slot, source: &str, channels: &str, target: &str) -> Result<Slot> {
        if channels.len() != width(target)? {
            return Err("wrong channel count".into());
        }
        let mut out = [4; 4];
        for (i, c) in channels.bytes().enumerate() {
            let lane = match c {
                b'x' | b'r' => 0,
                b'y' | b'g' => 1,
                b'z' | b'b' => 2,
                b'w' | b'a' => 3,
                b'0' => 4,
                b'1' => 5,
                _ => return Err("invalid channel".into()),
            };
            if lane < 4 && lane >= width(source)? {
                return Err("channel outside input".into());
            }
            out[i] = lane;
        }
        if target == "float" {
            out = [out[0]; 4];
        }
        self.c.emit(Op::Swizzle(reg, out))
    }

    // DCC exporters often serialize unchanged fields. Match the MaterialX
    // 1.39.4 ND_standard_surface_surfaceshader and ND_surface_unlit defaults
    // exactly. Linked values, even apparently constant ones, remain unsupported.
    fn neutral_inputs(&mut self, unlit: bool) -> Result<()> {
        let defaults: &[(&str, f32, &[&str])] = if unlit {
            &[
                ("float", 0., &["transmission"]),
                ("color3", 1., &["transmission_color"]),
            ]
        } else {
            &[
                (
                    "float",
                    0.,
                    &[
                        "diffuse_roughness",
                        "specular_anisotropy",
                        "specular_rotation",
                        "transmission_depth",
                        "transmission_scatter_anisotropy",
                        "transmission_dispersion",
                        "transmission_extra_roughness",
                        "subsurface",
                        "subsurface_anisotropy",
                        "coat_anisotropy",
                        "coat_rotation",
                        "coat_affect_color",
                        "coat_affect_roughness",
                        "thin_film_thickness",
                    ],
                ),
                ("float", 1., &["subsurface_scale"]),
                ("float", 0.3, &["sheen_roughness"]),
                ("float", 1.5, &["coat_IOR", "thin_film_IOR"]),
                ("color3", 0., &["transmission_scatter"]),
                (
                    "color3",
                    1.,
                    &[
                        "subsurface_color",
                        "subsurface_radius",
                        "sheen_color",
                        "coat_color",
                    ],
                ),
                ("boolean", 0., &["thin_walled"]),
            ]
        };
        for &(expected, neutral, ids) in defaults {
            for &id in ids {
                let Some(port) = self.inputs.remove(id) else {
                    continue;
                };
                let value = port.attribute("value");
                let matched = match value {
                    Some(raw) if expected == "boolean" => raw == "false",
                    Some(raw) => {
                        raw.split(',').count() == width(expected)?
                            && raw
                                .split(',')
                                .all(|v| v.trim().parse::<f32>() == Ok(neutral))
                    }
                    None => false,
                };
                if ty(port)? != expected || !matched {
                    return Err(format!("only the literal default is supported for {id}"));
                }
            }
        }
        Ok(())
    }

    fn surface(&mut self) -> Result<Surface> {
        // The numeric-to-surface conversion in the standard library makes
        // an unlit shader. Four-channel inputs also supply opacity.
        let converted = if tag(self.node) == "convert" {
            let (source, reg) = self.dynamic("in")?;
            if !self.inputs.is_empty() {
                return Err("unexpected surface conversion input".into());
            }
            Some((width(source)?, reg))
        } else {
            None
        };
        let unlit = tag(self.node) == "surface_unlit" || converted.is_some();
        let old = match (
            unlit,
            self.node.attribute("nodedef"),
            self.node.attribute("version"),
        ) {
            (false, Some("ND_standard_surface_surfaceshader_100"), None | Some("1.0.0"))
            | (false, None, Some("1.0.0")) => true,
            (false, None | Some("ND_standard_surface_surfaceshader"), None | Some("1.0.1"))
            | (true, None | Some("ND_surface_unlit"), None) => false,
            _ => return Err("unsupported surface definition or version".into()),
        };
        self.neutral_inputs(unlit)?;
        let emission = self.value("emission", "float", if unlit { 1. } else { 0. })?;
        let (emission_color, opacity) = if let Some((width, r)) = converted {
            let opacity = if width == 4 {
                Op::Swizzle(r, [3; 4])
            } else {
                Op::Literal(Vec4::ONE)
            };
            (r, self.c.emit(opacity)?)
        } else {
            (
                self.value("emission_color", "color3", 1.)?,
                self.value("opacity", if unlit { "float" } else { "color3" }, 1.)?,
            )
        };
        if unlit && !self.inputs.is_empty() {
            return Err("unsupported unlit input".into());
        }
        Ok(Surface {
            unlit,
            base: self.value(
                "base",
                "float",
                if unlit {
                    0.
                } else if old {
                    0.8
                } else {
                    1.
                },
            )?,
            color: self.value("base_color", "color3", if old { 1. } else { 0.8 })?,
            metalness: self.value("metalness", "float", 0.)?,
            specular: self.value("specular", "float", if unlit { 0. } else { 1. })?,
            specular_color: self.value("specular_color", "color3", 1.)?,
            roughness: self.value("specular_roughness", "float", 0.2)?,
            ior: self.value("specular_IOR", "float", 1.5)?,
            transmission: self.value("transmission", "float", 0.)?,
            transmission_color: self.value("transmission_color", "color3", 1.)?,
            coat: self.value("coat", "float", 0.)?,
            coat_roughness: self.value("coat_roughness", "float", 0.1)?,
            sheen: self.value("sheen", "float", 0.)?,
            emission,
            emission_color,
            opacity,
            normal: self
                .inputs
                .contains_key("normal")
                .then(|| self.value("normal", "vector3", 0.))
                .transpose()?,
        })
    }
}

fn encoding(el: Element<'_>, t: &str) -> Result<Encoding> {
    if !t.starts_with("color") {
        return Ok(Encoding::Raw);
    }
    match el.ancestors().find_map(|e| e.attribute("colorspace")) {
        None | Some("lin_rec709" | "linear" | "rec709") => Ok(Encoding::Linear(ColorSpace::Rec709)),
        Some("raw" | "data") => Ok(Encoding::Raw),
        Some("srgb_texture" | "srgb" | "sRGB") => Ok(Encoding::Srgb),
        Some("srgb_displayp3" | "display-p3") => Ok(Encoding::Assigned(SourceSpace::DisplayP3)),
        Some("lin_displayp3" | "lin_p3") => Ok(Encoding::Assigned(SourceSpace::LinearP3)),
        Some("rec2020") => Ok(Encoding::Assigned(SourceSpace::Rec2020)),
        Some("lin_rec2020") => Ok(Encoding::Assigned(SourceSpace::LinearRec2020)),
        Some("adobergb") => Ok(Encoding::Assigned(SourceSpace::AdobeRgb)),
        Some("lin_adobergb") => Ok(Encoding::Assigned(SourceSpace::LinearAdobeRgb)),
        Some("lin_ap1" | "acescg" | "ACEScg") => Ok(Encoding::Linear(ColorSpace::AcesCg)),
        Some("lin_ap0" | "aces2065-1" | "ACES2065-1") => {
            Ok(Encoding::Linear(ColorSpace::Aces2065_1))
        }
        _ => Err("unsupported color space".into()),
    }
}
