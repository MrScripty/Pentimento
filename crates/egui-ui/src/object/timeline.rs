//! A playhead and uncommitted animation controls for one object. Only the
//! engine writes curve data, including the undo entry for a multi-key edit.
use crate::{
    asks::Asks,
    egui::{self, Ui},
    theme::ROW,
    widgets::{
        Dropdown, Entry, Section, action_grid, heading, hint, name_field, strong_action,
        wide_action,
    },
};
use pentimento_frontend_core::file_dialog::FileDialog;
use pentimento_frontend_core::timeline::{INTERPOLATIONS, TimelineEditor, channels};
use pentimento_ipc::{
    AnimationEdit, AnimationTarget, TimelineAction, TimelineClip, TimelineState, UiToBevy,
};

mod curve;
mod ruler;
mod skin;
mod timing;

#[derive(Default)]
pub(super) struct Timeline {
    generation: String,
    object: String,
    form: TimelineEditor,
    timing: timing::Draft,
    curve: curve::Curve,
    skin: skin::Skin,
    companions: crate::companions::Picker,
}

struct Session<'a> {
    state: &'a TimelineState,
    asks: &'a mut Asks,
}

impl Session<'_> {
    fn send(&mut self, action: TimelineAction) {
        self.asks.send(UiToBevy::Timeline {
            object: self.state.object.clone(),
            action,
        });
    }
    fn edit(&mut self, edit: AnimationEdit) {
        self.send(TimelineAction::Edit { edit });
    }
}

fn text(ui: &mut Ui, name: &str, value: &mut String) {
    ui.horizontal(|ui| {
        ui.label(name);
        let response =
            ui.add(egui::TextEdit::singleline(value).desired_width(ui.available_width()));
        name_field(ui, response.id, name);
    });
}

fn numbers(ui: &mut Ui, title: &str, entries: &mut [f32]) -> bool {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 3.;
        ui.add_sized([68., ROW], egui::Label::new(title).truncate());
        let width = ((ui.available_width() + 3.) / entries.len() as f32 - 3.).max(27.);
        let vector = entries.len() > 1;
        let mut changed = false;
        for (axis, value) in ["X", "Y", "Z", "W"].iter().zip(entries) {
            let mut number = egui::DragValue::new(value)
                .speed(0.01)
                .update_while_editing(false);
            let label = if vector {
                number = number.prefix(format!("{axis} "));
                format!("{title} {axis}")
            } else {
                title.to_owned()
            };
            let response = ui.add_sized([width, ROW], number);
            name_field(ui, response.id, &label);
            changed |= response.changed();
            response.on_hover_text(label);
        }
        changed
    })
    .inner
}

fn number(ui: &mut Ui, title: &str, value: &mut f32) -> bool {
    numbers(ui, title, std::slice::from_mut(value))
}

