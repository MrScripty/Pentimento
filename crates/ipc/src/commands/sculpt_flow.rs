//! Rebuilding a sculpted object from four-sided faces whose edges follow its shape and
//! the guides drawn on it.
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct SculptFlowSettings {
    /// Wanted number of four-sided faces.
    pub faces: u32,
    /// Largest distance from the original, as a share of the longest side of the object.
    /// If given, it decides how many faces are made and `faces` does not count.
    #[serde(default)]
    pub deviation: Option<f32>,
    /// How much the edges turn into the directions in which the surface bends, from
    /// 0 to 1.
    pub curvature: f32,
    /// How much smaller faces get where the surface bends, from 0 to 1.
    #[serde(default)]
    pub adapt: f32,
    /// How many times as long as the smallest edges those on flat areas may be when
    /// `adapt` is 1.
    #[serde(default = "largest")]
    pub largest: f32,
    /// Keep edges at which the surface turns sharply.
    pub sharp_edges: bool,
    /// Smaller faces along sharp edges.
    #[serde(default)]
    pub finer_at_edges: bool,
    /// Smaller faces where the object is masked.
    #[serde(default)]
    pub finer_in_mask: bool,
    /// How far around a guide the edges turn along with it, in faces.
    pub reach: f32,
}

fn largest() -> f32 {
    8.0
}

impl Default for SculptFlowSettings {
    fn default() -> Self {
        Self {
            faces: 10_000,
            deviation: None,
            curvature: 0.5,
            adapt: 0.5,
            largest: largest(),
            sharp_edges: true,
            finer_at_edges: false,
            finer_in_mask: false,
            reach: 6.0,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub enum SculptFlowCommand {
    /// Strokes draw guides instead of sculpting; with Ctrl they remove them. Undo and
    /// redo apply to the guides meanwhile.
    SetDrawing {
        enabled: bool,
    },
    /// Remove the guide drawn last, with its mirror images.
    RemoveLast,
    ClearGuides,
    /// Rebuild the object. One undo step.
    Remesh {
        settings: SculptFlowSettings,
    },
}

/// The guides on the sculpted object.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct SculptGuideInfo {
    /// A guide and its mirror images count as one.
    pub count: usize,
    pub drawing: bool,
}
