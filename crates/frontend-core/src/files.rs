//! File work: which operations there are, their words, and what is sent for them.
use pentimento_ipc::{
    BakeCoordinates, BakeRequest, CameraMove, FileUse, LookCommand, ModelCommand, PictureRequest,
    ProjectCommand, RenderQueueCommand, UiToBevy,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FileOperation {
    New,
    Save,
    Open,
    Import,
    ImportAtSource,
    Export,
    Surroundings,
    Render,
    LightPicture,
    /// Light on the selected objects as textures.
    Bake,
}

pub struct FileWords {
    pub title: &'static str,
    pub about: &'static str,
    pub action: &'static str,
    pub example: &'static str,
}

/// A timeline render uses the project's camera and a private copy of the
/// sampling options. The chooser path is only a prefix for numbered files.
#[derive(Debug, Clone, PartialEq)]
pub struct SequenceOptions {
    pub object: String,
    pub clip: String,
    pub end: f32,
    pub additional: crate::timeline::ClipChoices,
    pub range: pentimento_ipc::FrameRange,
    /// Preserve a manually chosen frame count even if a clip happens to fit.
    pub follow_last_key: bool,
    pub camera: Option<CameraMove>,
    /// Those of the project that it can go to, by their number.
    pub cameras: Vec<(u32, String)>,
    pub samples: u32,
    pub bounces: u32,
    pub seed: u32,
    pub denoise: bool,
}

impl SequenceOptions {
    pub fn last_key(&self) -> f32 {
        crate::timeline::last_key(self.end, &self.additional)
    }

    pub fn through_end(&self) -> u32 {
        let end = self.last_key();
        let span = (f64::from(end) - self.range.start_seconds).max(0.);
        let last = (span * self.range.fps) as u32;
        // Use the same f32 comparison as the curve evaluator. A key at e.g.
        // 0.2s stored in f32 should land exactly on frame 7 at 30 fps.
        let extra = u32::from(self.range.time_at(last) < end);
        last.saturating_add(extra).saturating_add(1)
    }
}

/// Settings of a light map besides its path.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BakeOptions {
    pub size: u32,
    pub samples: u32,
    pub padding: u32,
    pub coordinates: BakeCoordinates,
    pub directional: bool,
    pub openness: Option<f32>,
}
impl Default for BakeOptions {
    fn default() -> Self {
        Self {
            size: 1024,
            samples: 128,
            padding: 4,
            coordinates: BakeCoordinates::Own,
            directional: false,
            openness: None,
        }
    }
}

/// Where the texture coordinates of a light map come from: value, name and meaning.
pub const BAKE_COORDINATES: [(BakeCoordinates, &str, &str); 2] = [
    (
        BakeCoordinates::Own,
        "Their own",
        "Each object gets a file for the texture coordinates that it has. They must not overlap.",
    ),
    (
        BakeCoordinates::Shared,
        "New, in one file",
        "All objects share one texture without overlaps. Its coordinates are saved beside it as .json.",
    ),
];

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
    pub sequence: Option<SequenceOptions>,
    /// Make the picture in the render queue. None where it cannot be.
    pub queue: Option<bool>,
    pub bake: BakeOptions,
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
            sequence: None,
            queue: None,
            bake: BakeOptions::default(),
            light: 0,
        }
    }
}

