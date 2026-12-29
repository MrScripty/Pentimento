//! Small pictures of materials and of the nodes of the graph that an editor shows.
//!
//! They are drawn on a thread of their own and sent as addresses that any browser
//! can show. Nodes whose picture cannot have changed are not drawn again.

use bevy::prelude::*;
use painting::procedural::{MaterialGraph, NodeKind, Preview, Program, built_in_materials};
use painting::uv_layers::UvLayersDocument;
use pentimento_ipc::{BevyToUi, MaterialInfo, MaterialPicture, NodePicture};
use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use crate::OutboundUiMessages;

/// Side of a picture. Interfaces show them somewhat smaller, or sharp on fine
/// screens.
const PIXELS: u32 = 96;
/// Radius in metres of the sample that pictures show.
const RADIUS: f32 = 0.5;

struct Drawn {
    node: u32,
    look: u64,
    image: String,
}

#[derive(Clone, Copy, PartialEq)]
enum Shown {
    /// That of a layer, or of the mask of it with this number.
    Layer(u32, Option<u32>),
    /// That of the selected object as a whole.
    Object,
}

#[derive(Resource, Default)]
pub(crate) struct LivePictures {
    /// The graph that an editor shows.
    shown: Option<Shown>,
    owner: Option<Entity>,
    /// What each node looked like in the picture that was sent.
    sent: HashMap<u32, u64>,
    drawing: Option<Mutex<Receiver<Drawn>>>,
    gallery: Option<Vec<MaterialPicture>>,
    painting_gallery: Option<Mutex<Receiver<Vec<MaterialPicture>>>>,
}

/// Everything that live layers can be made of.
pub(crate) fn catalog() -> BevyToUi {
    let info = |m: &painting::procedural::BuiltIn| MaterialInfo {
        key: m.key.into(),
        label: m.label.into(),
        hint: m.hint.into(),
    };
    BevyToUi::MaterialCatalog {
        catalog: serde_json::to_value(painting::procedural::catalog::catalog()).unwrap_or_default(),
        materials: built_in_materials().iter().map(info).collect(),
    }
}

impl LivePictures {
    /// Draw pictures for this graph from now on. All of them are sent, because the
    /// one who asks may have none.
    pub(crate) fn show(&mut self, shown: Option<(u32, Option<u32>)>) {
        self.turn_to(shown.map(|(layer, mask)| Shown::Layer(layer, mask)));
    }

    /// The same for the graph of the selected object.
    pub(crate) fn show_surface(&mut self, shown: bool) {
        self.turn_to(shown.then_some(Shown::Object));
    }

    fn turn_to(&mut self, shown: Option<Shown>) {
        self.shown = shown;
        self.sent.clear();
        self.drawing = None;
    }

    /// Bring the pictures of the selected object's graph up to date.
    pub(crate) fn update_surface(
        &mut self,
        owner: Option<Entity>,
        graph: Option<&MaterialGraph>,
        outbound: &mut OutboundUiMessages,
    ) {
        if self.shown != Some(Shown::Object) {
            return;
        }
        if self.owner != owner {
            self.owner = owner;
            self.turn_to(Some(Shown::Object));
        }
        let pictures = self.take();
        if !pictures.is_empty() {
            outbound.send(BevyToUi::SurfacePictures {
                owner: owner.map(|e| e.to_bits().to_string()),
                pictures,
            });
        }
        if let Some(graph) = graph.filter(|_| self.drawing.is_none()) {
            self.draw(graph);
        }
    }

    /// Send pictures of the materials to start from, now or once they are drawn.
    pub(crate) fn send_gallery(&mut self, outbound: &mut OutboundUiMessages) {
        if let Some(pictures) = self.gallery.clone() {
            outbound.send(BevyToUi::MaterialPictures { pictures });
        } else if self.painting_gallery.is_none() {
            let (sender, receiver) = channel();
            let work = move || {
                // Nobody listens any more if the program is ending.
                let _ = sender.send(draw_gallery());
            };
            if start(work) {
                self.painting_gallery = Some(Mutex::new(receiver));
            }
        }
    }

