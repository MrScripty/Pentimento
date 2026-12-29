//! Material graphs and mask stacks as they are saved, and their validation.
//!
//! Documents come from project files and from the interface, so nothing in them
//! is trusted. [`MaterialGraph::check`] and [`MaskStack::check`] accept exactly
//! what the compiler can use.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::hash::{Hash, Hasher};

use super::catalog::{Control, MASK_SHAPE, MaskKind, NodeKind, Output, Setting};

/// Farthest a node may lie from the middle of the editor.
const MAX_PLACE: f32 = 100_000.0;

/// A colour at a place from 0 to 1.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RampStop {
    pub at: f32,
    /// Linear red, green and blue.
    pub color: [f32; 3],
}

/// What a setting is set to. Colours and vectors are written alike; the catalog
/// tells them apart.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ParamValue {
    Toggle(bool),
    /// Also seeds, which stay exact up to 2^24.
    Number(f32),
    Choice(String),
    Triple([f32; 3]),
    Ramp(Vec<RampStop>),
}

/// Largest seed that every interface and file format keeps exactly.
const MAX_SEED: f32 = 16_777_215.0;

impl ParamValue {
    /// What a control starts as. `None` for one that has no value of its own.
    pub fn start(control: &Control) -> Option<Self> {
        Some(match *control {
            Control::Number { start, .. } => Self::Number(start),
            Control::Color { start } | Control::Vector { start, .. } => Self::Triple(start),
            Control::Toggle { start } => Self::Toggle(start),
            Control::Choice { start, .. } => Self::Choice(start.into()),
            Control::Ramp { start } => Self::Ramp(start.to_vec()),
            Control::Seed => Self::Number(0.0),
            Control::Surface { .. } | Control::Link { .. } => return None,
        })
    }

    /// Whether the value is one the control could have given.
    pub fn fits(&self, control: &Control) -> bool {
        let within = |v: f32, min: f32, max: f32| v.is_finite() && (min..=max).contains(&v);
        match (self, control) {
            (Self::Number(v), Control::Number { min, max, .. }) => within(*v, *min, *max),
            (Self::Number(v), Control::Seed) => within(*v, 0.0, MAX_SEED) && v.fract() == 0.0,
            (Self::Triple(c), Control::Color { .. }) => c.iter().all(|v| within(*v, 0.0, 1.0)),
            (Self::Triple(c), Control::Vector { min, max, .. }) => {
                c.iter().all(|v| within(*v, *min, *max))
            }
            (Self::Toggle(_), Control::Toggle { .. }) => true,
            (Self::Choice(v), Control::Choice { options, .. }) => {
                options.iter().any(|o| o.value == v)
            }
            (Self::Ramp(stops), Control::Ramp { .. }) => {
                !stops.is_empty()
                    && stops.is_sorted_by(|a, b| a.at <= b.at)
                    && stops.iter().all(|s| {
                        within(s.at, 0.0, 1.0) && s.color.iter().all(|v| within(*v, 0.0, 1.0))
                    })
            }
            _ => false,
        }
    }
}

/// Settings that differ from how they start, by their key.
pub type Values = BTreeMap<String, ParamValue>;

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GraphNode {
    pub id: u32,
    pub kind: NodeKind,
    #[serde(default, skip_serializing_if = "Values::is_empty")]
    pub values: Values,
    /// Place in the editor.
    #[serde(default)]
    pub at: [f32; 2],
}

/// Joins an output of one node to an input of another.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GraphLink {
    pub from: u32,
    pub output: String,
    pub to: u32,
    pub input: String,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MaterialGraph {
    pub nodes: Vec<GraphNode>,
    #[serde(default)]
    pub links: Vec<GraphLink>,
}

