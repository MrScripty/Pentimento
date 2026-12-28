//! The active layer when it fills itself: with a material, with masks from the shape
//! of its object, or both.
//!
//! Unlike the rest of the state this shows an edit at once and not only when the
//! renderer reports it, because links and sliders have to follow the pointer. Edits
//! are numbered, and reports from before the last one are left out. A report with its
//! number is the last word, also when the renderer refused the edit.
use crate::material_graph::{Catalog, MaskStack, MaterialGraph};
use crate::pictures::{Picture, read_picture};
use pentimento_ipc::{
    BevyToUi, LiveLayerCommand, LiveLayerState, MaterialInfo, PaintCommand, UvLayerCommand,
};
use std::{collections::HashMap, sync::Arc, time::SystemTime};

/// A pause of this many seconds ends a drag, so the next one undoes alone.
const PAUSE: f64 = 0.8;

#[derive(Debug, Clone, PartialEq)]
pub struct LiveLayer {
    pub mesh: u32,
    pub layer: u32,
    /// Absent for a layer that is painted by hand.
    pub graph: Option<Arc<MaterialGraph>>,
    pub masks: Arc<MaskStack>,
    /// The object does not show this state yet.
    pub working: bool,
    edit: u32,
}
impl LiveLayer {
    fn read(state: &LiveLayerState) -> Self {
        let graph = state.graph.as_ref();
        let graph: Option<MaterialGraph> =
            graph.and_then(|graph| serde_json::from_value(graph.clone()).ok());
        let masks: Option<MaskStack> = serde_json::from_value(state.masks.clone()).ok();
        Self {
            mesh: state.mesh_id,
            layer: state.layer_id,
            graph: graph.map(Arc::new),
            masks: Arc::new(masks.unwrap_or_default()),
            working: state.working,
            edit: state.edit,
        }
    }
}

/// The graph an editor shows: that of a layer, or that of one of its masks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct EditedGraph {
    pub mesh: u32,
    pub layer: u32,
    pub mask: Option<u32>,
}

/// Edits that follow each other in one drag have the same name and undo as one.
#[derive(Debug, Clone, Default, PartialEq)]
struct Run {
    name: String,
    at: f64,
    number: u32,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct LiveLayers {
    pub catalog: Option<Arc<Catalog>>,
    /// What a new layer can be filled with.
    pub materials: Vec<MaterialInfo>,
    /// Pictures of the materials, by their key.
    pub samples: HashMap<String, Picture>,
    layer: Option<LiveLayer>,
    editing: Option<EditedGraph>,
    graph: Option<Arc<MaterialGraph>>,
    /// Pictures of the nodes of the edited graph.
    pub pictures: HashMap<u32, Picture>,
    /// The object and layer of the last edit.
    sent: Option<(u32, u32)>,
    edit: u32,
    run: Run,
    commands: Vec<LiveLayerCommand>,
}

fn live(command: LiveLayerCommand) -> PaintCommand {
    PaintCommand::UvLayers {
        command: UvLayerCommand::Live { command },
    }
}
fn document<T: serde::Serialize>(document: &T) -> serde_json::Value {
    serde_json::to_value(document).unwrap_or_default()
}

impl LiveLayers {
    /// Takes a message that concerns live layers.
    pub fn receive(&mut self, message: &BevyToUi) -> bool {
        match message {
            BevyToUi::MaterialCatalog { catalog, materials } => {
                self.catalog = serde_json::from_value(catalog.clone()).ok().map(Arc::new);
                self.materials = materials.clone();
            }
            BevyToUi::MaterialPictures { pictures } => {
                let read = |p: &pentimento_ipc::MaterialPicture| {
                    Some((p.key.clone(), read_picture(&p.image)?))
                };
                self.samples = pictures.iter().filter_map(read).collect();
            }
            BevyToUi::LiveLayerChanged { layer } => self.report(layer.as_ref()),
            BevyToUi::NodePictures {
                layer_id,
                mask,
                pictures,
            } => {
                let shown = |e: EditedGraph| e.layer == *layer_id && e.mask == *mask;
                if self.editing.is_some_and(shown) {
                    for picture in pictures {
                        match read_picture(&picture.image) {
                            Some(image) => self.pictures.insert(picture.node, image),
                            // A node with nothing to see.
                            None => self.pictures.remove(&picture.node),
                        };
                    }
                }
            }
            _ => return false,
        }
        true
    }
    fn report(&mut self, state: Option<&LiveLayerState>) {
        if let Some(state) = state {
            let awaited = self.sent == Some((state.mesh_id, state.layer_id));
            if awaited && state.edit != self.edit {
                return;
            }
            self.edit = self.edit.max(state.edit);
        }
        self.layer = state.map(LiveLayer::read);
        self.close_if_gone();
    }

    /// Commands that edits and reports gave rise to since the last call.
    pub fn take_commands(&mut self) -> Vec<PaintCommand> {
        self.commands.drain(..).map(live).collect()
    }

