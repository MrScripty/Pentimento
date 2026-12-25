//! The canvas of a graph: drawing it, and turning the pointer and the keys into edits.
use super::{
    add_node::AddNode,
    editor::{Edit, Editor, Gesture, Under, Work},
    node::{self, Card, Fit, REACH, Socket},
};
use crate::{
    egui::{
        self, Color32, Id, Key, Modifiers, PointerButton, Pos2, Rect, Sense, Ui, WidgetInfo,
        WidgetType, epaint::CubicBezierShape,
    },
    pictures::Pictures,
    theme::{ACCENT, WELL},
    widgets::Tip,
};
use pentimento_frontend_core::{
    graph_layout::{Area, HEAD, Point, Shapes, View, curve, ends_of, shapes},
    material_graph::{GraphLink, MaterialGraph},
};

const DOTS: Color32 = Color32::from_rgb(0x34, 0x34, 0x34);
const CUT: Color32 = Color32::from_rgb(0xe0, 0x7a, 0x6a);
/// How far the pointer has to go before a press moves a node, in points.
const STILL: f32 = 3.0;

/// The nodes in the order they are drawn: chosen ones on top.
fn stacked(graph: &MaterialGraph, editor: &Editor) -> Vec<u32> {
    let mut ids: Vec<u32> = graph.nodes.iter().map(|n| n.id).collect();
    ids.sort_by_key(|id| editor.chosen.contains(id));
    ids
}

/// Where units of the canvas lie in the window.
struct Place {
    rect: Rect,
    view: View,
}
impl Place {
    fn show(&self, at: Point) -> Pos2 {
        let [x, y] = self.view.show(at);
        self.rect.min + egui::vec2(x, y)
    }
    fn area(&self, area: Area) -> Rect {
        Rect::from_min_max(self.show(area.min), self.show(area.max))
    }
    fn local(&self, at: Pos2) -> Point {
        (at - self.rect.min).into()
    }
    fn canvas(&self, at: Pos2) -> Point {
        self.view.canvas(self.local(at))
    }
    fn curve(&self, ends: [Point; 2]) -> [Pos2; 4] {
        curve(ends).map(|p| self.show(p))
    }
}

/// What has the keyboard in this frame.
#[derive(Clone, PartialEq)]
enum Focused {
    Elsewhere,
    Canvas,
    Node(u32),
    Socket(Socket),
}

impl Editor {
    pub(super) fn canvas(
        &mut self,
        ui: &mut Ui,
        rect: Rect,
        work: &mut Work,
        textures: &mut Pictures,
    ) {
        let id = ui.make_persistent_id("nodes");
        let response = ui.interact(rect, id, Sense::click_and_drag());
        response.widget_info(|| WidgetInfo::labeled(WidgetType::Other, true, "Nodes and links"));
        self.wheel(ui, &response);

        let graph = work.graph.clone();
        let found = shapes(&graph, work.shown.catalog, true);
        self.pointer(ui, &response, work, &graph, &found);

        // What is shown: the graph with a move or a lifted link that is still going on.
        let going_on = match &self.gesture {
            Some(Gesture::Move { by, moved, .. }) if *moved => {
                Some(work.graph.moved(&self.chosen, *by))
            }
            Some(Gesture::Link {
                lifted: Some(link), ..
            }) => Some(work.graph.without_links(std::slice::from_ref(link))),
            _ => None,
        };
        let graph = work.graph.clone();
        let graph = going_on.as_ref().unwrap_or(&graph);
        let shapes = shapes(graph, work.shown.catalog, true);
        let view = self.view;
        let place = Place { rect, view };
        let old_clip = ui.clip_rect();
        ui.set_clip_rect(rect.intersect(old_clip));
        dots(ui, &place);
        self.paint_links(ui, &place, graph, &shapes);
        let focused = self.paint_nodes(ui, &place, work, graph, &shapes, textures);
        self.paint_gesture(ui, &place, &shapes);
        ui.set_clip_rect(old_clip);

        let focused = if response.has_focus() {
            Focused::Canvas
        } else {
            self.by_pointer = false;
            focused
        };
        if focused != Focused::Elsewhere && self.menu.is_none() {
            self.keys(ui, id, focused, work, &shapes);
        }
        if response.has_focus() && !self.by_pointer {
            let stroke = egui::Stroke::new(1.0, ACCENT);
            ui.painter()
                .rect_stroke(rect, 0.0, stroke, egui::StrokeKind::Inside);
        }
    }