impl Timeline {
    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        snapshot: &crate::state::EguiUiSnapshot,
        reveal: bool,
        asks: &mut Asks,
    ) -> Option<FileDialog> {
        let generation = &snapshot.project.generation;
        let mut render = None;
        let Some(state) = snapshot.timeline.as_ref() else {
            *self = Self::default();
            if reveal {
                hint(ui, "Select one object to animate.");
            }
            return None;
        };
        if self.object != state.object || self.generation != *generation {
            *self = Self {
                object: state.object.clone(),
                generation: generation.into(),
                ..Default::default()
            };
        }
        self.form.sync(state);
        let note = if state.playing {
            "Playing"
        } else {
            state
                .clip
                .as_deref()
                .unwrap_or(if cfg!(target_os = "macos") {
                    "⌘ K"
                } else {
                    "Ctrl+K"
                })
        };
        let mut preview = None;
        Section::new("Animation")
            .closed()
            .reveal(reveal)
            .note(note)
            .show(ui, |ui| {
                if reveal {
                    ui.scroll_to_cursor(Some(egui::Align::Min));
                }
                if let Some(reason) = &state.unavailable {
                    hint(ui, reason);
                    return;
                }
                ui.push_id((generation, &state.object), |ui| {
                    let mut session = Session { state, asks };
                    if self.form.target.is_some() {
                        self.transport(ui, &mut session);
                        ui.add_enabled_ui(!state.playing, |ui| {
                            if !state.bones.is_empty() {
                                joints(ui, state, &mut self.form);
                            }
                            channel(ui, &mut session, &mut self.form);
                            if let Some(clip) = self.form.active(state) {
                                self.timing.show(ui, clip, &self.form, &mut session);
                                let ready = snapshot.look.is_some()
                                    && snapshot.project.available
                                    && !snapshot.project.active;
                                if wide_action(ui, ready, "Render frames…") {
                                    render = FileDialog::for_sequence(
                                        snapshot,
                                        &state.object,
                                        clip,
                                        &self.form.additional,
                                    );
                                }
                            }
                            self.curve.show(ui, &mut session, &self.form);
                            Section::new("Rig and shapes").closed().show(ui, |ui| {
                                rig(ui, &mut session, &mut self.form);
                            });
                            if state.bones.len() >= 2 {
                                Section::new("Skin weights").closed().show(ui, |ui| {
                                    preview = self.skin.show(ui, &mut session, &self.form);
                                });
                            }
                            if self.form.active(state).is_some() {
                                self.companions.show(
                                    ui,
                                    snapshot,
                                    &state.object,
                                    &mut self.form.additional,
                                    session.asks,
                                );
                            }
                        });
                    } else {
                        heading(ui, "Rig and shapes");
                        rig(ui, &mut session, &mut self.form);
                    }
                });
            });
        self.skin.sync(&mut Session { state, asks }, preview);
        render
    }

    fn transport(&mut self, ui: &mut Ui, session: &mut Session) {
        let state = session.state;
        let editor = &mut self.form;
        if !state.clips.is_empty() {
            let mut entries: Vec<_> = state
                .clips
                .iter()
                .enumerate()
                .map(|(i, c)| Entry::new(i, c.name.as_str()))
                .collect();
            entries.push(
                Entry::new(state.clips.len(), "New clip…")
                    .line(true)
                    .enabled(!state.playing),
            );
            let shown = editor
                .active(state)
                .and_then(|active| state.clips.iter().position(|c| c.name == active.name));
            if let Some(i) = Dropdown::new("Clip")
                .placeholder("New clip")
                .show(ui, shown, &entries)
            {
                if let Some(clip) = state.clips.get(i) {
                    session.send(editor.choose_clip(clip));
                } else {
                    editor.new_clip(state);
                }
            }
        }
        if let Some(clip) = editor.active(state) {
            playback(ui, session, editor, clip);
        } else {
            text(ui, "Clip name", &mut editor.clip);
            if editor.name_conflict(state) {
                hint(ui, "That clip already exists. Choose a new name.");
            } else {
                hint(ui, "Set the first key to create this clip.");
            }
        }
        if number(ui, "Time (s)", &mut editor.seconds) {
            editor.seconds = editor.seconds.max(0.);
            if editor.active(state).is_some() {
                session.send(editor.seek(editor.seconds));
            }
        }
    }
}

fn playback(ui: &mut Ui, session: &mut Session, editor: &TimelineEditor, clip: &TimelineClip) {
    let channel = editor.track(clip).map_or(&[][..], |t| &t.keys);
    let end = editor.end(clip);
    if let Some(seconds) = ruler::show(ui, clip, channel, editor.seconds, end) {
        session.send(editor.seek(seconds));
    }
    let (previous, next) = ruler::adjacent(clip, editor.seconds);
    let playing = session.state.playing;
    let can_play = end > 0.;
    let actions = [
        ("Previous key", previous.is_some()),
        (if playing { "Pause" } else { "Play" }, can_play),
        ("Next key", next.is_some()),
    ];
    match action_grid(ui, 3, &actions) {
        Some(0) => session.send(editor.seek(previous.unwrap())),
        Some(1) if playing => session.send(TimelineAction::Pause),
        Some(1) => session.send(editor.play()),
        Some(2) => session.send(editor.seek(next.unwrap())),
        _ => {}
    }
}

