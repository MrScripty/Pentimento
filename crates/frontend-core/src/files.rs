//! File work: which operations there are, their words, and what is sent for them.
use pentimento_ipc::{
    FileUse, LookCommand, ModelCommand, PictureRequest, ProjectCommand, UiToBevy,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FileOperation {
    New,
    Save,
    Open,
    Import,
    Export,
    Surroundings,
    Render,
    LightPicture,
}

pub struct FileWords {
    pub title: &'static str,
    pub about: &'static str,
    pub action: &'static str,
    pub example: &'static str,
}

/// What the user chose in a dialog besides the path.
#[derive(Debug, Clone, PartialEq)]
pub struct FileOptions {
    /// Export only what is selected.
    pub selected_only: bool,
    /// Export displaced objects without the shape that they are displayed in.
    pub own_geometry: bool,
    pub replace: bool,
    pub size: [u32; 2],
    pub transparent: bool,
    /// The light that a picture is chosen for.
    pub light: u32,
}
impl Default for FileOptions {
    fn default() -> Self {
        Self {
            selected_only: false,
            own_geometry: false,
            replace: false,
            size: [1920, 1080],
            transparent: false,
            light: 0,
        }
    }
}

/// Sides of a saved picture that the renderer takes, and usual ones.
pub const PICTURE_SIDE: [u32; 2] = [16, 8192];
pub const PICTURE_SIZES: [[u32; 2]; 6] = [
    [1280, 720],
    [1920, 1080],
    [2560, 1440],
    [3840, 2160],
    [2048, 2048],
    [1080, 1350],
];

/// What an export can write of objects that are displaced by their painted height: the
/// value of `own_geometry`, its name, and what it means.
pub const SHAPES: [(bool, &str, &str); 2] = [
    (
        false,
        "As displayed",
        "Painted height becomes triangles. Details finer than those stay in the normal map.",
    ),
    (
        true,
        "Own geometry",
        "Objects keep the triangles they have. All painted height stays in the normal map.",
    ),
];

/// Objects of the scene that are displayed in another shape than their own.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DisplacedObjects {
    pub all: usize,
    pub selected: usize,
}
impl DisplacedObjects {
    /// Whether an export has a choice between [`SHAPES`].
    pub fn matter(self, options: &FileOptions) -> bool {
        match options.selected_only {
            true => self.selected > 0,
            false => self.all > 0,
        }
    }
}

impl FileOperation {
    pub const ALL: [Self; 8] = [
        Self::New,
        Self::Save,
        Self::Open,
        Self::Import,
        Self::Export,
        Self::Surroundings,
        Self::Render,
        Self::LightPicture,
    ];

