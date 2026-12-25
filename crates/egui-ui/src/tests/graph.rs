//! The graph of a material below the object.
use super::{layers::with_material, *};
use egui::{Key, Modifiers, PointerButton};
use pentimento_frontend_core::material_graph::{MaterialGraph, ParamValue};

/// A material whose graph is open.
fn opened() -> (Harness, MaterialGraph) {
    opened_with("worn_paint")
}
fn opened_with(key: &str) -> (Harness, MaterialGraph) {
    let (mut h, graph) = with_material(key);
    h.size = egui::vec2(1440.0, 1000.0);
    h.settle();
    // The dock is higher than this window; the button is at its end.
    open(&mut h);
    h.settle();
    (h, serde_json::from_value(graph).unwrap())
}
fn open(h: &mut Harness) {
    let edited = pentimento_frontend_core::live_layers::EditedGraph {
        mesh: 3,
        layer: 1,
        mask: None,
    };
    h.snapshot.live.open(edited);
    h.frame(vec![]);
}
fn sent(commands: Vec<UiToBevy>) -> MaterialGraph {
    let graphs: Vec<_> = commands
        .into_iter()
        .filter_map(|command| match command {
            UiToBevy::PaintCommand(PaintCommand::UvLayers {
                command:
                    UvLayerCommand::Live {
                        command: LiveLayerCommand::SetGraph { graph, .. },
                    },
            }) => Some(graph),
            _ => None,
        })
        .collect();
    let [graph] = &graphs[..] else {
        panic!("one edit, not {}", graphs.len());
    };
    serde_json::from_value(graph.clone()).unwrap()
}
fn canvas(h: &Harness) -> egui::Rect {
    h.control("Nodes and links").rect
}
/// The name of a node on the canvas, which is where it can be taken.
fn node(h: &Harness, label: &str) -> egui::Pos2 {
    let name = format!("Node {label}");
    let node = h.controls.iter().find(|c| c.name == name);
    node.unwrap_or_else(|| panic!("no node {label}"))
        .rect
        .center()
}
fn socket(h: &Harness, start: &str) -> Control {
    let socket = h.controls.iter().find(|c| c.name.starts_with(start));
    socket
        .unwrap_or_else(|| panic!("no socket {start}"))
        .clone()
}
/// A place of the canvas without anything.
fn nothing(h: &Harness) -> egui::Pos2 {
    canvas(h).left_top() + egui::vec2(12.0, 12.0)
}
/// Starts with only the end of the graph.
fn empty(h: &mut Harness) -> MaterialGraph {
    h.press(nothing(h));
    h.key_with(Key::A, COMMAND);
    sent(h.key(Key::Delete));
    h.settle();
    h.click("Show everything");
    h.settle();
    // New nodes come to the middle.
    let end = node(h, "Material");
    let graph = sent(h.drag(end, end + egui::vec2(230.0, 0.0)));
    h.settle();
    graph
}
fn added(h: &mut Harness, search: &str) -> MaterialGraph {
    h.click("Add node");
    h.settle();
    h.frame(vec![egui::Event::Text(search.into())]);
    h.frame(vec![]);
    let graph = sent(h.key(Key::Enter));
    h.settle();
    graph
}

#[test]
fn the_graph_opens_below_the_object_and_shows_every_node() {
    let (h, graph) = opened();
    let canvas = canvas(&h);
    assert!(canvas.top() > 300.0 && canvas.bottom() <= h.size.y);
    let shown = h.controls.iter().filter(|c| c.name.starts_with("Node "));
    assert_eq!(shown.clone().count(), graph.nodes.len());
    for node in shown {
        assert!(
            canvas.contains_rect(node.rect),
            "{} at {:?} is out of {canvas:?}",
            node.name,
            node.rect
        );
    }
    assert!(h.shows("Material of Rust"));
    let regions = h.runtime.ui_regions();
    assert!(regions.iter().any(|r| r.contains_rect(canvas)));
}

#[test]
fn a_node_is_moved_once_it_is_let_go() {
    let (mut h, graph) = opened();
    let end = graph.nodes.iter().find(|n| n.kind == "Material").unwrap();
    let from = node(&h, "Material");
    let edited = sent(h.drag(from, from - egui::vec2(60.0, 30.0)));
    let moved = edited.node(end.id).unwrap();
    assert!(moved.at[0] < end.at[0] - 30.0 && moved.at[1] < end.at[1]);
    assert_eq!(edited.links, graph.links);
    // A press without a move only chooses.
    h.settle();
    let from = node(&h, "Material");
    assert!(h.press(from).is_empty());
    let other = h.runtime.graph.chosen_count();
    assert_eq!(other, 1);
}

