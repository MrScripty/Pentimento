//! Lights, surroundings, the look of the camera and materials of objects.

use super::{LightPattern, Medium, MediumKind};
use crate::types::{AmbientOcclusionSettings, LightingSettings};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LightKind {
    Point,
    Spot,
    Directional,
    /// A rectangle.
    Area,
}

/// A light that the user placed. Its place and direction belong to the scene.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LightSettings {
    pub kind: LightKind,
    pub enabled: bool,
    /// Colour as sRGB.
    pub color: [f32; 3],
    /// Kelvin of a glowing body whose colour the light takes, beside its own.
    pub temperature: Option<f32>,
    /// Lumens, or lux for a directional light.
    pub intensity: f32,
    /// Metres from the middle of a point or spot light to its edge.
    pub radius: f32,
    /// Degrees across the cone of a spot light.
    pub cone: f32,
    /// Part of the cone over which it fades out.
    pub blend: f32,
    /// Metres along the sides of an area light.
    pub size: [f32; 2],
    pub shadows: bool,
    /// What a spot or directional light shines through.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pattern: Option<LightPattern>,
}

impl LightSettings {
    pub fn new(kind: LightKind) -> Self {
        Self {
            kind,
            enabled: true,
            color: [1.0; 3],
            temperature: None,
            intensity: match kind {
                LightKind::Directional => 30_000.0,
                _ => 2_000_000.0,
            },
            radius: 0.1,
            cone: 50.0,
            blend: 0.2,
            size: [1.0, 1.0],
            shadows: true,
            pattern: None,
        }
    }
}

/// What lights the scene from all around.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SurroundingsKind {
    /// The sun and the air.
    Sky,
    /// A panorama from a file.
    Image,
    /// Three soft lamps: a bright one, a weak one and one from behind.
    ThreePoint,
    /// One large lamp above.
    SoftBox,
    /// Two strips behind the object.
    Rim,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Surroundings {
    pub kind: SurroundingsKind,
    /// Degrees about the vertical axis. The sun has a direction of its own.
    pub rotation: f32,
    pub brightness: f32,
    /// How much the background is blurred, up to one. Light and reflections stay sharp.
    pub blur: f32,
    /// Whether the surroundings are seen behind the objects.
    pub background: bool,
    /// Colour behind the objects otherwise, as sRGB.
    pub background_color: [f32; 3],
}

impl Default for Surroundings {
    fn default() -> Self {
        Self {
            kind: SurroundingsKind::Sky,
            rotation: 0.0,
            brightness: 1.0,
            blur: 0.0,
            background: true,
            background_color: [0.2; 3],
        }
    }
}

/// How bright light is brought to the range of a screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ToneMapping {
    #[default]
    Aces,
    AgX,
    /// Keeps colours of materials as they are up to bright highlights.
    Neutral,
    Filmic,
    Reinhard,
    /// Cuts off what is too bright.
    None,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ViewSettings {
    /// Exposure value at ISO 100. A higher one makes a darker picture.
    pub exposure: f32,
    pub tone: ToneMapping,
    /// Degrees from the lower to the upper edge.
    pub field_of_view: f32,
    /// Glow around bright places, up to one.
    pub bloom: f32,
    pub depth_of_field: bool,
    /// Metres to what is sharp, or none for what the camera turns around.
    pub focus: Option<f32>,
    /// F-number. A lower one blurs more.
    pub aperture: f32,
}

impl Default for ViewSettings {
    fn default() -> Self {
        Self {
            exposure: 13.0,
            tone: ToneMapping::Aces,
            field_of_view: 45.0,
            bloom: 0.0,
            depth_of_field: false,
            focus: None,
            aperture: 1.4,
        }
    }
}

/// An object's own material. Paint covers it without changing it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ObjectMaterial {
    /// Multiplies the texture, as sRGB.
    pub color: [f32; 3],
    pub opacity: f32,
    pub metallic: f32,
    pub roughness: f32,
    /// Strength of reflections on what is not metal.
    pub reflectance: f32,
    /// Colour of light given off, as sRGB.
    pub emissive: [f32; 3],
    pub emissive_strength: f32,
    pub clearcoat: f32,
    pub clearcoat_roughness: f32,
    pub double_sided: bool,
}

