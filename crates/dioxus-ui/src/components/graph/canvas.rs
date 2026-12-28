//! A clipped graph canvas. Only visible cards enter the DOM. Links and hit
//! tests use the same cubic path and the same socket coordinates.
use super::Action;
use dioxus::prelude::*;
use pentimento_frontend_core::{
    colors::{to_hex, to_srgb},
    graph_editor::{Editor, Gesture, Open, Socket, place, stacked},
    graph_layout::{
        Area, HEAD, NODE_WIDTH, NodeShape, PICTURE, Point, ROW, Shapes, View, curve, ends_of,
        shapes,
    },
    material_graph::{Control, MaterialGraph, ParamValue, SocketType},
};

fn color(socket: SocketType) -> &'static str {
    match socket {
        SocketType::Value => "#b4b4b4",
        SocketType::Color => "#d9b44a",
        SocketType::Vector => "#7f9fd6",
        SocketType::Surface => "#6cc08b",
    }
}

fn wire(ends: [Point; 2], view: View, stroke: &str, width: f32) -> Element {
    let [[x, y], [a, b], [c, d], [u, v]] = curve(ends).map(|p| view.show(p));
    rsx! { path { d:"M {x} {y} C {a} {b}, {c} {d}, {u} {v}", fill:"none", stroke:"{stroke}", stroke_width:"{width}" } }
}

fn gesture(editor: &Editor, shapes: &Shapes) -> Element {
    let view = editor.view;
    match &editor.gesture {
        Some(Gesture::Cut { from, to }) => {
            let [x, y] = view.show(*from);
            let [u, v] = view.show(*to);
            rsx! { path { d:"M {x} {y} L {u} {v}", fill:"none", stroke:"#e07a6a", stroke_width:"2" } }
        }
        Some(Gesture::Box { from, to, .. }) => {
            let area = Area::between(view.show(*from), view.show(*to));
            let [x, y] = area.min;
            let [u, v] = area.max;
            rsx! { rect { x:"{x}", y:"{y}", width:"{u-x}", height:"{v-y}", fill:"#a9bf93", fill_opacity:"0.15", stroke:"#a9bf93" } }
        }
        Some(Gesture::Link { from, to, .. }) => {
            let Some(shape) = shapes.get(&from.node) else {
                return rsx! {};
            };
            let Some(row) = Socket::all(shape).iter().position(|s| s == from) else {
                return rsx! {};
            };
            let start = place(shape, row);
            wire(
                if from.output {
                    [start, *to]
                } else {
                    [*to, start]
                },
                view,
                color(from.socket),
                2.,
            )
        }
        _ => rsx! {},
    }
}

pub(super) fn draw(open: &Open, editor: &Editor, send: EventHandler<Action>) -> Element {
    let preview = editor.preview(&open.graph);
    let graph = preview.as_ref().unwrap_or(&open.graph);
    let shapes = shapes(graph, open.catalog, true);
    let [w, h] = editor.window;
    let view = editor.view;
    let area = Area::between(view.canvas([-12., -12.]), view.canvas([w + 12., h + 12.]));
    let nodes = stacked(graph, editor);
    rsx! {
        svg { class:"graph-wires", xmlns:"http://www.w3.org/2000/svg", width:"{w}", height:"{h}", view_box:"0 0 {w} {h}",
            for link in &graph.links {
                if let Some(ends)=ends_of(link,&shapes) {
                    {
                        let stroke=shapes[&link.from].info.output(&link.output).map_or("#b4b4b4",|s| color(s.socket));
                        let width=if editor.chosen_link.as_ref()==Some(link) {4.} else {2.};
                        wire(ends,view,stroke,width*view.zoom.max(0.5))
                    }
                }
            }
            {gesture(editor,&shapes)}
        }
        for id in nodes {
            if let Some(shape)=shapes.get(&id) && shape.area().touches(&area) {
                {card(open,graph,shape,editor,send)}
            }
        }
    }
}

fn card(
    open: &Open,
    graph: &MaterialGraph,
    shape: &NodeShape,
    editor: &Editor,
    send: EventHandler<Action>,
) -> Element {
    let view = editor.view;
    let z = view.zoom;
    let [x, y] = view.show(shape.node.at);
    let id = shape.node.id;
    let selected = editor.chosen.contains(&id);
    let edge = if selected { "#a9bf93" } else { "#1b1b1b" };
    let head = if shape.info.is_end() {
        "#53634c"
    } else {
        "#3a3a3a"
    };
    let label = &shape.info.label;
    let doing = shape.info.doing(&shape.node.values);
    let sockets = Socket::all(shape);
    rsx! {
        div { key:"node-{id}", class:"graph-card", role:"group", aria_label:label.as_str(),
            style:"left:{x}px; top:{y}px; width:{NODE_WIDTH*z}px; height:{shape.height()*z}px; font-size:{12.5*z}px; outline:1px solid {edge};",
            button { title:shape.info.hint.as_str(), aria_label:"Choose {label}", aria_pressed:"{selected}",
                style:"height:{HEAD*z}px; background:{head}; gap:{5.*z}px; border-radius:4px 4px 0 0;",
                onkeydown:move |e| if e.key()==Key::Enter {
                    e.stop_propagation();
                    send.call(Action::Choose(id,e.modifiers().shift()));
                },
                span { "{label}" }
                span { style:"color:#aaa;", "{doing}" }
            }
            div { class:"node-picture", style:"height:{PICTURE*z}px;",
                if let Some(pic)=open.pictures.get(&id) {
                    img { src:pic.address.as_ref(), alt:"{label} preview", style:"width:{72.*z}px; height:{72.*z}px;" }
                }
            }
            for (index,socket) in sockets.into_iter().enumerate() {
                {port(shape,index,socket,graph,z,send)}
            }
        }
    }
}

fn port(
    shape: &NodeShape,
    index: usize,
    socket: Socket,
    graph: &MaterialGraph,
    z: f32,
    send: EventHandler<Action>,
) -> Element {
    let edge = color(socket.socket);
    let linked = socket.linked(graph);
    let fill = if linked { edge } else { "#232323" };
    let size = 10. * z;
    let position = if socket.output { "right" } else { "left" };
    let alignment = if socket.output {
        "flex-end"
    } else {
        "space-between"
    };
    let direction = if socket.output { "output" } else { "input" };
    let (label, detail) = if socket.output {
        (shape.info.outputs[index].label.as_str(), rsx! {})
    } else {
        let input = shape.inputs[index - shape.info.outputs.len()];
        let detail = match (linked, &input.control, input.value(&shape.node.values)) {
            (false, Control::Number { .. }, ParamValue::Number(v)) => {
                rsx! { span { style:"color:#aaa", "{v:.2}" } }
            }
            (false, Control::Color { .. }, ParamValue::Triple(c)) => {
                rsx! { span { style:"width:{20.*z}px; height:{11.*z}px; background:{to_hex(to_srgb(c))}" } }
            }
            _ => rsx! {},
        };
        (input.label.as_str(), detail)
    };
    rsx! {
        button { class:"port", aria_label:"{label} {direction}", aria_pressed:"{linked}",
            style:"height:{ROW*z}px; justify-content:{alignment}; padding:0 {11.*z}px;",
            onkeydown:move |e| if e.key()==Key::Enter { e.stop_propagation(); send.call(Action::Connect(socket.clone())); },
            i {style:"{position}:{-size/2.}px; width:{size}px; height:{size}px; border:1px solid {edge}; background:{fill};" }
            span { "{label}" }
            {detail}
        }
    }
}