#[test]
fn nodes_are_added_by_name_and_linked_by_dragging() {
    let (mut h, _) = opened();
    let graph = empty(&mut h);
    assert_eq!(graph.nodes.len(), 1, "the end stays");
    let graph = added(&mut h, "bricks");
    assert_eq!(graph.nodes[1].kind, "Bricks");
    h.click("Show everything");
    h.settle();
    let output = h
        .controls
        .iter()
        .find(|c| c.name.contains("output of Bricks"))
        .unwrap()
        .rect
        .center();
    let input = socket(&h, "Roughness, input of Material").rect.center();
    let linked = sent(h.drag(output, input));
    let link = &linked.links[0];
    assert_eq!((link.from, link.to), (graph.nodes[1].id, graph.nodes[0].id));
    assert_eq!(link.input, "roughness");
    h.settle();
    assert!(
        socket(&h, "Roughness, input of Material")
            .name
            .ends_with(", linked")
    );
    // Taking the link off its input and dropping it on nothing removes it.
    let cut = sent(h.drag(input, nothing(&h)));
    assert!(cut.links.is_empty());
}

#[test]
fn a_slow_frame_that_holds_press_and_movement_still_starts_where_it_was_pressed() {
    let (mut h, _) = opened();
    empty(&mut h);
    added(&mut h, "bricks");
    h.click("Show everything");
    h.settle();
    let output = h
        .controls
        .iter()
        .find(|c| c.name.contains("output of Bricks"))
        .unwrap()
        .rect
        .center();
    let input = socket(&h, "Roughness, input of Material").rect.center();
    let primary = egui::PointerButton::Primary;
    h.frame(vec![egui::Event::PointerMoved(output)]);
    let down = h.button(output, primary, true);
    let away = egui::Event::PointerMoved(output.lerp(input, 0.5));
    h.frame(vec![down, away]);
    h.frame(vec![egui::Event::PointerMoved(input)]);
    let up = h.button(input, primary, false);
    assert_eq!(sent(h.frame(vec![up])).links.len(), 1);
    h.settle();
    // A click that is over within one frame chooses, too.
    let at = node(&h, "Bricks");
    h.press(nothing(&h));
    assert_eq!(h.runtime.graph.chosen_count(), 0);
    h.frame(vec![egui::Event::PointerMoved(at)]);
    let click = [true, false].map(|pressed| h.button(at, primary, pressed));
    h.frame(click.into());
    assert_eq!(h.runtime.graph.chosen_count(), 1);
}

#[test]
fn a_link_dropped_on_nothing_asks_what_should_be_there() {
    let (mut h, _) = opened();
    empty(&mut h);
    let input = socket(&h, "Color, input of Material").rect.center();
    assert!(h.drag(input, input - egui::vec2(120.0, 0.0)).is_empty());
    h.settle();
    assert!(h.has("Search nodes"));
    h.frame(vec![egui::Event::Text("ramp".into())]);
    h.frame(vec![]);
    let graph = sent(h.key(Key::Enter));
    let ramp = graph.nodes.iter().find(|n| n.kind == "Ramp").unwrap();
    assert_eq!(graph.links.len(), 1);
    assert_eq!(graph.links[0].from, ramp.id);
    assert_eq!(graph.links[0].input, "color");
}

#[test]
fn a_box_chooses_what_it_touches_and_keys_change_the_choice() {
    let (mut h, graph) = opened();
    let canvas = canvas(&h);
    h.drag(nothing(&h), canvas.right_bottom() - egui::vec2(12.0, 12.0));
    h.settle();
    assert_eq!(h.runtime.graph.chosen_count(), graph.nodes.len());
    let without = sent(h.key(Key::Delete));
    assert_eq!(without.nodes.len(), 1);
    // The history of the object takes it back; the scene must not see the key.
    let undo = h.key_with(Key::Z, COMMAND);
    assert!(matches!(layered(undo), UvLayerCommand::Undo));
    let (mut h, graph) = opened();
    let at = node(&h, "Material");
    h.press(at);
    assert!(h.key_with(Key::D, COMMAND).is_empty(), "the end is alone");
    let other = &h.snapshot.live.catalog.clone().unwrap();
    let first = &graph.nodes[0];
    let label = &other.node(&first.kind).unwrap().label;
    let at = node(&h, label);
    h.press(at);
    let doubled = sent(h.key_with(Key::D, COMMAND));
    assert_eq!(doubled.nodes.len(), graph.nodes.len() + 1);
    h.settle();
    let nudged = sent(h.key(Key::ArrowRight));
    let last = doubled.nodes.last().unwrap();
    let moved = nudged.node(last.id).unwrap();
    assert_eq!(moved.at, [last.at[0] + 10.0, last.at[1]]);
}

