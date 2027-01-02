//! Lights, surroundings, the look of the camera and materials of objects.

use super::{LightPattern, Medium, MediumKind};
use crate::types::{AmbientOcclusionSettings, LightingSettings};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LightKind {
    Point,
    Spot,
    Directional,
    /// A rectangle.
    Area,
}

/// A light that the user placed. Its place and direction belong to the scene.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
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
    /// Name of the group that it is switched and mixed with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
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
            group: None,
        }
    }
}

/// What lights the scene from all around.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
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

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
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
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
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

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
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
    /// Seconds that the shutter stays open in traced pictures. What moves meanwhile is
    /// blurred. Zero stops all movement.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub shutter: f32,
}

fn is_zero(value: &f32) -> bool {
    *value == 0.0
}

impl ViewSettings {
    /// The longest that [`Self::shutter`] may be.
    pub const LONGEST_SHUTTER: f32 = 10.0;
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
            shutter: 0.0,
        }
    }
}

/// An object's own material. Paint covers it without changing it.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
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
    #[serde(default, skip_serializing_if = "Optics::is_ordinary")]
    pub optics: Optics,
}

/// What only some materials have: brushed metal, films of oil and glass with an index of
/// its own. The path tracer shows all of it.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Optics {
    /// How much longer highlights are in one direction than in the other, up to 1.
    pub stretch: f32,
    /// That direction in degrees, from the first texture coordinate. The horizontal
    /// without coordinates.
    pub stretch_angle: f32,
    /// Thickness of a clear film in nanometres. Zero for none.
    pub film: f32,
    /// Index of refraction of the film.
    pub film_ior: f32,
    /// Index of refraction of glass.
    pub ior: f32,
    /// How far glass spreads the colors: 20 divided by the Abbe number.
    pub dispersion: f32,
    /// Fills the object with smoke in place of its surface.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub smoke: Option<Smoke>,
    /// Lets hair grow on the surface.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hair: Option<Hair>,
}

/// Hair, fur or grass on the surface of an object, in the colors that are at its roots.
/// Shown in traced pictures.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Hair {
    /// How many there are, spread evenly.
    pub count: u32,
    /// As a share of the longest side of the object.
    pub length: f32,
    /// At the root, in millimetres.
    pub thickness: f32,
    /// How far it hangs down.
    pub droop: f32,
    pub curl: f32,
    /// How much of it comes together in tufts.
    pub clump: f32,
    /// How much lengths and directions differ.
    pub uneven: f32,
    pub roughness: f32,
    pub seed: u32,
}

impl Default for Hair {
    fn default() -> Self {
        Self {
            count: 20_000,
            length: 0.15,
            thickness: 2.0,
            droop: 0.3,
            curl: 0.0,
            clump: 0.3,
            uneven: 0.3,
            roughness: 0.3,
            seed: 1,
        }
    }
}

impl Hair {
    pub const MOST: u32 = 1_000_000;
    pub const LENGTHS: [f32; 2] = [0.001, 2.0];
    pub const THICKNESSES: [f32; 2] = [0.01, 100.0];

    fn is_valid(&self) -> bool {
        let within = |[low, high]: [f32; 2], v: &f32| (low..=high).contains(v);
        let shares = [
            self.droop,
            self.curl,
            self.clump,
            self.uneven,
            self.roughness,
        ];
        (1..=Self::MOST).contains(&self.count)
            && within(Self::LENGTHS, &self.length)
            && within(Self::THICKNESSES, &self.thickness)
            && shares.iter().all(|v| within([0.0, 1.0], v))
    }
}

/// Smoke, clouds and fog in the shape of an object. The color of the object is that of the
/// smoke, and its glow makes fire of it. Shown in traced pictures.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Smoke {
    /// How often light meets something within a metre where it is thickest.
    pub thickness: f32,
    /// Where light goes then: 1 is straight on, 0 anywhere and -1 back.
    pub forward: f32,
    /// How deep the valleys between billows are.
    pub uneven: f32,
    /// Of the largest billows, as a share of the longest side.
    pub size: f32,
    /// How gradually it begins, as a share of the way to its middle.
    pub softness: f32,
    /// Cells along the longest side.
    pub detail: u32,
    pub seed: u32,
}

impl Default for Smoke {
    fn default() -> Self {
        Self {
            thickness: 30.0,
            forward: 0.4,
            uneven: 0.6,
            size: 0.5,
            softness: 0.15,
            detail: 96,
            seed: 1,
        }
    }
}

impl Smoke {
    pub const MOST_THICKNESS: f32 = 1000.0;
    /// The sharpest directions that [`Self::forward`] takes either way.
    pub const MOST_FORWARD: f32 = 0.95;
    pub const SIZES: [f32; 2] = [0.02, 2.0];
    pub const DETAILS: [u32; 2] = [8, 256];

    fn is_valid(&self) -> bool {
        let share = |v| (0.0..=1.0).contains(v);
        (0.0..=Self::MOST_THICKNESS).contains(&self.thickness)
            && self.forward.abs() <= Self::MOST_FORWARD
            && share(&self.uneven)
            && share(&self.softness)
            && (Self::SIZES[0]..=Self::SIZES[1]).contains(&self.size)
            && (Self::DETAILS[0]..=Self::DETAILS[1]).contains(&self.detail)
    }
}

impl Default for Optics {
    fn default() -> Self {
        Self {
            stretch: 0.0,
            stretch_angle: 0.0,
            film: 0.0,
            film_ior: 1.33,
            ior: 1.5,
            dispersion: 0.0,
            smoke: None,
            hair: None,
        }
    }
}

