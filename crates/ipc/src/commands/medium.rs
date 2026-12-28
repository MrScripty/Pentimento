//! The water or air that lies between the camera and the objects.

use serde::{Deserialize, Serialize};

/// What the settings started from.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MediumKind {
    ClearWater,
    MurkyWater,
    Mist,
    Dust,
}

/// Water or air that takes light away with distance and scatters other light in.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Medium {
    pub kind: MediumKind,
    /// Colour that light keeps longest, as sRGB, which sets the loss of red, green and
    /// blue. Water keeps blue and loses red first.
    pub tint: [f32; 3],
    /// Metres after which almost nothing is left of what an object looks like.
    pub visibility: f32,
    /// Metres from the camera at which it begins.
    pub start: f32,
    /// How much light is scattered in. At one, far places look like the surroundings.
    pub scattering: f32,
    /// Colour of the light scattered in, as sRGB, instead of that of the surroundings.
    pub color: Option<[f32; 3]>,
    /// How much brighter it is toward directional lights, up to one.
    pub glow: f32,
    /// How clearly shadows and patterns of lights are seen in it, up to one.
    pub shafts: f32,
    /// Amount of fine particles, up to one.
    pub specks: f32,
    /// Millimetres across a particle.
    pub speck_size: f32,
    /// How fast particles drift. At zero they hang still.
    pub drift: f32,
}

impl Medium {
    pub fn new(kind: MediumKind) -> Self {
        // Turquoise and thin. Green is lost half as fast as red, and blue a little slower.
        let water = Self {
            kind,
            tint: [0.279, 0.846, 1.0],
            visibility: 45.0,
            start: 2.0,
            scattering: 1.0,
            color: Some([0.123, 0.473, 0.58]),
            glow: 0.5,
            shafts: 0.5,
            specks: 0.25,
            speck_size: 3.0,
            drift: 0.3,
        };
        match kind {
            MediumKind::ClearWater => water,
            MediumKind::MurkyWater => Self {
                tint: [0.55, 0.8, 0.55],
                color: None,
                visibility: 8.0,
                start: 0.0,
                glow: 0.3,
                shafts: 0.6,
                specks: 0.6,
                speck_size: 4.0,
                ..water
            },
            MediumKind::Mist => Self {
                tint: [1.0; 3],
                color: None,
                visibility: 40.0,
                start: 0.0,
                glow: 0.4,
                specks: 0.0,
                ..water
            },
            MediumKind::Dust => Self {
                tint: [1.0, 0.93, 0.82],
                color: None,
                visibility: 60.0,
                start: 0.0,
                glow: 0.6,
                shafts: 0.8,
                specks: 0.5,
                speck_size: 1.5,
                ..water
            },
        }
    }
}