#[test]
fn copied_nodes_are_pasted_with_the_links_between_them() {
    let (mut h, graph) = opened();
    h.press(nothing(&h));
    h.key_with(Key::A, COMMAND);
    assert!(h.key_with(Key::C, COMMAND).is_empty());
    let pasted = sent(h.key_with(Key::V, COMMAND));
    let copies = graph.nodes.len() - 1;
    assert_eq!(pasted.nodes.len(), graph.nodes.len() + copies);
    assert!(pasted.links.len() > graph.links.len());
}

#[test]
fn the_view_is_panned_zoomed_and_framed() {
    let (mut h, _) = opened();
    let canvas = canvas(&h);
    let before = node(&h, "Material");
    let middle = canvas.center();
    let by = egui::vec2(-40.0, 25.0);
    assert!(
        h.drag_with(middle, middle + by, PointerButton::Middle)
            .is_empty()
    );
    h.settle();
    let after = node(&h, "Material");
    assert!((after - before - by).length() < 2.0, "{before:?} {after:?}");
    let width = |h: &Harness| socket_width(h);
    let narrow = width(&h);
    for _ in 0..6 {
        h.frame(vec![
            egui::Event::PointerMoved(middle),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Line,
                delta: egui::vec2(0.0, 1.0),
                phase: egui::TouchPhase::Move,
                modifiers: Modifiers::NONE,
            },
        ]);
    }
    for _ in 0..12 {
        h.frame(vec![]);
    }
    assert!(width(&h) > narrow * 1.1);
    h.click("Show everything");
    h.settle();
    let end = node(&h, "Material");
    assert!(canvas.contains(end));
}
fn socket_width(h: &Harness) -> f32 {
    let node = h.controls.iter().find(|c| c.name == "Node Material");
    node.unwrap().rect.width()
}

#[test]
fn a_right_click_adds_at_the_pointer_and_escape_puts_it_away() {
    let (mut h, _) = opened();
    empty(&mut h);
    let at = canvas(&h).left_center() + egui::vec2(60.0, 0.0);
    h.press_with(at, PointerButton::Secondary);
    h.settle();
    assert!(h.has("Search nodes"));
    h.key(Key::Escape);
    h.settle();
    assert!(!h.has("Search nodes"));
    // The canvas takes Tab after a click in it.
    h.press(at);
    h.key(Key::Tab);
    h.settle();
    assert!(h.has("Search nodes"));
}

#[test]
fn links_are_made_with_the_keyboard_too() {
    let (mut h, _) = opened();
    empty(&mut h);
    added(&mut h, "bricks");
    let focus = |h: &mut Harness, part: &str| {
        h.settle();
        let id = h.controls.iter().find(|c| c.name.contains(part));
        let rect = id.unwrap_or_else(|| panic!("{part}")).rect;
        h.key(Key::F6);
        for _ in 0..400 {
            h.frame(vec![]);
            let focused = h.ctx.memory(|m| m.focused());
            let focused = focused.and_then(|id| h.ctx.read_response(id));
            if focused.is_some_and(|r| r.rect.center().distance(rect.center()) < 0.5) {
                return;
            }
            h.key(Key::Tab);
        }
        panic!("{part} cannot be reached");
    };
    h.click("Show everything");
    focus(&mut h, "output of Bricks");
    assert!(h.key(Key::Enter).is_empty());
    h.settle();
    assert!(h.shows("Choose the other end of the link, or press Escape."));
    focus(&mut h, "Roughness, input of Material");
    let graph = sent(h.key(Key::Enter));
    assert_eq!(graph.links.len(), 1);
}

#[test]
fn settings_of_a_node_change_beside_the_canvas() {
    let (mut h, _) = opened();
    empty(&mut h);
    let graph = added(&mut h, "bricks");
    let id = graph.nodes[1].id;
    let catalog = h.snapshot.live.catalog.clone().unwrap();
    let info = catalog.node("Bricks").unwrap();
    let width = info.inputs.iter().find(|s| s.key == "width").unwrap();
    let changed = sent(h.number(&width.label, "40"));
    let values = &changed.node(id).unwrap().values;
    assert_eq!(width.value(values), ParamValue::Number(40.0));
    h.settle();
    let first = sent(h.click("Back to the first settings"));
    assert!(first.node(id).unwrap().values.is_empty());
}

