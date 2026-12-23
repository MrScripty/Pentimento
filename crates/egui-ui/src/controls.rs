use crate::egui;
use pentimento_ipc::{PaintCommand, PaintOperation, SculptCommand, SculptOperation, UiToBevy};
use std::ops::RangeInclusive;

pub(crate) fn paint(commands: &mut Vec<UiToBevy>, command: PaintCommand) {
    commands.push(UiToBevy::PaintCommand(command));
}
pub(crate) fn sculpt(commands: &mut Vec<UiToBevy>, command: SculptCommand) {
    commands.push(UiToBevy::SculptCommand(command));
}
pub(crate) fn paint_layer(commands: &mut Vec<UiToBevy>, operation: PaintOperation) {
    paint(commands, PaintCommand::Operation { operation });
}
pub(crate) fn sculpt_object(commands: &mut Vec<UiToBevy>, operation: SculptOperation) {
    sculpt(commands, SculptCommand::Operation { operation });
}

pub(crate) fn button(ui: &mut egui::Ui, enabled: bool, label: &str) -> bool {
    ui.add_enabled(enabled, egui::Button::new(label)).clicked()
}
pub(crate) fn check(ui: &mut egui::Ui, value: bool, label: &str) -> Option<bool> {
    let mut edited = value;
    ui.checkbox(&mut edited, label).changed().then_some(edited)
}
pub(crate) fn slider(
    ui: &mut egui::Ui,
    value: f32,
    range: RangeInclusive<f32>,
    label: &str,
) -> Option<f32> {
    let mut edited = value;
    ui.add(egui::Slider::new(&mut edited, range).text(label))
        .changed()
        .then_some(edited)
}
/// A slider for a share from 0 to 1, shown in percent.
pub(crate) fn percent(
    ui: &mut egui::Ui,
    value: f32,
    range: RangeInclusive<f32>,
    label: &str,
) -> Option<f32> {
    slider(ui, (value * 100.0).round(), range, &format!("{label} %")).map(|v| v / 100.0)
}
/// A slider that gives small values more room.
pub(crate) fn wide_slider(
    ui: &mut egui::Ui,
    value: f32,
    range: RangeInclusive<f32>,
    label: &str,
) -> Option<f32> {
    let mut edited = value;
    ui.add(
        egui::Slider::new(&mut edited, range)
            .logarithmic(true)
            .text(label),
    )
    .changed()
    .then_some(edited)
}

/// Controls that stay together on one row. egui wraps single widgets only, so
/// the group starts a new row itself when its last known width no longer fits.
fn group<R>(ui: &mut egui::Ui, label: &str, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let id = ui.id().with(("group", label));
    let known = ui.data(|data| data.get_temp::<f32>(id));
    let room = ui.available_size_before_wrap().x;
    if ui.layout().main_wrap()
        && known.is_some_and(|width| width > room)
        && ui.cursor().left() > ui.max_rect().left()
    {
        ui.end_row();
    }
    let shown = ui.push_id(label, |ui| ui.horizontal(add).inner);
    let width = shown.response.rect.width();
    if known != Some(width) {
        ui.data_mut(|data| data.insert_temp(id, width));
        ui.ctx().request_repaint();
    }
    shown.inner
}

/// A labelled menu of fixed choices.
pub(crate) fn choose<T: Copy + PartialEq>(
    ui: &mut egui::Ui,
    label: &str,
    current: T,
    options: impl IntoIterator<Item = (T, &'static str)>,
) -> Option<T> {
    let options: Vec<_> = options.into_iter().collect();
    let shown = options
        .iter()
        .find(|(value, _)| *value == current)
        .map_or("", |(_, name)| name);
    let mut chosen = None;
    group(ui, label, |ui| {
        ui.label(label);
        egui::ComboBox::from_id_salt(label)
            .selected_text(shown)
            .show_ui(ui, |ui| {
                for (value, name) in options {
                    if ui.selectable_label(value == current, name).clicked() && value != current {
                        chosen = Some(value);
                    }
                }
            });
    });
    chosen
}

/// Choices side by side.
pub(crate) fn pick<T: Copy + PartialEq>(
    ui: &mut egui::Ui,
    current: T,
    options: impl IntoIterator<Item = (T, &'static str)>,
) -> Option<T> {
    let mut chosen = None;
    for (value, name) in options {
        if ui.selectable_label(value == current, name).clicked() && value != current {
            chosen = Some(value);
        }
    }
    chosen
}

pub(crate) fn mirror(ui: &mut egui::Ui, axes: [bool; 3], flat: bool) -> Option<[bool; 3]> {
    let mut edited = axes;
    group(ui, "Mirror", |ui| {
        ui.label("Mirror");
        for (axis, name) in ["X", "Y", "Z"]
            .iter()
            .enumerate()
            .take(if flat { 2 } else { 3 })
        {
            if ui.selectable_label(axes[axis], *name).clicked() {
                edited[axis] = !edited[axis];
            }
        }
    });
    (edited != axes).then_some(edited)
}

/// A bounded, labelled numeric control.
pub(crate) fn toolbar_value(
    ui: &mut egui::Ui,
    value: f32,
    range: RangeInclusive<f32>,
    label: &str,
) -> Option<f32> {
    let mut edited = value;
    group(ui, label, |ui| {
        ui.label(label);
        ui.add(
            egui::DragValue::new(&mut edited)
                .range(range)
                .speed(0.1)
                .max_decimals(2),
        )
        .changed()
        .then_some(edited)
    })
}
pub(crate) fn toolbar_percent(ui: &mut egui::Ui, value: f32, label: &str) -> Option<f32> {
    toolbar_value(ui, value * 100.0, 0.0..=100.0, &format!("{label} %")).map(|v| v / 100.0)
}

/// Where a tool of the strip is drawn and pressed.
pub(crate) fn tool_id(label: &str) -> egui::Id {
    egui::Id::new(("tool strip", label))
}

/// A square button with the outline of a tool.
pub(crate) fn tool_button(
    ui: &mut egui::Ui,
    selected: bool,
    label: &str,
    hint: &str,
    shortcut: Option<&str>,
    icon: &str,
) -> bool {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(36.0, 34.0), egui::Sense::hover());
    let response = ui.interact(rect, tool_id(label), egui::Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::Button, ui.is_enabled(), selected, label)
    });
    let visuals = ui.style().interact_selectable(&response, selected);
    if selected || response.hovered() || response.has_focus() {
        ui.painter()
            .rect_filled(rect, visuals.corner_radius, visuals.bg_fill);
    }
    let color = if ui.is_enabled() {
        visuals.text_color()
    } else {
        ui.visuals().weak_text_color()
    };
    crate::icons::draw(
        ui.painter(),
        rect.shrink(6.0),
        icon,
        egui::Stroke::new(1.5, color),
    );
    let clicked = response.clicked();
    response.on_hover_ui(|ui| {
        ui.strong(match shortcut {
            Some(key) => format!("{label} ({key})"),
            None => label.into(),
        });
        ui.label(hint);
    });
    clicked
}
