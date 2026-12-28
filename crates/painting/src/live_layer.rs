//! Layers that fill themselves: a material graph, a stack of masks, or both.
//!
//! Only the documents are what an artist made. What they give for the texels of an
//! object lies in the same planes as paint does, so that showing, exporting and
//! merging need not tell them apart. [`LivePlanes`] is one result, worked out away
//! from the layers and laid into them when it is finished.

use serde::{Deserialize, Serialize};
use std::sync::Mutex;
use std::sync::atomic::AtomicBool;

use crate::procedural::plan::{self, Texel};
use crate::procedural::{
    Filled, Has, MaskStack, MaterialGraph, NodeKind, Painted, ParamValue, Program, Region,
    SurfaceInputs,
};
use crate::relief::valid_height;
use crate::shading::{Shading, Spread};
use crate::spare::Spare;
use crate::threads;
use crate::uv_layers::MATERIAL;

/// What fills a layer.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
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
    /// How many properties of the shading change from place to place.
    pub shading: usize,
}
impl Laid {
    /// Numbers for each texel besides those of the colour, which is always there.
    pub fn channels(self) -> usize {
        MATERIAL * usize::from(self.material()) + usize::from(self.height) + self.shading
    }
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
        let Some(graph) = &self.graph else {
            return Laid::default();
        };
        let Some(node) = graph.material() else {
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
            shading: match graph.has_surface() {
                true => Program::material(graph).map_or(0, |p| p.varying().len()),
                false => 0,
            },
        }
    }

    /// Whether nothing holds the layer back anywhere on the surface.
    pub(crate) fn shows_everywhere(&self) -> bool {
        self.program().is_ok_and(|program| program.is_unmasked())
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

/// Planes that stay as the layer has them, because nothing they follow from changed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Kept {
    pub color: bool,
    pub material: bool,
    pub height: bool,
    pub mask: bool,
    pub shading: bool,
}

impl Kept {
    pub const ALL: Self = Self {
        color: true,
        material: true,
        height: true,
        mask: true,
        shading: true,
    };
}

/// The planes of a live layer for a rectangle of its texture, row by row.
#[derive(Clone, Debug, PartialEq)]
pub struct LivePlanes {
    pub region: Region,
    /// Those that are not among the following, although the layer has them.
    pub kept: Kept,
    /// Absent for a layer that keeps its paint.
    pub(crate) pixels: Option<Vec<[f32; 4]>>,
    pub(crate) material: Option<Vec<[f32; 4]>>,
    /// In the object's own units.
    pub(crate) height: Option<Vec<f32>>,
    pub(crate) mask: Vec<f32>,
    pub(crate) shading: Option<Shading>,
}

