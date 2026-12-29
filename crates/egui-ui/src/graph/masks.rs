//! Masks worked out from the shape of the object, joined from the bottom up.
use super::field;
use crate::{
    egui::{self, Key, Rect, Sense, Ui, WidgetInfo, WidgetType},
    icons::Mark,
    theme::{self, ACTIVE, HOVER, MUTED, RAISED, ROUND, ROW, TEXT, WELL},
    widgets::{Dropdown, Entry, IconButton, Tip, hint, wide_action, within},
};
use pentimento_frontend_core::material_graph::{
    Catalog, MaskLayer, MaskStack, with_mask, with_mask_at, with_mask_changed,
};

/// What is open or under way in the list.
#[derive(Default)]
pub(crate) struct MaskList {
    open: Option<u32>,
    dragged: Option<(u32, usize)>,
}
pub(crate) enum Asked {
    /// With the name of the run it belongs to.
    Change(MaskStack, Option<String>),
    EditGraph(u32),
    /// A new mask made of nodes, whose graph is opened.
    AddGraph(MaskStack, u32),
}

impl MaskList {
    pub(crate) fn show(
        &mut self,
        ui: &mut Ui,
        catalog: &Catalog,
        stack: &MaskStack,
    ) -> Option<Asked> {
        let mut asked = None;
        let kinds: Vec<_> = catalog
            .masks
            .iter()
            .map(|m| Entry::new(&*m.kind, &*m.label))
            .collect();
        ui.add_enabled_ui(
            catalog.max_masks.is_none_or(|max| stack.len() < max),
            |ui| {
                let kind = Dropdown::actions("Add mask").show(ui, None, &kinds);
                let added = kind.and_then(|kind| with_mask(stack, catalog, kind));
                if let Some((stack, id)) = added {
                    self.open = Some(id);
                    let graph = stack.last().is_some_and(|m| m.graph.is_some());
                    asked = Some(if graph {
                        Asked::AddGraph(stack, id)
                    } else {
                        Asked::Change(stack, None)
                    });
                }
            },
        );
        if stack.is_empty() {
            hint(ui, "Without a mask the layer covers the whole object.");
        }
        // The last one is joined last, and shown on top like the layers are.
        let shown = match self.dragged {
            Some((id, to)) => with_mask_at(stack, id, to),
            None => stack.clone(),
        };
        let mut heads = Vec::new();
        for mask in shown.iter().rev() {
            ui.push_id(mask.id, |ui| {
                let (head, change) = self.mask(ui, catalog, stack, mask);
                heads.push((mask.id, head));
                asked = change.or(asked.take());
            });
        }
        self.drag(ui, stack, &heads).or(asked)
    }

