//! Controls that every section shares. They look and behave like those of the Svelte
//! workspace: they show the accepted value, tell what the user asked for, and never
//! change anything themselves.
use crate::{
    egui::{self, Response, Sense, Ui, WidgetInfo, WidgetType},
    icons::{self, Mark},
    theme::{self, ACCENT, HOVER, MUTED, ON_ACCENT, ROUND, ROW, STRONG, TEXT, WELL},
};

mod color;
mod dropdown;
mod section;
mod slider;

pub(crate) use color::{
    Swatch, gradient, hex_field, hue_field, remember_hsv, remembered_hsv, shown,
};
pub(crate) use dropdown::{Dropdown, Entry};
pub(crate) use section::{Card, Section};
pub(crate) use slider::Slider;

/// What a control explains when the pointer rests on it.
#[derive(Clone, Copy, Default)]
pub(crate) struct Tip<'a> {
    pub(crate) title: &'a str,
    pub(crate) key: &'a str,
    pub(crate) hint: &'a str,
}
impl<'a> Tip<'a> {
    pub(crate) fn new(title: &'a str) -> Self {
        Self {
            title,
            ..Self::default()
        }
    }
    pub(crate) fn hint(self, hint: &'a str) -> Self {
        Self { hint, ..self }
    }
    pub(crate) fn key(self, key: &'a str) -> Self {
        Self { key, ..self }
    }
    pub(crate) fn on(self, response: &Response) {
        if self.title.is_empty() || !response.contains_pointer() {
            return;
        }
        let mut tooltip = if response.enabled() {
            egui::Tooltip::for_enabled(response)
        } else {
            egui::Tooltip::for_disabled(response)
        };
        let frame = egui::Frame::popup(&response.ctx.global_style())
            .fill(theme::TOOLTIP)
            .inner_margin(egui::Margin::symmetric(10, 7));
        tooltip.popup = tooltip.popup.frame(frame);
        tooltip.show(|ui| {
            ui.set_max_width(220.0);
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.horizontal(|ui| {
                ui.colored_label(theme::STRONG, self.title);
                if !self.key.is_empty() {
                    ui.colored_label(MUTED, self.key);
                }
            });
            if !self.hint.is_empty() {
                ui.colored_label(MUTED, self.hint);
            }
        });
    }
}

/// Adds controls in a place that was allocated before. Unlike `Ui::scope_builder`, what
/// follows goes on below that place, however small the controls are. Gives their area, too.
pub(crate) fn within<R>(
    ui: &mut Ui,
    place: egui::Rect,
    layout: egui::Layout,
    contents: impl FnOnce(&mut Ui) -> R,
) -> (R, egui::Rect) {
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(place).layout(layout));
    let inner = contents(&mut child);
    (inner, child.min_rect())
}

/// Words that stand out. The font has one weight, so they are drawn a little wider.
pub(crate) fn title(ui: &mut Ui, text: &str) {
    let rect = ui.colored_label(theme::STRONG, text).rect;
    let start = egui::Align2::LEFT_CENTER;
    theme::bold(ui.painter(), rect.left_center(), start, text, theme::STRONG);
}

/// Grey text that explains something, over as many lines as it needs.
pub(crate) fn hint(ui: &mut Ui, text: impl Into<String>) {
    ui.colored_label(MUTED, text.into());
}
/// Something the renderer has to say about the work at hand.
pub(crate) fn notice(ui: &mut Ui, text: &str) {
    egui::Frame::NONE
        .fill(theme::ACTIVE)
        .corner_radius(ROUND)
        .inner_margin(egui::Margin::symmetric(8, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(text);
        });
}