/// What a program made for one texel.
#[derive(Clone, Copy, Default)]
struct Point {
    color: [f32; 3],
    roughness: f32,
    metallic: f32,
    relief: f32,
    mask: f32,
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
        let spare = Spare::default();
        let made = Self::of_filled(live, filled, inputs, region, Kept::default(), &spare);
        Some(made)
    }

    /// The planes for what a program made for this rectangle. `kept` are those that
    /// it was not asked for.
    pub fn of_filled(
        live: &LiveLayer,
        mut filled: Filled,
        inputs: &SurfaceInputs,
        region: Region,
        kept: Kept,
        spare: &Spare,
    ) -> Self {
        let shading = filled.shading.take().filter(|_| !kept.shading);
        let single = |channel: &Option<Vec<f32>>, i: usize| channel.as_ref().map_or(0.0, |c| c[i]);
        let has = Has {
            color: filled.color.is_some(),
            roughness: filled.roughness.is_some(),
            metallic: filled.metallic.is_some(),
            height: filled.relief.is_some(),
            mask: filled.mask.is_some(),
            shading: shading.is_some(),
        };
        let made = lay_out(live, has, inputs, region, kept, spare, |_, place| Point {
            color: filled.color.as_ref().map_or([0.0; 3], |c| c[place]),
            roughness: single(&filled.roughness, place),
            metallic: single(&filled.metallic, place),
            relief: single(&filled.relief, place),
            mask: single(&filled.mask, place),
        });
        Self {
            shading: shading.map(|channels| {
                let mut shading = Shading {
                    channels: *channels,
                    coverage: Spread::Even(1.0),
                };
                for plane in shading.planes_mut() {
                    let threads = threads::for_layers(plane.len(), 1 << 16);
                    threads::in_bands(threads, plane, 1 << 15, |_, band| {
                        band.iter_mut().for_each(|v| *v = v.clamp(0.0, 1.0));
                    });
                }
                shading
            }),
            ..made
        }
    }

    /// The planes for the whole texture from finished points of a
    /// [`Plan`](crate::procedural::plan::Plan) of `program`. `None` if there is not
    /// one for each texel on the surface from each of its last steps.
    pub fn of_texels(
        live: &LiveLayer,
        program: &Program,
        found: &[Texel],
        inputs: &SurfaceInputs,
        kept: Kept,
        spare: &Spare,
    ) -> Option<Self> {
        let varying = program.varying();
        let count = inputs.texels().len();
        if found.len() != count * (1 + varying.len().div_ceil(plan::SHARES)) {
            return None;
        }
        let (found, more) = found.split_at(count);
        let (width, height) = inputs.texels().dimensions();
        let has = program.makes();
        let whole = (0, 0, width, height);
        let made = lay_out(live, has, inputs, whole, kept, spare, |i, _| {
            let [r, g, b, roughness, metallic, mask] = plan::shares(&found[i]);
            Point {
                color: [r, g, b],
                roughness,
                metallic,
                relief: f32::from_bits(found[i][3]),
                mask,
            }
        });
        let shading = program.even_shading().filter(|_| !kept.shading);
        let plane = |at: usize| {
            let (texels, share) = (&more[at / plan::SHARES * count..], at % plan::SHARES);
            let value = |i: usize| plan::shares(&texels[i])[share];
            spread_out(inputs, spare.value(width as usize * height as usize), value)
        };
        Some(Self {
            shading: shading.map(|even| {
                let mut planes = (0..varying.len()).map(plane);
                Shading {
                    channels: even.map(|v| match v {
                        Some(v) => Spread::Even(v.clamp(0.0, 1.0)),
                        None => {
                            Spread::Texels(planes.next().expect("one for each that varies").into())
                        }
                    }),
                    coverage: Spread::Even(1.0),
                }
            }),
            ..made
        })
    }

    /// The colour of each texel, if the layer gets a new one.
    pub fn pixels(&self) -> Option<&[[f32; 4]]> {
        self.pixels.as_deref()
    }

    /// All channels as plain numbers: colour, material, height, mask, and the planes of
    /// the shading one behind the other. Those that are not there are empty.
    pub fn channels(&self) -> [Vec<f32>; 5] {
        let color = |p: &Option<Vec<[f32; 4]>>| p.iter().flatten().flatten().copied().collect();
        [
            color(&self.pixels),
            color(&self.material),
            self.height.clone().unwrap_or_default(),
            self.mask.clone(),
            self.shading
                .iter()
                .flat_map(|s| &s.channels)
                .filter_map(|channel| match channel {
                    Spread::Even(_) => None,
                    Spread::Texels(plane) => Some(&plane[..]),
                })
                .collect::<Vec<_>>()
                .concat(),
        ]
    }

    /// Give the planes back instead of laying them.
    pub fn recycle(self, spare: &Spare) {
        self.pixels.into_iter().for_each(|p| spare.keep_color(p));
        self.material.into_iter().for_each(|p| spare.keep_color(p));
        self.height.into_iter().for_each(|p| spare.keep_value(p));
        spare.keep_value(self.mask);
        recycle_shading(self.shading, spare);
    }
}

/// Give the planes of a shading back.
pub(crate) fn recycle_shading(shading: Option<Shading>, spare: &Spare) {
    for channel in shading.into_iter().flat_map(|s| s.channels) {
        if let Spread::Texels(plane) = channel {
            plane
                .into_spare()
                .into_iter()
                .for_each(|p| spare.keep_value(p));
        }
    }
}

/// Put one value for each point of the surface into a plane of the whole texture.
fn spread_out(
    inputs: &SurfaceInputs,
    mut plane: Vec<f32>,
    value: impl Fn(usize) -> f32 + Sync,
) -> Vec<f32> {
    let texels = inputs.texels();
    let share = texels.dimensions().0.max(1) as usize * 32;
    let threads = threads::for_layers(plane.len(), 1 << 15);
    threads::in_bands(threads, &mut plane, share, |number, band| {
        band.fill(0.0);
        let start = number * share;
        for i in texels.first_from(start)..texels.first_from(start + band.len()) {
            band[texels.index(i) - start] = value(i);
        }
    });
    plane
}

