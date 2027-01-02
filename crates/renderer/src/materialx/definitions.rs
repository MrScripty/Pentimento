//! Portable node definitions implemented by local nodegraphs.
//! Each expansion binds caller ports to this instance's interface. References
//! to the same node from two different instances must never share those slots.
use super::*;

pub(super) type Outputs<'a> = HashMap<&'a str, (&'a str, Slot)>;

pub(super) enum Compiled<'a> {
    Closure(Closure),
    Outputs(Outputs<'a>),
    Uniform(Uniform<'a>),
    Value(Slot),
    Shader(Vec<Side>),
}

pub(super) struct Instance<'a> {
    pub(super) graph: Element<'a>,
    pub(super) bindings: HashMap<&'a str, Element<'a>>,
}

pub(super) struct Definitions<'a> {
    by_category: HashMap<&'a str, Vec<Element<'a>>>,
    implementations: HashMap<&'a str, Element<'a>>,
}

impl<'a> Definitions<'a> {
    pub(super) fn new(root: Element<'a>) -> Result<Self> {
        let mut defs = Self {
            by_category: HashMap::new(),
            implementations: HashMap::new(),
        };
        for el in root.children().filter(|n| n.is_element()) {
            match tag(el) {
                "nodedef" => {
                    let category = el
                        .attribute("node")
                        .ok_or("missing node category on nodedef")?;
                    defs.by_category.entry(category).or_default().push(el);
                }
                "nodegraph" => {
                    if let Some(id) = el.attribute("nodedef")
                        && defs.implementations.insert(id, el).is_some()
                    {
                        return Err("ambiguous nodegraph implementation".into());
                    }
                }
                _ => {}
            }
        }
        Ok(defs)
    }

    pub(super) fn find(&self, node: Element<'a>) -> Result<Option<Element<'a>>> {
        let Some(candidates) = self.by_category.get(tag(node)) else {
            return Ok(None);
        };
        let mut matches = candidates.iter().copied().filter(|def| {
            node.attribute("nodedef")
                .is_none_or(|id| def.attribute("name") == Some(id))
                && node
                    .attribute("version")
                    .is_none_or(|v| def.attribute("version") == Some(v))
                && {
                    let mut outputs = def.children().filter(|n| tag(*n) == "output");
                    let first = outputs.next();
                    if node.attribute("type") == Some("multioutput") {
                        outputs.next().is_some()
                    } else {
                        first.is_some_and(|n| n.attribute("type") == node.attribute("type"))
                            && outputs.next().is_none()
                    }
                }
        });
        let def = matches.next().ok_or("no matching local nodedef")?;
        if matches.next().is_some() {
            return Err("ambiguous local nodedef, specify nodedef by name".into());
        }
        Ok(Some(def))
    }
}

impl<'a> Compiler<'a> {
    pub(super) fn instantiate(
        &mut self,
        node: Element<'a>,
        def: Element<'a>,
    ) -> Result<Compiled<'a>> {
        let graph = *self
            .definitions
            .implementations
            .get(name(def)?)
            .ok_or("missing local nodegraph implementation")?;
        if self.instances.iter().any(|i| i.graph == graph) {
            return Err("recursive nodedef implementation".into());
        }
        if self.instances.len() >= 16 {
            return Err("nodedef nesting exceeds 16 instances".into());
        }
        let mut bindings = HashMap::new();
        let mut outputs = Vec::new();
        for port in def.children().filter(|n| n.is_element()) {
            match tag(port) {
                "input" => {
                    let key = name(port)?;
                    let actual = self.names.get(&(node.id(), key)).copied().unwrap_or(port);
                    if ty(port)? != ty(actual)? {
                        return Err(format!("nodedef type mismatch for '{}'", label(key)));
                    }
                    if actual == port && !port.has_attribute("value") {
                        return Err(format!("missing nodedef input '{}'", label(key)));
                    }
                    bindings.insert(key, actual);
                }
                "output" => {
                    let found = self.lookup(graph, name(port)?)?;
                    if tag(found) != "output" || ty(found)? != ty(port)? {
                        return Err("nodedef output does not match implementation".into());
                    }
                    outputs.push(found);
                }
                _ => return Err("expected nodedef inputs and outputs".into()),
            }
        }
        for input in node.children().filter(|n| n.is_element()) {
            if !bindings.contains_key(name(input)?) {
                return Err("unknown nodedef input".into());
            }
        }
        self.instances.push(Instance { graph, bindings });
        if outputs.len() > 1 {
            let result = self.local_outputs(node, graph, outputs)?;
            self.instances.pop();
            return Ok(Compiled::Outputs(result));
        }
        let output = outputs.pop().ok_or("missing nodedef output")?;
        let (source, port) = self.source(output)?;
        if port == source || port.has_attribute("channels") || ty(source)? == "multioutput" {
            return Err("nodedef output requires a single typed node".into());
        }
        let result = self.lower(source)?;
        self.instances.pop();
        Ok(result)
    }

    // Resolve the requested output branches together. Shared producers are
    // evaluated once for this instance, and unused branches stay unreachable.
    fn local_outputs(
        &mut self,
        node: Element<'a>,
        graph: Element<'a>,
        outputs: Vec<Element<'a>>,
    ) -> Result<Outputs<'a>> {
        let names = self
            .requested
            .remove(&node.id())
            .ok_or("missing named local outputs")?;
        let mut roots = Vec::new();
        let mut selected = Vec::new();
        for output in outputs {
            let key = name(output)?;
            if names.contains(key) {
                width(ty(output)?)?;
                if let Some(root) = self.require(output)? {
                    roots.push(root);
                }
                selected.push((key, output));
            }
        }
        if selected.len() != names.len() {
            return Err("unknown local output".into());
        }
        let order = self.lower_nodes(&roots)?;
        let mut ports = Ports {
            c: self,
            node: graph,
            inputs: selected.iter().copied().collect(),
        };
        let mut result = HashMap::new();
        for (key, output) in selected {
            let t = ty(output)?;
            let value = ports.value(key, t, 0.)?;
            result.insert(key, (t, value));
        }
        self.forget(order);
        Ok(result)
    }
}
