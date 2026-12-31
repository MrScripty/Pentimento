//! Mode selection and history routing for the native toolbars.
use crate::NativeUiState;
use pentimento_ipc::{
    EditMode, LookCommand, ModelingCommand, PaintCommand, SceneObjectCommand, SculptCommand,
    UiToBevy,
};

pub const MODES: [(EditMode, &str, &str); 5] = [
    (EditMode::None, "Object", "Select, move and add objects"),
    (
        EditMode::Paint,
        "Paint",
        "Paint on objects or a canvas (Shift+Tab)",
    ),
    (
        EditMode::Sculpt,
        "Sculpt",
        "Shape the selected object (Ctrl+Tab)",
    ),
    (
        EditMode::MeshEdit,
        "Edit mesh",
        "Model the selected object from vertices, edges and faces (Tab)",
    ),
    (
        EditMode::Render,
        "Render",
        "Light the scene, set its look and render it (F12)",
    ),
];

/// Whether the mode at hand can undo and redo.
pub fn history(state: &NativeUiState) -> [bool; 2] {
    match state.edit_mode {
        EditMode::None | EditMode::Render => state
            .look
            .as_ref()
            .map_or([false; 2], |l| [l.can_undo, l.can_redo]),
        EditMode::MeshEdit => [state.modeling.can_undo, state.modeling.can_redo],
        EditMode::Paint => state
            .paint
            .as_ref()
            .map_or([false; 2], |p| [p.can_undo, p.can_redo]),
        EditMode::Sculpt => {
            let steps = &state.sculpt_history;
            [steps.undo_strokes, steps.redo_strokes].map(|s| s > 0 && !steps.active)
        }
    }
}

pub fn history_step(mode: EditMode, redo: bool) -> UiToBevy {
    match mode {
        EditMode::None | EditMode::Render => UiToBevy::LookCommand(LookCommand::Object(if redo {
            SceneObjectCommand::Redo
        } else {
            SceneObjectCommand::Undo
        })),
        EditMode::MeshEdit => UiToBevy::Modeling(if redo {
            ModelingCommand::Redo
        } else {
            ModelingCommand::Undo
        }),
        EditMode::Paint => UiToBevy::PaintCommand(if redo {
            PaintCommand::Redo
        } else {
            PaintCommand::Undo
        }),
        EditMode::Sculpt => UiToBevy::SculptCommand(if redo {
            SculptCommand::Redo
        } else {
            SculptCommand::Undo
        }),
    }
}

use crate::files::FileOperation;
use pentimento_ipc::{CameraCommand, ProjectCommand};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Menu {
    File,
    Edit,
    View,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Ask(FileOperation),
    Save,
    ExportImages,
    Undo,
    Redo,
    Duplicate,
    EditableCopy,
    Delete,
    Zoom(i8),
    Frame,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Item {
    pub action: Action,
    pub label: &'static str,
    pub key: &'static str,
    pub enabled: bool,
    pub divider: bool,
}

impl Menu {
    pub const ALL: [Self; 3] = [Self::File, Self::Edit, Self::View];

    pub fn title(self) -> &'static str {
        match self {
            Self::File => "File",
            Self::Edit => "Edit",
            Self::View => "View",
        }
    }

    pub fn items(self, state: &NativeUiState) -> Vec<Item> {
        use Action::*;
        use FileOperation::{Export, Import, ImportAtSource, New, Open, Render};
        let item = |action, label, key, enabled| Item {
            action,
            label,
            key,
            enabled,
            divider: matches!(action, Ask(Import) | Duplicate),
        };
        match self {
            Self::File => {
                let ready = state.project.available && !state.project.active;
                let mut items = vec![
                    item(Ask(New), "New Project", "", ready),
                    item(Ask(Open), "Open...", "Ctrl O", ready),
                    item(Save, "Save", "Ctrl S", ready),
                    item(
                        Ask(FileOperation::Save),
                        "Save As...",
                        "Ctrl Shift S",
                        ready,
                    ),
                    item(Ask(Import), "Import model...", "", ready),
                    item(
                        Ask(ImportAtSource),
                        "Import at file coordinates...",
                        "",
                        ready,
                    ),
                    item(Ask(Export), "Export model...", "", ready),
                    item(
                        ExportImages,
                        "Export images...",
                        "",
                        state.edit_mode == EditMode::Paint,
                    ),
                ];
                if let Some(look) = &state.look {
                    items.push(item(
                        Ask(Render),
                        "Save picture...",
                        "",
                        ready && !look.busy,
                    ));
                }
                items
            }
            Self::Edit => {
                let [undo, redo] = history(state);
                let selected = state.edit_mode.on_objects()
                    && state.look.as_ref().is_some_and(|look| look.selected > 0);
                vec![
                    item(Undo, "Undo", "Ctrl Z", undo),
                    item(Redo, "Redo", "Ctrl Shift Z", redo),
                    item(Duplicate, "Duplicate", "Shift D", selected),
                    item(EditableCopy, "Make editable copy", "", selected),
                    item(Delete, "Delete", "Del", selected),
                ]
            }
            Self::View => vec![
                item(Zoom(2), "Zoom In", "", true),
                item(Zoom(-2), "Zoom Out", "", true),
                item(Frame, "Frame Object", ".", true),
            ],
        }
    }
}

/// Only the presentation layer knows how to open a prompt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Prompt {
    File(FileOperation),
    Images,
}

impl Action {
    pub fn run(self, state: &NativeUiState, send: impl FnOnce(UiToBevy)) -> Option<Prompt> {
        let project = &state.project;
        let command = match self {
            Self::Ask(op) => return Some(Prompt::File(op)),
            Self::ExportImages => return Some(Prompt::Images),
            Self::Save => match &project.path {
                Some(path) if project.available && !project.blocked => {
                    UiToBevy::ProjectCommand(ProjectCommand::Save { path: path.clone() })
                }
                _ => return Some(Prompt::File(FileOperation::Save)),
            },
            Self::Undo | Self::Redo => history_step(state.edit_mode, self == Self::Redo),
            Self::EditableCopy => {
                UiToBevy::LookCommand(LookCommand::Object(SceneObjectCommand::EditableCopy))
            }
            Self::Duplicate | Self::Delete => {
                UiToBevy::LookCommand(LookCommand::Object(if self == Self::Duplicate {
                    SceneObjectCommand::Duplicate
                } else {
                    SceneObjectCommand::Delete
                }))
            }
            Self::Zoom(steps) => UiToBevy::CameraCommand(CameraCommand::Zoom {
                delta: steps.into(),
            }),
            Self::Frame => UiToBevy::CameraCommand(CameraCommand::Frame),
        };
        send(command);
        None
    }
}
