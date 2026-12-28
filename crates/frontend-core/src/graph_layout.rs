//! Where everything on a node lies, in the units of the canvas, and how the canvas
//! is moved and zoomed.
use crate::material_graph::{Catalog, GraphLink, GraphNode, MaterialGraph, NodeInfo, Setting};
use std::collections::HashMap;

pub const NODE_WIDTH: f32 = 156.0;
pub const HEAD: f32 = 26.0;
pub const ROW: f32 = 20.0;
pub const PICTURE: f32 = 76.0;
const FOOT: f32 = 6.0;

pub type Point = [f32; 2];

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Area {
    pub min: Point,
    pub max: Point,
}
impl Area {
    /// The area between two corners in any order.
    pub fn between(a: Point, b: Point) -> Self {
        Self {
            min: [a[0].min(b[0]), a[1].min(b[1])],
            max: [a[0].max(b[0]), a[1].max(b[1])],
        }
    }
    pub fn touches(&self, other: &Self) -> bool {
        (0..2).all(|i| self.min[i] < other.max[i] && self.max[i] > other.min[i])
    }
    /// The smallest area around all of them.
    pub fn around(areas: impl IntoIterator<Item = Self>) -> Option<Self> {
        areas.into_iter().reduce(|a, b| Self {
            min: [a.min[0].min(b.min[0]), a.min[1].min(b.min[1])],
            max: [a.max[0].max(b.max[0]), a.max[1].max(b.max[1])],
        })
    }
}

/// A node with what the catalog says about it and the inputs that are in view.
#[derive(Debug, Clone)]
pub struct NodeShape<'a> {
    pub node: &'a GraphNode,
    pub info: &'a NodeInfo,
    pub inputs: Vec<&'a Setting>,
    pub picture: bool,
}
impl<'a> NodeShape<'a> {
    pub fn new(
        graph: &'a MaterialGraph,
        catalog: &'a Catalog,
        node: &'a GraphNode,
        picture: bool,
    ) -> Option<Self> {
        let info = catalog.node(&node.kind)?;
        // A linked input stays in view even while another setting switches it off.
        let shown = |s: &&Setting| {
            s.socket.is_some()
                && (s.applies(&info.inputs, &node.values)
                    || graph.link_into(node.id, &s.key).is_some())
        };
        Some(Self {
            node,
            info,
            inputs: info.inputs.iter().filter(shown).collect(),
            picture,
        })
    }

    /// Distance from the top of the node to its rows.
    pub fn rows_top(&self) -> f32 {
        HEAD + if self.picture { PICTURE } else { 0.0 }
    }
    pub fn height(&self) -> f32 {
        let rows = self.inputs.len() + self.info.outputs.len();
        self.rows_top() + rows as f32 * ROW + FOOT
    }
    pub fn area(&self) -> Area {
        let min = self.node.at;
        Area {
            min,
            max: [min[0] + NODE_WIDTH, min[1] + self.height()],
        }
    }
    fn socket(&self, side: f32, row: usize) -> Point {
        let top = self.rows_top() + (row as f32 + 0.5) * ROW;
        [self.node.at[0] + side, self.node.at[1] + top]
    }
    /// Outputs come first and lie at the right side.
    pub fn output(&self, index: usize) -> Point {
        self.socket(NODE_WIDTH, index)
    }
    pub fn input(&self, index: usize) -> Point {
        self.socket(0.0, self.info.outputs.len() + index)
    }
}

/// Every node that the catalog knows, by its number.
pub type Shapes<'a> = HashMap<u32, NodeShape<'a>>;

pub fn shapes<'a>(graph: &'a MaterialGraph, catalog: &'a Catalog, pictures: bool) -> Shapes<'a> {
    let shape = |node| NodeShape::new(graph, catalog, node, pictures);
    let shapes = graph.nodes.iter().filter_map(shape);
    shapes.map(|shape| (shape.node.id, shape)).collect()
}
/// Both ends of a link, from the output to the input.
pub fn ends_of(link: &GraphLink, shapes: &Shapes) -> Option<[Point; 2]> {
    let (from, to) = (shapes.get(&link.from)?, shapes.get(&link.to)?);
    let output = from.info.outputs.iter().position(|o| o.key == link.output);
    let input = to.inputs.iter().position(|s| s.key == link.input);
    Some([from.output(output?), to.input(input?)])
}

/// The bends of a link as the points of a cubic curve.
pub fn curve([from, to]: [Point; 2]) -> [Point; 4] {
    let across = to[0] - from[0];
    let back = if across < 0.0 { 60.0 } else { 0.0 };
    let reach = (across.abs() * 0.5 + back).clamp(30.0, 160.0);
    [from, [from[0] + reach, from[1]], [to[0] - reach, to[1]], to]
}
/// Sample a curved link for picking and cutting.
pub(crate) fn samples(bends: [Point; 4]) -> [Point; 25] {
    let at = |t: f32| -> Point {
        let s = 1.0 - t;
        let share = [s * s * s, 3.0 * s * s * t, 3.0 * s * t * t, t * t * t];
        std::array::from_fn(|i| (0..4).map(|k| share[k] * bends[k][i]).sum())
    };
    std::array::from_fn(|step| at(step as f32 / 24.0))
}
/// Whether a straight cut crosses a link.
pub fn cuts(cut: [Point; 2], ends: [Point; 2]) -> bool {
    let side = |p: Point, q: Point, r: Point| {
        (q[0] - p[0]) * (r[1] - p[1]) - (q[1] - p[1]) * (r[0] - p[0])
    };
    let points = samples(curve(ends));
    points.windows(2).any(|part| {
        side(cut[0], cut[1], part[0]) * side(cut[0], cut[1], part[1]) <= 0.0
            && side(part[0], part[1], cut[0]) * side(part[0], part[1], cut[1]) < 0.0
    })
}