    fn wheel(&mut self, ui: &Ui, response: &egui::Response) {
        if !response.contains_pointer() || self.menu.is_some() {
            return;
        }
        let Some(pointer) = ui.input(|i| i.pointer.hover_pos()) else {
            return;
        };
        let (scroll, zoom) = ui.input(|i| (i.smooth_scroll_delta(), i.zoom_delta()));
        let under = (pointer - response.rect.min).into();
        if scroll.x != 0.0 {
            self.look(self.view.panned([scroll.x, 0.0]));
        }
        let by = (scroll.y * 0.004).exp() * zoom;
        if by != 1.0 {
            self.look(self.view.zoomed(by, under));
        }
    }

    fn pointer(
        &mut self,
        ui: &Ui,
        response: &egui::Response,
        work: &mut Work,
        graph: &MaterialGraph,
        shapes: &Shapes,
    ) {
        let (rect, view) = (response.rect, self.view);
        let place = Place { rect, view };
        let input = ui.input(|i| i.clone_for_canvas());
        let Some(pointer) = input.at else {
            return;
        };
        // A slow frame holds the press together with movement, or even the release.
        let short = input.pressed.is_some_and(|b| response.clicked_by(b));
        if input.pressed.is_some() && (short || response.is_pointer_button_down_on()) {
            let start = input.start.unwrap_or(pointer);
            self.press(ui, response, &input, start, &place, graph, shapes);
        }
        let (at, local) = (place.canvas(pointer), place.local(pointer));
        let zoom = self.view.zoom;
        match &mut self.gesture {
            None => return,
            Some(Gesture::Pan { from, view }) => {
                let view = view.panned([local[0] - from[0], local[1] - from[1]]);
                self.look(view);
                ui.set_cursor_icon(egui::CursorIcon::Grabbing);
            }
            Some(Gesture::Move { from, by, moved }) => {
                *by = [at[0] - from[0], at[1] - from[1]];
                *moved |= (by[0].hypot(by[1])) * zoom > STILL;
            }
            Some(Gesture::Cut { to, .. } | Gesture::Link { to, .. }) => *to = at,
            Some(Gesture::Box { from, to, keep }) => {
                *to = at;
                let area = Area::between(*from, at);
                let small = (0..2).all(|i| area.max[i] - area.min[i] < 2.0);
                self.chosen = keep.clone();
                if !small {
                    let touched = shapes.iter().filter(|(_, s)| s.area().touches(&area));
                    self.chosen.extend(touched.map(|(id, _)| *id));
                }
            }
        }
        if !input.down {
            let under = under(pointer, &place, &stacked(graph, self), graph, shapes);
            self.finish(work, shapes, under, at);
        }
    }

    #[expect(clippy::too_many_arguments, reason = "what a press depends on")]
    fn press(
        &mut self,
        ui: &Ui,
        response: &egui::Response,
        input: &CanvasInput,
        pointer: Pos2,
        place: &Place,
        graph: &MaterialGraph,
        shapes: &Shapes,
    ) {
        response.request_focus();
        self.by_pointer = true;
        self.pending = None;
        let button = input.pressed;
        let at = place.canvas(pointer);
        if button == Some(PointerButton::Secondary) {
            self.gesture = None;
            self.menu = Some(AddNode::new(at, Some(pointer), None));
            return;
        }
        let held = ui.input(|i| i.key_down(Key::Space)) || input.modifiers.alt;
        let primary = button == Some(PointerButton::Primary);
        if button == Some(PointerButton::Middle) || primary && held {
            let (from, view) = (place.local(pointer), self.view);
            self.gesture = Some(Gesture::Pan { from, view });
            return;
        }
        if !primary {
            return;
        }
        let shift = input.modifiers.shift;
        let cut = input.modifiers.command;
        self.gesture = match under(pointer, place, &stacked(graph, self), graph, shapes) {
            Under::Socket(socket) => {
                let link = graph.link_into(socket.node, &socket.key);
                let lifted = link.filter(|_| !socket.output).cloned();
                // A linked input gives its link, which goes on from the other end.
                let from = lifted.as_ref().and_then(|link| {
                    let sockets = Socket::all(shapes.get(&link.from)?);
                    let mut sockets = sockets.into_iter();
                    sockets.find(|s| s.output && s.key == link.output)
                });
                let from = from.unwrap_or(socket);
                Some(Gesture::Link {
                    from,
                    to: at,
                    lifted,
                })
            }
            Under::Node(id) => {
                if shift || !self.chosen.contains(&id) {
                    self.choose(id, shift);
                }
                self.chosen_link = None;
                Some(Gesture::Move {
                    from: at,
                    by: [0.0; 2],
                    moved: false,
                })
            }
            _ if cut => Some(Gesture::Cut { from: at, to: at }),
            Under::Link(link) => {
                self.chosen.clear();
                self.chosen_link = Some(link);
                None
            }
            Under::Nothing => {
                self.chosen_link = None;
                if !shift {
                    self.chosen.clear();
                }
                let keep = self.chosen.clone();
                Some(Gesture::Box {
                    from: at,
                    to: at,
                    keep,
                })
            }
        };
    }