    pub(crate) fn update(
        &mut self,
        document: Option<&UvLayersDocument>,
        outbound: &mut OutboundUiMessages,
    ) {
        if let Some(receiver) = &self.painting_gallery {
            match receive(receiver) {
                Ok(pictures) => {
                    self.painting_gallery = None;
                    self.gallery = Some(pictures.clone());
                    outbound.send(BevyToUi::MaterialPictures { pictures });
                }
                Err(TryRecvError::Disconnected) => self.painting_gallery = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        let Some(Shown::Layer(layer_id, mask)) = self.shown else {
            return;
        };
        let pictures = self.take();
        if !pictures.is_empty() {
            outbound.send(BevyToUi::NodePictures {
                layer_id,
                mask,
                pictures,
            });
        }
        let graph = document.and_then(|d| shown_graph(d, layer_id, mask));
        if let Some(graph) = graph.filter(|_| self.drawing.is_none()) {
            self.draw(graph);
        }
    }

    /// What was drawn since the last look.
    fn take(&mut self) -> Vec<NodePicture> {
        let mut pictures = Vec::new();
        while let Some(receiver) = &self.drawing {
            match receive(receiver) {
                Ok(drawn) => {
                    self.sent.insert(drawn.node, drawn.look);
                    pictures.push(NodePicture {
                        node: drawn.node,
                        image: drawn.image,
                    });
                }
                Err(TryRecvError::Disconnected) => self.drawing = None,
                Err(TryRecvError::Empty) => break,
            }
        }
        pictures
    }

    /// Draw the nodes that look different from what was sent.
    fn draw(&mut self, graph: &MaterialGraph) {
        self.sent.retain(|id, _| graph.node(*id).is_some());
        let looks = graph.nodes.iter().map(|n| (n.id, graph.look(n.id)));
        let late: Vec<_> = looks
            .filter(|(id, look)| self.sent.get(id) != Some(look))
            .collect();
        if late.is_empty() {
            return;
        }
        let graph = graph.clone();
        let (sender, receiver) = channel();
        let work = move || {
            let preview = Preview::new(PIXELS, RADIUS);
            for (node, look) in late {
                let image = draw_node(&preview, &graph, node).unwrap_or_default();
                if sender.send(Drawn { node, look, image }).is_err() {
                    // The editor shows something else by now.
                    return;
                }
            }
        };
        if start(work) {
            self.drawing = Some(Mutex::new(receiver));
        }
    }
}

fn receive<T>(receiver: &Mutex<Receiver<T>>) -> Result<T, TryRecvError> {
    receiver
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .try_recv()
}

fn start(work: impl FnOnce() + Send + 'static) -> bool {
    let started = crate::background::start("material pictures", work);
    if let Err(error) = &started {
        warn!("Cannot draw pictures of materials: {error}");
    }
    started.is_ok()
}

fn shown_graph(
    document: &UvLayersDocument,
    layer_id: u32,
    mask: Option<u32>,
) -> Option<&MaterialGraph> {
    let layer = document.layers.iter().find(|l| l.meta.id == layer_id)?;
    let live = layer.live.as_ref()?;
    match mask {
        None => live.graph.as_ref(),
        Some(id) => {
            let mask = live.masks.masks.iter().find(|m| m.id == id)?;
            mask.graph.as_ref()
        }
    }
}

fn draw_gallery() -> Vec<MaterialPicture> {
    let preview = Preview::new(PIXELS, RADIUS);
    let picture = |m: &painting::procedural::BuiltIn| {
        let program = Program::material(&m.graph()).ok()?;
        Some(MaterialPicture {
            key: m.key.into(),
            image: address(&preview.material(&program), PIXELS)?,
        })
    };
    built_in_materials().iter().filter_map(picture).collect()
}

/// The finished material for the last node, plain values for all others. None for
/// a node that gives nothing to see.
fn draw_node(preview: &Preview, graph: &MaterialGraph, id: u32) -> Option<String> {
    let kind = graph.node(id)?.kind;
    let rgba = if kind == NodeKind::Material {
        preview.material(&Program::material(graph).ok()?)
    } else {
        let output = kind.info().outputs.first()?;
        preview.plain(&Program::node(graph, id, output.key).ok()?)
    };
    address(&rgba, preview.pixels())
}

/// The address of a square image that holds its own data.
fn address(rgba: &[u8], pixels: u32) -> Option<String> {
    let mut file = Vec::new();
    let mut encoder = png::Encoder::new(&mut file, pixels, pixels);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(png::Compression::Fast);
    let mut writer = encoder.write_header().ok()?;
    writer.write_image_data(rgba).ok()?;
    writer.finish().ok()?;
    let mut text = String::from("data:image/png;base64,");
    painting::pixel_codec::to_base64(&file, &mut text);
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use painting::live_layer::LiveLayer;
    use painting::uv_layers::{UvLayerOp, UvLayers};

    /// Everything sent until no drawing is going on.
    fn finish(pictures: &mut LivePictures, layers: &UvLayers) -> Vec<BevyToUi> {
        let mut outbound = OutboundUiMessages::default();
        loop {
            pictures.update(Some(layers.document()), &mut outbound);
            if pictures.drawing.is_none() && pictures.painting_gallery.is_none() {
                return outbound.messages;
            }
            std::thread::yield_now();
        }
    }
    fn nodes(messages: &[BevyToUi]) -> Vec<u32> {
        let mut all: Vec<u32> = messages
            .iter()
            .filter_map(|m| match m {
                BevyToUi::NodePictures { pictures, .. } => Some(pictures),
                _ => None,
            })
            .flatten()
            .inspect(|p| assert!(p.image.starts_with("data:image/png;base64,iVBOR")))
            .map(|p| p.node)
            .collect();
        all.sort();
        all
    }

    #[test]
    fn only_nodes_that_look_different_are_drawn_again() {
        let mut live = LiveLayer {
            graph: Some(built_in_materials()[0].graph()),
            ..Default::default()
        };
        let mut layers = UvLayers::new(16, 16).unwrap();
        layers
            .edit(UvLayerOp::CreateLive("Paint".into(), live.clone()))
            .unwrap();
        let id = layers.active().meta.id;
        let mut pictures = LivePictures::default();
        assert!(finish(&mut pictures, &layers).is_empty(), "nobody asked");
        pictures.show(Some((id, None)));
        let graph = live.graph.as_mut().unwrap();
        let mut all: Vec<u32> = graph.nodes.iter().map(|n| n.id).collect();
        all.sort();
        assert_eq!(nodes(&finish(&mut pictures, &layers)), all);

        // Moving a node changes nothing to see; the last node hears of nothing else.
        let end = graph.material().unwrap().id;
        for node in &mut graph.nodes {
            node.at[0] += 10.0;
        }
        let set = |live: &LiveLayer| UvLayerOp::SetLive {
            id,
            live: live.clone(),
            run: 0,
        };
        layers.edit(set(&live)).unwrap();
        assert!(finish(&mut pictures, &layers).is_empty());
        let graph = live.graph.as_mut().unwrap();
        let end_node = graph.nodes.iter_mut().find(|n| n.id == end).unwrap();
        end_node.values.insert(
            "roughness".into(),
            painting::procedural::ParamValue::Number(0.123),
        );
        layers.edit(set(&live)).unwrap();
        assert_eq!(nodes(&finish(&mut pictures, &layers)), [end]);
    }

    #[test]
    fn the_gallery_is_drawn_once_and_shows_every_material() {
        let layers = UvLayers::new(16, 16).unwrap();
        let mut pictures = LivePictures::default();
        let mut outbound = OutboundUiMessages::default();
        pictures.send_gallery(&mut outbound);
        assert!(outbound.messages.is_empty(), "drawing takes a moment");
        let sent = finish(&mut pictures, &layers);
        pictures.send_gallery(&mut outbound);
        for message in [&sent[0], &outbound.messages[0]] {
            let BevyToUi::MaterialPictures { pictures } = message else {
                panic!("{message:?}");
            };
            assert_eq!(pictures.len(), built_in_materials().len());
        }
    }
}