/// A button over the whole width.
pub(crate) fn wide_action(ui: &mut Ui, enabled: bool, label: &str) -> bool {
    wide_button(ui, enabled, egui::Button::new(label)).clicked()
}
pub(crate) fn wide_button(ui: &mut Ui, enabled: bool, button: egui::Button) -> Response {
    let size = egui::vec2(ui.available_width(), ROW);
    let layout = egui::Layout::top_down_justified(egui::Align::Center);
    ui.allocate_ui_with_layout(size, layout, |ui| {
        ui.add_enabled(enabled, button.min_size(size))
    })
    .inner
}
/// The most important button of a card.
pub(crate) fn strong_action(ui: &mut Ui, enabled: bool, label: &str) -> bool {
    let text = egui::RichText::new(label).color(ON_ACCENT);
    wide_button(ui, enabled, egui::Button::new(text).fill(ACCENT)).clicked()
}
/// A button that stays down while something is on.
pub(crate) fn toggle_action(ui: &mut Ui, on: bool, label: &str) -> bool {
    ui.add(egui::Button::new(label).selected(on)).clicked()
}
/// Buttons in even columns. Gives the index of the pressed one.
pub(crate) fn action_grid(ui: &mut Ui, columns: usize, actions: &[(&str, bool)]) -> Option<usize> {
    let gap = 4.0;
    let width = (ui.available_width() - gap * (columns as f32 - 1.0)) / columns as f32;
    let mut pressed = None;
    for (row, line) in actions.chunks(columns).enumerate() {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            ui.spacing_mut().button_padding.x = 4.0;
            for (column, (label, enabled)) in line.iter().enumerate() {
                let button = egui::Button::new(*label).truncate();
                let button = button.min_size(egui::vec2(width, ROW));
                ui.scope(|ui| {
                    ui.set_max_width(width);
                    if ui.add_enabled(*enabled, button).clicked() {
                        pressed = Some(row * columns + column);
                    }
                });
            }
        });
    }
    pressed
}

/// How a small button looks at the moment.
fn paint_state(ui: &Ui, response: &Response, on: bool) -> egui::Color32 {
    let rect = response.rect;
    let painter = ui.painter();
    let lit = response.enabled() && (response.hovered() || response.has_focus());
    if on {
        painter.rect_filled(rect, ROUND, ACCENT);
    } else if lit {
        painter.rect_filled(rect, ROUND, HOVER);
    }
    focus_ring(ui, response);
    let color = if on { ON_ACCENT } else { TEXT };
    theme::faded(ui, response.enabled(), color)
}
/// Shows which control has the keyboard.
pub(crate) fn focus_ring(ui: &Ui, response: &Response) {
    if response.has_focus() {
        let stroke = egui::Stroke::new(1.5, ACCENT);
        let inside = egui::StrokeKind::Inside;
        ui.painter()
            .rect_stroke(response.rect, ROUND, stroke, inside);
    }
}

/// A square button with a mark. `on` makes it a switch.
pub(crate) struct IconButton<'a> {
    name: &'a str,
    path: &'a str,
    on: Option<bool>,
    lit: bool,
    boxed: bool,
    enabled: bool,
    size: egui::Vec2,
    icon: f32,
    sense: Sense,
    tip: Tip<'a>,
}
impl<'a> IconButton<'a> {
    pub(crate) fn new(mark: Mark, name: &'a str) -> Self {
        Self::of(mark.path(), name)
    }
    pub(crate) fn of(path: &'a str, name: &'a str) -> Self {
        Self {
            name,
            path,
            on: None,
            lit: true,
            boxed: false,
            enabled: true,
            size: egui::Vec2::splat(ROW),
            icon: 17.0,
            sense: Sense::click(),
            tip: Tip::new(name),
        }
    }
    pub(crate) fn on(self, on: bool) -> Self {
        let on = Some(on);
        Self { on, ..self }
    }
    /// Stands out like a button with words.
    pub(crate) fn boxed(self) -> Self {
        Self {
            boxed: true,
            ..self
        }
    }
    /// A switch whose mark already tells its state.
    pub(crate) fn quiet(self) -> Self {
        Self { lit: false, ..self }
    }
    pub(crate) fn enabled(self, enabled: bool) -> Self {
        Self { enabled, ..self }
    }
    pub(crate) fn size(self, width: f32, height: f32, icon: f32) -> Self {
        let size = egui::vec2(width, height);
        Self { size, icon, ..self }
    }
    pub(crate) fn sense(self, sense: Sense) -> Self {
        Self { sense, ..self }
    }
    pub(crate) fn tip(self, tip: Tip<'a>) -> Self {
        Self { tip, ..self }
    }
    pub(crate) fn show(self, ui: &mut Ui) -> Response {
        let (_, rect) = ui.allocate_space(self.size);
        let id = ui.make_persistent_id(("icon", self.name));
        self.show_at(ui, rect, id)
    }
    pub(crate) fn show_at(self, ui: &mut Ui, rect: egui::Rect, id: egui::Id) -> Response {
        let enabled = self.enabled && ui.is_enabled();
        let layout = *ui.layout();
        let (response, _) = within(ui, rect, layout, |ui| {
            if !enabled {
                ui.disable();
            }
            ui.interact(rect, id, self.sense)
        });
        response.widget_info(|| match self.on {
            Some(on) => WidgetInfo::selected(WidgetType::Button, enabled, on, self.name),
            None => WidgetInfo::labeled(WidgetType::Button, enabled, self.name),
        });
        if ui.is_rect_visible(rect) {
            if self.boxed {
                ui.painter().rect_filled(rect, ROUND, theme::RAISED);
            }
            let color = paint_state(ui, &response, self.lit && self.on == Some(true));
            let color = if self.enabled {
                color
            } else {
                theme::faded(ui, false, TEXT)
            };
            let place = egui::Rect::from_center_size(rect.center(), egui::Vec2::splat(self.icon));
            icons::draw(
                ui.painter(),
                place,
                self.path,
                egui::Stroke::new(1.3, color),
            );
        }
        self.tip.on(&response);
        response
    }
    pub(crate) fn clicked(self, ui: &mut Ui) -> bool {
        self.show(ui).clicked()
    }
}