/// Rows of every plane that one thread fills.
struct Band<'a> {
    pixels: Option<&'a mut [[f32; 4]]>,
    material: Option<&'a mut [[f32; 4]]>,
    height: Option<&'a mut [f32]>,
    mask: Option<&'a mut [f32]>,
}

/// Put points into planes. `point` gets the number of a texel on the surface and its
/// place in the rectangle.
fn lay_out(
    live: &LiveLayer,
    has: Has,
    inputs: &SurfaceInputs,
    region: Region,
    kept: Kept,
    spare: &Spare,
    point: impl Fn(usize, usize) -> Point + Sync,
) -> LivePlanes {
    const ROWS: usize = 32;
    let (x, y, w, h) = region;
    let (w, count) = (w as usize, w as usize * h as usize);
    let (laid, filled) = (live.laid(), live.graph.is_some());
    let mut pixels = (filled && !kept.color).then(|| spare.color(count));
    let mut material = (filled && !kept.material && laid.material()).then(|| spare.color(count));
    let mut height = (filled && !kept.height && has.height).then(|| spare.value(count));
    let mut mask = if kept.mask {
        Vec::new()
    } else {
        spare.value(count)
    };
    // Documents measure height in the scene, layers in the object's own units.
    let scale = inputs.placement().linear.determinant().abs().cbrt();
    let size = (ROWS * w).max(1);
    fn cut<'a, T>(
        plane: Option<&'a mut Vec<T>>,
        size: usize,
    ) -> impl FnMut() -> Option<&'a mut [T]> {
        let mut parts = plane.map(|p| p.chunks_mut(size));
        move || parts.as_mut().and_then(Iterator::next)
    }
    let bands: Vec<Mutex<Band>> = {
        let mut pixels = cut(pixels.as_mut(), size);
        let mut material = cut(material.as_mut(), size);
        let mut height = cut(height.as_mut(), size);
        let mut mask = cut((!kept.mask).then_some(&mut mask), size);
        let mut band = |_| {
            Mutex::new(Band {
                pixels: pixels(),
                material: material(),
                height: height(),
                mask: mask(),
            })
        };
        (0..count.div_ceil(size)).map(&mut band).collect()
    };
    let texels = inputs.texels();
    let stride = texels.dimensions().0 as usize;
    let threads = threads::for_layers(count, 1 << 15);
    threads::in_order(threads, bands.len(), |number| {
        // Each band belongs to the one thread that took its number.
        let mut band = bands[number].lock().unwrap_or_else(|e| e.into_inner());
        let band = &mut *band;
        // Nothing shows beside the surface.
        band.pixels.iter_mut().for_each(|p| p.fill([0.0; 4]));
        band.material.iter_mut().for_each(|p| p.fill([0.0; 4]));
        band.height.iter_mut().for_each(|p| p.fill(0.0));
        let whole = if has.mask { 0.0 } else { 1.0 };
        band.mask.iter_mut().for_each(|p| p.fill(whole));
        let first = number * ROWS;
        for row in first..(first + ROWS).min(h as usize) {
            let start = (y as usize + row) * stride + x as usize;
            for i in texels.first_from(start)..texels.first_from(start + w) {
                let place = row * w + texels.index(i) - start;
                let at = place - first * w;
                let made = point(i, place);
                if let Some(pixels) = &mut band.pixels {
                    let [r, g, b] = made.color;
                    pixels[at] = if has.color { [r, g, b, 1.0] } else { [0.0; 4] };
                }
                if let Some(material) = &mut band.material {
                    let channel = |on, value| if on { [value, 1.0] } else { [0.0; 2] };
                    let [rough, a] = channel(has.roughness, made.roughness);
                    let [metal, b] = channel(has.metallic, made.metallic);
                    material[at] = [rough, a, metal, b];
                }
                if let Some(height) = &mut band.height {
                    let own = if scale > 0.0 {
                        made.relief / scale
                    } else {
                        0.0
                    };
                    height[at] = valid_height(own);
                }
                if let Some(mask) = &mut band.mask
                    && has.mask
                {
                    mask[at] = made.mask;
                }
            }
        }
    });
    drop(bands);
    LivePlanes {
        region,
        kept,
        pixels,
        material,
        height,
        mask,
        shading: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plane::Plane;
    use crate::procedural::{
        GraphLink, GraphNode, MaskKind, MaskLayer, NodeKind, Placement, Values,
    };
    use crate::shading::{ORDINARY, Property, Shades};
    use crate::stroke_paint::{BrushEffect, StrokeStyle};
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
    fn a_recipe_leaves_out_what_follows_from_it_and_gives_the_same_again() {
        let inputs = surface(1.0);
        let mut layers = UvLayers::new(SIZE, SIZE).unwrap();
        layers.paint(0, vec![[0.5; 4]; COUNT]).unwrap();
        let mask = masked(MaskKind::Facing, &[]);
        let live = UvLayerOp::SetLive {
            id: 0,
            live: mask,
            run: 0,
        };
        layers.edit(live).unwrap();
        settle(&mut layers, &inputs, WHOLE);
        layers
            .edit(UvLayerOp::CreateLive("Stone".into(), material(None)))
            .unwrap();
        settle(&mut layers, &inputs, WHOLE);
        paint_mask(&mut layers, 0.25);
        let full = layers.document().clone();
        assert!(!full.is_unfinished());

        let recipe = full.recipes(|_| false);
        assert!(recipe.is_unfinished() && recipe.has_recipes());
        // The room for what fills the layer counts, although the file does not take it.
        assert_eq!(recipe.value_count(), full.value_count());
        // The colour of the painted layer, and the painted mask of the other one.
        assert_eq!(recipe.stored_count(), COUNT * 4 + COUNT);
        let [paint, stone] = &recipe.layers[..] else {
            panic!("both layers stay");
        };
        assert_eq!(paint.pixels, full.layers[0].pixels, "paint is kept");
        assert_eq!(stone.mask, full.layers[1].mask, "and painted masks");
        let text = serde_json::to_string(&recipe).unwrap();
        assert!(!text.contains("live_mask") && !text.contains("material\":\""));

        let read: UvLayersDocument = serde_json::from_str(&text).unwrap();
        assert_eq!(read, recipe);
        let mut again = UvLayers::restore(read).unwrap();
        assert!(again.document().layers[1].is_unfinished());
        again.document().validate().unwrap();
        for id in [0, 1] {
            again.edit(UvLayerOp::Select(id)).unwrap();
            settle(&mut again, &inputs, WHOLE);
        }
        assert_eq!(again.document(), &full);

        // A layer that would not come back keeps what fills it.
        let kept = full.recipes(|id| id == 1);
        assert_eq!(kept.layers[1], full.layers[1]);
        assert!(kept.layers[0].live_mask.is_none());
        // Painted layers have nothing that their pixels could come from.
        let mut broken = recipe.clone();
        broken.layers[0].pixels = Plane::default();
        assert!(broken.validate().is_err());
        let mut half = recipe;
        half.layers[1].height = full.layers[1].height.clone();
        assert!(half.validate().is_err());
    }

    /// Skin whose amount is patterned, or the same everywhere.
    fn skin(patterned: bool) -> LiveLayer {
        let node = |id, kind| GraphNode {
            id,
            kind,
            values: Values::new(),
            at: [0.0; 2],
        };
        let link = |from, output: &str, to, input: &str| GraphLink {
            from,
            output: output.into(),
            to,
            input: input.into(),
        };
        let mut graph = MaterialGraph {
            nodes: vec![node(0, NodeKind::Material), node(1, NodeKind::SkinSurface)],
            links: vec![link(1, "surface", 0, "surface")],
        };
        if patterned {
            graph.nodes.push(node(2, NodeKind::Noise));
            graph.links.push(link(2, "value", 1, "amount"));
        }
        LiveLayer {
            graph: Some(graph),
            masks: MaskStack::default(),
        }
    }
    fn shades(layers: &UvLayers) -> Vec<Shades> {
        let mut out = vec![ORDINARY; COUNT];
        let stack = layers.document().stack();
        stack.lay_shading(None, None, WHOLE, &mut out);
        out
    }
    fn near(a: &[Shades], b: &[Shades]) {
        let mut pairs = a.iter().flatten().zip(b.iter().flatten());
        assert!(pairs.all(|(a, b)| (a - b).abs() < 1.0e-5));
    }

    #[test]
    fn even_skin_needs_no_plane_and_shows_over_everything_below() {
        let inputs = surface(1.0);
        let mut layers = UvLayers::new(SIZE, SIZE).unwrap();
        let live = UvLayerOp::CreateLive("Skin".into(), skin(false));
        layers.edit(live).unwrap();
        settle(&mut layers, &inputs, WHOLE);
        assert_eq!(layers.active().shading.as_ref().unwrap().planes(), 0);
        let stack = layers.document().stack();
        let sole = stack.sole_shading(ORDINARY).unwrap();
        assert_eq!(sole[Property::Scatter as usize], 1.0);
        assert_eq!(shades(&layers)[inside(&layers)], sole);
        // Half of it is half skin, and a mask makes it differ from place to place.
        layers.edit(UvLayerOp::Opacity(1, 0.5)).unwrap();
        let stack = layers.document().stack();
        let half = stack.sole_shading(ORDINARY).unwrap();
        assert_eq!(half[Property::Scatter as usize], 0.5);
        paint_mask(&mut layers, 0.5);
        let stack = layers.document().stack();
        assert!(stack.has_shading() && stack.sole_shading(ORDINARY).is_none());
        layers.edit(UvLayerOp::Visible(1, false)).unwrap();
        let stack = layers.document().stack();
        assert!(!stack.has_shading());
        assert_eq!(stack.sole_shading(ORDINARY), Some(ORDINARY));
    }

    #[test]
    fn skin_is_saved_baked_erased_merged_and_undone_like_other_paint() {
        let inputs = surface(1.0);
        let mut layers = UvLayers::new(SIZE, SIZE).unwrap();
        let live = UvLayerOp::CreateLive("Skin".into(), skin(true));
        layers.edit(live).unwrap();
        settle(&mut layers, &inputs, WHOLE);
        let before = shades(&layers);
        let i = inside(&layers);
        let scatter = Property::Scatter as usize;
        assert!(before[i][scatter] > 0.0 && before[i][scatter] < 1.0);

        let text = serde_json::to_string(layers.document()).unwrap();
        let read: UvLayersDocument = serde_json::from_str(&text).unwrap();
        assert_eq!(&read, layers.document());
        let mut broken = read.clone();
        let own = broken.layers[1].shading.as_mut().unwrap();
        own.channels[scatter] = Spread::Texels(vec![0.5; COUNT - 1].into());
        assert!(broken.validate().is_err());

        layers.edit(UvLayerOp::Bake(1)).unwrap();
        near(&shades(&layers), &before);
        let baked = layers.document().clone();

        // Erasing takes the skin away together with its colour.
        let erase = StrokeStyle {
            effect: BrushEffect::Erase,
            ..StrokeStyle::default()
        };
        let half = |at: usize| if at == i { 0.5 } else { 0.0 };
        let changed = layers.fill(&erase, half, |p, _, _| p[i] = p[i].map(|v| v * 0.5));
        assert!(changed.unwrap());
        layers.document().validate().unwrap();
        let left = shades(&layers);
        assert!((left[i][scatter] - before[i][scatter] * 0.5).abs() < 1.0e-5);
        layers.exchange(false);
        assert_eq!(layers.document(), &baked);
        layers.exchange(true);
        near(&shades(&layers), &left);

        // Merging changes nothing that is seen, and undo brings both layers back.
        layers.edit(UvLayerOp::Opacity(1, 0.7)).unwrap();
        layers.edit(UvLayerOp::Duplicate(1)).unwrap();
        let copy = layers.document().active_layer;
        let (seen, document) = (shades(&layers), layers.document().clone());
        layers.edit(UvLayerOp::MergeDown(copy)).unwrap();
        layers.document().validate().unwrap();
        near(&shades(&layers), &seen);
        layers.exchange(false);
        assert_eq!(layers.document().layers, document.layers);
        while layers.exchange(false) {}
        assert_eq!(layers.document().layers.len(), 1);
        assert!(!layers.document().stack().has_shading());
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
            |d| d.layers[0].live_mask = Some(vec![1.0; COUNT].into()),
            |d| d.layers[1].live_mask = Some(vec![2.0; COUNT].into()),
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
