//! The modeling workspace: what is selected, what can be done with it, and the numbers
//! of the last operation.
use crate::{
    app::{spring, tool_strip},
    asks::Asks,
    egui::{self, Sense, Ui, WidgetInfo, WidgetType},
    paint::{current_tool, wide},
    state::{EguiUiRuntime, EguiUiSnapshot},
    theme::{EDGE, HOVER, MUTED, RAISED, TEXT, font},
    toolbar,
    widgets::{
        Alternative, Dropdown, Entry, Section, Slider, action_grid, check, choice, hint, history,
    },
};
use pentimento_frontend_core::{
    modeling::{ALONG, RowValue, menu_items, operation_rows, sections},
    numbers::{Range, grouped},
};
use pentimento_ipc::{
    MeshEditCommand, MeshSelectionMode, ModelMenu, ModelOperation, ModelingCommand, UiToBevy,
};

fn pick(asks: &mut Asks, command: MeshEditCommand) {
    asks.send(UiToBevy::MeshEditCommand(command));
}

pub(crate) fn strip(ui: &mut Ui, state: &EguiUiSnapshot, asks: &mut Asks) {
    let tools = state.catalog.modeling_strip();
    if let Some(tool) = tool_strip(ui, state.mesh_edit_tool, true, &tools) {
        pick(asks, MeshEditCommand::SetTool(tool));
    }
}

pub(crate) fn options(ui: &mut Ui, state: &EguiUiSnapshot, asks: &mut Asks) {
    let modeling = &state.modeling;
    let mut tools = state.catalog.model_tools.iter();
    if let Some(info) = tools.find(|t| t.tool == state.mesh_edit_tool) {
        current_tool(ui, &info.icon, &info.label);
    }
    let elements = [
        Alternative::new(MeshSelectionMode::Vertex, "Vertices").hint("Key 1"),
        Alternative::new(MeshSelectionMode::Edge, "Edges").hint("Key 2"),
        Alternative::new(MeshSelectionMode::Face, "Faces").hint("Key 3"),
    ];
    let current = Some(state.mesh_selection_mode);
    if let Some(mode) = choice(ui, "Select", current, &elements) {
        pick(asks, MeshEditCommand::SetSelectionMode(mode));
    }
    let about = "Show and select what lies behind the surface, too. Alt Z";
    if let Some(on) = check(ui, "See through", modeling.see_through, about) {
        asks.modeling(ModelingCommand::SetSeeThrough(on));
    }
    let range = Range::new(0.0, 10.0, 0.01).power(3.0);
    let soft = Slider::new("Soft radius", modeling.soft_radius, range)
        .hint("How far around the selection the surface follows when you move, rotate or scale. O switches it, and scrolling changes it while you drag.");
    if let Some(radius) = soft.width(wide(ui)).show(ui) {
        asks.modeling(ModelingCommand::SetSoftRadius(radius));
    }
    if let Some(running) = &modeling.running {
        let room = (ui.max_rect().right() - ui.cursor().left() - 90.0).max(60.0);
        ui.scope(|ui| {
            ui.set_max_width(room);
            ui.add(egui::Label::new(running).truncate());
        });
    }
    spring(ui, "end", |ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        let [undo, redo] = toolbar::history(state);
        if let Some(step) = history(ui, undo, redo) {
            toolbar::step(state, step, asks);
        }
    });
}

pub(crate) fn dock(ui: &mut Ui, state: &EguiUiSnapshot, asks: &mut Asks) {
    let modeling = &state.modeling;
    let picked = [
        state.selected_vertex_count,
        state.selected_edge_count,
        state.selected_face_count,
    ];
    let [some, edges, _] = picked.map(|count| count > 0);
    Section::new("Selection").show(ui, |ui| {
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.spacing_mut().interact_size.y = 16.0;
            let names = ["Vertices", "Edges", "Faces"];
            for ((name, picked), total) in names.iter().zip(picked).zip(modeling.totals) {
                ui.horizontal(|ui| {
                    ui.colored_label(MUTED, *name);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let [picked, total] = [picked, total].map(|n| grouped(n as u64));
                        ui.label(format!("{picked} of {total}"));
                    });
                });
            }
        });
        let buttons = [
            ("All", true),
            ("None", some),
            ("Invert", true),
            ("Grow", some),
            ("Shrink", some),
            ("Linked", some),
            ("Loop", edges),
        ];
        match action_grid(ui, 3, &buttons) {
            Some(0) => pick(asks, MeshEditCommand::SelectAll),
            Some(1) => pick(asks, MeshEditCommand::DeselectAll),
            Some(2) => pick(asks, MeshEditCommand::InvertSelection),
            Some(3) => asks.modeling(ModelingCommand::SelectMore),
            Some(4) => asks.modeling(ModelingCommand::SelectLess),
            Some(5) => asks.modeling(ModelingCommand::SelectLinked),
            Some(_) => asks.modeling(ModelingCommand::SelectLoop),
            None => {}
        }
        hint(ui, "Alt click picks a loop, L what is linked.");
    });

    for group in sections(state.mesh_selection_mode, picked) {
        Section::new(group.label).show(ui, |ui| {
            let shown: Vec<_> = group
                .entries
                .iter()
                .map(|(label, on, _)| (*label, *on))
                .collect();
            if let Some(pressed) = action_grid(ui, group.columns, &shown) {
                asks.modeling(group.entries[pressed].2);
            }
            if !group.hint.is_empty() {
                hint(ui, group.hint);
            }
        });
    }
    // At the end, so that the buttons above keep their places.
    if let Some(last) = &modeling.last {
        Section::new(last.label())
            .note("last operation")
            .show(ui, |ui| last_operation(ui, last, asks));
    }
}

