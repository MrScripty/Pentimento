//! A list that drops down from a button: one value of several, or things to do.
use super::{Tip, focus_ring};
use crate::{
    egui::{self, Id, Key, Sense, Ui, WidgetInfo, WidgetType},
    icons::{self, Mark},
    theme::{self, ACCENT, EDGE, HOVER, MUTED, ON_ACCENT, ROUND, ROW, TEXT, WELL},
};

/// One line of a list.
#[derive(Clone)]
pub(crate) struct Entry<'a, T> {
    pub(crate) value: T,
    pub(crate) label: std::borrow::Cow<'a, str>,
    pub(crate) enabled: bool,
    /// Stands below a line.
    pub(crate) line: bool,
    /// Keys that do the same.
    pub(crate) key: &'a str,
}
impl<'a, T> Entry<'a, T> {
    pub(crate) fn new(value: T, label: impl Into<std::borrow::Cow<'a, str>>) -> Self {
        Self {
            value,
            label: label.into(),
            enabled: true,
            line: false,
            key: "",
        }
    }
    pub(crate) fn enabled(self, enabled: bool) -> Self {
        Self { enabled, ..self }
    }
    pub(crate) fn line(self, line: bool) -> Self {
        Self { line, ..self }
    }
    pub(crate) fn key(self, key: &'a str) -> Self {
        Self { key, ..self }
    }
}

pub(crate) struct Dropdown<'a> {
    label: &'a str,
    /// Shows its label and not a value.
    actions: bool,
    /// Without the mark of a list.
    plain: bool,
    placeholder: &'a str,
    width: Option<f32>,
    hint: &'a str,
    /// Stands below the entries.
    note: &'a str,
}
/// What happened to a list in this frame.
pub(crate) struct Dropped<T> {
    pub(crate) picked: Option<T>,
    pub(crate) opened: bool,
}
impl<'a> Dropdown<'a> {
    pub(crate) fn new(label: &'a str) -> Self {
        Self {
            label,
            actions: false,
            plain: false,
            placeholder: "",
            width: None,
            hint: "",
            note: "",
        }
    }
    /// A menu of things to do instead of a choice.
    pub(crate) fn actions(label: &'a str) -> Self {
        Self {
            actions: true,
            ..Self::new(label)
        }
    }
    /// A menu in the bar of the window.
    pub(crate) fn plain(label: &'a str) -> Self {
        Self {
            plain: true,
            ..Self::actions(label)
        }
    }
    /// Shown when no entry has the current value.
    pub(crate) fn placeholder(self, placeholder: &'a str) -> Self {
        Self {
            placeholder,
            ..self
        }
    }
    pub(crate) fn width(self, width: f32) -> Self {
        let width = Some(width);
        Self { width, ..self }
    }
    pub(crate) fn hint(self, hint: &'a str) -> Self {
        Self { hint, ..self }
    }
    pub(crate) fn note(self, note: &'a str) -> Self {
        Self { note, ..self }
    }