    /// The name that the renderer gives its receipt.
    pub fn name(self) -> &'static str {
        match self {
            Self::New => "New",
            Self::Save => "Save",
            Self::Open => "Open",
            Self::Import => "Import",
            Self::Export => "Export",
            Self::Surroundings => "Surroundings",
            Self::Render => "Render",
            Self::LightPicture => "LightPicture",
        }
    }
    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|o| o.name() == name)
    }

    pub fn words(self) -> FileWords {
        let words = |title, action, example, about| FileWords {
            title,
            about,
            action,
            example,
        };
        match self {
            Self::New => words(
                "New project",
                "Discard and create new",
                "",
                "Create an empty project? Any unsaved changes and all local Undo/Redo history will be discarded. Existing project files will remain on disk.",
            ),
            Self::Save => words(
                "Save project",
                "Save",
                "/home/me/artwork.pentimento",
                "Save editable geometry and paint layers to a local .pentimento file.",
            ),
            Self::Open => words(
                "Open project",
                "Open",
                "/home/me/artwork.pentimento",
                "Open a local .pentimento file and replace this document. Undo history starts fresh; live projection opens paused.",
            ),
            Self::Import => words(
                "Import model",
                "Import",
                "/home/me/chair.glb",
                "Add the objects of a glTF, OBJ, STL or PLY file to the scene, with their materials and textures.",
            ),
            Self::Export => words(
                "Export model",
                "Export",
                "/home/me/chair.glb",
                "Write objects as they look now. A .glb file holds everything; .obj is written with a material file and images beside it.",
            ),
            Self::Surroundings => words(
                "Choose a panorama",
                "Use",
                "/home/me/studio.hdr",
                "Light the scene with a picture of real surroundings. It is a .hdr or .exr file, twice as wide as it is high, and becomes part of the project.",
            ),
            Self::LightPicture => words(
                "Choose a picture for the light",
                "Use",
                "/home/me/leaves.png",
                "The light shines through the picture, like a slide in a projector. It is a .png, .jpg, .webp, .tga or .bmp file and becomes part of the project.",
            ),
            Self::Render => words(
                "Save picture",
                "Save",
                "/home/me/chair.png",
                "Save what the camera sees, without handles and signs of lights. A .png file looks as it does here; an .exr file holds the light itself in 16-bit floating point, before the tone curve, for grading.",
            ),
        }
    }

    /// What the chooser of the desktop is asked for; a new project has no file.
    pub fn chooser(self) -> Option<FileUse> {
        match self {
            Self::New => None,
            Self::Save => Some(FileUse::SaveProject),
            Self::Open => Some(FileUse::OpenProject),
            Self::Import => Some(FileUse::ImportModel),
            Self::Export => Some(FileUse::ExportModel),
            Self::Surroundings => Some(FileUse::OpenPanorama),
            Self::Render => Some(FileUse::SavePicture),
            Self::LightPicture => Some(FileUse::OpenLightPicture),
        }
    }

    /// The command that does the work. `generation` is that of the project the user
    /// was asked about, and `agreed` tells that the chooser already asked about
    /// replacing the file.
    pub fn command(
        self,
        path: &str,
        generation: &str,
        options: &FileOptions,
        agreed: bool,
    ) -> UiToBevy {
        let path = path.trim().to_owned();
        let replace = options.replace || agreed;
        match self {
            Self::New => UiToBevy::ProjectCommand(ProjectCommand::New {
                expected_generation: generation.into(),
                confirm_discard: true,
            }),
            Self::Save if agreed => UiToBevy::ProjectCommand(ProjectCommand::SaveOver { path }),
            Self::Save => UiToBevy::ProjectCommand(ProjectCommand::Save { path }),
            Self::Open => UiToBevy::ProjectCommand(ProjectCommand::Open { path }),
            Self::Import => UiToBevy::ModelCommand(ModelCommand::Import { path }),
            Self::Export => UiToBevy::ModelCommand(ModelCommand::Export {
                path,
                selected_only: options.selected_only,
                own_geometry: options.own_geometry,
                replace,
            }),
            Self::Surroundings => UiToBevy::LookCommand(LookCommand::LoadSurroundings { path }),
            Self::LightPicture => UiToBevy::LookCommand(LookCommand::LoadLightPicture {
                id: options.light,
                path,
            }),
            Self::Render => UiToBevy::LookCommand(LookCommand::SavePicture(PictureRequest {
                path,
                width: options.size[0],
                height: options.size[1],
                transparent: options.transparent,
                replace,
            })),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_that_the_chooser_asked_about_is_replaced_and_others_are_not() {
        let send = |operation: FileOperation, agreed| {
            operation.command(" /tmp/a ", "7", &FileOptions::default(), agreed)
        };
        assert!(matches!(
            send(FileOperation::Save, true),
            UiToBevy::ProjectCommand(ProjectCommand::SaveOver { path }) if path == "/tmp/a"
        ));
        assert!(matches!(
            send(FileOperation::Save, false),
            UiToBevy::ProjectCommand(ProjectCommand::Save { .. })
        ));
        for agreed in [false, true] {
            assert!(matches!(
                send(FileOperation::Export, agreed),
                UiToBevy::ModelCommand(ModelCommand::Export { replace, .. }) if replace == agreed
            ));
            assert!(matches!(
                send(FileOperation::Render, agreed),
                UiToBevy::LookCommand(LookCommand::SavePicture(PictureRequest { replace, width: 1920, .. })) if replace == agreed
            ));
        }
    }

    #[test]
    fn the_shape_is_a_choice_only_where_it_makes_a_difference() {
        let displaced = |all, selected| DisplacedObjects { all, selected };
        let options = |selected_only| FileOptions {
            selected_only,
            ..FileOptions::default()
        };
        assert!(!displaced(0, 0).matter(&options(false)));
        assert!(displaced(2, 0).matter(&options(false)));
        assert!(!displaced(2, 0).matter(&options(true)));
        assert!(displaced(0, 1).matter(&options(true)), "it is hidden");
        assert!(!SHAPES[0].0, "the displayed shape comes first");
        for (own, ..) in SHAPES {
            let options = FileOptions {
                own_geometry: own,
                ..FileOptions::default()
            };
            assert!(matches!(
                FileOperation::Export.command("/tmp/a.glb", "7", &options, false),
                UiToBevy::ModelCommand(ModelCommand::Export { own_geometry, .. }) if own_geometry == own
            ));
        }
    }

    #[test]
    fn receipts_and_choosers_belong_to_one_operation_each() {
        for operation in FileOperation::ALL {
            assert_eq!(FileOperation::named(operation.name()), Some(operation));
            let same = |o: &FileOperation| o.chooser() == operation.chooser();
            assert_eq!(FileOperation::ALL.iter().filter(|o| same(o)).count(), 1);
        }
        assert_eq!(FileOperation::named("Bake"), None);
    }
}
