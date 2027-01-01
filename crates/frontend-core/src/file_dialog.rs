//! A native project dialog owns one operation until its receipt arrives.
//! A delayed chooser response may only satisfy the purpose it was opened for.
use crate::{
    NativeUiState,
    files::{FileOperation, FileOptions},
};
use pentimento_ipc::{EditMode, ModelCommand, Renderer, UiToBevy};

const NO_CHOOSER: &str = "This desktop offers no file chooser. Type the path instead.";

#[derive(Debug, Clone, PartialEq)]
pub struct FileDialog {
    pub operation: FileOperation,
    /// The project that the user is asked about; later ones are not discarded.
    generation: String,
    pub path: String,
    pub options: FileOptions,
    /// Number of the last receipt before the command that is being worked on.
    pending: Option<u64>,
    /// Number of the last answer of the chooser before it was opened.
    choosing: Option<u64>,
    /// Ignore lists from earlier dialogs even if the same object is selected.
    previous_clips: Option<u64>,
    pub error: Option<String>,
    /// Gives the keyboard to the first control.
    pub start: bool,
    /// Whether the renderer still has to be asked what there is to choose.
    unasked: bool,
}

impl FileDialog {
    pub fn new(operation: FileOperation, state: &NativeUiState) -> Option<Self> {
        if !state.project.available || state.project.active {
            return None;
        }
        let known = matches!(operation, FileOperation::Save | FileOperation::Open);
        let path = state.project.path.clone().filter(|_| known);
        Some(Self {
            operation,
            generation: state.project.generation.clone(),
            path: path.unwrap_or_default(),
            options: match &state.look {
                Some(look) if operation == FileOperation::Render => FileOptions {
                    size: [look.render.width, look.render.height],
                    transparent: look.render.transparent,
                    // Only the path tracer works beside the editor. The page that shows
                    // the queue puts pictures into it.
                    queue: (look.render.renderer == Renderer::PathTracer)
                        .then_some(state.edit_mode == EditMode::Render),
                    ..FileOptions::default()
                },
                _ => FileOptions::default(),
            },
            pending: None,
            choosing: None,
            previous_clips: None,
            error: None,
            start: true,
            unasked: operation == FileOperation::Export,
        })
    }

    pub fn for_sequence(
        state: &NativeUiState,
        object: &str,
        clip: &pentimento_ipc::TimelineClip,
        additional: &crate::timeline::ClipChoices,
    ) -> Option<Self> {
        let end = clip.keys.last().copied().unwrap_or(0.);
        let mut dialog = Self::for_frames(state, object, &clip.name, end, additional)?;
        let sequence = dialog.options.sequence.as_mut()?;
        sequence.range.frames = sequence.through_end();
        Some(dialog)
    }

    /// Frames in which only the camera moves.
    pub fn for_camera(state: &NativeUiState) -> Option<Self> {
        let mut dialog = Self::for_frames(state, "", "", 0., &Default::default())?;
        let sequence = dialog.options.sequence.as_mut()?;
        sequence.camera = Some(pentimento_ipc::CameraMove::Turn { degrees: 360. });
        sequence.range.frames = 120;
        sequence.follow_last_key = false;
        Some(dialog)
    }

    fn for_frames(
        state: &NativeUiState,
        object: &str,
        clip: &str,
        end: f32,
        additional: &crate::timeline::ClipChoices,
    ) -> Option<Self> {
        let mut dialog = Self::new(FileOperation::Render, state)?;
        let look = state.look.as_ref()?;
        let profile = look.render;
        let sequence = crate::files::SequenceOptions {
            object: object.into(),
            clip: clip.into(),
            camera: None,
            cameras: (look.cameras.iter().map(|c| (c.id, c.name.clone()))).collect(),
            additional: additional.clone(),
            follow_last_key: true,
            end,
            range: pentimento_ipc::FrameRange {
                frames: 1,
                fps: 24.,
                start_seconds: 0.,
            },
            samples: profile.samples,
            bounces: profile.bounces,
            seed: profile.seed,
            denoise: profile.denoise,
        };
        dialog.previous_clips = state.sequence_clips.as_ref().map(|(n, _)| *n);
        dialog.options.sequence = Some(sequence);
        dialog.options.queue = Some(state.edit_mode == EditMode::Render);
        dialog.unasked = true;
        Some(dialog)
    }