    /// Draws the button and, while it is open, the list. Gives the entry that was
    /// chosen; choosing the current value again gives nothing.
    pub(crate) fn show<T: Copy + PartialEq>(
        self,
        ui: &mut Ui,
        current: Option<T>,
        entries: &[Entry<T>],
    ) -> Option<T> {
        self.drop(ui, current, entries).picked
    }
    pub(crate) fn drop<T: Copy + PartialEq>(
        self,
        ui: &mut Ui,
        current: Option<T>,
        entries: &[Entry<T>],
    ) -> Dropped<T> {
        let chosen = entries.iter().find(|e| current == Some(e.value));
        let text = if self.actions {
            self.label
        } else {
            chosen.map_or(self.placeholder, |e| &e.label)
        };
        let galley = ui
            .painter()
            .layout_no_wrap(text.to_owned(), theme::font(), TEXT);
        let width = self.width.unwrap_or_else(|| {
            let line = ui.layout().is_horizontal();
            if self.actions || line {
                galley.size().x + if self.plain { 20.0 } else { 34.0 }
            } else {
                ui.available_width()
            }
        });
        let width = width.min(ui.available_width().max(60.0));
        let (_, rect) = ui.allocate_space(egui::vec2(width, ROW));
        let id = ui.make_persistent_id(("dropdown", self.label));
        let response = ui.interact(rect, id, Sense::click());
        let name = if self.actions {
            self.label.to_owned()
        } else {
            format!("{}: {text}", self.label)
        };
        response.widget_info(|| WidgetInfo::labeled(WidgetType::ComboBox, ui.is_enabled(), &name));
        if ui.is_rect_visible(rect) {
            let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
            let lit = response.hovered() || response.has_focus();
            if !self.actions {
                painter.rect_filled(rect, ROUND, WELL);
                if lit {
                    let stroke = egui::Stroke::new(1.0, EDGE);
                    painter.rect_stroke(rect, ROUND, stroke, egui::StrokeKind::Inside);
                }
            } else if lit {
                painter.rect_filled(rect, ROUND, HOVER);
            }
            let words = egui::Rect::from_min_max(
                rect.min + egui::vec2(if self.plain { 10.0 } else { 8.0 }, 0.0),
                rect.max - egui::vec2(if self.plain { 0.0 } else { 20.0 }, 0.0),
            );
            let at = egui::pos2(words.left(), words.center().y - galley.size().y / 2.0);
            painter
                .with_clip_rect(words.intersect(ui.clip_rect()))
                .galley(at, galley, TEXT);
            let mark = egui::Rect::from_center_size(
                egui::pos2(rect.right() - 12.0, rect.center().y),
                egui::Vec2::splat(14.0),
            );
            let stroke = egui::Stroke::new(1.3, TEXT);
            if !self.plain {
                icons::draw(&painter, mark, Mark::Down.path(), stroke);
            }
            focus_ring(ui, &response);
        }
        let popup = egui::Popup::default_response_id(&response);
        let was_open = egui::Popup::is_id_open(ui.ctx(), popup);
        if !self.hint.is_empty() && !was_open {
            Tip::new(self.label).hint(self.hint).on(&response);
        }
        let by_keyboard = response.has_focus();
        if by_keyboard && !was_open {
            // Or else the arrow would lead to the control below.
            let vertical_arrows = true;
            let filter = egui::EventFilter {
                vertical_arrows,
                ..Default::default()
            };
            ui.memory_mut(|m| m.set_focus_lock_filter(id, filter));
            if ui.input(|i| i.key_pressed(Key::ArrowDown)) {
                egui::Popup::open_id(ui.ctx(), popup);
            }
        }
        let (keyboard_id, start_id) = (popup.with("keyboard"), popup.with("start"));
        if !was_open {
            ui.data_mut(|d| d.insert_temp(keyboard_id, by_keyboard));
            ui.data_mut(|d| d.insert_temp(start_id, true));
        }
        let picked = egui::Popup::menu(&response).gap(2.0).show(|ui| {
            // A frame that only measures the list cannot give it the keyboard.
            let start =
                !ui.is_sizing_pass() && ui.data_mut(|d| d.remove_temp::<bool>(start_id)).is_some();
            let picked = list(ui, current, entries, rect.width(), self.actions, start);
            if !self.note.is_empty() {
                ui.set_max_width(ui.min_rect().width());
                super::hint(ui, self.note);
            }
            picked
        });
        let opened = picked.is_some() && !was_open;
        let picked = picked.and_then(|shown| shown.inner);
        // The keyboard goes back to where it was.
        if was_open && !egui::Popup::is_id_open(ui.ctx(), popup) {
            let by_keyboard = ui.data(|d| d.get_temp(keyboard_id)).unwrap_or(false);
            if by_keyboard {
                response.request_focus();
            }
        }
        Dropped { picked, opened }
    }
}

