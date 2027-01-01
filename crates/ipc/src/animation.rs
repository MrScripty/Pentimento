//! Animation commands use seconds, object-local metres and parent-relative XYZW rotations.
//! Indices refer to the ordered bones and shape keys in the current rig.
use serde::{Deserialize, Serialize};

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(
    rename_all = "snake_case",
    tag = "property",
    content = "bone",
    deny_unknown_fields
)]
pub enum AnimationTarget {
    Translation(usize),
    Rotation(usize),
    Scale(usize),
    Weights,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Interpolation {
    Step,
    #[default]
    Linear,
    CubicSpline,
}

/// A selection measured on the original, unposed mesh.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum WeightRegion {
    /// Hardness is the fraction of the radius receiving full strength.
    Sphere {
        center: [f32; 3],
        radius: f32,
        #[serde(default)]
        hardness: f32,
    },
    /// Each index in the bind vertex array may be selected once.
    Vertices { indices: Vec<u32> },
}

/// Sphere defined on the unposed mesh. Strength is a fraction of the
/// source joint's existing weight. Hardness is a fraction of the radius.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WeightBrush {
    pub source: usize,
    pub destination: usize,
    pub amount: f32,
    pub center: [f32; 3],
    pub radius: f32,
    #[serde(default)]
    pub hardness: f32,
}

