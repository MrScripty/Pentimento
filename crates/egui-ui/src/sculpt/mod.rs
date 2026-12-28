//! The sculpting workspace: its options, its tools, and the dock with brush and mesh.
use crate::{
    app::{spring, tool_strip},
    asks::Asks,
    brushes,
    egui::{self, Ui},
    height,
    paint::{current_tool, mirror_line, narrow, wide},
    state::{EguiUiRuntime, EguiUiSnapshot},
    toolbar,
    widgets::{
        Alternative, Dropdown, Entry, Section, Slider, action_grid, check, choice, hint, history,
        wide_action,
    },
};
use pentimento_frontend_core::numbers::Range;
use pentimento_ipc::{
    SculptAlpha, SculptBrushSettings, SculptCommand, SculptOperation, SculptTool, SculptToolGroup,
};

mod flow;
mod levels;
mod mesh;
mod preview;

pub(crate) use pentimento_frontend_core::sculpt::Sculpt;
use pentimento_frontend_core::sculpt::{FALLOFFS, FILTERS, Goal, SHADINGS, mask_actions};

fn distance_slider(label: &str, distance: f32) -> Slider<'_> {
    let range = Range::new(0.001, 5.0, 0.001).power(3.0);
    Slider::new(label, distance, range).unit("%").hint(
        "How far the new surface may be from the old one anywhere, as a part of the object’s longest side.",
    )
}
pub(crate) fn strip(ui: &mut Ui, state: &EguiUiSnapshot, asks: &mut Asks) {
    let Some(brush) = &state.sculpt else { return };
    let tools = state.catalog.sculpt_strip();
    let busy = state.sculpt_mesh.as_ref().is_some_and(|m| m.busy.is_some());
    if let Some(tool) = tool_strip(ui, brush.tool, !busy, &tools) {
        asks.sculpt(SculptCommand::SetTool { tool });
    }
}

use pentimento_frontend_core::workspace::directions;
pub(crate) fn options(
    ui: &mut Ui,
    state: &EguiUiSnapshot,
    _runtime: &mut EguiUiRuntime,
    asks: &mut Asks,
) {
    let Some(brush) = &state.sculpt else { return };
    let free = !state.sculpt_locked();
    let tools = &state.catalog.sculpt_tools;
    let info = tools.iter().find(|t| t.tool == brush.tool);
    if let Some(info) = info {
        current_tool(ui, &info.icon, &info.label);
    }
    let moves = info.is_some_and(|i| i.group == SculptToolGroup::Move);
    ui.add_enabled_ui(free, |ui| {
        ui.horizontal(|ui| {
            let range = Range::new(0.01, 10.0, 0.01).power(3.0);
            let radius = Slider::new("Radius", brush.radius, range)
                .hint("In the units of the mesh. F, then move, sets it on the surface.");
            if let Some(radius) = radius.width(wide(ui)).show(ui) {
                asks.sculpt(SculptCommand::SetRadius { radius });
            }
            let percent = |ui: &mut Ui, label: &str, value: f32, hint: &str| {
                let slider = Slider::new(label, value * 100.0, Range::new(0.0, 100.0, 1.0));
                let asked = slider.unit("%").hint(hint).width(wide(ui)).show(ui);
                asked.map(|v| v / 100.0)
            };
            let about = "Shift F, then move, sets it on the surface.";
            if let Some(strength) = percent(ui, "Strength", brush.strength, about) {
                asks.sculpt(SculptCommand::SetStrength { strength });
            }
            if !moves && brush.tool != SculptTool::Mask {
                let about =
                    "Evens out small ripples behind the brush. Lower it to keep sharp detail.";
                if let Some(amount) = percent(ui, "Smoothing", brush.autosmooth, about) {
                    asks.sculpt(SculptCommand::SetAutoSmooth { amount });
                }
            }
            if let Some([up, down]) = directions(brush, moves) {
                let about = "Hold Ctrl for the opposite.";
                let ways = [
                    Alternative::new(false, up).hint(about),
                    Alternative::new(true, down).hint(about),
                ];
                if let Some(subtract) = choice(ui, "Direction", Some(brush.subtract), &ways) {
                    asks.sculpt(SculptCommand::SetSubtract { subtract });
                }
            }
            let about = "The brush trails the pointer, which smooths shaky lines.";
            if let Some(amount) = percent(ui, "Steady", brush.stabilizer, about) {
                asks.sculpt(SculptCommand::SetStabilizer { amount });
            }
            if let Some(axes) = mirror_line(ui, brush.symmetry, false) {
                asks.sculpt(SculptCommand::SetSymmetry { axes });
            }
        });
    });
    spring(ui, "end", |ui| {
        if !narrow(ui) {
            hint(ui, "Shift smooths, Ctrl reverses");
        }
        let [undo, redo] = toolbar::history(state).map(|can| can && free);
        if let Some(step) = history(ui, undo, redo) {
            toolbar::step(state, step, asks);
        }
    });
}

