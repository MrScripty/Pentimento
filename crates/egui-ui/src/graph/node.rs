//! One node on the canvas: its name, its picture and its sockets.
use crate::{
    egui::{self, Color32, Rect, Ui},
    pictures::{self, Pictures},
    theme::{ACCENT, ACTIVE, LINE, MUTED, PANEL, RAISED, TEXT, WELL},
    widgets::shown,
};
use pentimento_frontend_core::{
    colors::to_srgb,
    graph_layout::{HEAD, NodeShape, PICTURE, Point, ROW},
    material_graph::{Control, GraphLink, MaterialGraph, ParamValue, SocketType},
    pictures::Picture,
};

/// Half the side of the area that takes a press on a socket.
pub(super) const REACH: f32 = 10.0;

pub(super) fn socket_color(socket: SocketType) -> Color32 {
    match socket {
        SocketType::Value => Color32::from_rgb(0xb4, 0xb4, 0xb4),
        SocketType::Color => Color32::from_rgb(0xd9, 0xb4, 0x4a),
        SocketType::Vector => Color32::from_rgb(0x7f, 0x9f, 0xd6),
        SocketType::Surface => Color32::from_rgb(0x6c, 0xc0, 0x8b),
    }
}

/// One end of a link.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Socket {
    pub(super) node: u32,
    /// At the right side of its node.
    pub(super) output: bool,
    pub(super) key: String,
    pub(super) socket: SocketType,
}
impl Socket {
    /// The sockets of a node from above, outputs first.
    pub(super) fn all(shape: &NodeShape) -> Vec<Self> {
        let node = shape.node.id;
        let outputs = shape.info.outputs.iter().map(|o| (true, &o.key, o.socket));
        let inputs = shape.inputs.iter().map(|s| {
            let socket = s.socket.unwrap_or(SocketType::Value);
            (false, &s.key, socket)
        });
        outputs
            .chain(inputs)
            .map(|(output, key, socket)| Self {
                node,
                output,
                key: key.clone(),
                socket,
            })
            .collect()
    }
    /// The link between two sockets, or why there cannot be one.
    pub(super) fn joined(&self, other: &Self) -> Result<GraphLink, &'static str> {
        let (from, to) = match (self.output, other.output) {
            (true, false) => (self, other),
            (false, true) => (other, self),
            (true, true) => return Err("Two outputs cannot be linked."),
            (false, false) => return Err("Two inputs cannot be linked."),
        };
        Ok(GraphLink {
            from: from.node,
            output: from.key.clone(),
            to: to.node,
            input: to.key.clone(),
        })
    }
    pub(super) fn linked(&self, graph: &MaterialGraph) -> bool {
        graph.links.iter().any(|l| {
            if self.output {
                l.from == self.node && l.output == self.key
            } else {
                l.to == self.node && l.input == self.key
            }
        })
    }
}

/// Where the socket in a row lies, in units of the canvas.
pub(super) fn place(shape: &NodeShape, row: usize) -> Point {
    let outputs = shape.info.outputs.len();
    if row < outputs {
        shape.output(row)
    } else {
        shape.input(row - outputs)
    }
}

/// How a socket looks while a link is being drawn.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Fit {
    Any,
    Fits,
    Refuses,
}

