//! A local bind-space brush. The engine owns all vertex data, including
//! the exact coverage readout used to enable the transfer.
use super::{
    Dropdown, Session, TimelineAction, TimelineEditor, Ui, hint, joint_entries, number, numbers,
    strong_action, wide_action,
};
use crate::{
    egui::{self, Color32},
    theme::ROW,
    widgets::Slider,
};
use pentimento_ipc::WeightBrush;

#[derive(Default)]
pub(super) struct Skin {
    draft: Option<(usize, WeightBrush)>,
    sent: Option<WeightBrush>,
}

impl Skin {
    pub(super) fn sync(&mut self, session: &mut Session, brush: Option<WeightBrush>) {
        if self.sent != brush {
            self.sent = brush;
            if session.state.unavailable.is_none() {
                session.send(TimelineAction::PreviewWeights { brush });
            }
        }
    }

    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        session: &mut Session,
        editor: &TimelineEditor,
    ) -> Option<WeightBrush> {
        let state = session.state;
        let count = state.bones.len();
        let mut brush = self
            .draft
            .filter(|(joint, b)| {
                *joint == editor.joint && b.source < count && b.destination < count
            })
            .map(|(_, b)| b)
            .unwrap_or_else(|| WeightBrush {
                source: state.bones[editor.joint]
                    .parent
                    .unwrap_or(usize::from(editor.joint == 0)),
                destination: editor.joint,
                center: editor.center,
                radius: editor.radius,
                amount: 0.5,
                hardness: 0.,
            });
        let entries = joint_entries(state);
        let mut joint = |label: &str, color, current: &mut usize| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 3.;
                ui.add_sized(
                    [68., ROW],
                    egui::Label::new(egui::RichText::new(label).color(color)),
                );
                if let Some(value) = Dropdown::new(label).width(ui.available_width()).show(
                    ui,
                    Some(*current),
                    &entries,
                ) {
                    *current = value;
                }
            });
        };
        joint(
            "From joint",
            Color32::from_rgb(102, 202, 255),
            &mut brush.source,
        );
        joint(
            "To joint",
            Color32::from_rgb(255, 196, 80),
            &mut brush.destination,
        );
        if wide_action(ui, brush.source != brush.destination, "Swap joints") {
            std::mem::swap(&mut brush.source, &mut brush.destination);
        }
        hint(
            ui,
            "Bind pose in metres. Blue gives to amber. Green marks the edge.",
        );
        numbers(ui, "Region", &mut brush.center);
        number(ui, "Reach (m)", &mut brush.radius);
        if let Some(v) = Slider::percent(
            ui,
            "Amount",
            brush.amount,
            "Share of the source joint’s weight to transfer.",
        ) {
            brush.amount = v;
        }
        if let Some(v) = Slider::percent(
            ui,
            "Hardness",
            brush.hardness,
            "Fraction of the radius at full strength.",
        ) {
            brush.hardness = v;
        }
        self.draft = Some((editor.joint, brush));
        if state.playing {
            hint(ui, "Pause to adjust skin weights.");
            return None;
        }
        if brush.source == brush.destination {
            hint(ui, "Choose two different joints.");
            return None;
        }
        if !(brush.amount > 0.
            && brush.radius > 0.
            && brush.radius.is_finite()
            && brush.center.into_iter().all(f32::is_finite))
        {
            hint(
                ui,
                "Use a finite center, positive reach and positive amount.",
            );
            return None;
        }
        let preview = state.weight_preview.filter(|p| p.brush == brush);
        match preview {
            None => hint(ui, "Measuring influence…"),
            Some(p) if p.affected == 0 => hint(
                ui,
                "No source weight here. Adjust the region or swap joints.",
            ),
            Some(p) => {
                hint(ui, format!("{} of {} vertices", p.affected, p.vertices));
                hint(
                    ui,
                    format!(
                        "Mean {:.2}% · Max {:.2}%",
                        p.mean_transfer * 100.,
                        p.max_transfer * 100.
                    ),
                );
            }
        }
        if strong_action(
            ui,
            preview.is_some_and(|p| p.affected > 0),
            "Transfer weights",
        ) {
            session.edit(brush.transfer());
        }
        Some(brush)
    }
}