pub(crate) fn dock(
    ui: &mut Ui,
    state: &EguiUiSnapshot,
    runtime: &mut EguiUiRuntime,
    asks: &mut Asks,
) {
    let Some(brush) = &state.sculpt else { return };
    let free = !state.sculpt_locked();
    let mesh = state.sculpt_mesh.as_ref();
    Section::new("Brush").show(ui, |ui| {
        ui.add_enabled_ui(free, |ui| brush_settings(ui, state, brush, asks));
        brushes::shelf(ui, state, runtime, true, asks);
    });
    if let Some(mesh) = mesh {
        levels::show(ui, mesh, free, asks);
    }
    let sculpt = &mut runtime.sculpt;
    mesh::show(ui, state, brush, sculpt, asks);
    flow::show(
        ui,
        mesh,
        free,
        &mut sculpt.flow,
        &mut sculpt.flow_goal,
        &mut sculpt.tried[0],
        asks,
    );

    let masked = mesh.is_some_and(|m| m.masked);
    let note = if masked {
        "part of the object is protected"
    } else {
        ""
    };
    Section::new("Mask").note(note).show(ui, |ui| {
        let actions = mask_actions(masked);
        let shown = actions.map(|(label, on, _)| (label, on && free));
        if let Some(pressed) = action_grid(ui, 3, &shown) {
            asks.sculpt_operation(actions[pressed].2);
        }
    });
    Section::new("Whole object").show(ui, |ui| {
        ui.add_enabled_ui(free, |ui| {
            let filters = FILTERS.map(|(value, label)| Entry::new(value, label));
            let filter = Dropdown::new("Filter").show(ui, Some(sculpt.filter), &filters);
            sculpt.filter = filter.unwrap_or(sculpt.filter);
            let whole = Range::new(0.0, 100.0, 1.0);
            let amount = Slider::new("Amount", sculpt.amount * 100.0, whole).unit("%");
            let (asked, apply) = with_action(ui, amount, "Apply");
            sculpt.amount = asked.map_or(sculpt.amount, |v| v / 100.0);
            if apply {
                let (filter, amount) = (sculpt.filter, sculpt.amount);
                asks.sculpt_operation(SculptOperation::Filter { filter, amount });
            }
        });
        hint(ui, "Masked areas stay as they are.");
    });
    Section::new("Display").show(ui, |ui| {
        let shadings = SHADINGS.map(|(value,label)|Entry::new(value,label));
        if let Some(shading) = Dropdown::new("Shading").show(ui, Some(brush.shading), &shadings) {
            asks.sculpt(SculptCommand::SetShading { shading });
        }
        if let Some(visible) = check(ui, "Show edges", brush.wireframe, "") {
            asks.sculpt(SculptCommand::SetWireframe { visible });
        }
        let about = "Shows height from Paint mode on the surface, as light and shade or as real shape. Strokes work on the geometry below it.";
        if let Some(visible) = check(ui, "Show painted height", brush.painted_height, about) {
            asks.sculpt(SculptCommand::SetPaintedHeight { visible });
        }
    });
    height::show(ui, state, &mut runtime.height, free, asks);
}

