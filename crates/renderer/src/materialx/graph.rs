//! Resolve only the selected, reachable graph. XML names are local to their
//! parent scope. The evaluator sees a linear list with one slot per result.
use super::*;
use roxmltree::{Document, Node, NodeId, ParsingOptions};
use std::collections::HashSet;

#[path = "definitions.rs"]
mod definitions;
mod displacement;
mod transport;
use definitions::{Compiled, Definitions, Instance};
use transport::Closure;
pub use transport::MaterialXLight;
pub(super) use transport::MediumGraph;
pub(super) mod filters;
mod finish;
pub(super) mod hex;
pub(super) mod matrix;
#[path = "nodes.rs"]
mod nodes;
pub(super) mod procedural;
mod projections;
mod scalar;
mod surfaces;

/// Each place shows one of them.
const MOST_SURFACES: usize = 16;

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
        "float" | "boolean" | "integer" => Ok(1),
        "vector2" => Ok(2),
        "vector3" | "color3" => Ok(3),
        "vector4" | "color4" => Ok(4),
        _ => Err("unsupported value type".into()),
    }
}
fn label(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).take(80).collect()
}

pub(super) fn compile(
    xml: &str,
    material: Option<&str>,
    images: &Images,
    properties: &HashMap<String, GeometryProperty>,
) -> Result<Program> {
    with_document(xml, material, images, properties, compile_material)
}

fn with_document<T>(
    xml: &str,
    selector: Option<&str>,
    images: &Images,
    properties: &HashMap<String, GeometryProperty>,
    compile: impl for<'a> FnOnce(Compiler<'a>, Option<&'a str>) -> Result<T>,
) -> Result<T> {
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
        properties,
        definitions: Definitions::new(root)?,
        instances: Vec::new(),
        expanded: 0,
        names: HashMap::new(),
        slots: HashMap::new(),
        shaders: HashMap::new(),
        shared: HashMap::new(),
        closures: HashMap::new(),
        uniforms: HashMap::new(),
        outputs: HashMap::new(),
        requested: HashMap::new(),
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

    compile(c, selector)
}

fn compile_material<'a>(mut c: Compiler<'a>, material: Option<&'a str>) -> Result<Program> {
    let root = c.root;
    let mut candidates = root
        .children()
        .filter(|n| n.is_element() && matches!(tag(*n), "surfacematerial" | "volumematerial"));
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
            .filter(|n| matches!(n.attribute("type"), Some("surfaceshader" | "volumeshader")));
        let first = shaders.next().ok_or("no surface material")?;
        if shaders.next().is_some() {
            return Err("select one of multiple surfaces by name".into());
        }
        first
    };
    if tag(selected) == "volumematerial" || ty(selected)? == "volumeshader" {
        return c.compile_medium(selected);
    }
    let mut displacement = None;
    let surface = if tag(selected) == "surfacematerial" && ty(selected)? == "material" {
        let input = c.lookup(selected, "surfaceshader")?;
        for port in selected.children().filter(|n| n.is_element()) {
            if tag(port) != "input" {
                return Err("expected a material input".into());
            }
            match (name(port)?, ty(port)?) {
                ("surfaceshader", "surfaceshader") => {}
                ("displacementshader", "displacementshader") => {
                    let (source, end) = c.source(port)?;
                    if source == end && source.attribute("value") == Some("") {
                        continue;
                    }
                    if ty(source)? != "displacementshader" || end.has_attribute("channels") {
                        return Err("expected displacement shader".into());
                    }
                    let Compiled::Value(offset) = c.lower(source)? else {
                        return Err("expected displacement shader".into());
                    };
                    if c.code.iter().any(|i| matches!(i.op, Op::Time)) {
                        return Err(
                            "displacement must be static. Bind pentimento:frame instead of time"
                                .into(),
                        );
                    }
                    c.shared.clear();
                    displacement = Some(Displacement {
                        code: std::mem::take(&mut c.code),
                        offset,
                    });
                }
                _ => return Err("unsupported surface material input".into()),
            }
        }
        c.source(input)?.0
    } else {
        selected
    };
    if ty(surface)? != "surfaceshader" {
        return Err("expected surface shader".into());
    }
    let Compiled::Shader(sides) = c.lower(surface)? else {
        return Err("expected surface shader".into());
    };
    Ok(Program {
        patchy: is_patchy(&sides, &c.code),
        code: c.code,
        sides,
        displacement,
        medium: None,
    })
}

