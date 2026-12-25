//! Layers that fill themselves: a material graph, a stack of masks, or both.
//!
//! Only the documents are what an artist made. What they give for the texels of an
//! object lies in the same planes as paint does, so that showing, exporting and
//! merging need not tell them apart. [`LivePlanes`] is one result, worked out away
//! from the layers and laid into them when it is finished.

use serde::{Deserialize, Serialize};
use std::sync::atomic::AtomicBool;

use crate::procedural::{
    Filled, MaskStack, MaterialGraph, NodeKind, Painted, ParamValue, Program, Region, SurfaceInputs,
};
use crate::relief::valid_height;

/// What fills a layer.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LiveLayer {
    /// Without a graph the layer keeps its paint, and only its masks are live.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub graph: Option<MaterialGraph>,
    #[serde(default, skip_serializing_if = "MaskStack::is_empty")]
    pub masks: MaskStack,
}

/// The planes a layer gets from its graph.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Laid {
    pub color: bool,
    pub roughness: bool,
    pub metallic: bool,
    pub height: bool,
}
impl Laid {
    pub fn material(self) -> bool {
        self.roughness || self.metallic
    }
}

impl LiveLayer {
    pub fn is_empty(&self) -> bool {
        self.graph.is_none() && self.masks.is_empty()
    }

    /// The same layer with all nodes in one place: what its look follows from.
    pub fn without_places(&self) -> Self {
        let mut out = self.clone();
        let masks = out.masks.masks.iter_mut().filter_map(|m| m.graph.as_mut());
        for graph in out.graph.iter_mut().chain(masks) {
            graph.nodes.iter_mut().for_each(|n| n.at = [0.0; 2]);
        }
        out
    }

    pub fn check(&self) -> Result<(), String> {
        let graph = self.graph.as_ref().map_or(Ok(()), MaterialGraph::check);
        graph
            .and_then(|()| self.masks.check())
            .map_err(|e| e.to_string())
    }

    /// Compile what fills the layer.
    pub fn program(&self) -> Result<Program, String> {
        Program::layer(self.graph.as_ref(), &self.masks).map_err(|e| e.to_string())
    }

    /// The painted mask is an ingredient of the live one, which then already holds
    /// it. Otherwise the layer shows where both of them let it.
    pub fn masks_by_paint(&self) -> bool {
        self.masks.masks_by_paint()
            || self
                .graph
                .as_ref()
                .is_some_and(MaterialGraph::masks_by_paint)
    }

    pub(crate) fn laid(&self) -> Laid {
        let Some(node) = self.graph.as_ref().and_then(MaterialGraph::material) else {
            return Laid::default();
        };
        let on = |key| match node.values.get(key) {
            Some(ParamValue::Toggle(on)) => *on,
            _ => node
                .input(key)
                .is_some_and(|s| ParamValue::start(&s.control) == Some(ParamValue::Toggle(true))),
        };
        Laid {
            color: on("lay_color"),
            roughness: on("lay_roughness"),
            metallic: on("lay_metallic"),
            height: on("lay_height"),
        }
    }

    /// Let the material fill the height or not.
    pub(crate) fn set_lays_height(&mut self, lays: bool) {
        let nodes = self.graph.iter_mut().flat_map(|graph| &mut graph.nodes);
        for node in nodes.filter(|node| node.kind == NodeKind::Material) {
            let value = ParamValue::Toggle(lays);
            node.values.insert("lay_height".into(), value);
        }
    }

    /// Memory an undo step needs to keep the documents, roughly.
    pub(crate) fn bytes(&self) -> usize {
        let graph = |g: &MaterialGraph| g.nodes.len() * 256 + g.links.len() * 96;
        let masks = self.masks.masks.iter();
        self.graph.as_ref().map_or(0, graph)
            + masks
                .map(|m| 256 + m.graph.as_ref().map_or(0, graph))
                .sum::<usize>()
    }
}

/// The planes of a live layer for a rectangle of its texture, row by row.
#[derive(Clone, Debug, PartialEq)]
pub struct LivePlanes {
    pub region: Region,
    /// Absent for a layer that keeps its paint.
    pub(crate) pixels: Option<Vec<[f32; 4]>>,
    pub(crate) material: Option<Vec<[f32; 4]>>,
    /// In the object's own units.
    pub(crate) height: Option<Vec<f32>>,
    pub(crate) mask: Vec<f32>,
}