    fn paint_links(&self, ui: &Ui, place: &Place, graph: &MaterialGraph, shapes: &Shapes) {
        let zoom = self.view.zoom;
        for link in &graph.links {
            let Some(ends) = ends_of(link, shapes) else {
                continue;
            };
            let points = place.curve(ends);
            if !Rect::from_points(&points).intersects(place.rect) {
                continue;
            }
            let output = shapes[&link.from].info.output(&link.output);
            let color = output.map_or(Color32::GRAY, |o| node::socket_color(o.socket));
            let chosen = self.chosen_link.as_ref() == Some(link);
            let (width, color) = if chosen {
                (4.0, color)
            } else {
                (2.0, color.gamma_multiply(0.8))
            };
            wire(ui, points, egui::Stroke::new(width * zoom.max(0.5), color));
        }
    }

    /// Draws the nodes and makes them known to the keyboard. Gives which of them has it.
    fn paint_nodes(
        &mut self,
        ui: &mut Ui,
        place: &Place,
        work: &Work,
        graph: &MaterialGraph,
        shapes: &Shapes,
        textures: &mut Pictures,
    ) -> Focused {
        let zoom = self.view.zoom;
        let pointer = ui.input(|i| i.pointer.hover_pos());
        let pointer = pointer.filter(|p| place.rect.contains(*p));
        let mut focused = Focused::Elsewhere;
        let mut reveal = None;
        let linking = self.linking().cloned();
        for id in stacked(graph, self) {
            let Some(shape) = shapes.get(&id) else {
                continue;
            };
            let rect = place.area(shape.area());
            let chosen = self.chosen.contains(&id);
            let seen = rect.expand(REACH * zoom).intersects(place.rect);
            if seen {
                Card {
                    shape,
                    chosen,
                    picture: work.shown.pictures.get(&id),
                    rect,
                    zoom,
                }
                .paint(ui, graph, textures);
            }
            let label = &*shape.info.label;
            let head = Rect::from_min_size(rect.min, egui::vec2(rect.width(), HEAD * zoom));
            let node_id = ui.make_persistent_id(("node", id));
            let response = ui.interact(head, node_id, Sense::focusable_noninteractive());
            response.widget_info(|| {
                WidgetInfo::selected(WidgetType::Button, true, chosen, format!("Node {label}"))
            });
            if self.gesture.is_none() && self.menu.is_none() {
                Tip::new(label).hint(&shape.info.hint).on(&response);
            }
            if response.has_focus() {
                outline(ui, rect.expand(2.0), 5.0 * zoom);
                focused = Focused::Node(id);
                if response.gained_focus() {
                    reveal = Some(rect);
                }
            }
            if !seen {
                continue;
            }
            for (row, socket) in Socket::all(shape).into_iter().enumerate() {
                let at = place.show(node::place(shape, row));
                let area = Rect::from_center_size(at, egui::Vec2::splat(2.0 * REACH * zoom));
                let linked = socket.linked(graph);
                let socket_id = node_id.with((socket.output, &socket.key));
                let response = ui.interact(area, socket_id, Sense::focusable_noninteractive());
                response.widget_info(|| {
                    let name = if socket.output {
                        &shape.info.outputs[row].label
                    } else {
                        &shape.inputs[row - shape.info.outputs.len()].label
                    };
                    let side = if socket.output { "output" } else { "input" };
                    let more = if linked { ", linked" } else { "" };
                    let name = format!("{name}, {side} of {label}{more}");
                    WidgetInfo::labeled(WidgetType::Button, true, name)
                });
                let fit = linking.as_ref().map_or(Fit::Any, |from| {
                    let link = from.joined(&socket);
                    let fits = link.is_ok_and(|link| {
                        let refusal = graph.refusal(work.shown.catalog, &link);
                        refusal.is_none()
                    });
                    if fits { Fit::Fits } else { Fit::Refuses }
                });
                let lit = pointer.is_some_and(|p| area.contains(p));
                node::paint_socket(ui.painter(), at, zoom, &socket, linked, (fit, lit));
                if response.has_focus() {
                    outline(ui, area, REACH * zoom);
                    focused = Focused::Socket(socket);
                }
            }
        }
        // A node reached with the Tab key is brought into view.
        if let Some(rect) = reveal {
            let window = place.rect;
            let shift = |low: f32, high: f32, start: f32, end: f32| {
                if low < start {
                    start - low + 16.0
                } else if high > end {
                    (end - high - 16.0).max(start - low + 16.0)
                } else {
                    0.0
                }
            };
            self.view = self.view.panned([
                shift(rect.left(), rect.right(), window.left(), window.right()),
                shift(rect.top(), rect.bottom(), window.top(), window.bottom()),
            ]);
        }
        focused
    }