    pub fn other_actors<'a>(
        &self,
        state: &'a NativeUiState,
    ) -> &'a [pentimento_ipc::AnimatedObject] {
        if let Some(sequence) = &self.options.sequence
            && let Some((id, catalog)) = &state.sequence_clips
            && Some(*id) != self.previous_clips
            && catalog.generation == self.generation
            && catalog.object == sequence.object
        {
            &catalog.others
        } else {
            &[]
        }
    }

    pub fn working(&self) -> bool {
        self.pending.is_some()
    }

    pub fn choosing(&self) -> bool {
        self.choosing.is_some()
    }

    pub fn browse(&mut self, state: &NativeUiState) -> Option<UiToBevy> {
        if !self.ready(state) {
            return None;
        }
        let purpose = self.operation.chooser()?;
        self.choosing = Some(state.file_choice.as_ref().map_or(0, |c| c.0));
        self.error = None;
        Some(UiToBevy::ChooseFile {
            purpose,
            current: self.path.clone(),
        })
    }

    pub fn ready(&self, state: &NativeUiState) -> bool {
        let idle = self.pending.is_none() && self.choosing.is_none();
        idle && state.project.available && !state.project.active
    }
    pub fn complete(&self) -> bool {
        self.operation == FileOperation::New
            || !self.path.trim().is_empty()
                && self
                    .options
                    .sequence
                    .as_ref()
                    .is_none_or(|s| s.range.validate().is_ok())
    }
    pub fn send(&mut self, state: &NativeUiState, send: impl FnMut(UiToBevy)) {
        self.submit(state, false, send);
    }

    // Replacement consent belongs to one chooser result. A retry after a
    // conflict must never silently reuse permission for a previous version.
    fn submit(&mut self, state: &NativeUiState, agreed: bool, mut send: impl FnMut(UiToBevy)) {
        if !self.ready(state) || !self.complete() {
            return;
        }
        self.pending = Some(self.last_receipt(state));
        self.error = None;
        send(
            self.operation
                .command(&self.path, &self.generation, &self.options, agreed),
        );
    }
    fn last_receipt(&self, state: &NativeUiState) -> u64 {
        let receipt = state.project_receipts.get(&self.operation);
        receipt.map_or(0, |r| r.sequence)
    }

    /// Takes the answers of the renderer. Gives whether the work is done.
    pub fn answers(
        &mut self,
        state: &NativeUiState,
        no_chooser: &mut bool,
        mut send: impl FnMut(UiToBevy),
    ) -> bool {
        if std::mem::take(&mut self.unasked) {
            if let Some(sequence) = &self.options.sequence {
                send(UiToBevy::GetSequenceClips {
                    object: sequence.object.clone(),
                });
            } else {
                send(UiToBevy::ModelCommand(ModelCommand::GetDisplaced));
            }
        }
        if let Some(before) = self.pending
            && let Some(receipt) = state.project_receipts.get(&self.operation)
            && receipt.sequence > before
        {
            if receipt.success {
                return true;
            }
            self.pending = None;
            self.error = Some(receipt.message.clone());
        }
        if let (Some(before), Some((number, choice))) = (self.choosing, &state.file_choice)
            && *number > before
            && Some(choice.purpose) == self.operation.chooser()
        {
            self.choosing = None;
            if !choice.available {
                *no_chooser = true;
                self.error = Some(NO_CHOOSER.into());
                self.start = true;
            } else if let Some(path) = &choice.path {
                self.path = path.clone();
                if self.path.trim() != self.path {
                    self.error =
                        Some("Choose a path without leading or trailing whitespace.".into());
                } else if self.options.sequence.is_none() && self.operation != FileOperation::Bake {
                    self.submit(state, choice.replace, send);
                }
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::apply_native_ui_message;
    use pentimento_ipc::{BevyToUi, FileChoice, FileUse, ProjectCommand};

    fn state() -> NativeUiState {
        let mut state = NativeUiState::default();
        state.project.available = true;
        state
    }

    fn finished(state: &mut NativeUiState, operation: &str, success: bool) {
        apply_native_ui_message(
            state,
            &BevyToUi::ProjectOperationFinished {
                operation: operation.into(),
                success,
                message: "changed on disk".into(),
            },
        );
    }

    #[test]
    fn retry_requires_fresh_replacement_consent() {
        let mut state = state();
        let mut dialog = FileDialog::new(FileOperation::Save, &state).unwrap();
        dialog.browse(&state).unwrap();
        let mut commands = Vec::new();
        state.file_choice = Some((
            1,
            FileChoice {
                purpose: FileUse::SaveProject,
                path: Some("/work/art.pentimento".into()),
                replace: true,
                available: true,
            },
        ));
        assert!(!dialog.answers(&state, &mut false, |m| commands.push(m)));
        assert!(matches!(
            &commands[..],
            [UiToBevy::ProjectCommand(ProjectCommand::SaveOver { .. })]
        ));
        finished(&mut state, "Save", false);
        assert!(!dialog.answers(&state, &mut false, |_| unreachable!()));
        assert_eq!(dialog.error.as_deref(), Some("changed on disk"));
        assert!(!dialog.working());
        dialog.send(&state, |m| commands.push(m));
        assert!(matches!(
            commands.last(),
            Some(UiToBevy::ProjectCommand(ProjectCommand::Save { .. }))
        ));
    }

    #[test]
    fn stale_or_unrelated_receipts_do_not_close_a_dialog() {
        let mut state = state();
        finished(&mut state, "Open", true);
        let mut dialog = FileDialog::new(FileOperation::Open, &state).unwrap();
        dialog.path = "/work/art.pentimento".into();
        dialog.send(&state, |_| {});
        dialog.send(&state, |_| panic!("submitted twice"));
        finished(&mut state, "Save", true);
        assert!(!dialog.answers(&state, &mut false, |_| unreachable!()));
        assert!(dialog.working());
        finished(&mut state, "Open", true);
        assert!(dialog.answers(&state, &mut false, |_| unreachable!()));
    }

    #[test]
    fn new_refers_to_the_project_that_was_visible_at_confirmation() {
        let mut state = state();
        state.project.generation = "8".into();
        let mut dialog = FileDialog::new(FileOperation::New, &state).unwrap();
        state.project.generation = "9".into();
        let mut sent = None;
        dialog.send(&state, |m| sent = Some(m));
        assert!(
            matches!(sent, Some(UiToBevy::ProjectCommand(ProjectCommand::New {
            expected_generation, confirm_discard: true
        })) if expected_generation == "8")
        );
    }
}