fn brush_settings(
    ui: &mut Ui,
    state: &EguiUiSnapshot,
    brush: &SculptBrushSettings,
    asks: &mut Asks,
) {
    let falloffs = FALLOFFS.map(|(value, label, path)| Alternative::new(value, label).path(path));
    if let Some(falloff) = choice(ui, "Falloff", Some(brush.falloff), &falloffs) {
        asks.sculpt(SculptCommand::SetFalloff { falloff });
    }
    let about = "Share of the brush at full strength before the falloff starts.";
    if let Some(hardness) = Slider::percent(ui, "Hardness", brush.hardness, about) {
        asks.sculpt(SculptCommand::SetHardness { hardness });
    }
    let range = Range::new(1.0, 100.0, 1.0);
    let spacing = Slider::new("Spacing", brush.spacing * 100.0, range).unit("%");
    if let Some(spacing) = spacing.show(ui) {
        let spacing = spacing / 100.0;
        asks.sculpt(SculptCommand::SetSpacing { spacing });
    }
    let reliefs: Vec<_> = state
        .catalog
        .sculpt_alphas
        .iter()
        .map(|a| {
            let label = match a.alpha {
                SculptAlpha::None => "No relief".into(),
                _ => format!("{} relief", a.label),
            };
            Entry::new(a.alpha, label)
        })
        .collect();
    if let Some(alpha) = Dropdown::new("Relief").show(ui, Some(brush.alpha), &reliefs) {
        asks.sculpt(SculptCommand::SetAlpha { alpha });
    }
    let about = "Leaves the back of thin parts alone.";
    let facing = "Only the side facing me";
    if let Some(enabled) = check(ui, facing, brush.front_faces_only, about) {
        asks.sculpt(SculptCommand::SetFrontFacesOnly { enabled });
    }
    let (size, strength) = (brush.pressure_size, brush.pressure_strength);
    if let Some(size) = check(ui, "Pen pressure changes size", size, "") {
        asks.sculpt(SculptCommand::SetPressure { size, strength });
    }
    if let Some(strength) = check(ui, "Pen pressure changes strength", strength, "") {
        asks.sculpt(SculptCommand::SetPressure { size, strength });
    }
    if wide_action(ui, true, "Reset this tool") {
        asks.sculpt(SculptCommand::ResetTool);
    }
}

/// A number and the button that uses it, on one line.
fn with_action(ui: &mut Ui, slider: Slider, label: &str) -> (Option<f32>, bool) {
    beside(ui, label, |ui, width| slider.width(width).show(ui))
}
/// A bar with its button, or alone while a preview shows what the button would do.
fn with_action_unless(
    ui: &mut Ui,
    slider: Slider,
    label: &str,
    previewed: bool,
) -> (Option<f32>, bool) {
    match previewed {
        true => (slider.show(ui), false),
        false => with_action(ui, slider, label),
    }
}
/// A control and the button that uses it. The control gets the width that is left.
fn beside<R>(ui: &mut Ui, label: &str, control: impl FnOnce(&mut Ui, f32) -> R) -> (R, bool) {
    let words = ui
        .painter()
        .layout_no_wrap(label.into(), crate::theme::font(), crate::theme::TEXT);
    let button = (words.size().x + 20.0).max(64.0);
    ui.horizontal(|ui| {
        let gap = ui.spacing().item_spacing.x;
        let shown = control(ui, ui.available_width() - button - gap);
        let size = egui::vec2(button, crate::theme::ROW);
        let pressed = ui.add(egui::Button::new(label).min_size(size)).clicked();
        (shown, pressed)
    })
    .inner
}