#[test]
fn a_ramp_gets_colors_and_places() {
    let (mut h, _) = opened();
    empty(&mut h);
    let graph = added(&mut h, "ramp");
    let id = graph.nodes[1].id;
    let ramp = |graph: &MaterialGraph| match &graph.node(id).unwrap().values["ramp"] {
        ParamValue::Ramp(stops) => stops.clone(),
        other => panic!("{other:?}"),
    };
    h.settle();
    let stop = |h: &Harness, name| h.control_as(Role::Slider, name).rect.center();
    let [from, to] = ["Color 1", "Color 2"].map(|name| stop(&h, name));
    let more = sent(h.press(from.lerp(to, 0.25)));
    assert_eq!(ramp(&more).len(), 3);
    h.settle();
    let place = stop(&h, "Color 2");
    let moved = h.drag(place, from.lerp(to, 0.75));
    let last = sent(moved.into_iter().last().into_iter().collect());
    let at = ramp(&last)[1].at;
    assert!((at - 0.75).abs() < 0.03, "{at}");
    let fewer = sent(h.click("Remove this color"));
    // The two that it started with are not written down.
    assert!(fewer.node(id).unwrap().values.is_empty());
}

#[test]
fn a_stroke_and_another_layer_leave_the_graph_alone() {
    let (mut h, _) = opened();
    h.paint_state().target.active = true;
    let from = node(&h, "Material");
    assert!(h.drag(from, from - egui::vec2(60.0, 30.0)).is_empty());
    h.paint_state().target.active = false;
    let layers = h.paint_state().target.uv_layers.as_mut().unwrap();
    layers.layers[0].is_active = false;
    layers.layers[1].is_active = true;
    let commands = h.frame(vec![]);
    assert!(commands.iter().any(|c| matches!(
        c,
        UiToBevy::PaintCommand(PaintCommand::UvLayers {
            command: UvLayerCommand::Live {
                command: LiveLayerCommand::ShowGraph { layer_id: None, .. }
            }
        })
    )));
    h.settle();
    assert!(!h.has("Nodes and links"));
}

#[test]
fn the_height_of_the_pane_is_dragged_and_kept() {
    let (mut h, _) = opened();
    let before = canvas(&h).top();
    let edge = h.control("Height of the graph").rect.center();
    h.drag(edge, edge - egui::vec2(0.0, 80.0));
    h.settle();
    assert!((canvas(&h).top() - before + 80.0).abs() < 3.0);
    h.click("Close the graph");
    h.settle();
    assert!(!h.has("Nodes and links"));
    open(&mut h);
    h.settle();
    assert!((canvas(&h).top() - before + 80.0).abs() < 3.0);
}

/// Measures a large graph when asked, since times of a shared machine are no test.
#[test]
fn measure_frames_when_requested() {
    if std::env::var("PENTIMENTO_EGUI_TIMES").is_err() {
        return;
    }
    let (mut h, graph) = opened();
    let catalog = h.snapshot.live.catalog.clone().unwrap();
    let all = graph.nodes.iter().map(|n| n.id).collect();
    let mut large = graph.clone();
    while large.nodes.len() < 64 {
        let copies = graph.copied(&catalog, &all);
        let by = 40.0 * large.nodes.len() as f32;
        large = large.with_copies(&catalog, &copies, [0.0, by]).unwrap().0;
    }
    h.snapshot.live.set_graph(large.clone(), None, 0.0);
    h.settle();
    h.click("Show everything");
    h.settle();
    let time = |h: &mut Harness, name: &str, events: &dyn Fn(usize) -> Vec<egui::Event>| {
        let count = 200;
        let start = std::time::Instant::now();
        let mut shapes = 0;
        for step in 0..count {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, h.size)),
                time: Some(h.time + step as f64 * 0.016),
                events: events(step),
                ..Default::default()
            };
            let mut output = h.ctx.run_ui(input, |ui| {
                show_root_ui(ui.ctx(), &mut h.snapshot, &mut h.runtime);
            });
            h.textures.apply(&mut output.textures_delta);
            shapes = h.ctx.tessellate(output.shapes, 1.0).len();
        }
        h.time += count as f64 * 0.016;
        let each = start.elapsed().as_secs_f64() * 1000.0 / count as f64;
        println!("{name}: {each:.3} ms a frame, {shapes} meshes");
    };
    h.ctx.disable_accesskit();
    time(
        &mut h,
        &format!("{} nodes, idle", large.nodes.len()),
        &|_| vec![],
    );
    let rect = canvas(&h);
    let from = rect.center();
    h.frame(vec![egui::Event::PointerMoved(from)]);
    let down = h.button(from, PointerButton::Middle, true);
    h.time += 0.05;
    let time_now = Some(h.time);
    let input = |event| egui::RawInput {
        time: time_now,
        events: vec![event],
        ..Default::default()
    };
    let mut output = h.ctx.run_ui(input(down), |ui| {
        show_root_ui(ui.ctx(), &mut h.snapshot, &mut h.runtime);
    });
    h.textures.apply(&mut output.textures_delta);
    time(&mut h, "panning it", &|step| {
        let at = from + egui::vec2((step % 50) as f32, 0.0);
        vec![egui::Event::PointerMoved(at)]
    });
    h.snapshot.live.close();
    time(&mut h, "without a graph, idle", &|_| vec![]);
}
