//! Convert the native DOM's window coordinates and key events to the same
//! canvas actions used by egui. A gesture owns the pointer through release.
use super::{Panel, current};
use crate::bridge::DioxusBridge;
use dioxus::{html::input_data::MouseButton, prelude::*};
use pentimento_frontend_core::{
    editor::history_step,
    graph_editor::{Edit, Gesture, LEAST, Socket, Subject, Work, pane_height},
    graph_layout::{NODE_WIDTH, Point, shapes},
    material_graph::{GraphLink, ParamValue},
};
use pentimento_ipc::{EditMode, PaintCommand, UvLayerCommand};

pub(super) enum Action {
    Add,
    Pick(String),
    Search(String),
    Highlight(i32),
    Accept,
    Escape,
    Close,
    Delete,
    Copy(bool),
    Paste,
    Duplicate,
    SelectAll,
    Frame(bool),
    History(bool),
    Nudge(Point),
    Choose(u32, bool),
    Connect(Socket),
    Unlink(GraphLink),
    Reset(u32),
    Set(u32, String, ParamValue),
    Zoom(Point, f32, f32),
    Pan(bool),
    Resize,
    Taller(f32),
    Press {
        point: Point,
        button: MouseButton,
        modifiers: Modifiers,
    },
    Move(Point, bool),
}

#[derive(Default)]
pub(super) struct Search {
    pub at: Point,
    pub link: Option<Socket>,
    pub query: String,
    pub index: usize,
}

pub(super) fn shortcut(e: &KeyboardData) -> Option<Action> {
    let mods = e.modifiers();
    let shift = mods.shift();
    let ctrl = mods.ctrl() || (cfg!(target_os = "macos") && mods.meta());
    let step = if shift { 10. } else { 1. };
    Some(match e.key() {
        Key::Character(c) => match c.to_ascii_lowercase().as_str() {
            "a" if ctrl => Action::SelectAll,
            "a" if shift => Action::Add,
            "c" if ctrl => Action::Copy(false),
            "x" if ctrl => Action::Copy(true),
            "v" if ctrl => Action::Paste,
            "d" if ctrl || shift => Action::Duplicate,
            "f" if !ctrl => Action::Frame(true),
            "z" if ctrl => Action::History(shift),
            "y" if ctrl => Action::History(true),
            " " => Action::Pan(true),
            _ => return None,
        },
        Key::Tab if !shift => Action::Add,
        Key::Escape => Action::Escape,
        Key::Home => Action::Frame(false),
        Key::Delete | Key::Backspace => Action::Delete,
        Key::ArrowLeft => Action::Nudge([-step, 0.]),
        Key::ArrowRight => Action::Nudge([step, 0.]),
        Key::ArrowUp => Action::Nudge([0., -step]),
        Key::ArrowDown => Action::Nudge([0., step]),
        _ => return None,
    })
}

impl Panel {
    pub(super) fn dispatch(&mut self, bridge: &DioxusBridge, action: Action) {
        bridge.edit_graphs(|state| {
            let Some(open) = current(state) else { return };
            if self.subject.as_ref() != Some(&open.subject) {
                return;
            }
            let object = matches!(open.subject, Subject::Object(_));
            if matches!(action, Action::Close) {
                if object {
                    state.surface.close();
                } else {
                    state.live.close();
                }
                return;
            }
            let mut edits = vec![];
            let mut graph = open.graph.clone();
            let shown = open.shown();
            self.apply(
                action,
                &mut Work {
                    shown: &shown,
                    graph: &mut graph,
                    edits: &mut edits,
                },
            );
            for edit in edits {
                match edit {
                    Edit::Graph(graph, _) if object => state.surface.set_graph(graph),
                    Edit::Graph(graph, run) => {
                        state
                            .live
                            .set_graph(graph, run.as_deref(), bridge.elapsed())
                    }
                    Edit::Undo | Edit::Redo => {
                        let redo = matches!(edit, Edit::Redo);
                        if object {
                            bridge.send(history_step(EditMode::None, redo));
                        } else {
                            bridge.paint(PaintCommand::UvLayers {
                                command: if redo {
                                    UvLayerCommand::Redo
                                } else {
                                    UvLayerCommand::Undo
                                },
                            });
                        }
                    }
                }
            }
        });
    }

