//! An uncommitted timeline form. Commands contain a complete key, so typing
//! one component cannot publish a partial rotation or a half-entered clip.
use pentimento_ipc::{
    AnimationEdit, AnimationTarget, ClipPlayback, ClipSummary, Interpolation, TimelineAction,
    TimelineClip, TimelineState,
};

/// Additional actors chosen in the editor. A missing actor holds its pose.
pub type ClipChoices = std::collections::BTreeMap<String, ClipSummary>;

pub(crate) fn targets(choices: &ClipChoices) -> Vec<ClipPlayback> {
    choices
        .iter()
        .map(|(id, clip)| ClipPlayback {
            id: id.clone(),
            clip: clip.name.clone(),
        })
        .collect()
}

pub(crate) fn last_key(end: f32, choices: &ClipChoices) -> f32 {
    choices.values().map(|clip| clip.end).fold(end, f32::max)
}

#[derive(Default, Clone, Debug, PartialEq)]
pub struct TimelineEditor {
    object: String,
    displayed: Option<(Option<String>, f32, usize, usize)>,
    /// The last sampled values, separate from an uncommitted user edit.
    sampled: Vec<f32>,
    creating: bool,
    pub clip: String,
    pub additional: ClipChoices,
    pub seconds: f32,
    pub joint: usize,
    pub target: Option<AnimationTarget>,
    pub values: Vec<f32>,
    pub mode: Option<Interpolation>,
    pub center: [f32; 3],
    pub radius: f32,
    pub offset: [f32; 3],
    pub name: String,
}

pub const INTERPOLATIONS: [(Option<Interpolation>, &str); 4] = [
    (None, "Keep curve"),
    (Some(Interpolation::Linear), "Linear"),
    (Some(Interpolation::Step), "Step"),
    (Some(Interpolation::CubicSpline), "Cubic"),
];

pub fn channels(state: &TimelineState, bone: usize) -> Vec<(AnimationTarget, &'static str)> {
    use AnimationTarget::*;
    let mut choices = Vec::new();
    if bone < state.bones.len() {
        choices.extend([
            (Translation(bone), "Position (m)"),
            (Rotation(bone), "Rotation (XYZW)"),
            (Scale(bone), "Scale"),
        ]);
    }
    if !state.shapes.is_empty() {
        choices.push((Weights, "Shape weights"));
    }
    choices
}

impl TimelineEditor {
    pub fn sync(&mut self, state: &TimelineState) {
        if self.object != state.object {
            let size = state.extent.into_iter().fold(0., f32::max).max(0.001);
            *self = Self {
                object: state.object.clone(),
                clip: "Clip 1".into(),
                center: state.center,
                radius: size,
                offset: [0., size * 0.25, 0.],
                ..Default::default()
            };
        }
        let now = (
            state.clip.clone(),
            state.seconds,
            state.bones.len(),
            state.shapes.len(),
        );
        if self.displayed.as_ref() != Some(&now) {
            self.creating = false;
            if let Some(clip) = state
                .clip
                .as_ref()
                .or_else(|| state.clips.first().map(|c| &c.name))
            {
                self.clip.clone_from(clip);
            }
            self.seconds = state.seconds;
            if self.displayed.as_ref().is_some_and(|s| s.2 < now.2) {
                self.joint = now.2 - 1;
                self.target = Some(AnimationTarget::Translation(self.joint));
                self.name.clear();
            }
            if self.displayed.as_ref().is_some_and(|s| s.3 < now.3) {
                self.target = Some(AnimationTarget::Weights);
                self.name.clear();
            }
            self.displayed = Some(now);
            self.select(state, self.joint, self.target);
        } else if !self.still_sampled(state) {
            // Replacing a key and undoing it can both leave the playhead,
            // skeleton and channel count unchanged.
            self.select(state, self.joint, self.target);
        }
    }