impl LivePlanes {
    /// Run the program of a layer over a rectangle of the object's texture. `None`
    /// if it does not fit the surface, or if `stop` was raised meanwhile.
    pub fn evaluate(
        live: &LiveLayer,
        program: &Program,
        inputs: &SurfaceInputs,
        painted: Painted,
        region: Region,
        stop: &AtomicBool,
    ) -> Option<Self> {
        let filled = program.run_region(inputs, painted, region, stop)?;
        let count = filled.width as usize * filled.height as usize;
        let mask = filled.mask.clone().unwrap_or_else(|| vec![1.0; count]);
        if live.graph.is_none() {
            return Some(Self {
                region,
                pixels: None,
                material: None,
                height: None,
                mask,
            });
        }
        let laid = live.laid();
        let on_surface = covered(inputs, region);
        let pixels = match &filled.color {
            Some(color) => color
                .iter()
                .zip(&on_surface)
                .map(|([r, g, b], on)| if *on { [*r, *g, *b, 1.0] } else { [0.0; 4] })
                .collect(),
            None => vec![[0.0; 4]; count],
        };
        let material = laid.material().then(|| material(&filled, &on_surface));
        // Documents measure height in the scene, layers in the object's own units.
        let scale = inputs.placement().linear.determinant().abs().cbrt();
        let height = filled.relief.as_ref().map(|relief| {
            let own = |h: &f32| if scale > 0.0 { h / scale } else { 0.0 };
            relief.iter().map(|h| valid_height(own(h))).collect()
        });
        Some(Self {
            region,
            pixels: Some(pixels),
            material,
            height,
            mask,
        })
    }
}

/// Which texels of a rectangle lie on the object or repeat its border.
fn covered(inputs: &SurfaceInputs, (x, y, w, h): Region) -> Vec<bool> {
    let texels = inputs.texels();
    let stride = texels.dimensions().0 as usize;
    let mut out = vec![false; w as usize * h as usize];
    for row in 0..h as usize {
        let start = (y as usize + row) * stride + x as usize;
        for i in texels.first_from(start)..texels.first_from(start + w as usize) {
            out[row * w as usize + texels.index(i) - start] = true;
        }
    }
    out
}