/// One mask of a stack.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MaskLayer {
    pub id: u32,
    pub kind: MaskKind,
    #[serde(default = "yes", skip_serializing_if = "is_yes")]
    pub on: bool,
    #[serde(default, skip_serializing_if = "Values::is_empty")]
    pub values: Values,
    /// The graph of a [`MaskKind::Graph`]; its `mask` output counts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub graph: Option<MaterialGraph>,
}
fn yes() -> bool {
    true
}
fn is_yes(on: &bool) -> bool {
    *on
}

/// Masks joined from the first to the last.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct MaskStack {
    pub masks: Vec<MaskLayer>,
}

/// Why a document cannot be used. Nodes are named so that an editor can show them.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum DocumentError {
    #[error("Not enough memory or address space for the material graph.")]
    TooLarge,
    #[error("Not enough memory or address space for the layer masks.")]
    TooManyMasks,
    #[error("Two nodes or masks have the number {0}.")]
    DoubleId(u32),
    #[error("The setting \"{key}\" of {label} has a value that is not allowed.")]
    Setting {
        node: u32,
        label: &'static str,
        key: String,
    },
    #[error("A link leads to a node or socket that does not exist.")]
    Link(u32),
    #[error("A Surface joins only an input for a Surface, and such an input takes nothing else.")]
    SurfaceLink(u32),
    #[error("An input can take only one link.")]
    DoubleLink(u32),
    #[error("Links may not lead in a circle.")]
    Circle(u32),
    #[error("A material needs exactly one Material node.")]
    NoMaterial,
    #[error("A node lies outside the editor.")]
    Place(u32),
    #[error("Only a node graph mask can hold a graph, and it needs one.")]
    MaskGraph(u32),
}

fn check_values(
    id: u32,
    label: &'static str,
    values: &Values,
    settings: &[&[Setting]],
) -> Result<(), DocumentError> {
    for (key, value) in values {
        let setting = settings.iter().copied().flatten().find(|s| s.key == key);
        if !setting.is_some_and(|s| value.fits(&s.control)) {
            // Keys come from outside; an error does not repeat a whole file.
            let key = key.chars().take(40).collect();
            return Err(DocumentError::Setting {
                node: id,
                label,
                key,
            });
        }
    }
    Ok(())
}

impl GraphNode {
    pub fn input(&self, key: &str) -> Option<&'static Setting> {
        self.kind.info().inputs.iter().find(|s| s.key == key)
    }
    pub fn output(&self, key: &str) -> Option<&'static Output> {
        self.kind.info().outputs.iter().find(|o| o.key == key)
    }
}

impl MaterialGraph {
    pub fn node(&self, id: u32) -> Option<&GraphNode> {
        self.nodes.iter().find(|n| n.id == id)
    }

    /// The node whose inputs fill the layer.
    pub fn material(&self) -> Option<&GraphNode> {
        self.nodes.iter().find(|n| n.kind == NodeKind::Material)
    }

    /// Whether nodes for shading give the material its look.
    pub fn has_surface(&self) -> bool {
        let end = self.material().map(|m| m.id);
        let mut links = self.links.iter();
        links.any(|l| Some(l.to) == end && l.input == "surface")
    }

    /// Accept only a graph that can be compiled.
    pub fn check(&self) -> Result<(), DocumentError> {
        let mut nodes = HashMap::new();
        nodes
            .try_reserve(self.nodes.len())
            .map_err(|_| DocumentError::TooLarge)?;
        for n in &self.nodes {
            if nodes.insert(n.id, n).is_some() {
                return Err(DocumentError::DoubleId(n.id));
            }
            if n.at.iter().any(|v| !v.is_finite() || v.abs() > MAX_PLACE) {
                return Err(DocumentError::Place(n.id));
            }
            let info = n.kind.info();
            check_values(n.id, info.label, &n.values, &[info.inputs])?;
        }
        let materials = self
            .nodes
            .iter()
            .filter(|n| n.kind == NodeKind::Material)
            .count();
        if materials != 1 {
            return Err(DocumentError::NoMaterial);
        }
        let mut taken = HashSet::new();
        taken
            .try_reserve(self.links.len())
            .map_err(|_| DocumentError::TooLarge)?;
        for l in &self.links {
            let ends = nodes.get(&l.from).zip(nodes.get(&l.to));
            let sockets = ends.and_then(|(from, to)| {
                let output = from.output(&l.output)?.socket;
                Some((output, to.input(&l.input)?.socket?))
            });
            match sockets {
                None => return Err(DocumentError::Link(l.to)),
                Some((output, input)) if !output.joins(input) => {
                    return Err(DocumentError::SurfaceLink(l.to));
                }
                _ => {}
            }
            if !taken.insert((l.to, l.input.as_str())) {
                return Err(DocumentError::DoubleLink(l.to));
            }
        }
        self.order().map(|_| ())
    }