struct Compiler<'a> {
    root: Element<'a>,
    images: &'a Images,
    properties: &'a HashMap<String, GeometryProperty>,
    names: HashMap<(NodeId, &'a str), Element<'a>>,
    definitions: Definitions<'a>,
    instances: Vec<Instance<'a>>,
    expanded: usize,
    slots: HashMap<NodeId, Slot>,
    shaders: HashMap<NodeId, Vec<Side>>,
    /// Usual values that several inputs of surfaces share.
    shared: HashMap<[u32; 4], Slot>,
    closures: HashMap<NodeId, Closure>,
    uniforms: HashMap<NodeId, Uniform<'a>>,
    outputs: HashMap<NodeId, definitions::Outputs<'a>>,
    requested: HashMap<NodeId, HashSet<&'a str>>,
    code: Vec<Instruction>,
}

impl<'a> Compiler<'a> {
    fn lower(&mut self, root: Element<'a>) -> Result<Compiled<'a>> {
        let order = self.lower_nodes(&[root])?;
        let compiled = if let Some(shader) = self.shaders.get(&root.id()) {
            Compiled::Shader(shader.clone())
        } else if let Some(value) = self.closures.get(&root.id()) {
            Compiled::Closure(value.clone())
        } else if let Some(value) = self.uniforms.get(&root.id()) {
            Compiled::Uniform(*value)
        } else {
            Compiled::Value(*self.slots.get(&root.id()).ok_or("missing graph result")?)
        };
        self.forget(order);
        Ok(compiled)
    }

    fn lower_nodes(&mut self, roots: &[Element<'a>]) -> Result<Vec<Element<'a>>> {
        let order = self.order(roots)?;
        for &el in &order {
            let result = if let Some(def) = self.definitions.find(el)? {
                self.instantiate(el, def)?
            } else {
                let mut ports = Ports::new(self, el)?;
                let result = if matches!(ty(el)?, "string" | "filename") {
                    Compiled::Uniform(ports.uniform_node()?)
                } else if matches!(
                    ty(el)?,
                    "VDF" | "EDF" | "BSDF" | "lightshader" | "volumeshader"
                ) {
                    Compiled::Closure(ports.closure()?)
                } else if ty(el)? == "vector2"
                    && matches!(tag(el), "roughness_anisotropy" | "roughness_dual")
                {
                    Compiled::Value(ports.alpha()?)
                } else if ty(el)? == "displacementshader" {
                    Compiled::Value(ports.displacement()?)
                } else if ty(el)? == "surfaceshader" {
                    Compiled::Shader(match tag(el) {
                        "standard_surface" | "surface_unlit" | "convert" => ports.surface()?.into(),
                        "mix" | "dot" => ports.compose()?,
                        "surface" => ports.generic_surface()?,
                        "disney_principled" => ports.disney()?.into(),
                        "open_pbr_surface" | "gltf_pbr" | "UsdPreviewSurface" => {
                            ports.additional_surface()?.into()
                        }
                        _ => return Err("unsupported surface shader".into()),
                    })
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
                Compiled::Uniform(value) => {
                    self.uniforms.insert(el.id(), value);
                }
                Compiled::Outputs(outputs) => {
                    self.outputs.insert(el.id(), outputs);
                }
                Compiled::Closure(value) => {
                    self.closures.insert(el.id(), value);
                }
                Compiled::Shader(s) => {
                    self.shaders.insert(el.id(), s);
                }
                Compiled::Value(slot) => {
                    if ty(el)? == "displacementshader" {
                        self.code[slot].width = 3;
                    } else if !matches!(
                        ty(el)?,
                        "multioutput" | "integer" | "matrix33" | "matrix44"
                    ) {
                        self.code[slot].width = width(ty(el)?)?;
                    }
                    self.slots.insert(el.id(), slot);
                }
            }
        }
        Ok(order)
    }

    fn forget(&mut self, order: Vec<Element<'a>>) {
        // Keep ancestor slots, but never reuse this instance's intermediate
        // results when another instance binds different inputs.
        for el in order {
            self.slots.remove(&el.id());
            self.shaders.remove(&el.id());
            self.closures.remove(&el.id());
            self.uniforms.remove(&el.id());
            self.outputs.remove(&el.id());
            self.requested.remove(&el.id());
        }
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
                    if port.attribute("output").is_none() || port.has_attribute("channels") {
                        return Err("select a complete named output".into());
                    }
                    width(ty(port)?)?;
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

    fn require(&mut self, input: Element<'a>) -> Result<Option<Element<'a>>> {
        let (source, port) = self.source(input)?;
        if source == port {
            return Ok(None);
        }
        if ty(source)? == "multioutput" {
            let output = port.attribute("output").ok_or("missing named output")?;
            self.requested
                .entry(source.id())
                .or_default()
                .insert(output);
        }
        Ok(Some(source))
    }

    // Iterative depth-first postorder. Shared branches are compiled once and
    // depth is bounded by the XML budget instead of the machine stack.
    fn order(&mut self, roots: &[Element<'a>]) -> Result<Vec<Element<'a>>> {
        let mut order = Vec::new();
        let mut active = HashSet::new();
        let mut done = HashSet::new();
        let mut pending: Vec<_> = roots.iter().map(|&n| (n, false)).collect();
        while let Some((el, visited)) = pending.pop() {
            if done.contains(&el.id())
                || self.slots.contains_key(&el.id())
                || self.shaders.contains_key(&el.id())
                || self.closures.contains_key(&el.id())
                || self.uniforms.contains_key(&el.id())
                || self.outputs.contains_key(&el.id())
            {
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
                if let Some(source) = self.require(input)? {
                    pending.push((source, false));
                }
            }
        }
        Ok(order)
    }
}

// Uniform resources resolve before shading. Preserve the value's source for
// fileprefix and colorspace inheritance through dots and local definitions.
#[derive(Clone, Copy)]
struct Uniform<'a> {
    value: &'a str,
    source: Element<'a>,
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

    fn uniform_node(&mut self) -> Result<Uniform<'a>> {
        let t = ty(self.node)?;
        match tag(self.node) {
            "constant" => self.uniform("value", t, ""),
            "dot" => {
                self.text("note", "string", "")?;
                self.uniform("in", t, "")
            }
            "geompropvalueuniform" => {
                let name = self.text("geomprop", "string", "")?;
                let fallback = self.uniform("default", t, "")?;
                let value = match (t, self.c.properties.get(name)) {
                    (_, None) => return Ok(fallback),
                    ("string", Some(GeometryProperty::String(s)))
                    | ("filename", Some(GeometryProperty::Filename(s))) => s.as_str(),
                    _ => return Err(format!("expected {t} geometry property '{}'", label(name))),
                };
                Ok(Uniform {
                    value,
                    source: self.node,
                })
            }
            _ => Err("unsupported uniform resource node".into()),
        }
    }

    fn text(&mut self, id: &str, t: &str, default: &'a str) -> Result<&'a str> {
        Ok(self.uniform(id, t, default)?.value)
    }

    fn uniform(&mut self, id: &str, t: &str, default: &'a str) -> Result<Uniform<'a>> {
        let Some(input) = self.inputs.remove(id) else {
            return Ok(Uniform {
                value: default,
                source: self.node,
            });
        };
        let (source, port) = self.c.source(input)?;
        if ty(input)? != t || port.has_attribute("channels") {
            return Err(format!("expected {t} for {id}"));
        }
        if source == port {
            let value = source.attribute("value").ok_or("missing literal")?;
            return Ok(Uniform { value, source });
        }
        self.c
            .uniforms
            .get(&source.id())
            .copied()
            .ok_or_else(|| format!("expected uniform {id}"))
    }

    fn value(&mut self, id: &str, t: &str, default: f32) -> Result<Slot> {
        if matches!(t, "matrix33" | "matrix44") {
            return self.matrix_input(id, t, false);
        }
        let value = if t == "integer" {
            scalar::integer(default as i32)
        } else {
            Vec4::splat(default)
        };
        self.input(id, t, Op::Literal(value))
    }

    fn shared(&mut self, v: Vec4) -> Result<Slot> {
        let key = v.to_array().map(f32::to_bits);
        if let Some(&slot) = self.c.shared.get(&key) {
            return Ok(slot);
        }
        let slot = self.c.emit(Op::Literal(v))?;
        self.c.shared.insert(key, slot);
        Ok(slot)
    }

    fn input(&mut self, id: &str, t: &str, default: Op) -> Result<Slot> {
        let Some(input) = self.inputs.remove(id) else {
            // A value of a shader never becomes the result of a node, whose width can change.
            if let Op::Literal(v) = default
                && matches!(ty(self.node)?, "surfaceshader" | "BSDF")
            {
                return self.shared(v);
            }
            return self.c.emit(default);
        };
        if ty(input)? != t {
            return Err(format!("expected {t} for {id}"));
        }
        let (source, port) = self.c.source(input)?;
        if source == port {
            let raw = source.attribute("value").ok_or("missing literal")?;
            if t == "integer" {
                let value = raw
                    .trim()
                    .parse::<i32>()
                    .map_err(|_| "invalid integer literal")?;
                return self.c.emit(Op::Literal(scalar::integer(value)));
            }
            if t == "boolean" {
                let value = match raw.trim() {
                    "true" => Vec4::ONE,
                    "false" => Vec4::ZERO,
                    _ => return Err("invalid boolean literal".into()),
                };
                return self.c.emit(Op::Literal(value));
            }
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
            let encoding = if matches!(id, "lumacoeffs" | "opacity")
                || tag(self.node) == "conductor_bsdf" && matches!(id, "ior" | "extinction")
            {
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
        if let Some(outputs) = self.c.outputs.get(&source.id()) {
            let output = port.attribute("output").ok_or("missing named output")?;
            let &(actual, slot) = outputs.get(output).ok_or("unknown local output")?;
            if t != actual {
                return Err(format!("type mismatch on local output '{}'", label(output)));
            }
            return Ok(slot);
        }
        let reg = *self
            .c
            .slots
            .get(&source.id())
            .ok_or("missing compiled input")?;
        if ty(source)? == "multioutput" {
            if t != "float" {
                return Err("expected scalar separate output".into());
            }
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
        if matches!(source, "boolean" | "integer") || matches!(target, "boolean" | "integer") {
            return Err("integer and boolean channels require convert".into());
        }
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
                        "transmission_depth",
                        "transmission_scatter_anisotropy",
                        "transmission_extra_roughness",
                        "subsurface_anisotropy",
                        "coat_anisotropy",
                        "coat_rotation",
                    ],
                ),
                ("float", 1.5, &["coat_IOR"]),
                ("color3", 0., &["transmission_scatter"]),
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

    fn shader_input(&mut self, id: &str) -> Result<Vec<Side>> {
        let input = self.inputs.remove(id).ok_or("missing shader connection")?;
        let (source, port) = self.c.source(input)?;
        if ty(input)? != "surfaceshader" || port.has_attribute("channels") {
            return Err("expected a complete surface shader".into());
        }
        self.c
            .shaders
            .get(&source.id())
            .cloned()
            .ok_or_else(|| "expected a connected surface".into())
    }

    fn compose(&mut self) -> Result<Vec<Side>> {
        let definition = format!("ND_{}_surfaceshader", tag(self.node));
        if self
            .node
            .attribute("nodedef")
            .is_some_and(|v| v != definition)
            || self.node.has_attribute("version")
        {
            return Err("unsupported surface definition or version".into());
        }
        if tag(self.node) == "dot" {
            self.text("note", "string", "")?;
            return self.shader_input("in");
        }
        let front = self.shader_input("fg")?;
        let back = self.shader_input("bg")?;
        let plain = |sides: &[Side]| match sides {
            [Side { parts, .. }] if parts[0].surface.unlit => Some(parts[0].surface.clone()),
            _ => None,
        };
        let (Some(fg), Some(bg)) = (plain(&front), plain(&back)) else {
            return self.mix_surfaces(back, front);
        };
        // The unlit shader outputs premultiplied radiance. Mix it and
        // coverage together, then restore straight radiance for Hit.
        let mut associated = |s: &Surface| {
            self.c.emit(Op::Ternary(
                s.emission_color,
                s.emission,
                s.opacity,
                three(
                    |c, w, a| (c * w.x.max(0.) * a.x).with_w(a.x),
                    "vec4f(a.xyz * max(b.x, 0.0) * c.x, c.x)",
                ),
            ))
        };
        let foreground = associated(&fg)?;
        let background = associated(&bg)?;
        let weight = self.value("mix", "float", 0.)?;
        let rgba = self.c.emit(Op::Ternary(
            background,
            foreground,
            weight,
            three(|a, b, t| a.lerp(b, t.x), "mix(a, b, c.x)"),
        ))?;
        Ok(Surface {
            emission: self.shared(Vec4::ONE)?,
            emission_color: self.c.emit(Op::Unary(
                rgba,
                one(
                    |v| {
                        if v.w > 0. { v / v.w } else { Vec4::ZERO }
                    },
                    "select(vec4f(0.0), over(a, vec4f(a.w)), a.w > 0.0)",
                ),
            ))?,
            opacity: self.c.emit(Op::Swizzle(rgba, [3; 4]))?,
            ..bg
        }
        .into())
    }

    fn mix_surfaces(&mut self, back: Vec<Side>, front: Vec<Side>) -> Result<Vec<Side>> {
        let amount = self.value("mix", "float", 0.)?;
        let front_chance = self.c.emit(Op::Unary(
            amount,
            one(
                |v| v.clamp(Vec4::ZERO, Vec4::ONE),
                "clamp(a, vec4f(0.0), vec4f(1.0))",
            ),
        ))?;
        let back_chance = self
            .c
            .emit(Op::Unary(front_chance, one(|v| 1. - v, "1.0 - a")))?;
        let mut sides = Vec::with_capacity(back.len() + front.len());
        for (chance, parts) in [(back_chance, back), (front_chance, front)] {
            for side in parts {
                let chance = match side.chance {
                    Some(inner) => self.product(inner, chance)?,
                    None => chance,
                };
                sides.push(Side {
                    chance: Some(chance),
                    ..side
                });
            }
        }
        if sides.len() > MOST_SURFACES {
            return Err(format!("more than {MOST_SURFACES} mixed surfaces"));
        }
        Ok(sides)
    }

    fn surface(&mut self) -> Result<Surface> {
        // The numeric-to-surface conversion in the standard library makes
        // an unlit shader. Four-channel inputs also supply opacity.
        let converted = if tag(self.node) == "convert" {
            let (source, reg) = self.dynamic("in")?;
            if !self.inputs.is_empty() {
                return Err("unexpected surface conversion input".into());
            }
            if self
                .node
                .attribute("nodedef")
                .is_some_and(|id| id != format!("ND_convert_{source}_surfaceshader"))
                || self
                    .node
                    .attribute("version")
                    .is_some_and(|version| version != "1.0")
            {
                return Err("unsupported surface conversion definition or version".into());
            }
            let reg = if source == "integer" {
                self.c
                    .emit(Op::Unary(reg, one(|v| Vec4::splat(v.x), "vec4f(a.x)")))?
            } else {
                reg
            };
            Some((width(source)?, reg))
        } else {
            None
        };
        let unlit = tag(self.node) == "surface_unlit" || converted.is_some();
        let old = if converted.is_some() {
            false
        } else {
            match (
                unlit,
                self.node.attribute("nodedef"),
                self.node.attribute("version"),
            ) {
                (false, Some("ND_standard_surface_surfaceshader_100"), None | Some("1.0.0"))
                | (false, None, Some("1.0.0")) => true,
                (false, None | Some("ND_standard_surface_surfaceshader"), None | Some("1.0.1"))
                | (true, None | Some("ND_surface_unlit"), None) => false,
                _ => return Err("unsupported surface definition or version".into()),
            }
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
        if unlit {
            let zero = self.constant(0.)?;
            return Ok(Surface {
                unlit,
                base: zero,
                color: zero,
                specular: zero,
                ior: self.constant(1.5)?,
                metalness: zero,
                roughness: zero,
                transmission: zero,
                transmission_color: zero,
                specular_color: zero,
                coat: zero,
                coat_roughness: zero,
                emission,
                emission_color,
                opacity,
                ..Surface::default()
            });
        }
        self.standard(old, emission, emission_color, opacity)
    }

    fn standard(
        &mut self,
        old: bool,
        emission: Slot,
        emission_color: Slot,
        opacity: Slot,
    ) -> Result<Surface> {
        let normal = self.optional_normal("normal")?;
        let coat = self.scalar("coat", 0.)?;
        let coat_roughness = self.scalar("coat_roughness", 0.1)?;
        let metalness = self.scalar("metalness", 0.)?;
        let transmission = self.scalar("transmission", 0.)?;

        // A coat can deepen the color and blur the highlight of what it covers.
        let deepened = self.scalar("coat_affect_color", 0.)?;
        let gamma = self.product(coat, deepened)?;
        let deepen = |ports: &mut Self, color| {
            if ports.is_nothing(coat) || ports.is_nothing(deepened) {
                return Ok(color);
            }
            ports.c.emit(Op::Binary(
                color,
                gamma,
                two(
                    |c, g| c.max(Vec4::ZERO).powf(1. + g.x.clamp(0., 1.)),
                    "pow(max(a, vec4f(0.0)), vec4f(1.0 + clamp(b.x, 0.0, 1.0)))",
                ),
            ))
        };
        let color = self.value("base_color", "color3", if old { 1. } else { 0.8 })?;
        let base = self.scalar("base", if old { 0.8 } else { 1. })?;
        let mut color = self.product(color, base)?;
        let blurred = self.scalar("coat_affect_roughness", 0.)?;
        let mut roughness = self.scalar("specular_roughness", 0.2)?;
        if !self.is_nothing(coat) && !self.is_nothing(blurred) {
            let amount = self.product(coat, blurred)?;
            let amount = self.product(amount, coat_roughness)?;
            roughness = self.c.emit(Op::Binary(
                roughness,
                amount,
                two(|r, t| r.lerp(Vec4::ONE, t.x), "mix(a, vec4f(1.0), b.x)"),
            ))?;
        }

        let share = self.scalar("subsurface", 0.)?;
        let below_color = self.value("subsurface_color", "color3", 1.)?;
        let below_color = deepen(self, below_color)?;
        let radius = self.value("subsurface_radius", "color3", 1.)?;
        let scale = self.scalar("subsurface_scale", 1.)?;
        let below = self.spread(share, below_color, [radius, scale])?;
        // Metal keeps the color of its own.
        let bare = color;
        color = deepen(self, color)?;
        if below.is_some() {
            color = self.c.emit(Op::Ternary(
                color,
                below_color,
                share,
                three(|a, b, t| a.lerp(b, t.x), "mix(a, b, c.x)"),
            ))?;
        }
        if color != bare {
            color = self.c.emit(Op::Ternary(
                color,
                bare,
                metalness,
                three(
                    |a, b, t| a.lerp(b, t.x.clamp(0., 1.)),
                    "mix(a, b, clamp(c.x, 0.0, 1.0))",
                ),
            ))?;
        }

        let fibers = self.scalar("sheen", 0.)?;
        let fiber_color = self.value("sheen_color", "color3", 1.)?;
        let fiber_roughness = self.scalar("sheen_roughness", 0.3)?;
        let grained = self.scalar("diffuse_roughness", 0.)?;
        let stretch = self.stretch(
            ["specular_anisotropy", "tangent"],
            Some(("specular_rotation", 360.)),
            roughness,
            normal,
            standard_widths(),
        )?;
        let tint = self.coat_tint("coat_color", coat)?;
        let mut surface = Surface {
            base: self.constant(1.)?,
            color,
            metalness,
            specular: self.scalar("specular", 1.)?,
            diffuse: (!self.is_nothing(grained)).then_some(Diffuse {
                model: Rough::Oren,
                roughness: grained,
                standalone: false,
            }),
            specular_color: self.value("specular_color", "color3", 1.)?,
            roughness,
            ior: self.scalar("specular_IOR", 1.5)?,
            transmission,
            transmission_color: self.value("transmission_color", "color3", 1.)?,
            coat,
            coat_roughness,
            fuzz: self.fuzz(fibers, fiber_color, fiber_roughness, false),
            emission,
            emission_color,
            opacity,
            normal,
            stretch,
            film: self.film(
                None,
                ("thin_film_thickness", 0., 1.),
                ("thin_film_IOR", 1.5),
            )?,
            dispersion: self.dispersion("transmission_dispersion")?,
            below,
            ..Surface::default()
        };
        self.cover(&mut surface, tint)?;
        Ok(surface)
    }

    /// From an Abbe number, where zero stands for none.
    fn dispersion(&mut self, id: &str) -> Result<Option<Slot>> {
        let abbe = self.scalar(id, 0.)?;
        if self.is_nothing(abbe) {
            return Ok(None);
        }
        self.c
            .emit(Op::Unary(
                abbe,
                one(
                    |v| Vec4::splat(if v.x > 0. { 20. / v.x } else { 0. }),
                    "vec4f(select(0.0, 20.0 / a.x, a.x > 0.0))",
                ),
            ))
            .map(Some)
    }
}

/// Both widths of a brushed highlight by `mx_roughness_anisotropy`.
fn standard_widths() -> Twin<fn(Vec4, Vec4) -> Vec4> {
    two(
        |r, a| {
            let width = (r.x * r.x).clamp(f32::EPSILON, 1.);
            let aspect = (1. - a.x.clamp(0., 0.98)).sqrt();
            pair(Vec2::new((width / aspect).min(1.), width * aspect))
        },
        "vec4f(standard_widths(a.x, b.x), 0.0, 0.0)",
    )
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
