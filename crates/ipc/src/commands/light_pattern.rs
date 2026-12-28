//! Patterns that spot and sun lights shine through.

use super::LightKind;
use serde::{Deserialize, Serialize};

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LightPatternKind {
    /// The net of light that waves throw onto the ground under water. It repeats
    /// without a seam and leaves as much light as there is without it.
    Caustics,
    /// The picture that was chosen for the light, which holds light back like a slide
    /// in a projector.
    Picture,
}

/// What a spot or directional light shines through.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LightPattern {
    pub kind: LightPatternKind,
    /// Extent of one repetition: metres for a directional light, and a share of the
    /// width of the cone for a spot light.
    pub size: f32,
    /// From an even light at zero to the whole pattern at one.
    pub strength: f32,
    /// How thin the lines of the net are, up to one. Pictures do not use it.
    pub sharpness: f32,
    /// Degrees about the direction of the light.
    pub turn: f32,
    /// How fast it moves. At one it moves as below calm water, at zero it stands still.
    pub drift: f32,
    /// Whether a picture is repeated. Otherwise there is no light beside it.
    pub repeat: bool,
}

impl LightPattern {
    /// What a light starts with.
    pub fn new(kind: LightPatternKind, light: LightKind) -> Self {
        Self {
            kind,
            size: match light {
                LightKind::Directional => 3.0,
                _ => 1.0,
            },
            strength: 1.0,
            sharpness: 0.6,
            turn: 0.0,
            drift: 0.0,
            repeat: false,
        }
    }
}