/// A box that keeps showing the accepted value until a new one is reported.
pub(crate) fn check(ui: &mut Ui, label: &str, checked: bool, hint: &str) -> Option<bool> {
    let galley = ui
        .painter()
        .layout_no_wrap(label.into(), theme::font(), TEXT);
    let size = egui::vec2((24.0 + galley.size().x).min(ui.available_width()), 24.0);
    let (_, rect) = ui.allocate_space(size);
    let response = ui.interact(
        rect,
        ui.make_persistent_id(("check", label)),
        Sense::click(),
    );
    response.widget_info(|| {
        WidgetInfo::selected(WidgetType::Checkbox, ui.is_enabled(), checked, label)
    });
    let left = egui::pos2(rect.left() + 2.0, rect.center().y);
    let mark = egui::Rect::from_min_size(left - egui::vec2(0.0, 7.5), egui::Vec2::splat(15.0));
    let (fill, edge) = if checked {
        (ACCENT, ACCENT)
    } else if response.hovered() {
        (WELL, TEXT)
    } else {
        (WELL, theme::EDGE)
    };
    let painter = ui.painter();
    let stroke = egui::Stroke::new(1.0, edge);
    painter.rect(mark, 2.5, fill, stroke, egui::StrokeKind::Inside);
    if checked {
        let at = |x: f32, y: f32| mark.min + egui::vec2(x, y);
        let line = vec![at(3.5, 7.8), at(6.4, 10.6), at(11.6, 4.6)];
        painter.add(egui::Shape::line(line, egui::Stroke::new(2.0, ON_ACCENT)));
    }
    let text = egui::pos2(mark.right() + 7.0, rect.center().y - galley.size().y / 2.0);
    let clip = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    clip.galley(text, galley, TEXT);
    focus_ring(ui, &response);
    if !hint.is_empty() {
        Tip::new(label).hint(hint).on(&response);
    }
    response.clicked().then_some(!checked)
}

