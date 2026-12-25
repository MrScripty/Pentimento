//! Settings of the chosen node, beside the canvas so they stay readable at any zoom.
use super::field;
use crate::{
    egui::{self, Color32, Ui},
    icons::Mark,
    pictures::{self, Pictures},
    theme::{EDGE, MUTED, ROUND, ROW, STRONG, WELL},
    widgets::{IconButton, hint, within},
};
use pentimento_frontend_core::{
    material_graph::{Catalog, GraphLink, GraphNode, MaterialGraph, ParamValue, Setting},
    pictures::Picture,
};

pub(super) enum Asked<'a> {
    Set(&'a Setting, ParamValue),
    Unlink(GraphLink),
    Reset,
}

pub(super) fn show<'a>(
    ui: &mut Ui,
    catalog: &'a Catalog,
    graph: &MaterialGraph,
    node: &GraphNode,
    picture: Option<&Picture>,
    textures: &mut Pictures,
) -> Option<Asked<'a>> {
    let info = catalog.node(&node.kind)?;
    let mut asked = None;
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(&info.label).size(14.0).color(STRONG));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let reset = IconButton::new(Mark::Reset, "Back to the first settings");
            if reset.enabled(!node.values.is_empty()).clicked(ui) {
                asked = Some(Asked::Reset);
            }
        });
    });
    hint(ui, &info.hint);
    if let Some(picture) = picture {
        let texture = textures.picture(ui.ctx(), picture);
        let side = 128.0;
        let (_, area) = ui.allocate_space(egui::vec2(ui.available_width(), side));
        ui.painter().rect_filled(area, ROUND, WELL);
        let area = egui::Rect::from_center_size(area.center(), egui::Vec2::splat(side));
        pictures::draw(ui.painter(), texture, area, Color32::WHITE);
    }
    for setting in &info.inputs {
        if let Some(link) = graph.link_into(node.id, &setting.key) {
            let from = source(catalog, graph, link);
            let (_, row) = ui.allocate_space(egui::vec2(ui.available_width(), ROW));
            let edge = egui::Stroke::new(1.0, EDGE);
            let inside = egui::StrokeKind::Inside;
            ui.painter().rect_stroke(row, ROUND, edge, inside);
            let line = egui::Layout::left_to_right(egui::Align::Center);
            within(ui, row.with_min_x(row.left() + 8.0), line, |ui| {
                ui.label(&setting.label);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let name = format!("Unlink {}", setting.label);
                    if IconButton::new(Mark::Close, &name).clicked(ui) {
                        asked = Some(Asked::Unlink(link.clone()));
                    }
                    let from = egui::RichText::new(from).color(MUTED);
                    ui.add(egui::Label::new(from).truncate());
                });
            });
        } else if setting.applies(&info.inputs, &node.values) {
            if let Some(value) = field::show(ui, setting, setting.value(&node.values)) {
                asked = Some(Asked::Set(setting, value));
            }
        }
    }
    if info.inputs.is_empty() {
        hint(ui, "This node has no settings.");
    }
    asked
}

/// Which node feeds an input, with its output when it has several.
fn source(catalog: &Catalog, graph: &MaterialGraph, link: &GraphLink) -> String {
    let info = graph.node(link.from).and_then(|n| catalog.node(&n.kind));
    let Some((info, output)) = info.and_then(|i| Some((i, i.output(&link.output)?))) else {
        return String::new();
    };
    if info.outputs.len() > 1 {
        format!("{}, {}", info.label, output.label)
    } else {
        info.label.clone()
    }
}