    fn apply(&mut self, action: Action, work: &mut Work) {
        let editor = &mut self.editor;
        let graph = work.graph.clone();
        let catalog = work.shown.catalog;
        let local = |[x, y]: Point| [x, y - self.top];
        match action {
            Action::Add => {
                let [w, h] = editor.window;
                let at = editor.view.canvas([(w - NODE_WIDTH) / 2., h / 2. - 60.]);
                self.menu = Some(Search {
                    at,
                    link: editor.pending.take(),
                    ..Default::default()
                });
            }
            Action::Pick(kind) => {
                if let Some(menu) = self.menu.take() {
                    editor.add(work, &kind, menu.at, menu.link);
                }
            }
            Action::Search(query) => {
                if let Some(m) = &mut self.menu {
                    m.query = query;
                    m.index = 0;
                }
            }
            Action::Highlight(by) => {
                if let Some(m) = &mut self.menu {
                    let n = catalog.found(&m.query).len().max(1);
                    m.index = if by < 0 {
                        (m.index + n - 1) % n
                    } else {
                        (m.index + 1) % n
                    };
                }
            }
            Action::Accept => {
                if let Some(m) = &self.menu
                    && let Some(info) = catalog.found(&m.query).get(m.index)
                {
                    self.apply(Action::Pick(info.kind.clone()), work);
                }
            }
            Action::Escape => {
                if self.menu.take().is_none()
                    && editor.gesture.take().is_none()
                    && editor.pending.take().is_none()
                {
                    editor.chosen.clear();
                    editor.chosen_link = None;
                }
                self.resizing = false;
                editor.notice.clear();
            }
            Action::Close => {}
            Action::Delete => editor.remove(work),
            Action::Copy(cut) => {
                editor.copy(work);
                if cut {
                    editor.remove(work);
                }
            }
            Action::Paste => editor.paste(work),
            Action::Duplicate => editor.duplicate(work),
            Action::SelectAll => {
                editor.chosen_link = None;
                editor.chosen = graph.nodes.iter().map(|n| n.id).collect();
            }
            Action::Frame(selected) => editor.frame(
                &shapes(&graph, catalog, true),
                selected && editor.chosen.len() > 1,
            ),
            Action::History(redo) => {
                if !work.shown.locked {
                    work.edits.push(if redo { Edit::Redo } else { Edit::Undo });
                }
            }
            Action::Nudge(by) => {
                if editor.chosen.is_empty() {
                    editor.look(
                        editor
                            .view
                            .panned(by.map(|v| -40. * v.signum() * v.abs().min(1.))),
                    );
                } else {
                    editor.nudge(work, by);
                }
            }
            Action::Choose(id, shift) => editor.choose(id, shift),
            Action::Connect(socket) => editor.socket_key(work, socket),
            Action::Unlink(link) => editor.commit(work, graph.without_links(&[link]), None),
            Action::Reset(id) => editor.commit(work, graph.with_reset(id), None),
            Action::Set(id, key, value) => {
                if let Some(node) = graph.node(id)
                    && let Some(setting) = catalog.node(&node.kind).and_then(|n| n.setting(&key))
                {
                    editor.set(work, id, setting, value);
                }
            }
            Action::Zoom(point, x, y) => {
                let scale = (-y * 0.003).clamp(-2., 2.).exp();
                editor.look(editor.view.panned([-x, 0.]).zoomed(scale, local(point)));
            }
            Action::Pan(held) => self.space = held,
            Action::Resize => self.resizing = true,
            Action::Taller(by) => {
                editor.height = Some((pane_height(editor.height, self.window[1]) + by).max(LEAST))
            }
            Action::Press {
                point,
                button,
                modifiers,
            } => {
                let at = editor.view.canvas(local(point));
                self.menu = None;
                if button == MouseButton::Secondary {
                    self.menu = Some(Search {
                        at,
                        link: editor.pending.take(),
                        ..Default::default()
                    });
                } else if button == MouseButton::Auxiliary || modifiers.alt() || self.space {
                    editor.gesture = Some(Gesture::Pan {
                        from: local(point),
                        view: editor.view,
                    });
                } else if button == MouseButton::Primary {
                    let cut = modifiers.ctrl() || (cfg!(target_os = "macos") && modifiers.meta());
                    editor.press(
                        &graph,
                        &shapes(&graph, catalog, true),
                        at,
                        modifiers.shift(),
                        cut,
                    );
                }
            }
            Action::Move(point, release) => {
                if self.resizing {
                    editor.height =
                        Some(pane_height(Some(self.window[1] - point[1]), self.window[1]));
                    self.resizing = !release;
                } else if editor.gesture.is_some() {
                    let shapes = shapes(&graph, catalog, true);
                    let point = local(point);
                    editor.drag(point, &shapes);
                    if release {
                        let at = editor.view.canvas(point);
                        let under = editor.under(at, &graph, &shapes);
                        if let Some(from) = editor.finish(work, &shapes, under) {
                            self.menu = Some(Search {
                                at,
                                link: Some(from),
                                ..Default::default()
                            });
                        }
                    }
                }
            }
        }
    }
}