/// The numbers of the last operation, which is repeated with new ones.
fn last_operation(ui: &mut Ui, last: &ModelOperation, asks: &mut Asks) {
    let mut next = *last;
    for row in operation_rows(last) {
        match row.value {
            RowValue::Number {
                value,
                range,
                unit,
                set,
            } => {
                let slider = Slider::new(row.label, value, range).unit(unit);
                if let Some(value) = slider.show(ui) {
                    set(&mut next, value);
                }
            }
            RowValue::Switch { value, set } => {
                if let Some(value) = check(ui, row.label, value, "") {
                    set(&mut next, value);
                }
            }
            RowValue::Along(current) => {
                let ways = ALONG.map(|(along, label)| Entry::new(along, label));
                let asked = Dropdown::new(row.label).show(ui, Some(current), &ways);
                if let (Some(way), ModelOperation::Extrude { along, .. }) = (asked, &mut next) {
                    *along = way;
                }
            }
        }
    }
    if next != *last {
        asks.modeling(ModelingCommand::Adjust(next));
    }
}

/// Where the menu of a key such as X opened.
#[derive(Debug, Clone, Copy)]
pub(crate) struct OpenMenu {
    menu: ModelMenu,
    at: egui::Pos2,
}

/// Choices for a key such as X, at the pointer. Letters stay with the renderer, so the
/// menu does not take the keyboard.
pub(crate) fn menu(
    ctx: &egui::Context,
    state: &EguiUiSnapshot,
    runtime: &mut EguiUiRuntime,
    asks: &mut Asks,
) {
    let Some(menu) = state.modeling.menu else {
        runtime.model_menu = None;
        return;
    };
    // It opens where the pointer was and stays there.
    let known = runtime.model_menu.filter(|open| open.menu == menu);
    let open = known.unwrap_or_else(|| {
        let middle = ctx.content_rect().center();
        let at = ctx.pointer_latest_pos().unwrap_or(middle);
        let at = at - egui::vec2(20.0, 14.0);
        OpenMenu { menu, at }
    });
    runtime.model_menu = Some(open);

    let items = menu_items(menu, state.mesh_selection_mode);
    let last = items.len() - 1;
    egui::Area::new(egui::Id::new("model menu"))
        .order(egui::Order::Foreground)
        .fixed_pos(open.at)
        .constrain_to(ctx.content_rect().shrink(8.0))
        .show(ctx, |ui| {
            let frame = egui::Frame::popup(ui.style()).fill(RAISED).inner_margin(3);
            frame.show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for (index, (label, key, command)) in items.into_iter().enumerate() {
                    if index == last {
                        let (_, line) = ui.allocate_space(egui::vec2(170.0, 5.0));
                        let stroke = egui::Stroke::new(1.0, EDGE);
                        ui.painter().hline(line.x_range(), line.center().y, stroke);
                    }
                    if menu_item(ui, label, key) {
                        asks.modeling(command);
                    }
                }
            });
        });
}
fn menu_item(ui: &mut Ui, label: &str, key: &str) -> bool {
    let (_, rect) = ui.allocate_space(egui::vec2(170.0, 25.0));
    let id = ui.make_persistent_id(label);
    let response = ui.interact(rect, id, Sense::click());
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, label));
    if response.hovered() || response.has_focus() {
        ui.painter().rect_filled(rect, 2.0, HOVER);
    }
    let left = egui::pos2(rect.left() + 8.0, rect.center().y);
    let right = egui::pos2(rect.right() - 8.0, rect.center().y);
    let painter = ui.painter();
    painter.text(left, egui::Align2::LEFT_CENTER, label, font(), TEXT);
    painter.text(right, egui::Align2::RIGHT_CENTER, key, font(), MUTED);
    response.clicked()
}