/// Where the origin of the canvas lies in the window that shows it, and how large.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct View {
    pub at: Point,
    pub zoom: f32,
}
impl View {
    pub const MIN_ZOOM: f32 = 0.15;
    pub const MAX_ZOOM: f32 = 2.0;
    const MARGIN: f32 = 40.0;

    pub fn show(&self, canvas: Point) -> Point {
        [0, 1].map(|i| self.at[i] + canvas[i] * self.zoom)
    }
    pub fn canvas(&self, shown: Point) -> Point {
        [0, 1].map(|i| (shown[i] - self.at[i]) / self.zoom)
    }
    pub fn panned(self, by: Point) -> Self {
        Self {
            at: [self.at[0] + by[0], self.at[1] + by[1]],
            ..self
        }
    }
    /// Zoom while the point under the pointer stays where it is.
    pub fn zoomed(self, by: f32, under: Point) -> Self {
        let zoom = (self.zoom * by).clamp(Self::MIN_ZOOM, Self::MAX_ZOOM);
        let scale = zoom / self.zoom;
        Self {
            zoom,
            at: [0, 1].map(|i| under[i] - (under[i] - self.at[i]) * scale),
        }
    }
    /// The view in which an area fills the window, but never larger than it is.
    pub fn framing(area: Option<Area>, window: Point) -> Self {
        let middle = window.map(|side| side / 2.0);
        let Some(area) = area.filter(|_| window.iter().all(|side| *side > 0.0)) else {
            return Self {
                at: middle,
                zoom: 1.0,
            };
        };
        let fit = |i: usize| {
            let side = (area.max[i] - area.min[i]).max(1.0);
            (window[i] - 2.0 * Self::MARGIN) / side
        };
        let zoom = fit(0).min(fit(1)).clamp(Self::MIN_ZOOM, 1.0);
        Self {
            zoom,
            at: [0, 1].map(|i| middle[i] - (area.min[i] + area.max[i]) / 2.0 * zoom),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::material_graph::tests::fixture;

    #[test]
    fn every_link_of_every_built_in_material_ends_at_a_socket() {
        let (catalog, materials) = fixture();
        for (key, graph) in &materials {
            let shapes = shapes(graph, &catalog, true);
            assert_eq!(shapes.len(), graph.nodes.len(), "{key}");
            for link in &graph.links {
                let [from, to] = ends_of(link, &shapes).expect(key);
                assert_eq!(from[0], shapes[&link.from].area().max[0]);
                assert_eq!(to[0], shapes[&link.to].area().min[0]);
                let within = |id, y| {
                    let area = shapes[&id].area();
                    (area.min[1] + HEAD..area.max[1]).contains(&y)
                };
                assert!(within(link.from, from[1]) && within(link.to, to[1]));
            }
        }
    }

    #[test]
    fn a_cut_finds_the_links_it_crosses() {
        let link = [[0.0, 0.0], [100.0, 20.0]];
        assert!(cuts([[50.0, -20.0], [50.0, 40.0]], link));
        assert!(!cuts([[50.0, 60.0], [50.0, 90.0]], link));
    }

    #[test]
    fn zooming_keeps_what_is_under_the_pointer_and_stays_within_limits() {
        let view = View {
            at: [30.0, -10.0],
            zoom: 0.8,
        };
        let under = [210.0, 95.0];
        let closer = view.zoomed(1.3, under);
        let (before, after) = (view.canvas(under), closer.canvas(under));
        assert!((0..2).all(|i| (before[i] - after[i]).abs() < 0.01));
        assert_eq!(view.zoomed(100.0, under).zoom, View::MAX_ZOOM);
        assert_eq!(view.zoomed(0.0001, under).zoom, View::MIN_ZOOM);
        let back = view.canvas(view.show([7.0, 8.0]));
        assert!((back[0] - 7.0).abs() < 0.001 && (back[1] - 8.0).abs() < 0.001);
    }

    #[test]
    fn framing_shows_everything_without_enlarging_it() {
        let area = Area::between([1000.0, 0.0], [-600.0, 400.0]);
        let view = View::framing(Some(area), [800.0, 300.0]);
        for corner in [area.min, area.max] {
            let shown = view.show(corner);
            assert!((0.0..=800.0).contains(&shown[0]) && (0.0..=300.0).contains(&shown[1]));
        }
        let small = Area::between([0.0, 0.0], [10.0, 10.0]);
        assert_eq!(View::framing(Some(small), [800.0, 300.0]).zoom, 1.0);
        assert_eq!(View::framing(None, [800.0, 300.0]).at, [400.0, 150.0]);
    }
}
