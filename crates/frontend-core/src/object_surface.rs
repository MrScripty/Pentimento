//! The nodes that make the material of the selected object.
//!
//! As in [`crate::live_layers`] an edit shows at once, and reports from before the last
//! one are left out. The report with its number is the last word, also when the renderer
//! refused the edit.
use crate::material_graph::MaterialGraph;
use crate::pictures::{Picture, read_picture};
use pentimento_ipc::{BevyToUi, LookCommand, SelectedMaterial};
use std::{collections::HashMap, sync::Arc};

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ObjectSurface {
    object: String,
    owner: Option<String>,
    /// Absent while the material has no nodes. It stays the same allocation until it
    /// changes.
    graph: Option<Arc<MaterialGraph>>,
    open: bool,
    /// Nodes were asked for, and the editor opens as soon as they are there.
    opening: bool,
    /// Pictures of the nodes while the editor is open.
    pub pictures: HashMap<u32, Picture>,
    edit: u32,
    /// The report with the number of the last edit has not come yet.
    awaited: bool,
    commands: Vec<LookCommand>,
}

impl ObjectSurface {
    /// Takes a message that concerns these nodes. True if nobody else needs it.
    pub fn receive(&mut self, message: &BevyToUi) -> bool {
        match message {
            BevyToUi::LookStateChanged(look) => {
                self.report(look.material.as_ref());
                false
            }
            BevyToUi::SurfacePictures { owner, pictures } => {
                if owner.is_some() && owner != &self.owner {
                    return true;
                }
                for picture in pictures.iter().filter(|_| self.open) {
                    match read_picture(&picture.image) {
                        Some(image) => self.pictures.insert(picture.node, image),
                        None => self.pictures.remove(&picture.node),
                    };
                }
                true
            }
            _ => false,
        }
    }

    fn report(&mut self, material: Option<&SelectedMaterial>) {
        let name = material.map_or("", |m| &m.name);
        let owner = material.and_then(|m| m.owner.as_deref());
        if self.owner.as_deref() != owner || (owner.is_none() && self.object != name) {
            self.owner = owner.map(str::to_owned);
            self.opening = false;
            self.awaited = false;
            self.pictures.clear();
        }
        self.object = name.into();
        let Some(state) = material.and_then(|m| m.surface.as_ref()) else {
            self.graph = None;
            return self.close();
        };
        if self.awaited && state.edit != self.edit {
            return;
        }
        self.awaited = false;
        self.edit = self.edit.max(state.edit);
        let graph: Option<MaterialGraph> = serde_json::from_value(state.graph.clone()).ok();
        if self.graph.as_deref() != graph.as_ref() {
            self.graph = graph.map(Arc::new);
        }
        if self.graph.is_none() {
            self.close();
        } else if std::mem::take(&mut self.opening) {
            self.open();
        }
    }

    /// Commands that edits and reports gave rise to since the last call.
    pub fn take_commands(&mut self) -> Vec<LookCommand> {
        std::mem::take(&mut self.commands)
    }

    /// The name of the object.
    pub fn object(&self) -> &str {
        &self.object
    }
    /// The session handle, with the name as fallback for legacy senders.
    pub fn identity(&self) -> &str {
        self.owner.as_deref().unwrap_or(&self.object)
    }
    /// The graph while an editor shows it.
    pub fn shown(&self) -> Option<Arc<MaterialGraph>> {
        self.graph.clone().filter(|_| self.open)
    }

    pub fn open(&mut self) {
        if self.graph.is_some() && !self.open {
            self.open = true;
            self.commands.push(LookCommand::ShowSurface { shown: true });
        }
    }
    pub fn close(&mut self) {
        if std::mem::take(&mut self.open) {
            self.pictures.clear();
            self.commands
                .push(LookCommand::ShowSurface { shown: false });
        }
    }