    fn still_sampled(&self, state: &TimelineState) -> bool {
        use AnimationTarget::*;
        match self.target {
            None => self.sampled.is_empty(),
            Some(Translation(i)) => state
                .bones
                .get(i)
                .is_some_and(|b| self.sampled == b.translation),
            Some(Rotation(i)) => state
                .bones
                .get(i)
                .is_some_and(|b| self.sampled == b.rotation),
            Some(Scale(i)) => state.bones.get(i).is_some_and(|b| self.sampled == b.scale),
            Some(Weights) => self
                .sampled
                .iter()
                .copied()
                .eq(state.shapes.iter().map(|s| s.weight)),
        }
    }
    pub fn select(&mut self, state: &TimelineState, joint: usize, target: Option<AnimationTarget>) {
        use AnimationTarget::*;
        self.joint = joint.min(state.bones.len().saturating_sub(1));
        let choices = channels(state, self.joint);
        self.target = target
            .and_then(|t| {
                choices
                    .iter()
                    .find(|(c, _)| std::mem::discriminant(c) == std::mem::discriminant(&t))
            })
            .or_else(|| choices.first())
            .map(|c| c.0);
        self.values = match self.target {
            None => vec![],
            Some(Translation(i)) => state.bones[i].translation.to_vec(),
            Some(Rotation(i)) => state.bones[i].rotation.to_vec(),
            Some(Scale(i)) => state.bones[i].scale.to_vec(),
            Some(Weights) => state.shapes.iter().map(|s| s.weight).collect(),
        };
        self.sampled.clone_from(&self.values);
    }
    pub fn new_clip(&mut self, state: &TimelineState) {
        self.creating = true;
        let mut next = state.clips.len() + 1;
        self.clip = format!("Clip {next}");
        while state.clips.iter().any(|clip| clip.name == self.clip) {
            next += 1;
            self.clip = format!("Clip {next}");
        }
        self.seconds = 0.;
        self.mode = None;
    }
    pub fn choose_clip(&mut self, clip: &TimelineClip) -> TimelineAction {
        self.creating = false;
        self.clip.clone_from(&clip.name);
        self.seconds = 0.;
        self.seek(0.)
    }
    /// Typing the prefix of an existing clip must never turn a new take
    /// into an edit of that clip.
    pub fn name_conflict(&self, state: &TimelineState) -> bool {
        self.creating && state.clips.iter().any(|clip| clip.name == self.clip)
    }
    pub fn track<'a>(&self, clip: &'a TimelineClip) -> Option<&'a pentimento_ipc::TimelineTrack> {
        clip.tracks
            .iter()
            .find(|track| Some(track.target) == self.target)
    }
    pub fn channel_label<'a>(&self, state: &'a TimelineState, i: usize) -> &'a str {
        if self.target == Some(AnimationTarget::Weights) {
            state.shapes.get(i).map_or("Weight", |s| &s.name)
        } else {
            ["X", "Y", "Z", "W"][i]
        }
    }
    pub fn active<'a>(&self, state: &'a TimelineState) -> Option<&'a TimelineClip> {
        if self.creating {
            return None;
        }
        state.clips.iter().find(|c| c.name == self.clip)
    }
    pub fn seek(&self, seconds: f32) -> TimelineAction {
        let clip = self.clip.clone();
        if self.additional.is_empty() {
            TimelineAction::Seek { clip, seconds }
        } else {
            TimelineAction::SeekTogether {
                clip,
                seconds,
                additional: targets(&self.additional),
            }
        }
    }

    pub fn end(&self, clip: &TimelineClip) -> f32 {
        last_key(clip.keys.last().copied().unwrap_or(0.), &self.additional)
    }

    pub fn play(&self) -> TimelineAction {
        let clip = self.clip.clone();
        if self.additional.is_empty() {
            TimelineAction::Play { clip }
        } else {
            TimelineAction::PlayTogether {
                clip,
                additional: targets(&self.additional),
            }
        }
    }
    pub fn add_joint(&self, state: &TimelineState) -> AnimationEdit {
        let count = state.bones.len();
        AnimationEdit::Joint {
            name: if self.name.trim().is_empty() {
                format!("Joint {}", count + 1)
            } else {
                self.name.clone()
            },
            parent: (count > 0).then_some(self.joint),
            position: self.center,
            radius: self.radius,
        }
    }
    pub fn add_shape(&self, state: &TimelineState) -> AnimationEdit {
        AnimationEdit::Shape {
            name: if self.name.trim().is_empty() {
                format!("Shape {}", state.shapes.len() + 1)
            } else {
                self.name.clone()
            },
            center: self.center,
            radius: self.radius,
            offset: self.offset,
        }
    }
    pub fn key(&self) -> Option<AnimationEdit> {
        let target = self.target?;
        let mut values = self.values.clone();
        if matches!(target, AnimationTarget::Rotation(_)) {
            let norm = values.iter().map(|v| v * v).sum::<f32>().sqrt();
            if norm > 0. {
                values.iter_mut().for_each(|v| *v /= norm);
            }
        }
        Some(AnimationEdit::Key {
            clip: self.clip.clone(),
            seconds: self.seconds,
            target,
            values,
            interpolation: self.mode,
        })
    }
    pub fn delete_keys(&self) -> AnimationEdit {
        AnimationEdit::DeleteKey {
            clip: self.clip.clone(),
            seconds: self.seconds,
            target: None,
        }
    }
}