    /// The live part of a layer, if it was reported.
    pub fn layer(&self, mesh: u32, layer: u32) -> Option<&LiveLayer> {
        let layer = |l: &&LiveLayer| l.mesh == mesh && l.layer == layer;
        self.layer.as_ref().filter(layer)
    }
    pub fn editing(&self) -> Option<EditedGraph> {
        self.editing
    }
    /// The graph that is being edited, as long as it is there. It stays the same
    /// allocation until it changes.
    pub fn graph(&self) -> Option<Arc<MaterialGraph>> {
        self.graph.clone()
    }
    fn find_graph(&self) -> Option<Arc<MaterialGraph>> {
        let edited = self.editing?;
        let layer = self.layer(edited.mesh, edited.layer)?;
        let found = match edited.mask {
            None => return layer.graph.clone(),
            Some(id) => layer.masks.iter().find(|m| m.id == id)?.graph.as_ref()?,
        };
        match &self.graph {
            Some(known) if **known == *found => Some(known.clone()),
            _ => Some(Arc::new(found.clone())),
        }
    }

    pub fn open(&mut self, edited: EditedGraph) {
        self.pictures.clear();
        self.editing = Some(edited);
        self.graph = None;
        self.graph = self.find_graph();
        self.commands.push(LiveLayerCommand::ShowGraph {
            layer_id: Some(edited.layer),
            mask: edited.mask,
        });
    }
    pub fn close(&mut self) {
        if self.editing.take().is_some() {
            self.pictures.clear();
            self.graph = None;
            self.commands.push(LiveLayerCommand::ShowGraph {
                layer_id: None,
                mask: None,
            });
        }
    }
    fn close_if_gone(&mut self) {
        self.graph = self.find_graph();
        if self.editing.is_some() && self.graph().is_none() {
            self.close();
        }
    }

    fn next_edit(&mut self, mesh: u32, layer: u32) -> u32 {
        self.sent = Some((mesh, layer));
        self.edit = self.edit.wrapping_add(1);
        self.edit
    }
    /// A number for edits that undo together, or 0 for one that stands alone.
    fn run_number(&mut self, name: Option<&str>, now: f64) -> u32 {
        let Some(name) = name else {
            self.run.name.clear();
            return 0;
        };
        if self.run.number == 0 {
            // Runs of an earlier session may still be the last step to undo.
            let since = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
            self.run.number = since.map_or(1, |t| t.as_millis() as u32 >> 1);
        }
        if self.run.name != name || now - self.run.at > PAUSE {
            self.run.number = self.run.number.checked_add(1).unwrap_or(1);
        }
        self.run.name = name.into();
        self.run.at = now;
        self.run.number
    }