/// The entries of an open list, with arrow keys and letters.
pub(super) fn list<T: Copy + PartialEq>(
    ui: &mut Ui,
    current: Option<T>,
    entries: &[Entry<T>],
    at_least: f32,
    actions: bool,
    start: bool,
) -> Option<T> {
    let font = theme::font();
    let measure = |ui: &Ui, text: &str| {
        let galley = ui
            .painter()
            .layout_no_wrap(text.to_owned(), font.clone(), TEXT);
        galley.size().x
    };
    let widest = entries
        .iter()
        .map(|e| {
            let key = if e.key.is_empty() {
                0.0
            } else {
                measure(ui, e.key) + 18.0
            };
            measure(ui, &e.label) + key
        })
        .fold(at_least - 6.0 - 30.0, f32::max);
    let width = widest + 30.0;
    let ids: Vec<Id> = (0..entries.len()).map(|i| ui.id().with(i)).collect();
    if start {
        let start = entries.iter().position(|e| current == Some(e.value));
        let start = start.or_else(|| entries.iter().position(|e| e.enabled));
        if let Some(start) = start {
            ui.memory_mut(|m| m.request_focus(ids[start]));
        }
    }
    let focused = ui.memory(|m| m.focused());
    let focused = focused.and_then(|id| ids.iter().position(|i| *i == id));
    let moved = focused.and_then(|at| move_to(ui, at, entries));
    if let Some(focused) = focused {
        let filter = egui::EventFilter {
            horizontal_arrows: true,
            vertical_arrows: true,
            ..Default::default()
        };
        ui.memory_mut(|m| m.set_focus_lock_filter(ids[focused], filter));
    }
    if let Some(moved) = moved {
        ui.memory_mut(|m| m.request_focus(ids[moved]));
    }
    let mut picked = None;
    let tallest = (ui.ctx().content_rect().height() - 24.0).max(80.0);
    ui.set_max_height(tallest);
    egui::ScrollArea::vertical()
        .max_height(tallest)
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for (i, entry) in entries.iter().enumerate() {
                if entry.line {
                    let (_, rect) = ui.allocate_space(egui::vec2(width, 7.0));
                    let stroke = egui::Stroke::new(1.0, EDGE);
                    ui.painter()
                        .hline(rect.x_range().shrink(4.0), rect.center().y, stroke);
                }
                let (_, rect) = ui.allocate_space(egui::vec2(width, 25.0));
                let sense = if entry.enabled {
                    Sense::click()
                } else {
                    Sense::hover()
                };
                let response = ui.interact(rect, ids[i], sense);
                let on = !actions && current == Some(entry.value);
                response.widget_info(|| {
                    if actions {
                        WidgetInfo::labeled(WidgetType::Button, entry.enabled, &*entry.label)
                    } else {
                        let kind = WidgetType::SelectableLabel;
                        WidgetInfo::selected(kind, entry.enabled, on, &*entry.label)
                    }
                });
                if moved == Some(i) || (start && on) {
                    response.scroll_to_me(None);
                }
                let lit = entry.enabled && (response.hovered() || response.has_focus());
                let (fill, color) = match (on, lit) {
                    (true, _) => (ACCENT, ON_ACCENT),
                    (_, true) => (HOVER, TEXT),
                    _ => (egui::Color32::TRANSPARENT, TEXT),
                };
                let color = if entry.enabled {
                    color
                } else {
                    color.gamma_multiply(0.45)
                };
                let painter = ui.painter();
                painter.rect_filled(rect, 2.0, fill);
                let left = egui::pos2(rect.left() + 8.0, rect.center().y);
                let middle = egui::Align2::LEFT_CENTER;
                painter.text(left, middle, &entry.label, font.clone(), color);
                if !entry.key.is_empty() {
                    let right = egui::pos2(rect.right() - 8.0, rect.center().y);
                    let color = if on { ON_ACCENT } else { MUTED };
                    let end = egui::Align2::RIGHT_CENTER;
                    painter.text(right, end, entry.key, font.clone(), color);
                }
                if response.clicked() {
                    ui.close();
                    if actions || !on {
                        picked = Some(entry.value);
                    }
                }
            }
        });
    picked
}

/// The entry that a key leads to.
fn move_to<T>(ui: &Ui, at: usize, entries: &[Entry<T>]) -> Option<usize> {
    let open: Vec<usize> = (0..entries.len()).filter(|i| entries[*i].enabled).collect();
    let place = open.iter().position(|i| *i == at);
    let step = |by: isize| {
        let place = place.map_or(0, |p| p as isize + by);
        open.get(place.rem_euclid(open.len().max(1) as isize) as usize)
    };
    let (key, letter) = ui.input(|i| {
        let key = [Key::ArrowDown, Key::ArrowUp, Key::Home, Key::End];
        let key = key.into_iter().find(|key| i.key_pressed(*key));
        let letter = i.events.iter().find_map(|event| match event {
            egui::Event::Text(text) if !text.trim().is_empty() => Some(text.to_lowercase()),
            _ => None,
        });
        (key, letter)
    });
    match key {
        Some(Key::ArrowDown) => return step(1).copied(),
        Some(Key::ArrowUp) => return step(-1).copied(),
        Some(Key::Home) => return open.first().copied(),
        Some(Key::End) => return open.last().copied(),
        _ => {}
    }
    let letter = letter?;
    let split = place.map_or(0, |p| p + 1);
    let next = open[split..].iter().chain(&open[..split]);
    next.copied()
        .find(|i| entries[*i].label.to_lowercase().starts_with(&letter))
}
