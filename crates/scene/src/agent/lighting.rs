//! Coordinates and light settings shared by inspection and editable scenes.
pub use pentimento_ipc::{
    AmbientOcclusionSettings, BounceSettings, LightKind, LightPattern, LightPatternKind,
    LightSettings, LightingSettings, Medium, MediumKind, RenderProfile, Renderer, Surroundings,
    SurroundingsKind, ToneMapping, ViewSettings,
};
use serde::{Deserialize, Serialize};

/// A local -Z axis points into the scene. Positions and area sizes are metres.
/// A directional light uses lux, all other kinds use lumens.
#[derive(schemars::JsonSchema, Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlacedLight {
    pub name: String,
    pub position: [f32; 3],
    #[serde(default = "identity")]
    pub rotation_xyzw: [f32; 4],
    pub settings: LightSettings,
}

fn identity() -> [f32; 4] {
    [0., 0., 0., 1.]
}

impl PlacedLight {
    pub fn new(kind: LightKind, name: impl Into<String>, position: [f32; 3]) -> Self {
        Self {
            name: name.into(),
            position,
            rotation_xyzw: identity(),
            settings: LightSettings::new(kind),
        }
    }
}

/// The file name identifies the embedded slide. Its original path is not required.
#[derive(schemars::JsonSchema, Debug, Clone, Serialize)]
pub struct Light {
    pub id: u32,
    pub light: PlacedLight,
    pub picture: Option<String>,
}

#[derive(schemars::JsonSchema, Debug, Clone, Default, Serialize)]
pub struct Lighting {
    pub sources: Vec<Light>,
    pub surroundings: Surroundings,
    pub panorama: Option<String>,
    pub medium: Option<Medium>,
    pub view: ViewSettings,
}