/// One of a few alternatives side by side.
#[derive(Clone, Copy)]
pub(crate) struct Alternative<'a, T> {
    pub(crate) value: T,
    pub(crate) label: &'a str,
    /// Shown instead of the words, in a box of 30 by 20.
    pub(crate) path: &'a str,
    pub(crate) hint: &'a str,
    pub(crate) enabled: bool,
}
impl<'a, T> Alternative<'a, T> {
    pub(crate) fn new(value: T, label: &'a str) -> Self {
        Self {
            value,
            label,
            path: "",
            hint: "",
            enabled: true,
        }
    }
    pub(crate) fn hint(self, hint: &'a str) -> Self {
        Self { hint, ..self }
    }
    pub(crate) fn path(self, path: &'a str) -> Self {
        Self { path, ..self }
    }
    pub(crate) fn enabled(self, enabled: bool) -> Self {
        Self { enabled, ..self }
    }
}
/// Alternatives over the whole width, or as wide as their words in a line of controls.
pub(crate) fn choice<T: Copy + PartialEq>(
    ui: &mut Ui,
    group: &str,
    current: Option<T>,
    options: &[Alternative<T>],
) -> Option<T> {
    let galleys: Vec<_> = options
        .iter()
        .map(|o| {
            let on = current == Some(o.value);
            let color = if on { ON_ACCENT } else { MUTED };
            let text = if o.path.is_empty() { o.label } else { "" };
            ui.painter()
                .layout_no_wrap(text.into(), theme::font(), color)
        })
        .collect();
    let natural = |i: usize| {
        let words = galleys[i].size().x;
        let picture = if options[i].path.is_empty() {
            0.0
        } else {
            30.0
        };
        words.max(picture) + 16.0
    };
    let needed: f32 = (0..options.len()).map(natural).sum();
    let line = ui.layout().is_horizontal();
    let width = if line { needed } else { ui.available_width() };
    let (_, rect) = ui.allocate_space(egui::vec2(width, ROW));
    ui.painter().rect_filled(rect, ROUND, WELL);
    let mut chosen = None;
    let mut left = rect.left();
    for (i, option) in options.iter().enumerate() {
        let share = natural(i) / needed * width;
        let place = egui::Rect::from_min_size(egui::pos2(left, rect.top()), egui::vec2(share, ROW));
        left += share;
        let on = current == Some(option.value);
        let enabled = option.enabled && ui.is_enabled();
        let id = ui.make_persistent_id((group, option.label));
        let sense = if enabled {
            Sense::click()
        } else {
            Sense::hover()
        };
        let response = ui.interact(place, id, sense);
        response.widget_info(|| {
            WidgetInfo::selected(WidgetType::RadioButton, enabled, on, option.label)
        });
        let color = if on {
            ui.painter().rect_filled(place, ROUND, ACCENT);
            ON_ACCENT
        } else if enabled && (response.hovered() || response.has_focus()) {
            ui.painter().rect_filled(place, ROUND, HOVER);
            TEXT
        } else {
            MUTED
        };
        let color = theme::faded(ui, option.enabled, color);
        focus_ring(ui, &response);
        if option.path.is_empty() {
            let galley = galleys[i].clone();
            let at = place.center() - galley.size() / 2.0;
            let clip = ui.painter().with_clip_rect(place.intersect(ui.clip_rect()));
            clip.galley_with_override_text_color(at, galley, color);
        } else {
            let size = egui::vec2(30.0, 20.0);
            let picture = egui::Rect::from_center_size(place.center(), size);
            let stroke = egui::Stroke::new(1.6, color);
            icons::draw_in(ui.painter(), picture, size, option.path, stroke);
        }
        if !option.hint.is_empty() || !option.path.is_empty() {
            Tip::new(option.label).hint(option.hint).on(&response);
        }
        if response.clicked() && !on {
            chosen = Some(option.value);
        }
    }
    chosen
}

/// Mirrored strokes, one switch for each axis.
pub(crate) fn mirror(ui: &mut Ui, axes: [bool; 3], flat: bool) -> Option<[bool; 3]> {
    const ON_OBJECT: [&str; 3] = [
        "Mirror across the object's X axis",
        "Mirror across the object's Y axis",
        "Mirror across the object's Z axis",
    ];
    const FLAT: [&str; 2] = ["Mirror left and right", "Mirror top and bottom"];
    let names: &[&str] = if flat { &FLAT } else { &ON_OBJECT };
    let mut edited = axes;
    ui.spacing_mut().item_spacing.x = 2.0;
    for (axis, name) in names.iter().enumerate() {
        let (_, rect) = ui.allocate_space(egui::vec2(24.0, ROW));
        ui.painter().rect_filled(rect, ROUND, WELL);
        let response = ui.interact(rect, ui.make_persistent_id(name), Sense::click());
        response.widget_info(|| {
            WidgetInfo::selected(WidgetType::Button, ui.is_enabled(), axes[axis], *name)
        });
        let color = paint_state(ui, &response, axes[axis]);
        let color = if axes[axis] { color } else { MUTED };
        let letter = ["X", "Y", "Z"][axis];
        let middle = egui::Align2::CENTER_CENTER;
        ui.painter()
            .text(rect.center(), middle, letter, theme::font(), color);
        Tip::new(name).on(&response);
        if response.clicked() {
            edited[axis] = !edited[axis];
        }
    }
    (edited != axes).then_some(edited)
}

