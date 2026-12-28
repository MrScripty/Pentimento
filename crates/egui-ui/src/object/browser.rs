//! Searchable scene objects and a precise transform editor. Only visible
//! rows are laid out, including when many imported objects share a name.
use crate::{
    asks::Asks,
    egui::{self, Ui, WidgetInfo, WidgetType},
    icons::Mark,
    state::EguiUiSnapshot,
    theme::{self, ACTIVE, HOVER, MUTED, ROUND, ROW, STRONG, TEXT},
    widgets::{
        IconButton, Section, TextAnswer, Tip, action_grid, hint, name_field, select_all, text_field,
    },
};
use glam::{EulerRot, Quat};
use pentimento_frontend_core::NativeObjects;
use pentimento_ipc::{CameraCommand, ObjectCommand, SceneObject, Transform3D, UiToBevy};

#[derive(Default)]
pub(crate) struct Browser {
    watching: bool,
    visible: bool,
    generation: Option<String>,
    filter: String,
    revision: Option<u64>,
    matches: Vec<String>,
    edit: Option<Placement>,
    shown: std::ops::Range<usize>,
}

// Compare a decimal suffix as a number without requiring it to fit an integer.
fn ordering(id: &str) -> (&str, usize, &str, &str) {
    let prefix = id.trim_end_matches(|ch: char| ch.is_ascii_digit());
    let digits = id[prefix.len()..].trim_start_matches('0');
    (prefix, digits.len(), digits, id)
}

fn send(asks: &mut Asks, objects: &NativeObjects, command: ObjectCommand) {
    if let Some(command) = objects.edit(command) {
        asks.send(command);
    }
}

