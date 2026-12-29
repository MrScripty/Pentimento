//! How the height painted on an object is shown, and turning it into real geometry.

use serde::{Deserialize, Serialize};

/// What becomes of the height painted on an object.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
pub enum PaintedHeightView {
    /// Not at all.
    Hidden,
    /// As light and shade on the surface, which keeps its shape.
    #[default]
    Relief,
    /// The shown surface moves out by the height. Its outline, its shadows and saved
    /// pictures follow, while the geometry of the object stays as it is.
    Displaced,
}

/// Belongs to one object, is saved with it, and can be undone in object mode.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct PaintedHeightSettings {
    pub view: PaintedHeightView,
    /// Shown height for each unit of the painted one. 1 is the true height, and below
    /// zero hills become hollows.
    pub amount: f32,
    /// Show a displaced object with more triangles than it has, where it is too coarse
    /// for the details of its height.
    pub finer: bool,
}

impl PaintedHeightSettings {
    /// Greatest `amount` in both directions.
    pub const MOST: f32 = 10.0;

    pub fn is_valid(&self) -> bool {
        self.amount.is_finite() && self.amount.abs() <= Self::MOST
    }
}

impl Default for PaintedHeightSettings {
    fn default() -> Self {
        Self {
            view: PaintedHeightView::default(),
            amount: 1.0,
            finer: true,
        }
    }
}

/// These work on the object that is being sculpted or painted, and otherwise on the
/// only selected one.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub enum PaintedHeightCommand {
    /// Ask for a `PaintedHeightChanged`.
    GetState,
    Set(PaintedHeightSettings),
    /// Turn the height, times the amount that is set, into geometry. One undo step of
    /// the current mode, for geometry and paint together.
    Bake {
        /// Times that every triangle is split in four before, so that the geometry can
        /// hold finer details: a place in [`PaintedHeightInfo::faces`].
        splits: u32,
        /// Keep the height on its layers and hide it, or it would show twice. Otherwise
        /// it is cleared from every visible layer, and live materials there stop giving
        /// height. Colour, roughness and masks stay in both cases.
        keep_height: bool,
    },
}

/// The painted height of the object that [`PaintedHeightCommand`] works on.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct PaintedHeightInfo {
    pub object: String,
    pub settings: PaintedHeightSettings,
    /// Whether any layer has height, also one that is hidden.
    pub painted: bool,
    /// Triangles the object has after splitting them no, one, two or more times.
    pub faces: Vec<usize>,
    /// The place in `faces` that resolves the details of the texture.
    pub detailed: u32,
    /// Triangles it is displayed with while displaced.
    pub shown_faces: Option<usize>,
    /// What is being worked out, if anything.
    pub busy: Option<String>,
}