    fn paint_gesture(&self, ui: &Ui, place: &Place, shapes: &Shapes) {
        let painter = ui.painter();
        match &self.gesture {
            Some(Gesture::Box { from, to, .. }) => {
                let area = place.area(Area::between(*from, *to));
                let stroke = egui::Stroke::new(1.0, ACCENT);
                let fill = ACCENT.gamma_multiply(0.12);
                painter.rect(area, 0.0, fill, stroke, egui::StrokeKind::Inside);
            }
            Some(Gesture::Cut { from, to }) => {
                let line = [place.show(*from), place.show(*to)];
                let stroke = egui::Stroke::new(1.5, CUT);
                painter.extend(egui::Shape::dashed_line(&line, stroke, 6.0, 4.0));
            }
            Some(Gesture::Link { from, to, .. }) => {
                let Some(shape) = shapes.get(&from.node) else {
                    return;
                };
                let row = Socket::all(shape).iter().position(|s| s == from);
                let fixed = node::place(shape, row.unwrap_or(0));
                let ends = if from.output {
                    [fixed, *to]
                } else {
                    [*to, fixed]
                };
                let color = node::socket_color(from.socket);
                let curve = CubicBezierShape::from_points_stroke(
                    place.curve(ends),
                    false,
                    Color32::TRANSPARENT,
                    egui::Stroke::NONE,
                );
                let line = curve.flatten(Some(1.0));
                let stroke = egui::Stroke::new(2.0, color);
                painter.extend(egui::Shape::dashed_line(&line, stroke, 5.0, 4.0));
            }
            _ => {}
        }
    }