impl Browser {
    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        state: &EguiUiSnapshot,
        find: bool,
        asks: &mut Asks,
    ) {
        let objects = &state.objects;
        if self.generation.as_ref() != Some(&state.project.generation) {
            self.filter.clear();
            self.edit = None;
            self.revision = None;
            self.generation = Some(state.project.generation.clone());
        }
        let note = if self.watching && objects.generation.is_some() {
            format!(
                "{} selected / {}",
                objects.selected.len(),
                objects.rows.len()
            )
        } else {
            if cfg!(target_os = "macos") {
                "⌘ F"
            } else {
                "Ctrl+F"
            }
            .into()
        };
        Section::new("Objects")
            .closed()
            .note(&note)
            .reveal(find)
            .show(ui, |ui| {
                self.visible = true;
                ui.push_id(&state.project.generation, |ui| {
                    self.contents(ui, objects, find, asks);
                });
            });
    }

    /// Runs even after a mode switch, when the Object dock no longer draws.
    pub(crate) fn end_frame(&mut self, snapshot: &mut EguiUiSnapshot, asks: &mut Asks) {
        let visible = std::mem::take(&mut self.visible);
        if self.watching != visible {
            asks.send(UiToBevy::WatchObjects { enabled: visible });
            self.watching = visible;
            if !visible {
                self.edit = None;
                self.matches = Vec::new();
                self.revision = None;
                snapshot.objects = Default::default();
            }
        }
    }

    fn contents(&mut self, ui: &mut Ui, objects: &NativeObjects, find: bool, asks: &mut Asks) {
        let field = ui.add(
            egui::TextEdit::singleline(&mut self.filter)
                .hint_text("Find by name or ID")
                .desired_width(f32::INFINITY),
        );
        name_field(ui, field.id, "Find objects");
        if find {
            field.request_focus();
            select_all(ui.ctx(), field.id, self.filter.chars().count());
            field.scroll_to_me(Some(egui::Align::Center));
        }
        if objects.generation != self.generation {
            hint(ui, "Loading objects…");
            return;
        }
        if field.changed() || self.revision != Some(objects.names_revision) {
            self.revision = Some(objects.names_revision);
            let query = self.filter.trim().to_lowercase();
            self.matches.clear();
            self.matches.extend(
                objects
                    .rows
                    .values()
                    .filter(|row| {
                        query.is_empty()
                            || row.name.to_lowercase().contains(&query)
                            || row.id.to_lowercase().contains(&query)
                    })
                    .map(|row| row.id.clone()),
            );
            self.matches
                .sort_unstable_by(|a, b| ordering(a).cmp(&ordering(b)));
        }
        if field.lost_focus()
            && ui.input(|i| i.key_pressed(egui::Key::Enter))
            && let Some(first) = self.matches.first()
        {
            send(asks, objects, objects.select(first, false));
        }
        if self.matches.is_empty() {
            hint(
                ui,
                if objects.rows.is_empty() {
                    "No objects in this scene."
                } else {
                    "No matching objects."
                },
            );
        } else {
            ui.scope(|ui| {
                ui.spacing_mut().item_spacing.y = 1.;
                let mut area = egui::ScrollArea::vertical()
                    .id_salt("object-list")
                    .max_height(6. * (ROW + 1.))
                    .auto_shrink([false, true]);
                if field.changed() {
                    area = area.vertical_scroll_offset(0.);
                } else if let Some(item) = objects.single()
                    && self.edit.as_ref().is_none_or(|edit| edit.id != item.id)
                    && let Ok(index) = self
                        .matches
                        .binary_search_by(|id| ordering(id).cmp(&ordering(&item.id)))
                    && !self.shown.contains(&index)
                {
                    let offset = index
                        .saturating_sub(2)
                        .min(self.matches.len().saturating_sub(6));
                    area = area.vertical_scroll_offset(offset as f32 * (ROW + 1.));
                }
                area.show_rows(ui, ROW, self.matches.len(), |ui, range| {
                    self.shown = range.clone();
                    for id in &self.matches[range] {
                        let Some(item) = objects.rows.get(id) else {
                            continue;
                        };
                        ui.push_id(id, |ui| row(ui, objects, item, asks));
                    }
                });
            });
        }
        let actions = [
            ("Select matches", !self.matches.is_empty()),
            ("Frame selection", !objects.selected.is_empty()),
        ];
        match action_grid(ui, 2, &actions) {
            Some(0) => send(
                asks,
                objects,
                ObjectCommand::Select {
                    ids: self.matches.clone(),
                },
            ),
            Some(1) => asks.send(UiToBevy::CameraCommand(CameraCommand::Frame)),
            _ => {}
        }
        let Some(item) = objects.single() else {
            self.edit = None;
            hint(
                ui,
                "Shift-click to select more. Select one object to edit its name and transform.",
            );
            return;
        };
        ui.push_id(&item.id, |ui| {
            if let TextAnswer::Entered(name) =
                text_field(ui, "Object name", &item.name, ui.available_width(), false)
                && name != item.name
            {
                send(
                    asks,
                    objects,
                    ObjectCommand::Rename {
                        id: item.id.clone(),
                        name,
                    },
                );
            }
            if self
                .edit
                .as_ref()
                .is_none_or(|e| e.id != item.id || e.original != item.transform)
            {
                self.edit = Some(Placement::new(item));
            }
            if let Some(edit) = self.edit.as_mut() {
                edit.show(ui, objects, asks);
            }
        });
    }
}

fn row(ui: &mut Ui, objects: &NativeObjects, item: &SceneObject, asks: &mut Asks) {
    let selected = objects.selected.contains(&item.id);
    let (_, rect) = ui.allocate_space(egui::vec2(ui.available_width(), ROW));
    let (eye, label) = rect.split_left_right_at_x(rect.left() + ROW);
    let response = ui.interact(label, ui.make_persistent_id("select"), egui::Sense::click());
    let name = format!("{} ({})", item.name, item.id);
    response.widget_info(|| {
        WidgetInfo::selected(
            WidgetType::SelectableLabel,
            true,
            selected,
            format!("Select {name}"),
        )
    });
    if selected || response.hovered() || response.has_focus() {
        ui.painter()
            .rect_filled(rect, ROUND, if selected { ACTIVE } else { HOVER });
    }
    let (icon, verb) = if item.visible {
        (Mark::Eye, "Hide")
    } else {
        (Mark::ClosedEye, "Show")
    };
    let toggle = format!("{verb} {name}");
    if IconButton::new(icon, &toggle)
        .show_at(ui, eye, ui.make_persistent_id("eye"))
        .clicked()
    {
        send(
            asks,
            objects,
            ObjectCommand::SetVisibility {
                id: item.id.clone(),
                visible: !item.visible,
            },
        );
    }
    let color = if !item.visible {
        MUTED
    } else if selected {
        STRONG
    } else {
        TEXT
    };
    let painter = ui.painter().with_clip_rect(label.intersect(ui.clip_rect()));
    let id = painter.layout_no_wrap(item.id.clone(), theme::font(), MUTED);
    let width = id.size().x.min(label.width() * 0.42);
    let (title, side) = label.split_left_right_at_x(label.right() - width - 7.);
    painter
        .with_clip_rect(title.shrink(2.).intersect(painter.clip_rect()))
        .text(
            title.left_center() + egui::vec2(4., 0.),
            egui::Align2::LEFT_CENTER,
            &item.name,
            theme::font(),
            color,
        );
    painter
        .with_clip_rect(side.intersect(painter.clip_rect()))
        .galley(
            side.right_center() - egui::vec2(id.size().x + 4., id.size().y / 2.),
            id,
            MUTED,
        );
    Tip::new(&name)
        .hint("Shift-click to extend the selection. Double-click to frame.")
        .on(&response);
    if response.clicked() {
        let extend = ui.input(|i| i.modifiers.shift || i.modifiers.command);
        send(asks, objects, objects.select(&item.id, extend));
        if response.double_clicked() && !extend {
            asks.send(UiToBevy::CameraCommand(CameraCommand::Frame));
        }
    }
}

