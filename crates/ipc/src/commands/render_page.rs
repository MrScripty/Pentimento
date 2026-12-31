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

/// A part of the picture that is looked at instead of all of it.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TracePass {
    /// Colors of surfaces without light.
    Albedo,
    Normal,
    Depth,
    /// Light that comes to the first surface without a detour.
    Direct,
    Indirect,
    /// How much noise is left.
    Noise,
}

/// What the Light Mixer does to the light of one source or group.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LightGain {
    pub enabled: bool,
    /// Times as bright.
    pub strength: f32,
    /// sRGB, beside the color that the light has.
    pub tint: [f32; 3],
    /// Kelvin of a further tint.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub temperature: Option<f32>,
}

impl Default for LightGain {
    fn default() -> Self {
        Self {
            enabled: true,
            strength: 1.0,
            tint: [1.0; 3],
            temperature: None,
        }
    }
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LightBalance {
    pub light: u32,
    pub gain: LightGain,
}

/// A balance of lights that is seen without tracing again. Whatever is not named stays.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LightMix {
    pub lights: Vec<LightBalance>,
    pub groups: std::collections::BTreeMap<String, LightGain>,
    /// Times as bright, with the sun of the sky.
    pub surroundings: f32,
    /// The light of materials that glow. Only the mixed picture has it.
    pub glow: f32,
    /// Brighter by this many stops.
    pub exposure: f32,
}

impl Default for LightMix {
    fn default() -> Self {
        Self {
            lights: Default::default(),
            groups: Default::default(),
            surroundings: 1.0,
            glow: 1.0,
            exposure: 0.0,
        }
    }
}

impl LightMix {
    /// The most that a light becomes brighter.
    pub const STRONGEST: f32 = 100.0;

    pub fn of_light(&self, id: u32) -> LightGain {
        let own = self.lights.iter().find(|l| l.light == id);
        own.map(|l| l.gain).unwrap_or_default()
    }

    pub fn of_group(&self, name: &str) -> LightGain {
        self.groups.get(name).copied().unwrap_or_default()
    }

    /// Set the gain of a light. One that changes nothing is not kept.
    pub fn set_light(&mut self, light: u32, gain: LightGain) {
        self.lights.retain(|l| l.light != light);
        if gain != LightGain::default() {
            self.lights.push(LightBalance { light, gain });
        }
    }

    pub fn set_group(&mut self, name: &str, gain: LightGain) {
        self.groups.remove(name);
        if gain != LightGain::default() {
            self.groups.insert(name.to_owned(), gain);
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        let strong = |v: f32| (0.0..=Self::STRONGEST).contains(&v);
        let gain = |g: &LightGain| {
            strong(g.strength)
                && g.tint.iter().all(|v| (0.0..=1.0).contains(v))
                && g.temperature
                    .is_none_or(|k| (1000.0..=20_000.0).contains(&k))
        };
        let mut ids: Vec<u32> = self.lights.iter().map(|l| l.light).collect();
        ids.sort_unstable();
        let valid = ids.windows(2).all(|pair| pair[0] != pair[1])
            && self.lights.iter().all(|l| gain(&l.gain))
            && self.groups.values().all(gain)
            && strong(self.surroundings)
            && strong(self.glow)
            && (-10.0..=10.0).contains(&self.exposure);
        valid
            .then_some(())
            .ok_or("This balance of lights is not possible.".into())
    }
}

/// A light as it was when the mixer captured the view.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MixedLight {
    pub id: u32,
    pub name: String,
    pub group: Option<String>,
}

/// The Light Mixer while it is open.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct MixerState {
    /// The share of the capture that is done.
    pub captured: f32,
    /// Lights can be mixed. The picture is rough until the capture is done.
    pub ready: bool,
    pub lights: Vec<MixedLight>,
    pub mix: LightMix,
    /// The scene changed since, so that the picture is an earlier one.
    pub outdated: bool,
    /// The camera looks elsewhere. The picture comes back when it returns.
    pub moved: bool,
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
    /// The part of the picture that is shown. None shows all of it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pass: Option<TracePass>,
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
            pass: None,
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
    pub mixer: Option<MixerState>,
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
    /// Open the Light Mixer: trace the view once more with the light of each source
    /// apart. An open mixer takes the view anew and keeps its balance.
    CaptureLights {
        samples: u32,
    },
    SetMix(LightMix),
    /// Give the lights the balance of the mixer, and close it.
    ApplyMix,
    CloseMixer,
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