    /// Every node after those it needs.
    pub(super) fn order(&self) -> Result<Vec<u32>, DocumentError> {
        let mut waiting: BTreeMap<u32, usize> = self.nodes.iter().map(|n| (n.id, 0)).collect();
        let mut feeds: HashMap<u32, Vec<u32>> = HashMap::new();
        for l in &self.links {
            *waiting.entry(l.to).or_default() += 1;
            feeds.entry(l.from).or_default().push(l.to);
        }
        let mut order: Vec<u32> = waiting
            .iter()
            .filter(|(_, links)| **links == 0)
            .map(|(id, _)| *id)
            .collect();
        let mut done = 0;
        while let Some(&id) = order.get(done) {
            done += 1;
            for to in feeds.get(&id).into_iter().flatten() {
                let left = waiting.get_mut(to).expect("counted above");
                *left -= 1;
                if *left == 0 {
                    order.push(*to);
                }
            }
        }
        match waiting.iter().find(|(_, links)| **links > 0) {
            Some((id, _)) => Err(DocumentError::Circle(*id)),
            None => Ok(order),
        }
    }

    /// Whether the painted mask decides, through any links, where the layer shows.
    pub fn masks_by_paint(&self) -> bool {
        let mut open: Vec<u32> = self
            .links
            .iter()
            .filter(|l| l.input == "mask" && self.material().is_some_and(|m| m.id == l.to))
            .map(|l| l.from)
            .collect();
        let mut seen = HashSet::new();
        while let Some(id) = open.pop() {
            if !seen.insert(id) {
                continue;
            }
            if self
                .node(id)
                .is_some_and(|n| n.kind == NodeKind::PaintedMask)
            {
                return true;
            }
            open.extend(self.links.iter().filter(|l| l.to == id).map(|l| l.from));
        }
        false
    }

    /// Identity of what a node shows: it changes when the node, or anything that
    /// leads to it, is set differently, and not when nodes are only moved.
    pub fn look(&self, id: u32) -> u64 {
        let mut hash = std::hash::DefaultHasher::new();
        let mut open = vec![id];
        let mut seen = HashSet::new();
        while let Some(id) = open.pop() {
            if !seen.insert(id) {
                continue;
            }
            let Some(node) = self.node(id) else {
                continue;
            };
            (id, node.kind).hash(&mut hash);
            for (key, value) in &node.values {
                key.hash(&mut hash);
                let mut number = |v: f32| v.to_bits().hash(&mut hash);
                match value {
                    ParamValue::Toggle(on) => number(f32::from(u8::from(*on))),
                    ParamValue::Number(v) => number(*v),
                    ParamValue::Triple(v) => v.iter().for_each(|v| number(*v)),
                    ParamValue::Ramp(stops) => stops.iter().for_each(|s| {
                        number(s.at);
                        s.color.iter().for_each(|v| number(*v));
                    }),
                    ParamValue::Choice(v) => v.hash(&mut hash),
                }
            }
            let mut links: Vec<_> = self.links.iter().filter(|l| l.to == id).collect();
            links.sort_by(|a, b| a.input.cmp(&b.input));
            for l in links {
                (&l.input, l.from, &l.output).hash(&mut hash);
                open.push(l.from);
            }
        }
        hash.finish()
    }
}

