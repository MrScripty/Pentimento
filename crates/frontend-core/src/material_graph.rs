//! Material graphs and mask stacks as documents, and every edit of them.
//!
//! Which nodes, masks and settings exist is told by the renderer's catalog; nothing
//! here knows one by name except that one node ends every graph. Edits return a new
//! document and leave the old one as it was. The renderer checks every document it
//! gets, so refusals here only spare the user a round trip.
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};

mod catalog;
pub mod ramp;
pub use catalog::*;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct RampStop {
    pub at: f32,
    /// Linear red, green and blue.
    pub color: [f32; 3],
}

/// What a setting is set to. Colors and vectors are written alike.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ParamValue {
    Toggle(bool),
    Number(f32),
    Choice(String),
    Triple([f32; 3]),
    Ramp(Vec<RampStop>),
}

/// Settings that differ from how they start, by their key.
pub type Values = BTreeMap<String, ParamValue>;
pub type NodeIds = BTreeSet<u32>;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GraphNode {
    pub id: u32,
    pub kind: String,
    #[serde(default, skip_serializing_if = "Values::is_empty")]
    pub values: Values,
    #[serde(default)]
    pub at: [f32; 2],
}
/// Joins an output of one node to an input of another.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GraphLink {
    pub from: u32,
    pub output: String,
    pub to: u32,
    pub input: String,
}
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct MaterialGraph {
    pub nodes: Vec<GraphNode>,
    #[serde(default)]
    pub links: Vec<GraphLink>,
}

/// One mask. The last one of a stack is applied last and shown on top.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MaskLayer {
    pub id: u32,
    pub kind: String,
    #[serde(default = "yes", skip_serializing_if = "is_yes")]
    pub on: bool,
    #[serde(default, skip_serializing_if = "Values::is_empty")]
    pub values: Values,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub graph: Option<MaterialGraph>,
}
fn yes() -> bool {
    true
}
fn is_yes(on: &bool) -> bool {
    *on
}
pub type MaskStack = Vec<MaskLayer>;

/// Keep ascending ids for ordinary edits. A graph from another editor may
/// already contain u32::MAX, in which case unoccupied ids remain available.
fn free_ids(used: impl Iterator<Item = u32> + Clone) -> impl Iterator<Item = u32> {
    let last = used.clone().max().unwrap_or(0);
    let gaps = std::iter::once_with(move || {
        let taken: NodeIds = used.collect();
        (1..=last).filter(move |id| !taken.contains(id))
    });
    (last..u32::MAX).map(|id| id + 1).chain(gaps.flatten())
}

impl MaterialGraph {
    pub fn node(&self, id: u32) -> Option<&GraphNode> {
        self.nodes.iter().find(|n| n.id == id)
    }
    /// The link that feeds an input.
    pub fn link_into(&self, node: u32, input: &str) -> Option<&GraphLink> {
        self.links.iter().find(|l| l.to == node && l.input == input)
    }

    /// Adds a node and tells its number; none when the graph is full.
    pub fn with_node(&self, catalog: &Catalog, kind: &str, at: [f32; 2]) -> Option<(Self, u32)> {
        let info = catalog.node(kind)?;
        if info.is_end() || catalog.max_nodes.is_some_and(|max| self.nodes.len() >= max) {
            return None;
        }
        let id = free_ids(self.nodes.iter().map(|n| n.id)).next()?;
        let mut graph = self.clone();
        graph.nodes.push(GraphNode {
            id,
            kind: kind.into(),
            values: Values::new(),
            at: at.map(f32::round),
        });
        Some((graph, id))
    }

    pub fn with_value(&self, id: u32, setting: &Setting, value: ParamValue) -> Self {
        let mut graph = self.clone();
        if let Some(node) = graph.nodes.iter_mut().find(|n| n.id == id) {
            setting.put(&mut node.values, value);
        }
        graph
    }
    /// Every setting of a node as it started.
    pub fn with_reset(&self, id: u32) -> Self {
        let mut graph = self.clone();
        if let Some(node) = graph.nodes.iter_mut().find(|n| n.id == id) {
            node.values.clear();
        }
        graph
    }

    pub fn moved(&self, ids: &NodeIds, by: [f32; 2]) -> Self {
        let mut graph = self.clone();
        for node in graph.nodes.iter_mut().filter(|n| ids.contains(&n.id)) {
            node.at = [node.at[0] + by[0], node.at[1] + by[1]].map(f32::round);
        }
        graph
    }