    fn send(&mut self, graph: Option<&MaterialGraph>) {
        self.edit = self.edit.wrapping_add(1);
        self.awaited = true;
        self.commands.push(LookCommand::SetSurface {
            owner: self.owner.clone(),
            graph: graph.map(|g| serde_json::to_value(g).unwrap_or_default()),
            edit: self.edit,
        });
    }
    /// Gives a material without nodes its first ones, and opens them.
    pub fn start(&mut self, graph: &MaterialGraph) {
        self.opening = true;
        self.send(Some(graph));
    }
    pub fn set_graph(&mut self, graph: MaterialGraph) {
        if self.graph.is_some() {
            self.send(Some(&graph));
            self.graph = Some(Arc::new(graph));
        }
    }
    /// Makes an ordinary material of it again, which looks the same but does not let
    /// light in.
    pub fn remove(&mut self) {
        self.send(None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::material_graph::tests::fixture;
    use pentimento_ipc::{NodePicture, ObjectMaterial, SurfaceState};

    fn material(surface: Option<(&MaterialGraph, u32)>) -> SelectedMaterial {
        SelectedMaterial {
            owner: None,
            name: "Head".into(),
            material: ObjectMaterial {
                color: [0.5; 3],
                opacity: 1.0,
                metallic: 0.0,
                roughness: 0.5,
                reflectance: 0.5,
                emissive: [1.0; 3],
                emissive_strength: 0.0,
                clearcoat: 0.0,
                clearcoat_roughness: 0.5,
                double_sided: false,
                optics: Default::default(),
            },
            surface: surface.map(|(graph, edit)| SurfaceState {
                graph: serde_json::to_value(graph).unwrap(),
                edit,
            }),
        }
    }
    fn graph() -> MaterialGraph {
        fixture().0.empty_graph().unwrap()
    }
    fn opened() -> (ObjectSurface, MaterialGraph) {
        let (mut surface, graph) = (ObjectSurface::default(), graph());
        surface.report(Some(&material(Some((&graph, 4)))));
        surface.open();
        let sent = surface.take_commands();
        assert_eq!(sent, [LookCommand::ShowSurface { shown: true }]);
        (surface, graph)
    }

    #[test]
    fn an_edit_shows_at_once_and_the_report_with_its_number_has_the_last_word() {
        let (mut surface, first) = opened();
        let edited = first.moved(&[1].into(), [40.0, 0.0]);
        surface.set_graph(edited.clone());
        assert_eq!(*surface.shown().unwrap(), edited);
        let sent = surface.take_commands();
        assert!(matches!(
            sent[..],
            [LookCommand::SetSurface {
                edit: 5,
                graph: Some(_),
                ..
            }]
        ));
        surface.report(Some(&material(Some((&first, 4)))));
        assert_eq!(*surface.shown().unwrap(), edited, "an old report");
        surface.report(Some(&material(Some((&first, 5)))));
        assert_eq!(*surface.shown().unwrap(), first, "refused");
    }

    #[test]
    fn the_first_nodes_open_once_they_are_there_and_close_when_they_are_gone() {
        let mut surface = ObjectSurface::default();
        surface.report(Some(&material(None)));
        surface.open();
        assert!(
            surface.take_commands().is_empty(),
            "there is nothing to open"
        );
        let graph = graph();
        surface.start(&graph);
        surface.report(Some(&material(None)));
        assert!(surface.shown().is_none(), "an old report");
        surface.report(Some(&material(Some((&graph, 1)))));
        assert!(surface.shown().is_some());
        surface.take_commands();
        surface.report(None);
        assert!(surface.shown().is_none());
        assert_eq!(
            surface.take_commands(),
            [LookCommand::ShowSurface { shown: false }]
        );
    }

    #[test]
    fn nodes_asked_for_do_not_open_on_another_object() {
        let mut surface = ObjectSurface::default();
        surface.report(Some(&material(None)));
        let graph = graph();
        surface.start(&graph);
        let mut other = material(Some((&graph, 1)));
        other.name = "Table".into();
        surface.report(Some(&other));
        assert!(surface.shown().is_none());
    }

    #[test]
    fn pictures_are_taken_only_while_the_editor_is_open() {
        let (mut surface, _) = opened();
        let picture = Picture {
            size: [1, 1],
            rgba: [0; 4].into(),
            address: "".into(),
        };
        surface.pictures.insert(1, picture);
        let empty = BevyToUi::SurfacePictures {
            owner: None,
            pictures: vec![NodePicture {
                node: 1,
                image: String::new(),
            }],
        };
        assert!(surface.receive(&empty));
        assert!(surface.pictures.is_empty(), "nothing to see");
    }

    #[test]
    fn renaming_keeps_pending_edits_but_another_owner_replaces_them() {
        let mut surface = ObjectSurface::default();
        let graph = graph();
        let mut first = material(None);
        first.owner = Some("12".into());
        surface.report(Some(&first));
        surface.start(&graph);
        let mut renamed = material(Some((&graph, 1)));
        renamed.name = "Table".into();
        renamed.owner = first.owner;
        surface.report(Some(&renamed));
        assert!(surface.shown().is_some());
        surface.set_graph(graph.moved(&[1].into(), [30., 0.]));
        let mut another = renamed;
        another.owner = Some("13".into());
        surface.report(Some(&another));
        assert_eq!(*surface.shown().unwrap(), graph);
        assert_eq!(surface.identity(), "13");
        surface.pictures.insert(
            1,
            Picture {
                size: [1, 1],
                rgba: [0; 4].into(),
                address: "".into(),
            },
        );
        surface.receive(&BevyToUi::SurfacePictures {
            owner: Some("12".into()),
            pictures: vec![NodePicture {
                node: 1,
                image: String::new(),
            }],
        });
        assert!(surface.pictures.contains_key(&1));
    }
}