impl MaskStack {
    pub fn is_empty(&self) -> bool {
        self.masks.is_empty()
    }

    /// Whether the painted mask has a place of its own in the stack.
    pub fn masks_by_paint(&self) -> bool {
        self.masks.iter().filter(|m| m.on).any(|m| {
            m.kind == MaskKind::Painted
                || m.graph.as_ref().is_some_and(MaterialGraph::masks_by_paint)
        })
    }

    pub fn check(&self) -> Result<(), DocumentError> {
        let mut ids = HashSet::new();
        ids.try_reserve(self.masks.len())
            .map_err(|_| DocumentError::TooManyMasks)?;
        for m in &self.masks {
            if !ids.insert(m.id) {
                return Err(DocumentError::DoubleId(m.id));
            }
            let info = m.kind.info();
            check_values(m.id, info.label, &m.values, &[info.settings, MASK_SHAPE])?;
            match (&m.graph, m.kind) {
                (Some(graph), MaskKind::Graph) => graph.check()?,
                (None, kind) if kind != MaskKind::Graph => {}
                _ => return Err(DocumentError::MaskGraph(m.id)),
            }
        }
        Ok(())
    }
}

/// The set value of a setting, or what it starts as.
pub(super) struct Settings<'a> {
    pub values: &'a Values,
    pub known: [&'static [Setting]; 2],
}