    fn keys(&mut self, ui: &Ui, canvas: Id, focused: Focused, work: &mut Work, shapes: &Shapes) {
        let on_canvas = focused == Focused::Canvas;
        let busy = self.gesture.is_some() || self.pending.is_some();
        let something = busy || !self.chosen.is_empty() || self.chosen_link.is_some();
        // What the canvas takes for itself; the rest of the keys move the focus.
        if let Some(id) = ui.memory(|m| m.focused()) {
            let filter = egui::EventFilter {
                tab: on_canvas && self.by_pointer,
                horizontal_arrows: true,
                vertical_arrows: true,
                escape: something,
            };
            ui.memory_mut(|m| m.set_focus_lock_filter(id, filter));
        }
        let pointer = ui.input(|i| i.pointer.hover_pos());
        let pressed: Vec<(Key, Modifiers)> = ui.input(|i| {
            let pressed = i.events.iter().filter_map(|event| match event {
                egui::Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } => Some((*key, *modifiers)),
                _ => None,
            });
            pressed.collect()
        });
        for (key, modifiers) in pressed {
            let (command, shift) = (modifiers.command, modifiers.shift);
            let step = if shift { 50.0 } else { 10.0 };
            let arrow = match key {
                Key::ArrowLeft => Some([-1.0, 0.0]),
                Key::ArrowRight => Some([1.0, 0.0]),
                Key::ArrowUp => Some([0.0, -1.0]),
                Key::ArrowDown => Some([0.0, 1.0]),
                _ => None,
            };
            match key {
                Key::Z if command && shift => work.edits.push(Edit::Redo),
                Key::Z if command => work.edits.push(Edit::Undo),
                Key::Y if command => work.edits.push(Edit::Redo),
                Key::C if command => self.copy(work),
                Key::X if command => {
                    self.copy(work);
                    self.chosen_link = None;
                    self.remove(work);
                }
                Key::V if command => self.paste(work),
                Key::D if command || shift => self.duplicate(work),
                Key::A if command => {
                    self.chosen_link = None;
                    self.chosen = work.graph.nodes.iter().map(|n| n.id).collect();
                }
                _ if command => {}
                Key::A if shift => self.menu_at(ui, canvas, pointer),
                Key::Tab if on_canvas && self.by_pointer && !shift => {
                    self.menu_at(ui, canvas, pointer);
                }
                Key::Delete | Key::Backspace => self.remove(work),
                Key::F => self.frame(shapes, self.chosen.len() > 1),
                Key::Home => self.frame(shapes, false),
                Key::Escape if busy => {
                    self.gesture = None;
                    self.pending = None;
                    self.notice.clear();
                }
                Key::Escape => {
                    self.chosen.clear();
                    self.chosen_link = None;
                    self.notice.clear();
                }
                Key::Enter | Key::Space => match &focused {
                    Focused::Node(id) => self.choose(*id, shift),
                    Focused::Socket(socket) => self.socket_key(work, socket.clone()),
                    _ => {}
                },
                _ => {
                    let Some(arrow) = arrow else { continue };
                    if self.chosen.is_empty() {
                        self.view = self.view.panned(arrow.map(|a: f32| -40.0 * a));
                    } else {
                        self.nudge(work, arrow.map(|a: f32| step * a));
                    }
                }
            }
        }
    }

    /// Opens the menu of nodes at the pointer, or in the canvas when it is elsewhere.
    fn menu_at(&mut self, ui: &Ui, canvas: Id, pointer: Option<Pos2>) {
        let Some(rect) = ui.ctx().read_response(canvas).map(|r| r.rect) else {
            return;
        };
        let view = self.view;
        let middle = egui::pos2(rect.center().x - 118.0, rect.top() + 60.0);
        let at = pointer.filter(|p| rect.contains(*p)).unwrap_or(middle);
        let place = Place { rect, view };
        self.menu = Some(AddNode::new(place.canvas(at), Some(at), None));
    }

    /// Shows the menu of nodes while it is open.
    pub(super) fn add_menu(&mut self, ui: &mut Ui, canvas: Rect, work: &mut Work) {
        let Some(mut menu) = self.menu.take() else {
            return;
        };
        let view = self.view;
        let place = Place { rect: canvas, view };
        let at = menu.window.unwrap_or_else(|| place.show(menu.at));
        match menu.show(ui.ctx(), at, work.shown.catalog) {
            super::add_node::Answer::Open => self.menu = Some(menu),
            super::add_node::Answer::Closed => self.back(ui),
            super::add_node::Answer::Picked(kind) => {
                self.back(ui);
                self.add(work, &kind, menu.at, menu.link);
            }
        }
    }
    /// The canvas has the keyboard again.
    fn back(&mut self, ui: &Ui) {
        self.by_pointer = true;
        let canvas = ui.make_persistent_id("nodes");
        ui.memory_mut(|m| m.request_focus(canvas));
    }
}

