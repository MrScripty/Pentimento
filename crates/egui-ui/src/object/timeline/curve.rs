//! A pair of tangents is one edit. Keep drafts local until explicitly applied.
use super::{Session, Ui, action_grid, egui, hint, number, numbers, wide_action};
use crate::widgets::{Section, check, toggle_action};
use pentimento_frontend_core::timeline::{INTERPOLATIONS, TimelineEditor};
use pentimento_ipc::{AnimationEdit, AnimationTarget, Interpolation, KeyTangents, TimelineTrack};

#[derive(Default)]
pub(super) struct Curve {
    draft: Option<Draft>,
}

struct Draft {
    clip: String,
    seconds: f32,
    target: AnimationTarget,
    original: KeyTangents,
    values: KeyTangents,
    linked: bool,
}

impl Curve {
    pub(super) fn show(&mut self, ui: &mut Ui, session: &mut Session, editor: &TimelineEditor) {
        let Some(track) = editor
            .active(session.state)
            .and_then(|clip| editor.track(clip))
        else {
            self.draft = None;
            return;
        };
        let current = track.tangents.as_ref().filter(|_| {
            session.state.clip.as_ref() == Some(&editor.clip)
                && editor.seconds == session.state.seconds
        });
        if self.draft.as_ref().is_some_and(|draft| {
            draft.clip != editor.clip
                || draft.target != track.target
                || draft.seconds != editor.seconds
                || Some(&draft.original) != current
        }) {
            self.draft = None;
        }
        Section::new("Curve").closed().show(ui, |ui| {
            if change_mode(ui, session, track, &editor.clip) {
                return;
            }
            if track.interpolation != Interpolation::CubicSpline {
                return;
            }
            if !matches!(track.target, AnimationTarget::Rotation(_)) {
                hint(
                    ui,
                    "Smooth uses the neighbouring keys and flattens turns and endpoints.",
                );
                if wide_action(ui, track.keys.len() > 1, "Smooth curve") {
                    session.edit(AnimationEdit::SmoothCurve {
                        clip: editor.clip.clone(),
                        target: track.target,
                    });
                    return;
                }
            }
            let Some(tangents) = current else {
                hint(ui, "Move to a key on this channel to edit its tangents.");
                return;
            };
            let draft = self.draft.get_or_insert_with(|| Draft {
                clip: editor.clip.clone(),
                seconds: editor.seconds,
                target: track.target,
                original: tangents.clone(),
                values: tangents.clone(),
                linked: false,
            });
            draft.show(ui, session);
        });
    }
}

fn change_mode(ui: &mut Ui, session: &mut Session, track: &TimelineTrack, clip: &str) -> bool {
    let mut changed = false;
    ui.horizontal_wrapped(|ui| {
        for (mode, label) in INTERPOLATIONS {
            let Some(interpolation) = mode else {
                continue;
            };
            let active = interpolation == track.interpolation;
            if toggle_action(ui, active, label) && !active {
                session.edit(AnimationEdit::SetInterpolation {
                    clip: clip.into(),
                    target: track.target,
                    interpolation,
                });
                changed = true;
            }
        }
    });
    if track.interpolation == Interpolation::CubicSpline {
        hint(
            ui,
            "Switching to Linear or Step removes tangents from this channel.",
        );
    } else {
        hint(
            ui,
            "Interpolation applies to the whole channel. Cubic starts with flat tangents.",
        );
    }
    changed
}

impl Draft {
    fn show(&mut self, ui: &mut Ui, session: &mut Session) {
        hint(
            ui,
            "Tangents give the speed before and after this key, in units per second.",
        );
        if let Some(linked) = check(
            ui,
            "Link tangents",
            self.linked,
            "Match the outgoing speed to the incoming speed.",
        ) {
            self.linked = linked;
            if linked {
                self.values.outgoing.clone_from(&self.values.incoming);
            }
        }
        let KeyTangents { incoming, outgoing } = &mut self.values;
        if self.target == AnimationTarget::Weights {
            egui::ScrollArea::vertical()
                .id_salt("tangent-weights")
                .max_height(190.)
                .show_rows(ui, super::ROW * 2. + 5., incoming.len(), |ui, visible| {
                    for i in visible {
                        let name = &session.state.shapes[i].name;
                        if number(ui, &format!("In · {name}"), &mut incoming[i]) && self.linked {
                            outgoing[i] = incoming[i];
                        }
                        if number(ui, &format!("Out · {name}"), &mut outgoing[i]) && self.linked {
                            incoming[i] = outgoing[i];
                        }
                    }
                });
        } else {
            if numbers(ui, "Incoming", incoming) && self.linked {
                outgoing.clone_from(incoming);
            }
            if numbers(ui, "Outgoing", outgoing) && self.linked {
                incoming.clone_from(outgoing);
            }
        }
        let valid = incoming.iter().chain(&*outgoing).all(|v| v.is_finite());
        let changed = self.values != self.original;
        match action_grid(ui, 2, &[("Flatten", true), ("Reset slopes", changed)]) {
            Some(0) => {
                self.values.incoming.fill(0.);
                self.values.outgoing.fill(0.);
            }
            Some(1) => {
                self.linked = false;
                self.values.clone_from(&self.original);
            }
            _ => {}
        }
        if wide_action(ui, valid && self.values != self.original, "Apply tangents") {
            session.edit(AnimationEdit::SetTangents {
                clip: self.clip.clone(),
                seconds: self.seconds,
                target: self.target,
                incoming: self.values.incoming.clone(),
                outgoing: self.values.outgoing.clone(),
            });
        }
    }
}
