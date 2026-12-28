//! What graphs and masks can be made of, as the renderer lists it.
use super::{GraphLink, GraphNode, MaterialGraph, ParamValue, RampStop, Values};
use serde::Deserialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
pub enum SocketType {
    Value,
    Color,
    Vector,
    /// Everything about how a material takes light, together. It joins only its like.
    Surface,
}
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ChoiceOption {
    pub value: String,
    pub label: String,
}
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub enum Control {
    Number {
        min: f32,
        max: f32,
        step: f32,
        power: f32,
        unit: String,
        start: f32,
    },
    /// Linear red, green and blue.
    Color {
        start: [f32; 3],
    },
    Vector {
        min: f32,
        max: f32,
        step: f32,
        unit: String,
        start: [f32; 3],
    },
    Toggle {
        start: bool,
    },
    Choice {
        options: Vec<ChoiceOption>,
        start: String,
    },
    Ramp {
        start: Vec<RampStop>,
    },
    Seed,
    /// Follows the surface until something is linked.
    Surface {
        label: String,
    },
    /// Has no value of its own. The label says what counts until something is linked.
    Link {
        label: String,
    },
}
impl Control {
    pub fn start(&self) -> ParamValue {
        match self {
            Self::Number { start, .. } => ParamValue::Number(*start),
            Self::Color { start } | Self::Vector { start, .. } => ParamValue::Triple(*start),
            Self::Toggle { start } => ParamValue::Toggle(*start),
            Self::Choice { start, .. } => ParamValue::Choice(start.clone()),
            Self::Ramp { start } => ParamValue::Ramp(start.clone()),
            Self::Seed | Self::Surface { .. } | Self::Link { .. } => ParamValue::Number(0.0),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Condition {
    pub key: String,
    pub is: Vec<String>,
}
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Setting {
    pub key: String,
    pub label: String,
    pub hint: String,
    pub control: Control,
    /// Present when the setting can be linked.
    pub socket: Option<SocketType>,
    /// Only used while another setting has one of these choices.
    pub when: Option<Condition>,
}
impl Setting {
    pub fn value(&self, values: &Values) -> ParamValue {
        let set = values.get(&self.key).cloned();
        set.unwrap_or_else(|| self.control.start())
    }
    /// Sets a value. What equals the start is left out, as in saved files.
    pub fn put(&self, values: &mut Values, value: ParamValue) {
        if value == self.control.start() {
            values.remove(&self.key);
        } else {
            values.insert(self.key.clone(), value);
        }
    }
    /// Whether the setting has any effect, given the others.
    pub fn applies<'a>(&self, all: impl IntoIterator<Item = &'a Setting>, values: &Values) -> bool {
        let Some(when) = &self.when else { return true };
        let other = all.into_iter().find(|s| s.key == when.key);
        other.is_some_and(|other| match other.value(values) {
            ParamValue::Choice(value) => when.is.contains(&value),
            ParamValue::Toggle(on) => when.is.iter().any(|is| *is == on.to_string()),
            _ => false,
        })
    }
    /// The words for the value of a choice.
    pub fn choice(&self, values: &Values) -> Option<&str> {
        let Control::Choice { options, start } = &self.control else {
            return None;
        };
        let value = match values.get(&self.key) {
            Some(ParamValue::Choice(value)) => value,
            _ => start,
        };
        let option = options.iter().find(|o| o.value == *value)?;
        Some(&option.label)
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct OutputSocket {
    pub key: String,
    pub label: String,
    pub socket: SocketType,
}
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct NodeInfo {
    pub kind: String,
    pub label: String,
    pub hint: String,
    pub group: String,
    pub inputs: Vec<Setting>,
    pub outputs: Vec<OutputSocket>,
}
impl NodeInfo {
    /// The node that every graph ends in. There is always exactly one.
    pub fn is_end(&self) -> bool {
        self.group == "Output"
    }
    pub fn setting(&self, key: &str) -> Option<&Setting> {
        self.inputs.iter().find(|s| s.key == key)
    }
    pub fn output(&self, key: &str) -> Option<&OutputSocket> {
        self.outputs.iter().find(|o| o.key == key)
    }
    /// What a node that can do several things is set to do: its first setting, if
    /// that is a choice.
    pub fn doing(&self, values: &Values) -> &str {
        let first = self.inputs.first();
        first.and_then(|s| s.choice(values)).unwrap_or_default()
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct MaskInfo {
    pub kind: String,
    pub label: String,
    pub hint: String,
    pub settings: Vec<Setting>,
}
impl MaskInfo {
    /// Masks of this kind are made of nodes.
    pub fn is_graph(&self) -> bool {
        self.kind == "Graph"
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Catalog {
    /// Key and label of each group of the menu that adds nodes.
    pub groups: Vec<(String, String)>,
    pub nodes: Vec<NodeInfo>,
    pub masks: Vec<MaskInfo>,
    /// Settings that every mask has: how it is shaped and joined to those below.
    pub mask_shape: Vec<Setting>,
    pub max_nodes: Option<usize>,
    pub max_masks: Option<usize>,
}
impl Catalog {
    pub fn node(&self, kind: &str) -> Option<&NodeInfo> {
        self.nodes.iter().find(|n| n.kind == kind)
    }
    pub fn mask(&self, kind: &str) -> Option<&MaskInfo> {
        self.masks.iter().find(|m| m.kind == kind)
    }
    pub fn is_end(&self, node: &GraphNode) -> bool {
        self.node(&node.kind).is_some_and(NodeInfo::is_end)
    }
    /// A graph with nothing but its end.
    pub fn empty_graph(&self) -> Option<MaterialGraph> {
        let end = self.nodes.iter().find(|n| n.is_end())?;
        Some(MaterialGraph {
            nodes: vec![GraphNode {
                id: 1,
                kind: end.kind.clone(),
                values: Values::new(),
                at: [0.0; 2],
            }],
            links: Vec::new(),
        })
    }
    /// Nodes that are a whole surface by themselves, with which one can begin.
    pub fn surfaces(&self) -> impl Iterator<Item = &NodeInfo> {
        let whole = |n: &&NodeInfo| {
            let gives = n.outputs.iter().any(|o| o.socket == SocketType::Surface);
            gives
                && n.inputs
                    .iter()
                    .all(|s| s.socket != Some(SocketType::Surface))
        };
        self.nodes.iter().filter(whole)
    }
    /// Start a surface without changing the material settings that its node supports.
    pub fn from_material(
        &self,
        kind: &str,
        now: &pentimento_ipc::ObjectMaterial,
    ) -> Option<MaterialGraph> {
        let values = Values::from([
            (
                "color".into(),
                ParamValue::Triple(crate::colors::to_linear(now.color)),
            ),
            ("roughness".into(), ParamValue::Number(now.roughness)),
            ("metallic".into(), ParamValue::Number(now.metallic)),
            ("reflections".into(), ParamValue::Number(now.reflectance)),
        ]);
        self.surface_graph(kind, &values)
    }
    /// A graph with one node that is a whole surface. It takes over the values given for
    /// settings that it has.
    pub fn surface_graph(&self, kind: &str, values: &Values) -> Option<MaterialGraph> {
        let info = self.surfaces().find(|n| n.kind == kind)?;
        let is_surface = |s: &&Setting| s.socket == Some(SocketType::Surface);
        let mut graph = self.empty_graph()?;
        let end = graph.nodes.first()?;
        let input = self.node(&end.kind)?.inputs.iter().find(is_surface)?;
        let link = GraphLink {
            from: 2,
            output: info.outputs.first()?.key.clone(),
            to: end.id,
            input: input.key.clone(),
        };
        let mut kept = Values::new();
        for setting in &info.inputs {
            if let Some(value) = values.get(&setting.key) {
                setting.put(&mut kept, value.clone());
            }
        }
        graph.nodes.push(GraphNode {
            id: 2,
            kind: info.kind.clone(),
            values: kept,
            at: [-240.0, 0.0],
        });
        graph.links.push(link);
        Some(graph)
    }
    /// Settings of a mask in the order they are shown. The first mask of a stack has
    /// nothing below it to be joined with.
    pub fn mask_settings<'a>(
        &'a self,
        info: &'a MaskInfo,
        first: bool,
    ) -> impl Iterator<Item = &'a Setting> {
        let shape = self.mask_shape.iter();
        info.settings
            .iter()
            .chain(shape.filter(move |s| !(first && s.key == "blend")))
    }

    /// Nodes of the menu that match every word, those whose name starts with the
    /// text first. Without a text they come in the order of their groups.
    pub fn found(&self, text: &str) -> Vec<&NodeInfo> {
        let text = text.trim().to_lowercase();
        let words: Vec<&str> = text.split_whitespace().collect();
        let fits = |node: &&NodeInfo| {
            let all = format!("{} {}", node.label, node.hint).to_lowercase();
            !node.is_end() && words.iter().all(|word| all.contains(word))
        };
        let mut found: Vec<&NodeInfo> = self.nodes.iter().filter(fits).collect();
        if words.is_empty() {
            let place = |n: &NodeInfo| self.groups.iter().position(|(key, _)| *key == n.group);
            found.sort_by_key(|n| place(n));
        } else {
            found.sort_by_key(|n| !n.label.to_lowercase().starts_with(words[0]));
        }
        found
    }
}