    fn mask(
        &mut self,
        ui: &mut Ui,
        catalog: &Catalog,
        stack: &MaskStack,
        mask: &MaskLayer,
    ) -> (Rect, Option<Asked>) {
        let info = catalog.mask(&mask.kind);
        let label = info.map_or(&*mask.kind, |i| &i.label);
        let first = stack.first().is_some_and(|m| m.id == mask.id);
        let open = self.open == Some(mask.id);
        let mut asked = None;
        let mut change = |stack: MaskStack| asked = Some(Asked::Change(stack, None));
        let (_, head) = ui.allocate_space(egui::vec2(ui.available_width(), ROW + 2.0));
        let dragged = self.dragged.is_some_and(|(id, _)| id == mask.id);
        let fill = if dragged { ACTIVE } else { RAISED };
        ui.painter().rect_filled(head, ROUND, fill);
        let place = head.shrink2(egui::vec2(2.0, 1.0));
        let end = egui::Layout::right_to_left(egui::Align::Center);
        within(ui, place, end, |ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            if IconButton::new(Mark::Trash, &format!("Delete {label}")).clicked(ui) {
                let rest = stack.iter().filter(|m| m.id != mask.id);
                change(rest.cloned().collect());
            }
            let name = format!("Move {label}. Use the up and down arrows");
            let grip = IconButton::new(Mark::Grip, &name)
                .enabled(stack.len() > 1)
                .sense(Sense::click_and_drag())
                .tip(Tip::new("Move").hint("Drag, or use the up and down arrows."))
                .show(ui);
            let at = stack.iter().position(|m| m.id == mask.id).unwrap_or(0);
            if grip.drag_started() {
                self.dragged = Some((mask.id, at));
            }
            if grip.has_focus() {
                let by = vertical_keys(ui, grip.id);
                let to = at.checked_add_signed(by).filter(|to| *to < stack.len());
                if let Some(to) = to.filter(|to| *to != at) {
                    change(with_mask_at(stack, mask.id, to));
                }
            }
            let line = egui::Layout::left_to_right(egui::Align::Center);
            ui.with_layout(line, |ui| {
                let (mark, does) = if mask.on {
                    (Mark::Eye, "Turn off")
                } else {
                    (Mark::ClosedEye, "Turn on")
                };
                let eye = format!("{does} {label}");
                if IconButton::new(mark, &eye).on(mask.on).quiet().clicked(ui) {
                    change(with_mask_changed(stack, mask.id, |m| m.on = !m.on));
                }
                let (_, rect) = ui.allocate_space(egui::vec2(ui.available_width(), ROW));
                let id = ui.make_persistent_id("name");
                let response = ui.interact(rect, id, Sense::click());
                response.widget_info(|| {
                    WidgetInfo::selected(WidgetType::CollapsingHeader, true, open, label)
                });
                if response.hovered() || response.has_focus() {
                    ui.painter().rect_filled(rect, ROUND, HOVER);
                }
                let color = if mask.on { TEXT } else { MUTED };
                let clip = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
                let at = egui::pos2(rect.left() + 6.0, rect.center().y);
                let start = egui::Align2::LEFT_CENTER;
                let name = clip.text(at, start, label, theme::font(), color);
                let blend = catalog.mask_shape.iter().find(|s| s.key == "blend");
                let blend = blend.filter(|_| !first);
                if let Some(blend) = blend.and_then(|s| s.choice(&mask.values)) {
                    let at = egui::pos2(name.right() + 8.0, rect.center().y);
                    clip.text(at, start, blend, theme::font(), MUTED);
                }
                if let Some(info) = info {
                    Tip::new(&info.label).hint(&info.hint).on(&response);
                }
                if response.clicked() {
                    self.open = (!open).then_some(mask.id);
                }
            });
        });
        if let Some(info) = info.filter(|_| open && self.dragged.is_none()) {
            let margin = egui::Margin::symmetric(8, 6);
            let body = egui::Frame::NONE
                .fill(WELL.gamma_multiply(0.6))
                .inner_margin(margin);
            body.show(ui, |ui| {
                ui.set_width(ui.available_width());
                if mask.graph.is_some() && wide_action(ui, true, "Edit graph") {
                    asked = Some(Asked::EditGraph(mask.id));
                }
                let all = || info.settings.iter().chain(&catalog.mask_shape);
                for setting in catalog.mask_settings(info, first) {
                    if !setting.applies(all(), &mask.values) {
                        continue;
                    }
                    let Some(value) = field::show(ui, setting, setting.value(&mask.values)) else {
                        continue;
                    };
                    let next = with_mask_changed(stack, mask.id, |m| {
                        setting.put(&mut m.values, value);
                    });
                    let run = format!("{}:{}", mask.id, setting.key);
                    asked = Some(Asked::Change(next, Some(run)));
                }
            });
        }
        (head, asked)
    }

    /// Follows a mask that is being dragged, and moves it when it is let go.
    fn drag(&mut self, ui: &Ui, stack: &MaskStack, heads: &[(u32, Rect)]) -> Option<Asked> {
        let (id, to) = self.dragged?;
        if ui.input(|i| i.pointer.any_down()) {
            let y = ui.input(|i| i.pointer.latest_pos())?.y;
            let others = heads.iter().filter(|(other, _)| *other != id);
            let above = others.filter(|(_, head)| y > head.center().y).count();
            let to = stack.len().saturating_sub(1 + above);
            self.dragged = Some((id, to));
            ui.set_cursor_icon(egui::CursorIcon::Grabbing);
            return None;
        }
        self.dragged = None;
        let from = stack.iter().position(|m| m.id == id)?;
        (from != to).then(|| Asked::Change(with_mask_at(stack, id, to), None))
    }
}

/// How many places the arrow keys move something up.
fn vertical_keys(ui: &Ui, id: egui::Id) -> isize {
    let filter = egui::EventFilter {
        vertical_arrows: true,
        ..Default::default()
    };
    ui.memory_mut(|m| m.set_focus_lock_filter(id, filter));
    ui.input(|i| i.num_presses(Key::ArrowUp) as isize - i.num_presses(Key::ArrowDown) as isize)
}