    /// Whether `to` is needed, directly or not, to work out `from`.
    fn leads_to(&self, to: u32, from: u32) -> bool {
        let mut open = vec![from];
        let mut seen = NodeIds::new();
        while let Some(id) = open.pop() {
            if id == to {
                return true;
            }
            if seen.insert(id) {
                let feeding = self.links.iter().filter(|l| l.to == id);
                open.extend(feeding.map(|l| l.from));
            }
        }
        false
    }
    /// Why a link cannot be made, in words for the user.
    pub fn refusal(&self, catalog: &Catalog, link: &GraphLink) -> Option<&'static str> {
        let info = |id| catalog.node(&self.node(id)?.kind);
        let output = info(link.from).and_then(|i| i.output(&link.output));
        let input = info(link.to).and_then(|i| i.setting(&link.input));
        if output.is_none() || input.is_none_or(|s| s.socket.is_none()) {
            return Some("Nothing can be linked here.");
        }
        let gives = output.map(|o| o.socket) == Some(SocketType::Surface);
        let takes = input.and_then(|s| s.socket) == Some(SocketType::Surface);
        if gives != takes {
            return Some(if gives {
                "A surface can only be linked to an input for a surface."
            } else {
                "This input takes only a surface, from a node of the group Shading."
            });
        }
        self.leads_to(link.to, link.from)
            .then_some("This would lead in a circle.")
    }
    /// An input takes one link; a new one replaces it.
    pub fn with_link(&self, catalog: &Catalog, link: GraphLink) -> Result<Self, &'static str> {
        if let Some(why) = self.refusal(catalog, &link) {
            return Err(why);
        }
        let mut graph = self.clone();
        graph
            .links
            .retain(|l| l.to != link.to || l.input != link.input);
        graph.links.push(link);
        Ok(graph)
    }
    pub fn without_links(&self, gone: &[GraphLink]) -> Self {
        let mut graph = self.clone();
        graph.links.retain(|l| !gone.contains(l));
        graph
    }

    /// The nodes of a choice that may be deleted and copied: all but the end.
    fn loose(&self, catalog: &Catalog, ids: &NodeIds) -> NodeIds {
        let loose = |n: &&GraphNode| ids.contains(&n.id) && !catalog.is_end(n);
        self.nodes.iter().filter(loose).map(|n| n.id).collect()
    }
    pub fn without_nodes(&self, catalog: &Catalog, ids: &NodeIds) -> Self {
        let gone = self.loose(catalog, ids);
        let mut graph = self.clone();
        graph.nodes.retain(|n| !gone.contains(&n.id));
        graph
            .links
            .retain(|l| !gone.contains(&l.from) && !gone.contains(&l.to));
        graph
    }
    /// The chosen nodes with the links between them, for pasting.
    pub fn copied(&self, catalog: &Catalog, ids: &NodeIds) -> Self {
        let kept = self.loose(catalog, ids);
        let inside = |l: &&GraphLink| kept.contains(&l.from) && kept.contains(&l.to);
        Self {
            nodes: self
                .nodes
                .iter()
                .filter(|n| kept.contains(&n.id))
                .cloned()
                .collect(),
            links: self.links.iter().filter(inside).cloned().collect(),
        }
    }
    /// Adds copied nodes under new numbers, moved by `by`; none when there is no room.
    pub fn with_copies(
        &self,
        catalog: &Catalog,
        copied: &Self,
        by: [f32; 2],
    ) -> Option<(Self, NodeIds)> {
        let count = self.nodes.len().checked_add(copied.nodes.len())?;
        if copied.nodes.is_empty() || catalog.max_nodes.is_some_and(|max| count > max) {
            return None;
        }
        let free = free_ids(self.nodes.iter().map(|n| n.id));
        let new: HashMap<u32, u32> = copied.nodes.iter().map(|n| n.id).zip(free).collect();
        if new.len() != copied.nodes.len() {
            return None;
        }
        let mut graph = self.clone();
        for node in &copied.nodes {
            graph.nodes.push(GraphNode {
                id: new[&node.id],
                at: [node.at[0] + by[0], node.at[1] + by[1]].map(f32::round),
                ..node.clone()
            });
        }
        for link in &copied.links {
            if let (Some(from), Some(to)) = (new.get(&link.from), new.get(&link.to)) {
                graph.links.push(GraphLink {
                    from: *from,
                    to: *to,
                    ..link.clone()
                });
            }
        }
        Some((graph, new.into_values().collect()))
    }
}

/// Adds a mask on top and tells its number; none when the stack is full.
pub fn with_mask(stack: &MaskStack, catalog: &Catalog, kind: &str) -> Option<(MaskStack, u32)> {
    let info = catalog.mask(kind)?;
    if catalog.max_masks.is_some_and(|max| stack.len() >= max) {
        return None;
    }
    let id = free_ids(stack.iter().map(|m| m.id)).next()?;
    let mut stack = stack.clone();
    stack.push(MaskLayer {
        id,
        kind: kind.into(),
        on: true,
        values: Values::new(),
        graph: info.is_graph().then(|| catalog.empty_graph()).flatten(),
    });
    Some((stack, id))
}
/// Moves a mask to a place counted from the bottom.
pub fn with_mask_at(stack: &MaskStack, id: u32, to: usize) -> MaskStack {
    let mut stack = stack.clone();
    if let Some(from) = stack.iter().position(|m| m.id == id) {
        let mask = stack.remove(from);
        stack.insert(to.min(stack.len()), mask);
    }
    stack
}
pub fn with_mask_changed(
    stack: &MaskStack,
    id: u32,
    change: impl FnOnce(&mut MaskLayer),
) -> MaskStack {
    let mut stack = stack.clone();
    if let Some(mask) = stack.iter_mut().find(|m| m.id == id) {
        change(mask);
    }
    stack
}

#[cfg(test)]
pub(crate) mod tests;