/// Positive pixel dimensions. The renderer checks the actual device or
/// available memory when it knows the output format and both dimensions.
pub const PICTURE_SIDE: [u32; 2] = [1, u32::MAX];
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
    pub const ALL: [Self; 10] = [
        Self::New,
        Self::Save,
        Self::Open,
        Self::Import,
        Self::ImportAtSource,
        Self::Export,
        Self::Surroundings,
        Self::Render,
        Self::LightPicture,
        Self::Bake,
    ];

    /// The name that the renderer gives its receipt.
    pub fn name(self) -> &'static str {
        match self {
            Self::New => "New",
            Self::Save => "Save",
            Self::Open => "Open",
            Self::Import => "Import",
            Self::ImportAtSource => "ImportAtSource",
            Self::Export => "Export",
            Self::Surroundings => "Surroundings",
            Self::Render => "Render",
            Self::LightPicture => "LightPicture",
            // Painted height has a receipt called "Bake".
            Self::Bake => "BakeLight",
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
            Self::ImportAtSource => words(
                "Import at file coordinates",
                "Import",
                "/home/me/part.glb",
                "Keep the file’s scale, origins and placement so parts of an assembly line up. Objects can overlap.",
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
            Self::Bake => words(
                "Bake light",
                "Add to the queue",
                "/home/me/light.exr",
                "Save the light on the selected objects as textures for games. They hold light without the color of the surface. Several objects add their names to the file.",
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
            Self::ImportAtSource => Some(FileUse::ImportModelAtSource),
            Self::Export => Some(FileUse::ExportModel),
            Self::Surroundings => Some(FileUse::OpenPanorama),
            Self::Render => Some(FileUse::SavePicture),
            Self::LightPicture => Some(FileUse::OpenLightPicture),
            Self::Bake => Some(FileUse::SaveLightMap),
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
            Self::ImportAtSource => UiToBevy::ModelCommand(ModelCommand::ImportAtSource { path }),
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
            Self::Render => match &options.sequence {
                Some(sequence) => {
                    let request = pentimento_ipc::SequenceRequest {
                        expected_generation: generation.into(),
                        object: sequence.object.clone(),
                        clip: sequence.clip.clone(),
                        additional: crate::timeline::targets(&sequence.additional),
                        camera: sequence.camera,
                        range: sequence.range,
                        path,
                        profile: pentimento_ipc::RenderProfile {
                            renderer: pentimento_ipc::Renderer::PathTracer,
                            width: options.size[0],
                            height: options.size[1],
                            transparent: options.transparent,
                            samples: sequence.samples,
                            bounces: sequence.bounces,
                            seed: sequence.seed,
                            denoise: sequence.denoise,
                        },
                    };
                    match options.queue {
                        Some(true) => {
                            UiToBevy::RenderQueue(RenderQueueCommand::AddAnimation(request))
                        }
                        _ => UiToBevy::RenderSequence(request),
                    }
                }
                None => {
                    let request = PictureRequest {
                        path,
                        width: options.size[0],
                        height: options.size[1],
                        transparent: options.transparent,
                        replace,
                    };
                    match options.queue {
                        Some(true) => {
                            UiToBevy::RenderQueue(RenderQueueCommand::AddPicture(request))
                        }
                        _ => UiToBevy::LookCommand(LookCommand::SavePicture(request)),
                    }
                }
            },
            Self::Bake => {
                let bake = options.bake;
                UiToBevy::RenderQueue(RenderQueueCommand::AddBake(BakeRequest {
                    path,
                    size: bake.size,
                    samples: bake.samples,
                    padding: bake.padding,
                    coordinates: bake.coordinates,
                    directional: bake.directional,
                    openness: bake.openness,
                    // The chooser only asked about this name, not about those of
                    // several objects.
                    replace: options.replace,
                }))
            }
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
    fn pictures_and_animations_go_to_the_queue_if_asked() {
        let options = FileOptions {
            queue: Some(true),
            ..FileOptions::default()
        };
        let send = |operation: FileOperation| operation.command("/tmp/a", "7", &options, true);
        assert!(matches!(
            send(FileOperation::Render),
            UiToBevy::RenderQueue(RenderQueueCommand::AddPicture(request)) if request.replace
        ));
        // The chooser asked about one name, and there may be several files.
        assert!(matches!(
            send(FileOperation::Bake),
            UiToBevy::RenderQueue(RenderQueueCommand::AddBake(request))
                if !request.replace && request.validate().is_ok()
        ));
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