pub(super) struct Card<'a> {
    pub(super) shape: &'a NodeShape<'a>,
    pub(super) chosen: bool,
    pub(super) picture: Option<&'a Picture>,
    /// The whole node in the window.
    pub(super) rect: Rect,
    pub(super) zoom: f32,
}
impl Card<'_> {
    pub(super) fn paint(&self, ui: &Ui, graph: &MaterialGraph, textures: &mut Pictures) {
        let (rect, zoom, shape) = (self.rect, self.zoom, self.shape);
        let painter = ui.painter();
        let round = 5.0 * zoom;
        let edge = if self.chosen {
            egui::Stroke::new(1.5 * zoom.max(0.7), ACCENT)
        } else {
            egui::Stroke::new(1.0, LINE)
        };
        painter.rect_filled(
            rect.translate(egui::vec2(0.0, 3.0 * zoom))
                .expand(2.0 * zoom),
            round + 2.0 * zoom,
            Color32::from_black_alpha(60),
        );
        painter.rect(rect, round, PANEL, edge, egui::StrokeKind::Outside);
        let head = Rect::from_min_size(rect.min, egui::vec2(rect.width(), HEAD * zoom));
        let fill = if shape.info.is_end() { ACTIVE } else { RAISED };
        let top = egui::CornerRadius {
            nw: round as u8,
            ne: round as u8,
            sw: 0,
            se: 0,
        };
        painter.rect_filled(head, top, fill);
        let left = 8.0 * zoom;
        let mut room = rect.width() - 2.0 * left;
        let at = egui::pos2(rect.left() + left, head.center().y);
        let used = self.words(ui, &shape.info.label, at, room, egui::Align::Min, TEXT);
        room -= used + 7.0 * zoom;
        let doing = shape.info.doing(&shape.node.values);
        if !doing.is_empty() && room > 10.0 * zoom {
            let at = at + egui::vec2(used + 7.0 * zoom, 0.0);
            self.words(ui, doing, at, room, egui::Align::Min, MUTED);
        }
        if shape.picture {
            let area =
                Rect::from_min_size(head.left_bottom(), egui::vec2(rect.width(), PICTURE * zoom));
            painter.rect_filled(area, 0.0, WELL);
            if let Some(picture) = self.picture {
                let texture = textures.picture(ui.ctx(), picture);
                let size = egui::Vec2::splat(72.0 * zoom);
                let area = Rect::from_center_size(area.center(), size);
                pictures::draw(painter, texture, area, Color32::WHITE);
            }
        }
        self.rows(ui, graph);
    }

    fn rows(&self, ui: &Ui, graph: &MaterialGraph) {
        let (rect, zoom, shape) = (self.rect, self.zoom, self.shape);
        let margin = 11.0 * zoom;
        let row = |index: usize| {
            let top = shape.rows_top() + (index as f32 + 0.5) * ROW;
            rect.top() + top * zoom
        };
        for (index, output) in shape.info.outputs.iter().enumerate() {
            let at = egui::pos2(rect.right() - margin, row(index));
            let room = rect.width() - 2.0 * margin;
            self.words(ui, &output.label, at, room, egui::Align::Max, TEXT);
        }
        for (index, input) in shape.inputs.iter().enumerate() {
            let y = row(shape.info.outputs.len() + index);
            let mut room = rect.width() - 2.0 * margin;
            // The set value of an input that nothing is linked to, in short.
            if graph.link_into(shape.node.id, &input.key).is_none() {
                let right = rect.right() - margin;
                match (input.value(&shape.node.values), &input.control) {
                    (ParamValue::Triple(color), Control::Color { .. }) => {
                        let size = egui::vec2(20.0, 11.0) * zoom;
                        let chip = egui::pos2(right - size.x / 2.0, y);
                        let chip = Rect::from_center_size(chip, size);
                        ui.painter()
                            .rect_filled(chip, 2.0 * zoom, shown(to_srgb(color)));
                        room -= size.x + 6.0 * zoom;
                    }
                    (ParamValue::Number(value), Control::Number { .. }) => {
                        let at = egui::pos2(right, y);
                        let text = brief(value);
                        room -= self.words(ui, &text, at, room, egui::Align::Max, MUTED);
                        room -= 6.0 * zoom;
                    }
                    _ => {}
                }
            }
            let at = egui::pos2(rect.left() + margin, y);
            self.words(ui, &input.label, at, room, egui::Align::Min, TEXT);
        }
    }

    /// One line of text in at most `room`. Gives its width.
    fn words(
        &self,
        ui: &Ui,
        text: &str,
        at: egui::Pos2,
        room: f32,
        align: egui::Align,
        color: Color32,
    ) -> f32 {
        // Few sizes, because every size of every letter is kept as a picture.
        let size = (12.5 * self.zoom * 2.0).round() / 2.0;
        if size < 4.0 || room <= 0.0 {
            return 0.0;
        }
        let galley = egui::WidgetText::from(text).into_galley(
            ui,
            Some(egui::TextWrapMode::Truncate),
            room,
            egui::FontId::proportional(size),
        );
        let used = galley.size();
        let left = match align {
            egui::Align::Max => at.x - used.x,
            _ => at.x,
        };
        let at = egui::pos2(left, at.y - used.y / 2.0);
        ui.painter()
            .galley_with_override_text_color(at, galley, color);
        used.x
    }
}

pub(super) fn paint_socket(
    painter: &egui::Painter,
    at: egui::Pos2,
    zoom: f32,
    socket: &Socket,
    linked: bool,
    (fit, lit): (Fit, bool),
) {
    let color = socket_color(socket.socket);
    let color = if fit == Fit::Refuses {
        color.gamma_multiply(0.25)
    } else {
        color
    };
    let large = fit == Fit::Fits || lit && fit == Fit::Any;
    let radius = if large { 6.0 } else { 4.6 } * zoom;
    let fill = if linked { color } else { PANEL };
    let stroke = egui::Stroke::new((2.0 * zoom).max(1.0), color);
    painter.circle(at, radius, fill, stroke);
}

/// Three digits that count.
fn brief(value: f32) -> String {
    if value == 0.0 {
        return "0".into();
    }
    let places = 2 - value.abs().log10().floor() as i32;
    pentimento_frontend_core::numbers::plain(value, places.clamp(0, 6) as usize)
}
