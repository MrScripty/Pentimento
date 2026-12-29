//! Optional clips to sample on the selected object's clock. The list can
//! be much longer than the dialog, so only construct the visible menus.
use crate::{asks::Asks, state::EguiUiSnapshot, widgets::hint};
use crate::{
    egui::{self, Ui},
    theme::ROW,
    widgets::{Dropdown, Entry, Section, action_grid},
};
use pentimento_frontend_core::timeline::ClipChoices;
use pentimento_ipc::{AnimatedObject, UiToBevy};

/// The editor keeps its choices when folded. Refresh the list on opening
/// so that undo, deletion or another object becoming hidden cannot go unnoticed.
#[derive(Default)]
pub(crate) struct Picker {
    open: bool,
    previous: Option<u64>,
}

impl Picker {
    pub(crate) fn show(
        &mut self,
        ui: &mut Ui,
        state: &EguiUiSnapshot,
        object: &str,
        chosen: &mut ClipChoices,
        asks: &mut Asks,
    ) {
        let mut open = false;
        let note = if chosen.is_empty() {
            "Solo".into()
        } else {
            format!("+{}", chosen.len())
        };
        Section::new("Play together").closed().note(&note).show(ui, |ui| {
            open = true;
            if !self.open {
                self.previous = state.sequence_clips.as_ref().map(|(n, _)| *n);
                asks.send(UiToBevy::GetSequenceClips {object: object.into()});
            }
            if let Some((n, list)) = &state.sequence_clips
                && Some(*n) != self.previous && list.object == object && list.generation == state.project.generation
            {
                if list.others.is_empty() {
                    hint(ui, "Give another visible object a clip to animate it here.");
                } else {
                    hint(ui, "Play and scrub these clips with this object. Render frames starts with the same choices.");
                }
                if !list.others.is_empty() || !chosen.is_empty() {
                    choices(ui, chosen, &list.others);
                }
            } else {
                hint(ui, "Looking for other clips…");
            }
        });
        self.open = open;
    }
}

pub(crate) fn render(ui: &mut Ui, chosen: &mut ClipChoices, actors: &[AnimatedObject]) -> bool {
    let mut changed = false;
    let note = format!("{} of {} playing", chosen.len(), actors.len());
    Section::new("Other objects")
        .closed()
        .note(&note)
        .show(ui, |ui| {
            changed = choices(ui, chosen, actors);
        });
    changed
}

fn choices(ui: &mut Ui, chosen: &mut ClipChoices, actors: &[AnimatedObject]) -> bool {
    let mut changed = false;
    let actions = [
        (
            "Use active clips",
            actors.iter().any(|a| a.current.is_some()),
        ),
        ("Hold all poses", !chosen.is_empty()),
    ];
    match action_grid(ui, 2, &actions) {
        Some(0) => {
            chosen.clear();
            for actor in actors {
                if let Some(clip) = actor
                    .clips
                    .iter()
                    .find(|c| Some(&c.name) == actor.current.as_ref())
                {
                    chosen.insert(actor.id.clone(), clip.clone());
                }
            }
            changed = true;
        }
        Some(1) => {
            chosen.clear();
            changed = true;
        }
        _ => {}
    }
    egui::ScrollArea::vertical()
        .id_salt("clips")
        .max_height((ROW + 5.) * 4.)
        .show_rows(ui, ROW, actors.len(), |ui, range| {
            for actor in &actors[range] {
                ui.push_id(&actor.id, |ui| {
                    ui.horizontal(|ui| {
                        let title = format!("{}  ·  {}", actor.name, actor.id);
                        ui.add_sized(
                            [ui.available_width() * 0.41, ROW],
                            egui::Label::new(&title).truncate(),
                        )
                        .on_hover_text(&title);
                        let mut entries = vec![Entry::new(None, "Hold pose")];
                        entries.extend(actor.clips.iter().enumerate().map(|(i, c)| {
                            Entry::new(Some(i), format!("{}  ·  {:.3} s", c.name, c.end))
                        }));
                        let selected = chosen.get(&actor.id).and_then(|c| {
                            actor.clips.iter().position(|entry| entry.name == c.name)
                        });
                        if let Some(choice) = Dropdown::new(&title)
                            .width(ui.available_width())
                            .show(ui, Some(selected), &entries)
                        {
                            if let Some(i) = choice {
                                chosen.insert(actor.id.clone(), actor.clips[i].clone());
                            } else {
                                chosen.remove(&actor.id);
                            }
                            changed = true;
                        }
                    })
                });
            }
        });
    changed
}
