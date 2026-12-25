//! The modeling workspace: what is selected, what can be done with it, and the numbers
//! of the last operation.
use crate::{
    app::{Tool, spring, tool_strip},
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
    modeling::{ALONG, MERGE_BY_DISTANCE, MERGING, RowValue, deleting, operation_rows},
    numbers::{Range, grouped},
};
use pentimento_ipc::{
    MeshEditCommand, MeshSelectionMode, ModelAction, ModelMenu, ModelOperation, ModelingCommand,
    UiToBevy,
};

fn pick(asks: &mut Asks, command: MeshEditCommand) {
    asks.send(UiToBevy::MeshEditCommand(command));
}

pub(crate) fn strip(ui: &mut Ui, state: &EguiUiSnapshot, asks: &mut Asks) {
    let tools: Vec<_> = state
        .catalog
        .model_tools
        .iter()
        .map(|t| Tool {
            tool: t.tool,
            label: &t.label,
            hint: &t.hint,
            key: t.shortcut.as_deref(),
            icon: &t.icon,
            group: t.group as u8,
        })
        .collect();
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
    let [some, edges, faces] = picked.map(|count| count > 0);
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

    use ModelingCommand::{Act, Run};
    let mut section = |ui: &mut Ui, title, columns, about: &str, does: &[(&str, bool, _)]| {
        Section::new(title).show(ui, |ui| {
            let shown: Vec<_> = does.iter().map(|(label, on, _)| (*label, *on)).collect();
            if let Some(pressed) = action_grid(ui, columns, &shown) {
                asks.modeling(does[pressed].2);
            }
            if !about.is_empty() {
                hint(ui, about);
            }
        });
    };
    let subdivide = ModelOperation::Subdivide { cuts: 1 };
    let bridge = ModelOperation::Bridge {
        segments: 1,
        twist: 0,
    };
    let build = [
        ("Subdivide", edges, Run(subdivide)),
        ("Fill", some, Act(ModelAction::Fill)),
        ("Connect", some, Act(ModelAction::Connect)),
        ("Bridge", some, Run(bridge)),
    ];
    section(ui, "Build", 3, "", &build);
    let mut merge = MERGING.map(|m| (m.label, some, Act(m.action))).to_vec();
    merge.push(("By distance", some, Run(MERGE_BY_DISTANCE)));
    section(ui, "Merge", 3, "", &merge);
    let remove = deleting(state.mesh_selection_mode).map(|m| (m.label, some, Act(m.action)));
    let about = "Deleting leaves a hole. Dissolving joins the faces around it.";
    section(ui, "Remove", 2, about, &remove);
    let surface = [
        ("Smooth shading", faces, Act(ModelAction::ShadeSmooth)),
        ("Flat shading", faces, Act(ModelAction::ShadeFlat)),
        ("Hard edges", edges, Act(ModelAction::MarkHard)),
        ("Soft edges", edges, Act(ModelAction::ClearHard)),
        ("Turn faces over", faces, Act(ModelAction::FlipNormals)),
        ("Face outside", faces, Act(ModelAction::FaceOutside)),
    ];
    section(ui, "Surface", 2, "", &surface);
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

    use ModelingCommand::{Act, Run, SetMenu};
    let delete = deleting(state.mesh_selection_mode);
    let named: &[_] = match menu {
        ModelMenu::Delete => &delete,
        ModelMenu::Merge => &MERGING,
    };
    let mut items: Vec<(&str, &str, ModelingCommand)> = named
        .iter()
        .map(|item| (item.label, item.key.unwrap_or_default(), Act(item.action)))
        .collect();
    if menu == ModelMenu::Merge {
        items.push(("By distance", "B", Run(MERGE_BY_DISTANCE)));
    }
    items.push(("Cancel", "Esc", SetMenu(None)));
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
