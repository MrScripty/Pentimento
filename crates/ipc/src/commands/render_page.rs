//! The Render page: a path traced view of the scene that refines while nothing changes.

use serde::{Deserialize, Serialize};

/// Where paths are traced.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum TraceDevice {
    #[default]
    Cpu,
    /// The graphics card finds what paths meet. It is never replaced by the processor
    /// without telling.
    Gpu,
}

/// What a click or drag in the scene does on the Render page.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum RenderTool {
    /// Select and move objects and lights.
    #[default]
    Select,
    /// Drag the part of the view that is traced.
    Region,
    /// Click what the camera focuses on.
    Focus,
    /// Drag over the scene to turn the selected light towards the pointer.
    Aim,
    /// Drag over the scene to place the selected light so that its highlight is there.
    Highlight,
}

/// Shows some lights alone. Only the traced view follows it, never a saved picture.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Solo {
    pub lights: Vec<u32>,
    /// Whether the light of the surroundings stays.
    pub surroundings: bool,
}

/// A picture of the traced view that was kept, with the lights and look it was made with.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotInfo {
    pub id: u32,
    pub name: String,
    pub size: [u32; 2],
    pub samples: u32,
}

/// Shows a snapshot at the left of the divider and the traced view at its right.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Comparison {
    pub snapshot: u32,
    /// As a share of the width of the window.
    pub divider: f32,
}

/// How the view of the Render page is traced. It belongs to the open editor, not to
/// the project. Bounces, seed and noise reduction are those of the project's pictures.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TracedView {
    /// Whether the page shows traced light or the view that objects are modeled in.
    pub traced: bool,
    pub paused: bool,
    pub device: TraceDevice,
    /// Paths per pixel after which the picture rests.
    pub samples: u32,
    /// Pixels of the window along one side of a traced pixel.
    pub coarseness: u32,
    /// Left, top, right and bottom of the part to trace, as shares of the window.
    pub region: Option<[f32; 4]>,
}

impl Default for TracedView {
    fn default() -> Self {
        Self {
            traced: true,
            paused: false,
            device: TraceDevice::Cpu,
            samples: 256,
            coarseness: 1,
            region: None,
        }
    }
}

impl TracedView {
    pub const MOST_SAMPLES: u32 = 65_536;
    pub const COARSEST: u32 = 8;

    pub fn validate(&self) -> Result<(), String> {
        if !(1..=Self::MOST_SAMPLES).contains(&self.samples)
            || !(1..=Self::COARSEST).contains(&self.coarseness)
        {
            return Err("The view takes 1 to 65536 samples and 1 to 8 pixels per sample.".into());
        }
        if let Some([left, top, right, bottom]) = self.region
            && !(0.0 <= left
                && left < right
                && right <= 1.0
                && 0.0 <= top
                && top < bottom
                && bottom <= 1.0)
        {
            return Err("The region lies outside of the window.".into());
        }
        Ok(())
    }
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum TracePhase {
    /// Nothing is traced: another page or the modeling view is shown.
    #[default]
    Idle,
    /// The scene is being taken over.
    Preparing,
    Tracing,
    Paused,
    /// All samples are there.
    Done,
    /// The scene cannot be traced. The message says why.
    Failed,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct TraceProgress {
    pub phase: TracePhase,
    /// Complete samples of every pixel.
    pub samples: u32,
    /// Time spent on this picture.
    pub seconds: f32,
    /// Width and height of what is traced.
    pub size: [u32; 2],
    /// Name of the device in use.
    pub device: String,
    pub message: Option<String>,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct RenderPageState {
    pub view: TracedView,
    pub tool: RenderTool,
    pub progress: TraceProgress,
    /// The region while it is dragged.
    pub dragged: Option<[f32; 4]>,
    /// Devices that this build can trace with.
    pub devices: Vec<TraceDevice>,
    pub solo: Option<Solo>,
    pub snapshots: Vec<SnapshotInfo>,
    pub comparison: Option<Comparison>,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum RenderPageCommand {
    /// Ask for a `RenderPageChanged`.
    GetState,
    SetView(TracedView),
    SetTool(RenderTool),
    /// Begin the picture anew.
    Restart,
    SetSolo(Option<Solo>),
    /// Keep the traced view as it is, with the lights and look that made it.
    TakeSnapshot,
    RenameSnapshot {
        id: u32,
        name: String,
    },
    RemoveSnapshot {
        id: u32,
    },
    /// Bring back the lights and look of a snapshot. Objects and the camera stay.
    RestoreSnapshot {
        id: u32,
    },
    Compare(Option<Comparison>),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn views_outside_the_window_or_without_samples_are_refused() {
        TracedView::default().validate().unwrap();
        let view = |change: fn(&mut TracedView)| {
            let mut view = TracedView::default();
            change(&mut view);
            view.validate()
        };
        view(|v| v.region = Some([0.0, 0.25, 0.5, 1.0])).unwrap();
        assert!(view(|v| v.samples = 0).is_err());
        assert!(view(|v| v.coarseness = 9).is_err());
        assert!(view(|v| v.region = Some([0.5, 0.0, 0.5, 1.0])).is_err());
        assert!(view(|v| v.region = Some([f32::NAN, 0.0, 0.5, 1.0])).is_err());
        assert!(view(|v| v.region = Some([0.0, 0.0, 1.5, 1.0])).is_err());
    }
}
