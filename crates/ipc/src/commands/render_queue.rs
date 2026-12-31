//! Pictures, animations and light maps that are made one after another.
use super::PictureRequest;
use crate::SequenceRequest;
use serde::{Deserialize, Serialize};

/// Light on the selected objects as textures for games: one .exr file for each object,
/// or one for all of them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BakeRequest {
    pub path: String,
    /// Pixels along each side.
    pub size: u32,
    pub samples: u32,
    /// Pixels beyond the edge of each part, so that no seams show.
    pub padding: u32,
    pub coordinates: BakeCoordinates,
    /// Keep how light changes with direction, for normal maps.
    pub directional: bool,
    /// Also measure how open the surroundings are, up to so many metres.
    pub openness: Option<f32>,
    pub replace: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum BakeCoordinates {
    /// The texture coordinates of each object. Each gets its own file.
    #[default]
    Own,
    /// New coordinates without overlaps for all objects in one file. They are saved
    /// beside it as .json.
    Shared,
}

impl BakeRequest {
    pub const SIZES: [u32; 5] = [256, 512, 1024, 2048, 4096];

    pub fn validate(&self) -> Result<(), String> {
        let valid = (16..=4096).contains(&self.size)
            && (1..=65_536).contains(&self.samples)
            && self.padding <= 64
            && 2 * self.padding < self.size
            && self
                .openness
                .is_none_or(|reach| reach.is_finite() && reach > 0.0);
        valid
            .then_some(())
            .ok_or("These light map settings are not possible.".into())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum RenderQueueCommand {
    /// Ask for a `RenderQueueChanged`.
    GetState,
    /// Path trace the present view. The scene is taken as it is now. The answer is a
    /// `ProjectOperationFinished` for `Render`.
    AddPicture(PictureRequest),
    /// Also answered for `Render`.
    AddAnimation(SequenceRequest),
    /// Bake light onto the selected objects. Answered for `BakeLight`.
    AddBake(BakeRequest),
    Pause(bool),
    /// Give a job up, or take a finished one off the list.
    Remove {
        id: u32,
    },
    /// Take all finished jobs off the list.
    Clear,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum QueuedKind {
    Picture,
    Animation,
    LightMap,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum QueuedPhase {
    Waiting,
    Running {
        /// From 0 to 1.
        share: f32,
        seconds: f32,
        /// Seconds that are probably left.
        left: Option<f32>,
    },
    Done,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QueuedJob {
    pub id: u32,
    pub kind: QueuedKind,
    /// The name of the file.
    pub name: String,
    pub phase: QueuedPhase,
    /// What was saved, or why it failed.
    pub message: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct RenderQueueState {
    pub paused: bool,
    pub jobs: Vec<QueuedJob>,
}
