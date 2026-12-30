//! Portable, single-output node definitions implemented by local nodegraphs.
//! Each expansion binds caller ports to this instance's interface. References
//! to the same node from two different instances must never share those slots.
use super::*;

pub(super) enum Compiled {
    Value(Slot),
    Shader(Surface),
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
                && def
                    .children()
                    .any(|n| tag(n) == "output" && n.attribute("type") == node.attribute("type"))
        });
        let def = matches.next().ok_or("no matching local nodedef")?;
        if matches.next().is_some() {
            return Err("ambiguous local nodedef, specify nodedef by name".into());
        }
        Ok(Some(def))
    }
}

impl<'a> Compiler<'a> {
    pub(super) fn instantiate(&mut self, node: Element<'a>, def: Element<'a>) -> Result<Compiled> {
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
        let mut output = None;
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
                "output" if output.is_none() => {
                    let found = self.lookup(graph, name(port)?)?;
                    if tag(found) != "output" || ty(found)? != ty(port)? {
                        return Err("nodedef output does not match implementation".into());
                    }
                    output = Some(found);
                }
                _ => return Err("expected inputs and a single nodedef output".into()),
            }
        }
        for input in node.children().filter(|n| n.is_element()) {
            if !bindings.contains_key(name(input)?) {
                return Err("unknown nodedef input".into());
            }
        }
        self.instances.push(Instance { graph, bindings });
        let output = output.ok_or("missing nodedef output")?;
        let (source, port) = self.source(output)?;
        if port == source || port.has_attribute("channels") || ty(source)? == "multioutput" {
            return Err("nodedef output requires a single typed node".into());
        }
        let result = self.lower(source)?;
        self.instances.pop();
        Ok(result)
    }
}