impl WeightBrush {
    pub fn transfer(self) -> AnimationEdit {
        AnimationEdit::TransferWeights {
            source: self.source,
            destination: self.destination,
            amount: self.amount,
            region: WeightRegion::Sphere {
                center: self.center,
                radius: self.radius,
                hardness: self.hardness,
            },
        }
    }
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct WeightPreview {
    pub brush: WeightBrush,
    pub vertices: usize,
    pub affected: usize,
    /// Mean absolute weight transferred, over affected vertices only.
    pub mean_transfer: f32,
    pub max_transfer: f32,
}

/// Edits shared by the typed agent API and all hosts.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum AnimationEdit {
    /// The first joint binds the whole mesh. A child takes influence from
    /// its parent within a spherical falloff around the given bind position.
    Joint {
        name: String,
        parent: Option<usize>,
        position: [f32; 3],
        radius: f32,
    },
    /// Transfer a fraction of one joint's influence to another.
    TransferWeights {
        source: usize,
        destination: usize,
        amount: f32,
        region: WeightRegion,
    },
    /// Add a local soft displacement as an independent shape key.
    Shape {
        name: String,
        center: [f32; 3],
        radius: f32,
        offset: [f32; 3],
    },
    /// Create or replace one key. Keep the interpolation of an existing curve.
    Key {
        clip: String,
        seconds: f32,
        target: AnimationTarget,
        values: Vec<f32>,
        #[serde(default)]
        interpolation: Option<Interpolation>,
    },
    /// Change a whole curve. New cubic keys start with zero derivatives.
    SetInterpolation {
        clip: String,
        target: AnimationTarget,
        interpolation: Interpolation,
    },
    /// Replace both cubic derivatives at one exact key, in units per second.
    SetTangents {
        clip: String,
        seconds: f32,
        target: AnimationTarget,
        incoming: Vec<f32>,
        outgoing: Vec<f32>,
    },
    /// Recompute cubic derivatives with flat endpoints and no scalar overshoot.
    SmoothCurve {
        clip: String,
        target: AnimationTarget,
    },
    /// Remove matching keys, dropping empty tracks and clips.
    DeleteKey {
        clip: String,
        seconds: f32,
        target: Option<AnimationTarget>,
    },
    /// Move matching keys, preserving cubic tangents. Never replace another key.
    MoveKey {
        clip: String,
        seconds: f32,
        to_seconds: f32,
        target: Option<AnimationTarget>,
    },
    /// Copy matching keys to an unoccupied time on their own curves.
    CopyKey {
        clip: String,
        seconds: f32,
        to_seconds: f32,
        target: Option<AnimationTarget>,
    },
    /// Stretch all channels from zero to a new positive duration in seconds.
    RetimeClip {
        clip: String,
        duration: f32,
    },
    /// Create an independent take with the same curves and make it current.
    CopyClip {
        clip: String,
        name: String,
    },
    RenameClip {
        clip: String,
        name: String,
    },
    RemoveClip {
        clip: String,
    },
    /// Remove animation data, keeping the displayed shape.
    Freeze,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum TimelineAction {
    /// A session-only guide. Clear it when the weight controls close.
    PreviewWeights {
        brush: Option<WeightBrush>,
    },
    Seek {
        clip: String,
        seconds: f32,
    },
    /// Sample explicit clips together. A failure leaves all poses unchanged.
    SeekTogether {
        clip: String,
        seconds: f32,
        additional: Vec<ClipPlayback>,
    },
    Rest,
    Play {
        clip: String,
    },
    /// Advance the chosen actors on one clock through the last key.
    PlayTogether {
        clip: String,
        additional: Vec<ClipPlayback>,
    },
    Pause,
    Edit {
        edit: AnimationEdit,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TimelineBone {
    pub name: String,
    pub parent: Option<usize>,
    pub translation: [f32; 3],
    pub rotation: [f32; 4],
    pub scale: [f32; 3],
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TimelineShape {
    pub name: String,
    pub weight: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TimelineClip {
    pub name: String,
    /// The union of all channel times, sorted, in seconds.
    pub keys: Vec<f32>,
    /// Individual curves for key selection and non-destructive retiming.
    #[serde(default)]
    pub tracks: Vec<TimelineTrack>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TimelineTrack {
    pub target: AnimationTarget,
    pub interpolation: Interpolation,
    pub keys: Vec<f32>,
    /// Only populated at an exact key in the active clip.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tangents: Option<KeyTangents>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct KeyTangents {
    pub incoming: Vec<f32>,
    pub outgoing: Vec<f32>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TimelineState {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weight_preview: Option<WeightPreview>,
    pub object: String,
    pub unavailable: Option<String>,
    pub bones: Vec<TimelineBone>,
    pub shapes: Vec<TimelineShape>,
    pub clips: Vec<TimelineClip>,
    pub clip: Option<String>,
    pub seconds: f32,
    pub playing: bool,
    pub center: [f32; 3],
    pub extent: [f32; 3],
}

/// Numbered output begins at one. Frame n samples start_seconds + (n - 1) / fps.
/// A clip holds its end pose when a sample falls past the last key.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FrameRange {
    #[serde(default)]
    pub start_seconds: f64,
    pub fps: f64,
    pub frames: u32,
}

impl FrameRange {
    pub fn validate(&self) -> Result<(), String> {
        if !self.start_seconds.is_finite() || self.start_seconds < 0. {
            return Err("Choose a finite start time of zero seconds or later".into());
        }
        if self.frames == 0 || !self.fps.is_finite() || self.fps <= 0. {
            return Err("Choose a positive number of frames and a positive frame rate".into());
        }
        if !self.time_at(self.frames - 1).is_finite() {
            return Err("The final sample is outside the animation time range".into());
        }
        Ok(())
    }

    /// Sample by zero-based index to avoid accumulating rounding errors.
    pub fn time_at(&self, index: u32) -> f32 {
        (self.start_seconds + f64::from(index) / self.fps) as f32
    }
}

/// A clip and its owner on the shared clock. Use the IDs supplied by the
/// host's object list, or by inspect in a headless session.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClipPlayback {
    pub id: String,
    pub clip: String,
}

/// Summaries for choosing synchronized animation, without key or mesh data.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ClipSummary {
    pub name: String,
    pub end: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AnimatedObject {
    pub id: String,
    pub name: String,
    pub current: Option<String>,
    pub clips: Vec<ClipSummary>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SequenceClips {
    pub generation: String,
    pub object: String,
    pub others: Vec<AnimatedObject>,
}

/// What the camera does during a sequence. It begins where it is.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum CameraMove {
    /// Go around its target. A whole turn ends one frame before it would repeat the first.
    Turn { degrees: f32 },
    /// Go to a camera of the project, slowly at both ends.
    To { camera: u32 },
}

/// Native timeline export. Consent to replace a numbered file always comes
/// from a separate decision covering the actual destinations.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SequenceRequest {
    pub expected_generation: String,
    /// Empty if only the camera moves, as is the clip.
    pub object: String,
    pub clip: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub camera: Option<CameraMove>,
    /// Visible objects to play alongside the selected clip.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub additional: Vec<ClipPlayback>,
    pub range: FrameRange,
    pub path: String,
    pub profile: crate::RenderProfile,
}