/// The two buttons at the end of the options. Gives whether to undo or to redo.
pub(crate) enum History {
    Undo,
    Redo,
}
pub(crate) fn history(ui: &mut Ui, can_undo: bool, can_redo: bool) -> Option<History> {
    let undo = IconButton::new(Mark::Undo, "Undo").tip(Tip::new("Undo").key("Ctrl Z"));
    let redo = IconButton::new(Mark::Redo, "Redo").tip(Tip::new("Redo").key("Ctrl Shift Z"));
    let undo = undo.enabled(can_undo).clicked(ui);
    let redo = redo.enabled(can_redo).clicked(ui);
    if undo {
        Some(History::Undo)
    } else if redo {
        Some(History::Redo)
    } else {
        None
    }
}

/// A line of text that is sent with Enter or when it is left, and forgotten with
/// Escape. Shows `accepted` until it is touched.
pub(crate) fn text_field(
    ui: &mut Ui,
    name: &str,
    accepted: &str,
    width: f32,
    start: bool,
) -> TextAnswer {
    let id = ui.make_persistent_id(("text", name));
    let known: Option<(String, String)> = ui.data(|d| d.get_temp(id));
    let mut text = match &known {
        // A new accepted text replaces what was typed.
        Some((of, text)) if of == accepted => text.clone(),
        _ => accepted.to_owned(),
    };
    let field = egui::TextEdit::singleline(&mut text)
        .id(id)
        .desired_width(width)
        .min_size(egui::vec2(0.0, ROW))
        .vertical_align(egui::Align::Center)
        .margin(egui::Margin::symmetric(6, 3));
    let response = ui.add(field);
    name_field(ui, id, name);
    focus_ring(ui, &response);
    if start && known.is_none() {
        response.request_focus();
        select_all(ui.ctx(), id, text.chars().count());
    }
    if response.lost_focus() {
        ui.data_mut(|d| d.remove::<(String, String)>(id));
        let left = ui.input(|i| i.key_pressed(egui::Key::Escape));
        if left || text == accepted {
            return TextAnswer::Left;
        }
        return TextAnswer::Entered(text);
    }
    if response.has_focus() || response.changed() || start {
        ui.data_mut(|d| d.insert_temp(id, (accepted.to_owned(), text)));
    }
    TextAnswer::None
}
/// The name of something in a list. It is chosen with a click and renamed with two.
pub(crate) fn list_name(ui: &mut Ui, name: &str, chosen: bool, width: f32, hint: &str) -> Response {
    let (_, rect) = ui.allocate_space(egui::vec2(width, ROW));
    let response = ui.interact(rect, ui.make_persistent_id("name"), Sense::click());
    response.widget_info(|| WidgetInfo::selected(WidgetType::SelectableLabel, true, chosen, name));
    if !chosen && (response.hovered() || response.has_focus()) {
        ui.painter().rect_filled(rect, ROUND, HOVER);
    }
    focus_ring(ui, &response);
    let color = if chosen { STRONG } else { TEXT };
    let at = egui::pos2(rect.left() + 6.0, rect.center().y);
    let clip = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    clip.text(at, egui::Align2::LEFT_CENTER, name, theme::font(), color);
    Tip::new(name).hint(hint).on(&response);
    response
}
/// Whether a name was clicked twice, also just after a click elsewhere.
pub(crate) fn renames(name: &Response) -> bool {
    name.double_clicked() || name.triple_clicked()
}
pub(crate) enum TextAnswer {
    None,
    /// Left without a change.
    Left,
    Entered(String),
}
/// Gives a text field the name that it has on screen in another place.
pub(crate) fn name_field(ui: &Ui, id: egui::Id, name: &str) {
    ui.ctx()
        .accesskit_node_builder(id, |node| node.set_label(name));
}
pub(crate) fn select_all(ctx: &egui::Context, id: egui::Id, length: usize) {
    let mut state = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
    let all = egui::text::CCursorRange::two(
        egui::text::CCursor::new(0),
        egui::text::CCursor::new(length),
    );
    state.cursor.set_char_range(Some(all));
    state.store(ctx, id);
}
/// A name above the controls that belong together.
pub(crate) fn heading(ui: &mut Ui, text: &str) {
    ui.add_space(5.0);
    ui.colored_label(MUTED, text);
}