/// Turns the view or the lights slowly around the object.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Turntable {
    /// Turn the lights and surroundings instead of the camera.
    pub lights: bool,
    /// For one whole turn.
    pub seconds: f32,
}

/// A picture of the present view. A path that ends in .exr gets linear light in half
/// floats, before the tone curve, and one in .png what is seen. It ends with a `ProjectOperationFinished` for
/// `Render`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PictureRequest {
    pub path: String,
    pub width: u32,
    pub height: u32,
    /// Leave out the background and the ground.
    pub transparent: bool,
    /// Whether the user agreed to replace an existing file.
    pub replace: bool,
}

/// What happens to the selected objects and lights, and to everything done in object
/// mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SceneObjectCommand {
    Delete,
    Duplicate,
    Undo,
    Redo,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum LookCommand {
    /// Ask for a `LookStateChanged`.
    GetState,
    AddLight {
        kind: LightKind,
    },
    SetLight {
        id: u32,
        light: LightSettings,
    },
    RenameLight {
        id: u32,
        name: String,
    },
    /// Select one light alone.
    SelectLight {
        id: u32,
    },
    SetSurroundings(Surroundings),
    /// Use a panorama from a .hdr or .exr file. It ends with a
    /// `ProjectOperationFinished` for `Surroundings`.
    LoadSurroundings {
        path: String,
    },
    /// The grey plane below the objects.
    ShowGround {
        visible: bool,
    },
    SetView(ViewSettings),
    /// Take the distance of the next click in the scene as focus.
    PickFocus {
        active: bool,
    },
    /// Change the material of the selected object.
    SetMaterial(ObjectMaterial),
    SetTurntable(Option<Turntable>),
    SavePicture(PictureRequest),
    Object(SceneObjectCommand),
    /// Make the material of the selected object of nodes, as in
    /// [`super::LiveLayerCommand::SetGraph`], but the same everywhere on the object.
    /// Without a graph it keeps the values that it has. `edit` counts up with every
    /// change of the sender and comes back in [`SurfaceState`].
    SetSurface {
        graph: Option<Value>,
        edit: u32,
    },
    /// Whether an editor shows those nodes and wants pictures of them.
    ShowSurface {
        shown: bool,
    },
    /// Let a spot or directional light shine through a picture from a file. It ends
    /// with a `ProjectOperationFinished` for `LightPicture`.
    LoadLightPicture {
        id: u32,
        path: String,
    },
    /// Change the water or air before the camera, or take it away.
    SetMedium(Option<Medium>),
    /// Fill the scene with water or air, with the settings it starts from.
    StartMedium(MediumKind),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SceneLightInfo {
    pub id: u32,
    pub name: String,
    pub selected: bool,
    pub light: LightSettings,
    /// Name of the picture that was chosen for its pattern.
    pub picture: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SelectedMaterial {
    pub name: String,
    pub material: ObjectMaterial,
    /// The nodes that decide about colour, roughness, metalness and reflections, and
    /// about light below the surface.
    #[serde(default)]
    pub surface: Option<SurfaceState>,
}

/// The nodes of an object's own material.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SurfaceState {
    pub graph: Value,
    /// The last `edit` that this state includes.
    pub edit: u32,
}

/// Everything about lights and look, sent whenever some of it changed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LookState {
    pub lights: Vec<SceneLightInfo>,
    pub surroundings: Surroundings,
    /// Name of the panorama in the project.
    pub panorama: Option<String>,
    pub ground: bool,
    pub view: ViewSettings,
    pub sky: LightingSettings,
    pub ambient_occlusion: AmbientOcclusionSettings,
    /// Material of the selected object, if there is exactly one.
    pub material: Option<SelectedMaterial>,
    /// Number of selected objects and lights.
    pub selected: u32,
    pub can_undo: bool,
    pub can_redo: bool,
    pub picking_focus: bool,
    pub turntable: Option<Turntable>,
    /// A picture is being made.
    pub busy: bool,
    /// Whether this graphics card can show patterns of lights.
    pub light_patterns: bool,
    /// Water or air between the camera and the objects.
    pub medium: Option<Medium>,
}