/// Roughness and metalness as [`crate::material`] stores them.
fn material(filled: &Filled, on_surface: &[bool]) -> Vec<[f32; 4]> {
    let channel = |values: &Option<Vec<f32>>, i: usize| match values {
        Some(values) => [values[i], 1.0],
        None => [0.0; 2],
    };
    let texel = |(i, on): (usize, &bool)| {
        if !on {
            return [0.0; 4];
        }
        let ([rough, a], [metal, b]) =
            (channel(&filled.roughness, i), channel(&filled.metallic, i));
        [rough, a, metal, b]
    };
    on_surface.iter().enumerate().map(texel).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::procedural::{
        GraphLink, GraphNode, MaskKind, MaskLayer, NodeKind, Placement, Values,
    };
    use crate::surface_brush::SurfaceAtlas;
    use crate::surface_mesh::fixtures;
    use crate::uv_layers::{UvLayerOp, UvLayers, UvLayersDocument, UvPaintTarget};
    use glam::{Mat3, Vec3};
    use std::sync::Arc;

    const SIZE: u32 = 64;
    const COUNT: usize = (SIZE * SIZE) as usize;

    fn surface(scale: f32) -> SurfaceInputs {
        let atlas = SurfaceAtlas::new(Arc::new(fixtures::cube()), SIZE, SIZE).unwrap();
        let placement = Placement {
            linear: Mat3::from_diagonal(Vec3::splat(scale)),
            ..Placement::default()
        };
        SurfaceInputs::of_atlas(&atlas, placement)
    }
    fn values(all: &[(&str, ParamValue)]) -> Values {
        let own = |(k, v): &(&str, ParamValue)| ((*k).to_owned(), v.clone());
        all.iter().map(own).collect()
    }
    /// Noise as the colour, with height, and `mask` as what the mask is made of.
    fn material(mask: Option<NodeKind>) -> LiveLayer {
        let node = |id, kind, values| GraphNode {
            id,
            kind,
            values,
            at: [0.0; 2],
        };
        let link = |from, output: &str, input: &str| GraphLink {
            from,
            output: output.into(),
            to: 0,
            input: input.into(),
        };
        let end = values(&[
            ("lay_height", ParamValue::Toggle(true)),
            ("height", ParamValue::Number(1.0)),
            ("depth", ParamValue::Number(2.0)),
            ("lay_metallic", ParamValue::Toggle(false)),
        ]);
        let mut graph = MaterialGraph {
            nodes: vec![
                node(0, NodeKind::Material, end),
                node(1, NodeKind::Noise, Values::new()),
            ],
            links: vec![link(1, "color", "color")],
        };
        if let Some(kind) = mask {
            graph.nodes.push(node(2, kind, Values::new()));
            graph.links.push(link(2, "value", "mask"));
        }
        LiveLayer {
            graph: Some(graph),
            masks: MaskStack::default(),
        }
    }
    fn masked(kind: MaskKind, own: &[(&str, ParamValue)]) -> LiveLayer {
        LiveLayer {
            graph: None,
            masks: MaskStack {
                masks: vec![MaskLayer {
                    id: 1,
                    kind,
                    on: true,
                    values: values(own),
                    graph: None,
                }],
            },
        }
    }
    /// Work out the active layer as the program does, all of it or a rectangle.
    fn settle(layers: &mut UvLayers, inputs: &SurfaceInputs, region: Region) {
        let layer = layers.active();
        let (id, live) = (layer.meta.id, layer.live.clone().unwrap());
        let program = live.program().unwrap();
        let mask = layer.mask.clone().filter(|_| layer.meta.mask_enabled);
        let below = layers.document().composite_below(id);
        let painted = Painted {
            mask: mask.as_deref(),
            below: Some(&below),
        };
        let stop = AtomicBool::new(false);
        let made = LivePlanes::evaluate(&live, &program, inputs, painted, region, &stop);
        assert!(layers.lay(id, made.unwrap()));
        layers.document().validate().unwrap();
    }
    const WHOLE: Region = (0, 0, SIZE, SIZE);
    fn paint_mask(layers: &mut UvLayers, v: f32) {
        let id = layers.document().active_layer;
        if layers.active().mask.is_none() {
            layers.edit(UvLayerOp::AddMask(id)).unwrap();
        }
        layers
            .edit(UvLayerOp::PaintTarget(id, UvPaintTarget::Mask))
            .unwrap();
        layers.paint(id, vec![[v, v, v, 1.0]; COUNT]).unwrap();
    }
    fn looks(layers: &UvLayers) -> (Vec<[f32; 4]>, Vec<[f32; 4]>, Vec<f32>) {
        let document = layers.document();
        (
            document.composite(),
            document.material_region(None, None, WHOLE),
            document.height_region(None, None, WHOLE).values,
        )
    }
    /// A texel that lies on the cube.
    fn inside(layers: &UvLayers) -> usize {
        let pixels = &layers.active().pixels;
        pixels.iter().position(|p| p[3] == 1.0).unwrap()
    }

    #[test]
    fn a_material_fills_colour_roughness_and_height_in_the_objects_units() {
        let inputs = surface(4.0);
        let mut layers = UvLayers::new(SIZE, SIZE).unwrap();
        layers
            .edit(UvLayerOp::CreateLive("Stone".into(), material(None)))
            .unwrap();
        settle(&mut layers, &inputs, WHOLE);
        let layer = layers.active();
        let i = inside(&layers);
        // Two centimetres on an object that is shown four times as large.
        assert!((layer.height.as_ref().unwrap()[i] - 0.005).abs() < 1.0e-6);
        let [rough, a, metal, b] = layer.material.as_ref().unwrap()[i];
        assert_eq!([rough, a, metal, b], [0.5, 1.0, 0.0, 0.0]);
        let text = serde_json::to_string(layers.document()).unwrap();
        let read: UvLayersDocument = serde_json::from_str(&text).unwrap();
        assert_eq!(&read, layers.document());
        UvLayers::restore(read).unwrap();
        // Undo takes the layer away and redo waits for the same result again.
        layers.exchange(false);
        assert_eq!(layers.document().layers.len(), 1);
        layers.exchange(true);
        assert!(layers.active().live_mask.is_none());
        settle(&mut layers, &inputs, WHOLE);
        assert_eq!(serde_json::to_string(layers.document()).unwrap(), text);
    }

    #[test]
    fn only_the_mask_of_a_material_layer_can_be_painted() {
        let inputs = surface(1.0);
        let mut layers = UvLayers::new(SIZE, SIZE).unwrap();
        layers
            .edit(UvLayerOp::CreateLive("Stone".into(), material(None)))
            .unwrap();
        settle(&mut layers, &inputs, WHOLE);
        let id = layers.document().active_layer;
        assert!(layers.paint(id, vec![[1.0; 4]; COUNT]).is_err());
        assert!(layers.edit_height(|h, _| h.fill(1.0)).is_err());
        let i = inside(&layers);
        let full = layers.document().composite()[i];
        paint_mask(&mut layers, 0.5);
        let half = layers.document().composite()[i];
        assert_eq!(half, full.map(|v| v * 0.5));
    }

    #[test]
    fn a_painted_mask_inside_the_live_one_counts_once() {
        let inputs = surface(1.0);
        for live in [
            material(Some(NodeKind::PaintedMask)),
            material(Some(NodeKind::Noise)),
        ] {
            let mut layers = UvLayers::new(SIZE, SIZE).unwrap();
            let holds = live.masks_by_paint();
            layers
                .edit(UvLayerOp::CreateLive("Stone".into(), live))
                .unwrap();
            settle(&mut layers, &inputs, WHOLE);
            let i = inside(&layers);
            let before = layers.document().composite()[i][3];
            paint_mask(&mut layers, 0.25);
            settle(&mut layers, &inputs, WHOLE);
            let after = layers.document().composite()[i][3];
            let expected = if holds { 0.25 } else { before * 0.25 };
            assert!((after - expected).abs() < 1.0e-6, "{after} {expected}");
        }
    }

    #[test]
    fn a_drag_is_one_undo_step_and_undo_restores_the_document() {
        let inputs = surface(1.0);
        let mut layers = UvLayers::new(SIZE, SIZE).unwrap();
        layers.paint(0, vec![[0.5; 4]; COUNT]).unwrap();
        let steps = layers.undo_count();
        let set = |layers: &mut UvLayers, amount, run| {
            let live = masked(MaskKind::Height, &[("amount", ParamValue::Number(amount))]);
            layers
                .edit(UvLayerOp::SetLive { id: 0, live, run })
                .unwrap()
        };
        assert!(set(&mut layers, 0.2, 7));
        assert!(!set(&mut layers, 0.2, 7));
        assert!(set(&mut layers, 0.3, 7));
        assert!(set(&mut layers, 0.4, 7));
        assert_eq!(layers.undo_count(), steps + 1);
        assert!(set(&mut layers, 0.6, 8));
        assert_eq!(layers.undo_count(), steps + 2);
        settle(&mut layers, &inputs, WHOLE);
        let shown = layers.document().composite();
        assert!(shown.iter().any(|p| p[3] < 0.5) && shown.iter().any(|p| p[3] > 0.0));
        layers.exchange(false);
        assert_eq!(
            layers.active().live.as_ref().unwrap().masks.masks[0].values["amount"],
            ParamValue::Number(0.4)
        );
        layers.exchange(false);
        assert!(layers.active().live.is_none() && layers.active().live_mask.is_none());
        assert!(layers.document().composite().iter().all(|p| *p == [0.5; 4]));
        layers.document().validate().unwrap();
    }

    #[test]
    fn baking_changes_nothing_that_is_seen() {
        let inputs = surface(1.0);
        let mut layers = UvLayers::new(SIZE, SIZE).unwrap();
        layers.paint(0, vec![[0.25, 0.1, 0.0, 0.5]; COUNT]).unwrap();
        let mut live = material(None);
        live.masks = masked(MaskKind::Height, &[]).masks;
        layers
            .edit(UvLayerOp::CreateLive("Stone".into(), live.clone()))
            .unwrap();
        let id = layers.document().active_layer;
        assert!(layers.edit(UvLayerOp::Bake(id)).is_err(), "not finished");
        settle(&mut layers, &inputs, WHOLE);
        paint_mask(&mut layers, 0.75);
        settle(&mut layers, &inputs, WHOLE);
        let before = looks(&layers);
        assert!(layers.edit(UvLayerOp::Bake(id)).unwrap());
        assert_eq!(looks(&layers), before);
        assert!(layers.active().live.is_none());
        layers.document().validate().unwrap();
        layers
            .edit(UvLayerOp::PaintTarget(id, UvPaintTarget::Color))
            .unwrap();
        layers.paintable().unwrap();
        layers.exchange(false);
        assert_eq!(layers.active().live, Some(live));
        assert_eq!(looks(&layers), before);
        // Merging uses the same picture.
        layers.edit(UvLayerOp::MergeDown(id)).unwrap();
        assert!(layers.active().live.is_none());
        for (a, b) in looks(&layers).0.iter().zip(&before.0) {
            for c in 0..4 {
                assert!((a[c] - b[c]).abs() < 1.0e-6);
            }
        }
    }

    #[test]
    fn a_rectangle_gives_the_same_texels_as_the_whole() {
        let inputs = surface(1.0);
        let live = material(Some(NodeKind::PaintedMask));
        let make = |regions: &[Region]| {
            let mut layers = UvLayers::new(SIZE, SIZE).unwrap();
            layers
                .edit(UvLayerOp::CreateLive("Stone".into(), live.clone()))
                .unwrap();
            settle(&mut layers, &inputs, WHOLE);
            paint_mask(&mut layers, 0.3);
            for region in regions {
                settle(&mut layers, &inputs, *region);
            }
            looks(&layers)
        };
        let parts = [(0, 0, 20, 64), (20, 0, 44, 30), (20, 30, 44, 34)];
        assert_eq!(make(&parts), make(&[WHOLE]));
    }

    #[test]
    fn stamps_tell_what_a_live_layer_depends_on() {
        let inputs = surface(1.0);
        let mut layers = UvLayers::new(SIZE, SIZE).unwrap();
        layers
            .edit(UvLayerOp::CreateLive("Stone".into(), material(None)))
            .unwrap();
        let id = layers.document().active_layer;
        let (own, under) = (layers.stamps(id), layers.stamps(0));
        settle(&mut layers, &inputs, WHOLE);
        assert_eq!(layers.stamps(id).mask, own.mask, "a result is no input");
        assert_ne!(layers.stamps(id).look, own.look);
        assert_eq!(layers.stamps(0), under);
        layers.edit(UvLayerOp::Opacity(0, 0.5)).unwrap();
        assert_ne!(layers.stamps(0).look, under.look);
        assert_eq!(layers.stamps(0).mask, under.mask);
        paint_mask(&mut layers, 0.5);
        let painted = layers.stamps(id).mask;
        assert_ne!(painted, own.mask);
        layers.exchange(false);
        assert_ne!(layers.stamps(id).mask, painted);
    }

    #[test]
    fn broken_documents_are_refused() {
        let mut layers = UvLayers::new(SIZE, SIZE).unwrap();
        let empty = LiveLayer::default();
        let mut wrong = material(None);
        wrong.graph.as_mut().unwrap().links[0].from = 9;
        assert!(
            layers
                .edit(UvLayerOp::CreateLive("x".into(), wrong.clone()))
                .is_err()
        );
        // Paint is not replaced by a material without a word.
        let live = material(None);
        assert!(
            layers
                .edit(UvLayerOp::SetLive {
                    id: 0,
                    live: live.clone(),
                    run: 0
                })
                .is_err()
        );
        layers
            .edit(UvLayerOp::CreateLive("x".into(), live.clone()))
            .unwrap();
        let id = layers.document().active_layer;
        assert!(
            layers
                .edit(UvLayerOp::SetLive {
                    id,
                    live: empty.clone(),
                    run: 0
                })
                .is_err()
        );
        let good = layers.document().clone();
        type Harm = fn(&mut UvLayersDocument);
        let harms: [Harm; 4] = [
            |d| d.layers[1].live = Some(LiveLayer::default()),
            |d| d.layers[0].live_mask = Some(vec![1.0; COUNT]),
            |d| d.layers[1].live_mask = Some(vec![2.0; COUNT]),
            |d| d.compositor = crate::uv_layers::UV_COMPOSITOR.into(),
        ];
        for harm in harms {
            let mut document = good.clone();
            harm(&mut document);
            assert!(UvLayers::restore(document).is_err());
        }
        let mut document = good;
        document.layers[1].live = Some(wrong);
        assert!(UvLayers::restore(document).is_err());
    }
}
