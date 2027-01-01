//! Models from and for other programs, and choosing files.

use serde::{Deserialize, Serialize};

/// Bring models in and out. `Import` and `Export` end with a `ProjectOperationFinished`
/// of that name.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ModelCommand {
    /// Add the objects of a .glb, .gltf, .obj, .stl or .ply file to the scene.
    Import { path: String },
    /// Keep file coordinates so that separately imported parts line up.
    ImportAtSource { path: String },
    /// Write objects with their current textures to a .glb or .obj file.
    Export {
        path: String,
        selected_only: bool,
        /// Whether the user agreed to replace an existing file.
        replace: bool,
        /// Write objects that painted height displaces on screen with their own
        /// geometry. Otherwise they are written in the shape that is displayed.
        #[serde(default)]
        own_geometry: bool,
    },
    /// Ask for `DisplacedObjects`, to know whether `own_geometry` makes a difference.
    GetDisplaced,
}

/// What a file is chosen for, which decides the title and the kinds of file shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FileUse {
    OpenProject,
    SaveProject,
    ImportModel,
    ImportModelAtSource,
    ExportModel,
    /// A panorama that lights the scene.
    OpenPanorama,
    SavePicture,
    /// A picture that a light shines through.
    OpenLightPicture,
    SaveLightMap,
}

impl FileUse {
    pub fn saves(self) -> bool {
        matches!(
            self,
            Self::SaveProject | Self::ExportModel | Self::SavePicture | Self::SaveLightMap
        )
    }
}

/// Answer of the file chooser of the desktop.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FileChoice {
    pub purpose: FileUse,
    /// None if the user closed the chooser.
    pub path: Option<String>,
    /// Whether the user agreed to replace the existing file at `path`.
    pub replace: bool,
    /// Whether this desktop offers a chooser. The path can always be typed.
    pub available: bool,
}