impl Optics {
    /// In nanometres. Thicker films show no color.
    pub const THICKEST_FILM: f32 = 5000.0;
    pub const MOST_IOR: f32 = 3.0;
    /// Twice that of the densest flint glass.
    pub const MOST_DISPERSION: f32 = 2.0;

    pub fn is_ordinary(&self) -> bool {
        *self == Self::default()
    }

    pub fn is_valid(&self) -> bool {
        let index = |v| (1.0..=Self::MOST_IOR).contains(v);
        (0.0..=1.0).contains(&self.stretch)
            && self.stretch_angle.abs() <= 3600.0
            && (0.0..=Self::THICKEST_FILM).contains(&self.film)
            && index(&self.film_ior)
            && index(&self.ior)
            && (0.0..=Self::MOST_DISPERSION).contains(&self.dispersion)
            && self.smoke.is_none_or(|smoke| smoke.is_valid())
            && self.hair.is_none_or(|hair| hair.is_valid())
    }
}

/// Turns the view or the lights slowly around the object.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Turntable {
    /// Turn the lights and surroundings instead of the camera.
    pub lights: bool,
    /// For one whole turn.
    pub seconds: f32,
}

/// Quality of the live diffuse lighting grid. Resolution is the number
/// of samples on its longest side. Other sides follow the scene bounds.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct BounceSettings {
    pub enabled: bool,
    pub resolution: u32,
    pub rays: u32,
    pub strength: f32,
    pub seed: u32,
}

/// A single control is applied against the current document. A second
/// control may have changed since the host received its last snapshot.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BounceChange {
    Enabled(bool),
    Resolution(u32),
    Rays(u32),
    Strength(f32),
    Seed(u32),
}

impl BounceChange {
    pub fn apply(self, mut value: BounceSettings) -> BounceSettings {
        match self {
            Self::Enabled(on) => value.enabled = on,
            Self::Resolution(n) => value.resolution = n,
            Self::Rays(n) => value.rays = n,
            Self::Strength(s) => value.strength = s,
            Self::Seed(n) => value.seed = n,
        }
        value
    }
}

impl Default for BounceSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            resolution: 16,
            rays: 64,
            strength: 1.,
            seed: 1,
        }
    }
}

impl BounceSettings {
    pub fn validate(&self) -> Result<(), String> {
        if self.resolution < 2 || self.rays < 6 || !self.strength.is_finite() || self.strength < 0.
        {
            return Err("Use at least two light probes per side, six rays and a nonnegative bounce strength".into());
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum BounceStatus {
    #[default]
    Off,
    Baking,
    Ready,
    Unavailable,
    Failed,
}

/// The viewport uses the graphics card. The offline renderer integrates
/// camera paths on the CPU, including reflections and indirect light.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Renderer {
    #[default]
    Viewport,
    PathTracer,
}

/// Reusable output settings. Position, lens and exposure come from the camera.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RenderProfile {
    pub renderer: Renderer,
    pub width: u32,
    pub height: u32,
    pub transparent: bool,
    /// Independent paths per pixel.
    pub samples: u32,
    /// Maximum additional surface interactions after the camera ray.
    pub bounces: u32,
    pub seed: u32,
    /// Take out the noise that few paths leave.
    pub denoise: bool,
}

impl Default for RenderProfile {
    fn default() -> Self {
        Self {
            renderer: Renderer::Viewport,
            width: 1920,
            height: 1080,
            transparent: false,
            samples: 8,
            bounces: 3,
            seed: 1,
            denoise: true,
        }
    }
}

impl RenderProfile {
    pub fn validate(&self) -> Result<(), String> {
        if self.width == 0 || self.height == 0 || self.samples == 0 {
            return Err("Width, height and samples per pixel must be positive".into());
        }
        Ok(())
    }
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
    EditableCopy,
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
    /// Switch several lights at once, as the groups do.
    SwitchLights {
        ids: Vec<u32>,
        enabled: bool,
    },
    /// Put lights into a group, or take them out of theirs.
    GroupLights {
        ids: Vec<u32>,
        group: Option<String>,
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
    SetRender(RenderProfile),
    SetBounce(BounceSettings),
    AdjustBounce(BounceChange),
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
        /// Opaque handle from SelectedMaterial. Old senders may omit it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        owner: Option<String>,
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
    /// Keep the present view under a name of its own.
    SaveCamera,
    /// Look through a saved camera.
    UseCamera {
        id: u32,
    },
    /// Give a saved camera the present view.
    UpdateCamera {
        id: u32,
    },
    RenameCamera {
        id: u32,
        name: String,
    },
    RemoveCamera {
        id: u32,
    },
}

/// A view that the project keeps: where the camera is and what its lens does.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SavedCamera {
    pub id: u32,
    pub name: String,
    /// The point that the camera turns around.
    pub target: [f32; 3],
    /// Radians around and above that point.
    pub yaw: f32,
    pub pitch: f32,
    pub distance: f32,
    pub field_of_view: f32,
    pub depth_of_field: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub focus: Option<f32>,
    pub aperture: f32,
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
    /// Stable for this object's lifetime in this editor, including renames.
    /// This is a session handle, distinct from a project's durable object ID.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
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
    #[serde(default)]
    pub render: RenderProfile,
    #[serde(default)]
    pub bounce: BounceSettings,
    #[serde(default)]
    pub bounce_status: BounceStatus,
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
    #[serde(default)]
    pub cameras: Vec<SavedCamera>,
}
