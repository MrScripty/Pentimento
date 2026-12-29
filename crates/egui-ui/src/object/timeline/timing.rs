//! Drafts stay in the panel until the artist explicitly edits a key or clip.
use super::{
    Dropdown, Entry, Section, Session, TimelineEditor, Ui, action_grid, hint, number, text,
    wide_action,
};
use pentimento_ipc::{AnimationEdit, TimelineClip};

#[derive(Default)]
pub(super) struct Draft {
    clip: String,
    label: String,
    all_channels: bool,
    destination: f32,
    original_end: f32,
    duration: f32,
}

fn keyed(keys: &[f32], seconds: f32) -> bool {
    keys.get(keys.partition_point(|&t| t < seconds)) == Some(&seconds)
}

impl Draft {
    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        clip: &TimelineClip,
        editor: &TimelineEditor,
        session: &mut Session,
    ) {
        let end = clip.keys.last().copied().unwrap_or_default();
        if self.clip != clip.name {
            *self = Self {
                label: clip.name.clone(),
                clip: clip.name.clone(),
                original_end: end,
                duration: end,
                destination: end + 0.25,
                ..Self::default()
            };
        } else if self.original_end != end {
            self.original_end = end;
            self.duration = end;
        }
        let here = keyed(&clip.keys, editor.seconds);
        let note = if !here {
            "Between keys"
        } else if self.all_channels {
            "All channels"
        } else {
            "This channel"
        };
        Section::new("Key timing")
            .closed()
            .note(note)
            .show(ui, |ui| {
                self.keys(ui, clip, editor, session);
            });
        Section::new("Clip settings")
            .closed()
            .show(ui, |ui| self.settings(ui, session));
    }

    fn keys(
        &mut self,
        ui: &mut Ui,
        clip: &TimelineClip,
        editor: &TimelineEditor,
        session: &mut Session,
    ) {
        let scope = [
            Entry::new(false, "This channel"),
            Entry::new(true, "All channels"),
        ];
        if let Some(all) = Dropdown::new("Affect").show(ui, Some(self.all_channels), &scope) {
            self.all_channels = all;
        }
        let target = if self.all_channels {
            None
        } else {
            editor.target
        };
        let seconds = editor.seconds;
        number(ui, "To (s)", &mut self.destination);
        let to_seconds = self.destination;
        let mut count = 0;
        let mut conflict = false;
        for track in &clip.tracks {
            if target.is_none_or(|t| t == track.target) && keyed(&track.keys, seconds) {
                count += 1;
                conflict |= keyed(&track.keys, to_seconds);
            }
        }
        let present = count > 0;
        let valid = to_seconds.is_finite() && to_seconds >= 0. && to_seconds != seconds;
        let can_place = present && valid && !conflict;
        let names = if self.all_channels {
            ["Move keys", "Copy keys", "Delete keys"]
        } else {
            ["Move key", "Copy key", "Delete key"]
        };
        let actions = [
            (names[0], can_place),
            (names[1], can_place),
            (names[2], present),
        ];
        let choice = action_grid(ui, 3, &actions);
        // Keep the next section stationary when the destination becomes
        // occupied by the key just placed.
        if !present {
            hint(ui, "Choose a key on the ruler.");
        } else if !valid {
            hint(ui, "Choose a different, nonnegative time.");
        } else if conflict {
            hint(ui, "The destination already has a key.");
        } else if self.all_channels {
            hint(ui, format!("Channels affected here · {count}"));
        } else {
            hint(ui, "Only the selected channel will change.");
        }
        let Some(choice) = choice else { return };
        let clip = clip.name.clone();
        session.edit(match choice {
            0 => AnimationEdit::MoveKey {
                clip,
                seconds,
                to_seconds,
                target,
            },
            1 => AnimationEdit::CopyKey {
                clip,
                seconds,
                to_seconds,
                target,
            },
            _ => AnimationEdit::DeleteKey {
                clip,
                seconds,
                target,
            },
        });
    }

    fn settings(&mut self, ui: &mut Ui, session: &mut Session) {
        if self.original_end > 0. {
            number(ui, "Length (s)", &mut self.duration);
            let valid = self.duration.is_finite()
                && self.duration > 0.
                && self.duration != self.original_end;
            if wide_action(ui, valid, "Retime clip") {
                session.edit(AnimationEdit::RetimeClip {
                    clip: self.clip.clone(),
                    duration: self.duration,
                });
            }
        }
        text(ui, "Name", &mut self.label);
        let free = !self.label.trim().is_empty()
            && !session.state.clips.iter().any(|c| c.name == self.label);
        let actions = [("Rename clip", free), ("Copy clip", free)];
        match action_grid(ui, 2, &actions) {
            Some(0) => session.edit(AnimationEdit::RenameClip {
                clip: self.clip.clone(),
                name: self.label.clone(),
            }),
            Some(1) => session.edit(AnimationEdit::CopyClip {
                clip: self.clip.clone(),
                name: self.label.clone(),
            }),
            _ => {}
        }
        if wide_action(ui, true, "Delete clip") {
            session.edit(AnimationEdit::RemoveClip {
                clip: self.clip.clone(),
            });
        }
    }
}
