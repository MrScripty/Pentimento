//! Trying settings for a rebuild of the sculpted object before the object is changed.
use super::SculptFlowSettings;
use serde::{Deserialize, Serialize};

/// A rebuild that can be tried.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub enum SculptRebuild {
    /// Four-sided faces along the shape and the guides.
    Flow { settings: SculptFlowSettings },
    /// Fewer faces from those that are there, with the numbers of
    /// [`super::SculptOperation::Decimate`].
    Reduce {
        ratio: f32,
        quads: bool,
        #[serde(default)]
        deviation: Option<f32>,
    },
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub enum SculptPreviewCommand {
    /// Show what a rebuild makes of the object, or what it makes with other settings. It
    /// always starts from the object as it was before.
    Show { rebuild: SculptRebuild },
    /// Make what is shown the object, as one undo step.
    Apply,
    /// Show the object again, which did not change.
    Cancel,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
pub enum SculptPreviewStage {
    /// The object is being prepared. This is done once.
    #[default]
    Preparing,
    /// A rough result, or none yet, is shown while a better one is worked out.
    Refining,
    /// What is shown is what [`SculptPreviewCommand::Apply`] makes.
    Ready,
    /// It becomes the object as soon as it is ready.
    Applying,
}

/// A rebuild that is being tried.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct SculptPreviewInfo {
    /// Of the faces that are there, or new ones along the shape.
    pub reduces: bool,
    pub stage: SculptPreviewStage,
    /// What the shown result reached, or why there is none.
    pub text: Option<String>,
    /// It replaces the last rebuild and starts from the object before that.
    pub again: bool,
}