fn joint_entries(state: &TimelineState) -> Vec<Entry<'static, usize>> {
    state
        .bones
        .iter()
        .enumerate()
        .map(|(i, j)| Entry::new(i, format!("{}  {}", i + 1, j.name)))
        .collect()
}

fn joints(ui: &mut Ui, state: &TimelineState, editor: &mut TimelineEditor) {
    let joints = joint_entries(state);
    if let Some(i) = Dropdown::new("Joint").show(ui, Some(editor.joint), &joints) {
        editor.select(state, i, editor.target);
    }
}

fn channel(ui: &mut Ui, session: &mut Session, editor: &mut TimelineEditor) {
    let state = session.state;
    let choices: Vec<_> = channels(state, editor.joint)
        .into_iter()
        .map(|(target, label)| Entry::new(target, label))
        .collect();
    if let Some(target) = Dropdown::new("Channel").show(ui, editor.target, &choices) {
        editor.select(state, editor.joint, Some(target));
    }
    if editor.target == Some(AnimationTarget::Weights) {
        egui::ScrollArea::vertical()
            .id_salt("shape-weights")
            .max_height(5. * (ROW + 4.))
            .show_rows(ui, ROW, state.shapes.len(), |ui, range| {
                for i in range {
                    number(ui, &state.shapes[i].name, &mut editor.values[i]);
                }
            });
    } else {
        numbers(ui, "Value", &mut editor.values);
    }
    if let Some(track) = editor.active(state).and_then(|clip| editor.track(clip)) {
        editor.mode = None;
        if let Some((_, name)) = INTERPOLATIONS
            .iter()
            .find(|(m, _)| *m == Some(track.interpolation))
        {
            hint(ui, format!("{} curve · {} keys", name, track.keys.len()));
        }
    } else {
        let modes = INTERPOLATIONS.map(|(mode, name)| {
            Entry::new(
                mode,
                if mode.is_none() {
                    "Default (linear)"
                } else {
                    name
                },
            )
        });
        if let Some(mode) = Dropdown::new("Interpolation").show(ui, Some(editor.mode), &modes) {
            editor.mode = mode;
        }
    }
    let rotation_valid = editor.target != Some(AnimationTarget::Rotation(editor.joint))
        || editor.values.iter().any(|v| *v != 0.);
    let scale_valid =
        editor.target != Some(AnimationTarget::Scale(editor.joint)) || !editor.values.contains(&0.);
    let valid = rotation_valid
        && scale_valid
        && editor.values.iter().all(|v| v.is_finite())
        && editor.seconds.is_finite();
    if !valid {
        hint(
            ui,
            "Use finite values, nonzero scales and a nonzero rotation.",
        );
    }
    let named = !editor.clip.trim().is_empty() && !editor.name_conflict(state);
    if strong_action(ui, valid && named, "Set key")
        && let Some(key) = editor.key()
    {
        session.edit(key);
    }
    if state.clip.is_some() && wide_action(ui, true, "Rest pose") {
        session.send(TimelineAction::Rest);
    }
}

fn rig(ui: &mut Ui, session: &mut Session, editor: &mut TimelineEditor) {
    let state = session.state;
    hint(
        ui,
        "Use local XYZ in metres. A child takes weight from the selected joint inside the radius.",
    );
    text(ui, "Name", &mut editor.name);
    numbers(ui, "Center", &mut editor.center);
    number(ui, "Radius", &mut editor.radius);
    let title = if state.bones.is_empty() {
        "Add root joint"
    } else {
        "Add child joint"
    };
    if wide_action(ui, editor.radius > 0., title) {
        session.edit(editor.add_joint(state));
    }
    numbers(ui, "Offset", &mut editor.offset);
    if wide_action(
        ui,
        editor.radius > 0. && editor.offset != [0.; 3],
        "Add shape key",
    ) {
        session.edit(editor.add_shape(state));
    }
    if editor.target.is_some() {
        hint(
            ui,
            "Freezing keeps the visible mesh and removes its rig, shapes and clips.",
        );
        if wide_action(ui, true, "Freeze pose") {
            session.edit(AnimationEdit::Freeze);
        }
    }
}