struct CanvasInput {
    at: Option<Pos2>,
    /// Where the button went down.
    start: Option<Pos2>,
    pressed: Option<PointerButton>,
    /// Any button is held.
    down: bool,
    modifiers: Modifiers,
}
trait ForCanvas {
    fn clone_for_canvas(&self) -> CanvasInput;
}
impl ForCanvas for egui::InputState {
    fn clone_for_canvas(&self) -> CanvasInput {
        let buttons = [
            PointerButton::Primary,
            PointerButton::Middle,
            PointerButton::Secondary,
        ];
        let pressed = |b: &PointerButton| self.pointer.button_pressed(*b);
        CanvasInput {
            at: self.pointer.interact_pos(),
            start: self.pointer.press_origin(),
            pressed: buttons.into_iter().find(pressed),
            down: self.pointer.any_down(),
            modifiers: self.modifiers,
        }
    }
}

/// What lies under a place in the window.
fn under(
    pointer: Pos2,
    place: &Place,
    stacked: &[u32],
    graph: &MaterialGraph,
    shapes: &Shapes,
) -> Under {
    let at = place.canvas(pointer);
    for shape in stacked.iter().rev().filter_map(|id| shapes.get(id)) {
        let near = |row: &usize| {
            let socket = node::place(shape, *row);
            (at[0] - socket[0]).hypot(at[1] - socket[1]) <= REACH
        };
        let rows = shape.info.outputs.len() + shape.inputs.len();
        if let Some(row) = (0..rows).find(near) {
            return Under::Socket(Socket::all(shape).swap_remove(row));
        }
        let area = shape.area();
        if (0..2).all(|i| (area.min[i]..=area.max[i]).contains(&at[i])) {
            return Under::Node(shape.node.id);
        }
    }
    let reach = 5.5_f32.max(4.0 / place.view.zoom) * place.view.zoom;
    let close = |link: &&GraphLink| {
        let Some(ends) = ends_of(link, shapes) else {
            return false;
        };
        let points = place.curve(ends);
        if !Rect::from_points(&points).expand(reach).contains(pointer) {
            return false;
        }
        let curve = CubicBezierShape::from_points_stroke(
            points,
            false,
            Color32::TRANSPARENT,
            egui::Stroke::NONE,
        );
        let line: Vec<Pos2> = (0..=24).map(|i| curve.sample(i as f32 / 24.0)).collect();
        line.windows(2)
            .any(|part| distance(pointer, part[0], part[1]) <= reach)
    };
    match graph.links.iter().rev().find(close) {
        Some(link) => Under::Link(link.clone()),
        None => Under::Nothing,
    }
}
fn distance(point: Pos2, from: Pos2, to: Pos2) -> f32 {
    let along = to - from;
    let share = (point - from).dot(along) / along.length_sq().max(1e-6);
    point.distance(from + along * share.clamp(0.0, 1.0))
}

fn wire(ui: &Ui, points: [Pos2; 4], stroke: egui::Stroke) {
    ui.painter().add(CubicBezierShape::from_points_stroke(
        points,
        false,
        Color32::TRANSPARENT,
        stroke,
    ));
}
fn outline(ui: &Ui, rect: Rect, round: f32) {
    let stroke = egui::Stroke::new(1.5, ACCENT);
    ui.painter()
        .rect_stroke(rect, round, stroke, egui::StrokeKind::Outside);
}

/// A grid of dots that moves and grows with the graph.
fn dots(ui: &Ui, place: &Place) {
    let rect = place.rect;
    ui.painter().rect_filled(rect, 0.0, WELL);
    let mut gap = 24.0 * place.view.zoom;
    while gap < 14.0 {
        gap *= 2.0;
    }
    let origin = place.show([0.0; 2]);
    let start = |low: f32, from: f32| low + (from - low).rem_euclid(gap);
    let mut mesh = egui::Mesh::default();
    let size = egui::Vec2::splat((2.0 * place.view.zoom).clamp(1.0, 3.0));
    let mut y = start(rect.top(), origin.y);
    while y < rect.bottom() {
        let mut x = start(rect.left(), origin.x);
        while x < rect.right() {
            let dot = Rect::from_center_size(egui::pos2(x, y), size);
            mesh.add_colored_rect(dot, DOTS);
            x += gap;
        }
        y += gap;
    }
    ui.painter().add(mesh);
}