    /// Changes the edited graph. Edits with the same `run` that follow each other
    /// within a moment undo as one; `now` is any clock in seconds.
    pub fn set_graph(&mut self, graph: MaterialGraph, run: Option<&str>, now: f64) {
        let (Some(edited), Some(layer)) = (self.editing, &mut self.layer) else {
            return;
        };
        if (layer.mesh, layer.layer) != (edited.mesh, edited.layer) {
            return;
        }
        if let Some(mask) = edited.mask {
            let masks = crate::material_graph::with_mask_changed(&layer.masks, mask, |m| {
                m.graph = Some(graph)
            });
            return self.set_masks(edited.mesh, edited.layer, masks, run, now);
        }
        let value = document(&graph);
        let graph = Arc::new(graph);
        layer.graph = Some(graph.clone());
        layer.working = true;
        self.graph = Some(graph);
        let command = LiveLayerCommand::SetGraph {
            layer_id: edited.layer,
            graph: value,
            edit: self.next_edit(edited.mesh, edited.layer),
            run: self.run_number(run, now),
        };
        self.commands.push(command);
    }
    /// Changes the masks of a layer, also of one that had none and was not reported
    /// therefore.
    pub fn set_masks(
        &mut self,
        mesh: u32,
        layer: u32,
        masks: MaskStack,
        run: Option<&str>,
        now: f64,
    ) {
        let graph = self.layer(mesh, layer).and_then(|l| l.graph.clone());
        let command = LiveLayerCommand::SetMasks {
            layer_id: layer,
            masks: document(&masks),
            edit: self.next_edit(mesh, layer),
            run: self.run_number(run, now),
        };
        self.layer = Some(LiveLayer {
            mesh,
            layer,
            graph,
            masks: Arc::new(masks),
            working: true,
            edit: self.edit,
        });
        self.commands.push(command);
        self.close_if_gone();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::material_graph::{tests::fixture, with_mask};
    use pentimento_ipc::NodePicture;

    const LAYER: EditedGraph = EditedGraph {
        mesh: 3,
        layer: 7,
        mask: None,
    };

    fn state(graph: Option<&MaterialGraph>, masks: &MaskStack, edit: u32) -> BevyToUi {
        BevyToUi::LiveLayerChanged {
            layer: Some(LiveLayerState {
                mesh_id: LAYER.mesh,
                layer_id: LAYER.layer,
                graph: graph.map(document),
                masks: document(masks),
                edit,
                working: false,
            }),
        }
    }
    fn opened() -> (LiveLayers, MaterialGraph) {
        let (catalog, _) = fixture();
        let graph = catalog.empty_graph().unwrap();
        let mut layers = LiveLayers {
            catalog: Some(Arc::new(catalog)),
            ..Default::default()
        };
        layers.receive(&state(Some(&graph), &MaskStack::new(), 0));
        layers.open(LAYER);
        layers.take_commands();
        (layers, graph)
    }
    fn sent(layers: &mut LiveLayers) -> Vec<LiveLayerCommand> {
        let commands = layers.take_commands().into_iter();
        let inner = |command| match command {
            PaintCommand::UvLayers {
                command: UvLayerCommand::Live { command },
            } => command,
            other => panic!("{other:?}"),
        };
        commands.map(inner).collect()
    }

    #[test]
    fn an_edit_shows_at_once_and_reports_from_before_it_are_left_out() {
        let (mut layers, first) = opened();
        let edited = first.moved(&[1].into(), [40.0, 0.0]);
        layers.set_graph(edited.clone(), None, 0.0);
        assert_eq!(*layers.graph().unwrap(), edited);
        assert!(layers.layer(3, 7).unwrap().working);
        let [
            LiveLayerCommand::SetGraph {
                edit: 1, run: 0, ..
            },
        ] = sent(&mut layers)[..]
        else {
            panic!("one numbered edit is sent");
        };
        layers.receive(&state(Some(&first), &MaskStack::new(), 0));
        assert_eq!(*layers.graph().unwrap(), edited, "an old report");
        layers.receive(&state(Some(&first), &MaskStack::new(), 1));
        assert_eq!(*layers.graph().unwrap(), first, "refused");
        assert!(!layers.layer(3, 7).unwrap().working);
    }

    #[test]
    fn a_drag_undoes_as_one_until_it_pauses() {
        let (mut layers, graph) = opened();
        let mut runs = Vec::new();
        for (run, now) in [
            (Some("a"), 0.0),
            (Some("a"), 0.5),
            (Some("a"), 1.0),
            (Some("a"), 3.0),
            (Some("b"), 3.1),
            (None, 3.2),
            (Some("b"), 3.3),
        ] {
            layers.set_graph(graph.clone(), run, now);
            match sent(&mut layers)[..] {
                [LiveLayerCommand::SetGraph { run, .. }] => runs.push(run),
                _ => panic!("an edit"),
            }
        }
        assert_eq!(runs[5], 0);
        assert!(runs[0] == runs[1] && runs[1] == runs[2]);
        let mut alone = [runs[2], runs[3], runs[4], runs[6], 0].to_vec();
        alone.sort_unstable();
        alone.dedup();
        assert_eq!(alone.len(), 5);
    }

    #[test]
    fn a_layer_gets_its_first_mask_and_the_graph_in_it_is_edited() {
        let (mut layers, _) = opened();
        let catalog = layers.catalog.clone().unwrap();
        let (masks, id) = with_mask(&MaskStack::new(), &catalog, "Graph").unwrap();
        // Another layer, which is painted by hand and was never reported.
        layers.set_masks(3, 9, masks, None, 0.0);
        assert!(layers.editing().is_none(), "the edited graph is not there");
        assert!(matches!(
            sent(&mut layers)[..],
            [
                LiveLayerCommand::SetMasks { layer_id: 9, .. },
                LiveLayerCommand::ShowGraph { layer_id: None, .. }
            ]
        ));
        layers.open(EditedGraph {
            mesh: 3,
            layer: 9,
            mask: Some(id),
        });
        let graph = layers.graph().unwrap();
        let (graph, _) = graph.with_node(&catalog, "Noise", [0.0; 2]).unwrap();
        layers.set_graph(graph.clone(), None, 0.0);
        assert_eq!(*layers.graph().unwrap(), graph);
        assert!(matches!(
            &sent(&mut layers)[..],
            [
                LiveLayerCommand::ShowGraph {
                    layer_id: Some(9),
                    mask: Some(1)
                },
                LiveLayerCommand::SetMasks { layer_id: 9, .. }
            ]
        ));
    }

    #[test]
    fn the_editor_closes_when_its_graph_is_gone() {
        let (mut layers, _) = opened();
        layers.receive(&BevyToUi::LiveLayerChanged { layer: None });
        assert!(layers.editing().is_none());
        assert!(matches!(
            sent(&mut layers)[..],
            [LiveLayerCommand::ShowGraph {
                layer_id: None,
                mask: None
            }]
        ));
        layers.close();
        assert!(sent(&mut layers).is_empty(), "closed already");
    }

    #[test]
    fn pictures_of_another_graph_are_left_out_and_empty_ones_removed() {
        let (mut layers, _) = opened();
        let picture = Picture {
            size: [1, 1],
            rgba: [0; 4].into(),
            address: "".into(),
        };
        layers.pictures.insert(1, picture);
        let empty = |layer_id| BevyToUi::NodePictures {
            layer_id,
            mask: None,
            pictures: vec![NodePicture {
                node: 1,
                image: String::new(),
            }],
        };
        layers.receive(&empty(8));
        assert_eq!(layers.pictures.len(), 1);
        layers.receive(&empty(7));
        assert!(layers.pictures.is_empty());
    }
}