impl Settings<'_> {
    fn control(&self, key: &str) -> &'static Control {
        let found = self.known.iter().copied().flatten().find(|s| s.key == key);
        &found
            .expect("the compiler asks for settings of the catalog")
            .control
    }
    pub fn number(&self, key: &str) -> f32 {
        match (self.values.get(key), self.control(key)) {
            (Some(ParamValue::Number(v)), _) => *v,
            (_, Control::Number { start, .. }) => *start,
            _ => 0.0,
        }
    }
    /// 0 for what has no seed.
    pub fn seed(&self) -> u32 {
        match self
            .known
            .iter()
            .copied()
            .flatten()
            .any(|s| s.key == "seed")
        {
            true => self.number("seed") as u32,
            false => 0,
        }
    }
    pub fn triple(&self, key: &str) -> [f32; 3] {
        match (self.values.get(key), self.control(key)) {
            (Some(ParamValue::Triple(v)), _) => *v,
            (_, Control::Color { start } | Control::Vector { start, .. }) => *start,
            _ => [0.0; 3],
        }
    }
    pub fn on(&self, key: &str) -> bool {
        match (self.values.get(key), self.control(key)) {
            (Some(ParamValue::Toggle(v)), _) => *v,
            (_, Control::Toggle { start }) => *start,
            _ => false,
        }
    }
    pub fn choice(&self, key: &str) -> &str {
        match (self.values.get(key), self.control(key)) {
            (Some(ParamValue::Choice(v)), _) => v,
            (_, Control::Choice { start, .. }) => start,
            _ => "",
        }
    }
    pub fn ramp(&self, key: &str) -> Vec<RampStop> {
        match (self.values.get(key), self.control(key)) {
            (Some(ParamValue::Ramp(v)), _) => v.clone(),
            (_, Control::Ramp { start }) => start.to_vec(),
            _ => Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn graph(json: &str) -> Result<MaterialGraph, serde_json::Error> {
        serde_json::from_str(json)
    }
    const NODES: &str =
        r#"{"id":1,"kind":"Material"},{"id":2,"kind":"Noise"},{"id":3,"kind":"Ramp"}"#;
    fn linked(links: &str) -> MaterialGraph {
        graph(&format!(r#"{{"nodes":[{NODES}],"links":[{links}]}}"#)).unwrap()
    }
    fn link(from: u32, output: &str, to: u32, input: &str) -> String {
        format!(r#"{{"from":{from},"output":"{output}","to":{to},"input":"{input}"}}"#)
    }

    #[test]
    fn a_graph_survives_saving_and_leaves_out_what_was_not_set() {
        let mut g = linked(&link(2, "value", 3, "value"));
        g.nodes[1]
            .values
            .insert("size".into(), ParamValue::Number(4.25));
        g.nodes[1]
            .values
            .insert("style".into(), ParamValue::Choice("Ridged".into()));
        g.nodes[2].values.insert(
            "ramp".into(),
            ParamValue::Ramp(vec![RampStop {
                at: 0.5,
                color: [0.1, 0.2, 0.3],
            }]),
        );
        g.nodes[0]
            .values
            .insert("color".into(), ParamValue::Triple([0.1, 0.5, 1.0]));
        g.nodes[0]
            .values
            .insert("lay_height".into(), ParamValue::Toggle(true));
        g.check().unwrap();
        let text = serde_json::to_string(&g).unwrap();
        assert_eq!(graph(&text).unwrap(), g);
        let plain = serde_json::to_string(&linked("")).unwrap();
        assert!(!plain.contains("values"));
    }

    #[test]
    fn malformed_graphs_are_refused_with_the_place_of_the_fault() {
        use DocumentError as E;
        let circle = [
            link(2, "value", 3, "value"),
            link(3, "color", 2, "position"),
        ]
        .join(",");
        assert_eq!(linked(&circle).check(), Err(E::Circle(2)));
        assert_eq!(
            linked(&link(2, "value", 2, "size")).check(),
            Err(E::Circle(2))
        );
        for bad in [
            link(9, "value", 3, "value"),
            link(2, "value", 9, "value"),
            link(2, "nothing", 3, "value"),
            link(2, "value", 3, "nothing"),
            // A ramp is a setting but not a socket.
            link(2, "value", 3, "ramp"),
            link(1, "value", 3, "value"),
        ] {
            assert!(matches!(linked(&bad).check(), Err(E::Link(_))), "{bad}");
        }
        let twice = [link(2, "value", 3, "value"), link(2, "color", 3, "value")].join(",");
        assert_eq!(linked(&twice).check(), Err(E::DoubleLink(3)));

        let with = |key: &str, value: ParamValue| {
            let mut g = linked("");
            g.nodes[1].values.insert(key.into(), value);
            g.check()
        };
        for (key, value) in [
            ("size", ParamValue::Number(f32::NAN)),
            ("size", ParamValue::Number(0.0)),
            ("size", ParamValue::Number(1.0e9)),
            ("size", ParamValue::Toggle(true)),
            ("detail", ParamValue::Number(1000.0)),
            ("seed", ParamValue::Number(1.5)),
            ("seed", ParamValue::Number(-1.0)),
            ("style", ParamValue::Choice("Wild".into())),
            ("position", ParamValue::Triple([0.0; 3])),
            ("unknown", ParamValue::Number(1.0)),
        ] {
            assert!(
                matches!(with(key, value.clone()), Err(E::Setting { node: 2, .. })),
                "{key} {value:?}"
            );
        }
        let ramp = |stops: &[f32]| {
            let mut g = linked("");
            let stops = stops.iter().map(|at| RampStop {
                at: *at,
                color: [0.0; 3],
            });
            g.nodes[2]
                .values
                .insert("ramp".into(), ParamValue::Ramp(stops.collect()));
            g.check()
        };
        ramp(&[0.0, 0.5, 0.5, 1.0]).unwrap();
        ramp(&[0.1; 1024]).unwrap();
        for stops in [&[][..], &[0.5, 0.2], &[f32::NAN], &[2.0]] {
            assert!(ramp(stops).is_err(), "{stops:?}");
        }

        let none = graph(r#"{"nodes":[]}"#).unwrap();
        assert_eq!(none.check(), Err(E::NoMaterial));
        let two = graph(r#"{"nodes":[{"id":1,"kind":"Material"},{"id":2,"kind":"Material"}]}"#);
        assert_eq!(two.unwrap().check(), Err(E::NoMaterial));
        let same = graph(r#"{"nodes":[{"id":1,"kind":"Material"},{"id":1,"kind":"Noise"}]}"#);
        assert_eq!(same.unwrap().check(), Err(E::DoubleId(1)));
        let mut far = linked("");
        far.nodes[0].at = [f32::INFINITY, 0.0];
        assert_eq!(far.check(), Err(E::Place(1)));
        let many = MaterialGraph {
            nodes: (0..300)
                .map(|id| GraphNode {
                    id,
                    kind: NodeKind::Noise,
                    values: Values::new(),
                    at: [0.0; 2],
                })
                .collect(),
            links: Vec::new(),
        };
        assert_eq!(many.check(), Err(E::NoMaterial));

        for text in [
            r#"{"nodes":[{"id":1,"kind":"Teapot"}]}"#,
            r#"{"nodes":[{"id":-1,"kind":"Noise"}]}"#,
            r#"{"nodes":[{"id":1,"kind":"Noise","code":"x"}]}"#,
        ] {
            assert!(graph(text).is_err(), "{text}");
        }
    }

    #[test]
    fn surfaces_join_only_surfaces() {
        let nodes = r#"{"id":1,"kind":"Material"},{"id":2,"kind":"SkinSurface"},
            {"id":3,"kind":"MixSurfaces"},{"id":4,"kind":"Noise"}"#;
        let with = |links: &[String]| {
            let links = links.join(",");
            graph(&format!(r#"{{"nodes":[{nodes}],"links":[{links}]}}"#)).unwrap()
        };
        let good = with(&[
            link(4, "value", 2, "amount"),
            link(2, "surface", 3, "a"),
            link(3, "surface", 1, "surface"),
        ]);
        good.check().unwrap();
        assert!(good.has_surface() && !with(&[link(2, "surface", 3, "a")]).has_surface());
        for bad in [
            link(2, "surface", 1, "color"),
            link(2, "surface", 3, "factor"),
            link(4, "color", 1, "surface"),
            link(4, "value", 3, "b"),
        ] {
            let found = with(std::slice::from_ref(&bad)).check();
            assert!(matches!(found, Err(DocumentError::SurfaceLink(_))), "{bad}");
        }
    }

    #[test]
    fn mask_stacks_are_checked_as_strictly() {
        let mask = |kind| MaskLayer {
            id: 1,
            kind,
            on: true,
            values: Values::new(),
            graph: None,
        };
        let stack = |masks: Vec<MaskLayer>| MaskStack { masks }.check();
        stack(vec![mask(MaskKind::Edges)]).unwrap();
        assert!(stack(vec![mask(MaskKind::Graph)]).is_err());
        let mut with_graph = mask(MaskKind::Graph);
        with_graph.graph = Some(linked(""));
        stack(vec![with_graph.clone()]).unwrap();
        with_graph.kind = MaskKind::Edges;
        assert!(stack(vec![with_graph]).is_err());
        assert!(stack(vec![mask(MaskKind::Edges), mask(MaskKind::Noise)]).is_err());
        let mut bad = mask(MaskKind::Edges);
        bad.values.insert("amount".into(), ParamValue::Number(2.0));
        assert!(stack(vec![bad]).is_err());
        let many = (0..40).map(|id| MaskLayer {
            id,
            ..mask(MaskKind::Noise)
        });
        assert_eq!(stack(many.collect()), Ok(()));
    }

    #[test]
    fn a_nodes_look_follows_only_what_leads_to_it() {
        let g = linked(&link(2, "value", 3, "value"));
        let looks = |g: &MaterialGraph| [1, 2, 3].map(|id| g.look(id));
        let before = looks(&g);
        let mut moved = g.clone();
        moved.nodes[1].at = [50.0, 9.0];
        assert_eq!(looks(&moved), before);
        let mut changed = g.clone();
        changed.nodes[1]
            .values
            .insert("size".into(), ParamValue::Number(3.0));
        let after = looks(&changed);
        assert_eq!(after[0], before[0]);
        assert!(after[1] != before[1] && after[2] != before[2]);
    }
}