struct Placement {
    id: String,
    original: Transform3D,
    position: [f32; 3],
    rotation: [f32; 3],
    scale: [f32; 3],
}

fn degrees(rotation: [f32; 4]) -> [f32; 3] {
    let (x, y, z) = Quat::from_array(rotation).to_euler(EulerRot::XYZ);
    [x, y, z].map(|v| if v == 0. { 0. } else { v.to_degrees() })
}

impl Placement {
    fn new(item: &SceneObject) -> Self {
        Self {
            id: item.id.clone(),
            original: item.transform.clone(),
            position: item.transform.position,
            rotation: degrees(item.transform.rotation),
            scale: item.transform.scale,
        }
    }
    fn value(&self) -> Transform3D {
        let rotation = if self.rotation == degrees(self.original.rotation) {
            self.original.rotation
        } else {
            let [x, y, z] = self.rotation.map(f32::to_radians);
            Quat::from_euler(EulerRot::XYZ, x, y, z)
                .normalize()
                .to_array()
        };
        Transform3D {
            position: self.position,
            rotation,
            scale: self.scale,
        }
    }
    fn show(&mut self, ui: &mut Ui, objects: &NativeObjects, asks: &mut Asks) {
        axes(ui, "Position", "m", &mut self.position, 0.01);
        axes(ui, "Rotation", "°", &mut self.rotation, 0.5);
        axes(ui, "Scale", "", &mut self.scale, 0.01);
        let valid = self.scale.iter().all(|v| *v != 0.)
            && self
                .position
                .iter()
                .chain(&self.scale)
                .chain(&self.rotation)
                .all(|v| v.is_finite());
        if !valid {
            hint(ui, "Use finite numbers and nonzero scale on every axis.");
        }
        let changed = valid && self.original != self.value();
        match action_grid(
            ui,
            2,
            &[("Apply transform", changed), ("Revert", !valid || changed)],
        ) {
            Some(0) => send(
                asks,
                objects,
                ObjectCommand::Transform {
                    id: self.id.clone(),
                    transform: self.value(),
                },
            ),
            Some(1) => {
                self.position = self.original.position;
                self.rotation = degrees(self.original.rotation);
                self.scale = self.original.scale;
            }
            _ => {}
        }
    }
}

fn axes(ui: &mut Ui, title: &str, unit: &str, values: &mut [f32; 3], speed: f32) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 3.;
        ui.add_sized([56., ROW], egui::Label::new(title));
        let width = ((ui.available_width() - 6.) / 3.).max(26.);
        for (axis, value) in ["X", "Y", "Z"].into_iter().zip(values) {
            let name = format!("{title} {axis}");
            let response = ui.add_sized(
                [width, ROW],
                egui::DragValue::new(value)
                    .speed(speed)
                    .prefix(format!("{axis} "))
                    .suffix(unit)
                    .update_while_editing(false),
            );
            name_field(ui, response.id, &name);
            response.on_hover_text(name);
        }
    });
}
