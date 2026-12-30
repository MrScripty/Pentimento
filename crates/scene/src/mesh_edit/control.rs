//! What keys and pointer do while an object is modeled.

use super::drag::Drag;
use super::session::{Choice, Order, Session, center, loop_preview};
use super::view::Sighting;
use crate::gizmo::{GizmoState, handle_axis_key};
use crate::gizmo_raycast::{GizmoGeometry, GizmoHandle, raycast_gizmo};
use bevy::prelude::*;
use painting::poly_mesh::search::Finder;
use painting::poly_mesh::tools::{Knife, KnifePoint, Spot};
use painting::poly_mesh::{Element, Refusal, Selection, pick, select};
use pentimento_ipc::{
    ExtrudeAlong, GizmoAxis, GizmoMode, MeshEditTool, MeshSelectionMode, ModelAction, ModelMenu,
    ModelOperation, ModelingCommand,
};
use std::collections::VecDeque;

/// Pixels that the pointer moves before a press counts as dragging.
const DRAG_START: f32 = 4.0;
/// Distance in pixels at which elements are picked.
const REACH: f32 = 18.0;
/// The same for points of the knife, which may also lie beside an element.
const SNAP: f32 = 9.0;
/// Length of the handles.
const HANDLE_PIXELS: f32 = 95.0;
/// Keys and clicks that are kept while something is worked out. If that takes longer
/// than this many seconds, nobody expects them to count any more.
const PATIENCE: f32 = 1.0;
const MOST_WAITING: usize = 32;

/// A key press keeps the modifier and cursor state it had when received.
/// Later keys in a rapid modeling sequence may already have changed both.
#[derive(Clone, Copy)]
pub(super) struct Press {
    pub code: KeyCode,
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub pointer: Option<Vec2>,
}

/// Keys and pointer of one frame.
#[derive(Clone, Default)]
pub(super) struct Input {
    pub keys: Vec<Press>,
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
    /// `None` while the pointer belongs to the interface or is elsewhere.
    pub pointer: Option<Vec2>,
    pub pressed: bool,
    pub released: bool,
    pub right: bool,
    pub wheel: i32,
}

impl Input {
    pub(super) fn has_key(&self, code: KeyCode) -> bool {
        self.keys.iter().any(|press| press.code == code)
    }
}

/// A tool that waits for the pointer.
pub(super) enum Running {
    Drag(Drag),
    /// The button went down, but it is open whether to click or to drag.
    Press {
        at: Vec2,
    },
    Box {
        from: Vec2,
        to: Vec2,
    },
    Loop {
        cuts: u32,
        edge: Option<u32>,
        lines: Vec<[Vec3; 2]>,
    },
    Knife {
        knife: Box<Knife>,
        /// Follows the cut, which the mesh of the session does not have yet.
        finder: Option<Box<Finder>>,
        hover: Option<KnifePoint>,
        way: Vec<Vec3>,
        blocked: bool,
    },
}

/// Everything the user controls, besides the mesh itself.
pub(super) struct Controls {
    pub tool: MeshEditTool,
    pub running: Option<Running>,
    pub see_through: bool,
    pub soft_radius: f32,
    /// Radius to return to when it is switched on again.
    soft_before: f32,
    pub menu: Option<ModelMenu>,
    /// Handles of the move, rotate and scale tools.
    pub gizmo: GizmoState,
    /// Middle of the selection, where the handles are.
    pub pivot: Option<Vec3>,
    /// What the pointer and the camera were when hovering was last worked out.
    seen: Option<(Vec2, Mat4)>,
    /// Keys and clicks for when the running work is done, oldest first.
    waiting: VecDeque<Input>,
    /// Sentences for the user.
    pub messages: Vec<String>,
}

impl Default for Controls {
    fn default() -> Self {
        Self {
            tool: MeshEditTool::Select,
            running: None,
            see_through: false,
            soft_radius: 0.0,
            soft_before: 0.5,
            menu: None,
            gizmo: GizmoState {
                always_visible: false,
                ..default()
            },
            pivot: None,
            seen: None,
            waiting: VecDeque::new(),
            messages: Vec::new(),
        }
    }
}

pub(super) fn element(mode: MeshSelectionMode) -> Element {
    match mode {
        MeshSelectionMode::Vertex => Element::Vertex,
        MeshSelectionMode::Edge => Element::Edge,
        MeshSelectionMode::Face => Element::Face,
    }
}

pub(super) fn mode(kind: Element) -> MeshSelectionMode {
    match kind {
        Element::Vertex => MeshSelectionMode::Vertex,
        Element::Edge => MeshSelectionMode::Edge,
        Element::Face => MeshSelectionMode::Face,
    }
}

fn loop_cut_tool() -> Running {
    Running::Loop {
        cuts: 1,
        edge: None,
        lines: Vec::new(),
    }
}

fn knife_tool(session: &Session) -> Running {
    Running::Knife {
        knife: Box::new(Knife::new(&session.now().mesh, &session.now().links)),
        finder: None,
        hover: None,
        way: Vec::new(),
        blocked: false,
    }
}

fn digit(key: KeyCode) -> Option<char> {
    Some(match key {
        KeyCode::Digit0 | KeyCode::Numpad0 => '0',
        KeyCode::Digit1 | KeyCode::Numpad1 => '1',
        KeyCode::Digit2 | KeyCode::Numpad2 => '2',
        KeyCode::Digit3 | KeyCode::Numpad3 => '3',
        KeyCode::Digit4 | KeyCode::Numpad4 => '4',
        KeyCode::Digit5 | KeyCode::Numpad5 => '5',
        KeyCode::Digit6 | KeyCode::Numpad6 => '6',
        KeyCode::Digit7 | KeyCode::Numpad7 => '7',
        KeyCode::Digit8 | KeyCode::Numpad8 => '8',
        KeyCode::Digit9 | KeyCode::Numpad9 => '9',
        KeyCode::Period | KeyCode::NumpadDecimal | KeyCode::Comma | KeyCode::NumpadComma => '.',
        KeyCode::Minus | KeyCode::NumpadSubtract => '-',
        _ => return None,
    })
}

impl Controls {
    fn note<T>(&mut self, result: Result<T, Refusal>) -> Option<T> {
        result
            .map_err(|refusal| self.messages.push(refusal.to_string()))
            .ok()
    }

    /// Whether the camera has to stay, and whether the wheel changes a number.
    pub fn holds(&self) -> (bool, bool) {
        let dragging = matches!(self.running, Some(Running::Drag(_) | Running::Box { .. }));
        (
            dragging,
            dragging || matches!(self.running, Some(Running::Loop { .. })),
        )
    }

    pub fn is_busy(&self) -> bool {
        matches!(self.running, Some(Running::Drag(_) | Running::Box { .. }))
            || matches!(&self.running, Some(Running::Knife { knife, .. }) if knife.point_count() > 0)
    }

    /// The tool is there, but has done nothing yet.
    pub fn is_waiting(&self) -> bool {
        match &self.running {
            Some(Running::Loop { .. }) => true,
            Some(Running::Knife { knife, .. }) => knife.point_count() == 0,
            _ => false,
        }
    }

    /// Let a waiting tool forget what it saw of an earlier mesh.
    pub fn look_again(&mut self, session: &Session) {
        self.seen = None;
        match &mut self.running {
            Some(Running::Loop { edge, lines, .. }) => {
                *edge = None;
                lines.clear();
            }
            Some(Running::Knife { knife, .. }) if knife.point_count() == 0 => {
                self.running = Some(knife_tool(session));
            }
            _ => {}
        }
    }

    /// One line about the running tool.
    pub fn describe(&self) -> Option<String> {
        Some(match self.running.as_ref()? {
            Running::Drag(drag) => drag.describe(),
            Running::Loop { cuts, .. } => format!(
                "Loop cut with {cuts} {}. Scroll for more, click an edge to cut, drag to slide, Esc to leave.",
                if *cuts == 1 { "cut" } else { "cuts" }
            ),
            Running::Knife { knife, .. } => match knife.point_count() {
                0 => "Knife. Click the first point of the cut. Esc to leave.".into(),
                _ => "Knife. Click further points, Enter to apply, Backspace for the last point, Esc to cancel.".into(),
            },
            Running::Press { .. } | Running::Box { .. } => return None,
        })
    }

    pub fn set_tool(&mut self, session: &mut Session, tool: MeshEditTool) {
        self.cancel(session);
        self.tool = tool;
        self.menu = None;
        self.sync_gizmo();
    }

    fn sync_gizmo(&mut self) {
        let dragged = match &self.running {
            Some(Running::Drag(drag)) => Some(drag),
            _ => None,
        };
        self.gizmo.is_active = dragged.is_some();
        self.gizmo.mode = match (dragged.map(|d| d.order.operation), self.tool) {
            (Some(ModelOperation::Move { .. } | ModelOperation::ExtrudeEdges { .. }), _) => {
                GizmoMode::Translate
            }
            (Some(ModelOperation::Rotate { .. }), _) => GizmoMode::Rotate,
            (Some(ModelOperation::Scale { .. }), _) => GizmoMode::Scale,
            (Some(_), _) => GizmoMode::None,
            (None, MeshEditTool::Move) => GizmoMode::Translate,
            (None, MeshEditTool::Rotate) => GizmoMode::Rotate,
            (None, MeshEditTool::Scale) => GizmoMode::Scale,
            _ => GizmoMode::None,
        };
    }

    /// Leave the running tool without a change.
    pub fn cancel(&mut self, session: &mut Session) {
        session.cancel();
        self.running = None;
        self.seen = None;
        self.gizmo.cancel();
        self.sync_gizmo();
    }

    /// Finish the running tool.
    pub fn apply(&mut self, session: &mut Session) {
        match self.running.take() {
            Some(Running::Drag(drag)) if drag.does_nothing() => session.cancel(),
            Some(Running::Drag(_)) => session.apply(),
            Some(Running::Knife { knife, finder, .. }) => {
                match knife.finish() {
                    Ok((mesh, links, picked)) => session.accept(mesh, links, &picked),
                    Err(refusal) => {
                        self.messages.push(refusal.to_string());
                        self.running = Some(Running::Knife {
                            knife,
                            finder,
                            hover: None,
                            way: Vec::new(),
                            blocked: false,
                        });
                        return;
                    }
                }
                self.seen = None;
            }
            _ => {}
        }
        self.gizmo.confirm();
        self.sync_gizmo();
    }

    pub fn command(&mut self, session: &mut Session, command: ModelingCommand) {
        match command {
            ModelingCommand::Apply => return self.apply(session),
            ModelingCommand::Cancel => {
                self.menu = None;
                return self.cancel(session);
            }
            ModelingCommand::SetMenu(menu) => {
                self.menu = menu;
                return;
            }
            ModelingCommand::Undo if self.take_back_point() => return,
            _ => {}
        }
        self.cancel(session);
        match command {
            ModelingCommand::Run(operation) => {
                let result = session.run(Order {
                    operation: self.with_soft_radius(operation),
                    edge: u32::MAX,
                });
                self.note(result);
            }
            ModelingCommand::Adjust(operation) => {
                let result = session.adjust(operation);
                self.note(result);
            }
            ModelingCommand::Act(action) => {
                self.menu = None;
                let result = session.act(action);
                self.note(result);
            }
            ModelingCommand::SelectMore => self.choose(session, Choice::More),
            ModelingCommand::SelectLess => self.choose(session, Choice::Less),
            ModelingCommand::SelectLinked => self.choose(session, Choice::Linked),
            ModelingCommand::SelectLoop => self.choose(session, Choice::Loops),
            ModelingCommand::Undo => {
                session.undo();
            }
            ModelingCommand::Redo => {
                session.redo();
            }
            ModelingCommand::SetSeeThrough(on) => {
                self.see_through = on;
            }
            ModelingCommand::SetSoftRadius(radius) => {
                if radius.is_finite() {
                    self.soft_radius = radius.clamp(0.0, 1.0e4);
                }
                if self.soft_radius > 0.0 {
                    self.soft_before = self.soft_radius;
                }
            }
            ModelingCommand::Apply | ModelingCommand::Cancel | ModelingCommand::SetMenu(_) => {}
        }
    }

    fn with_soft_radius(&self, mut operation: ModelOperation) -> ModelOperation {
        if let ModelOperation::Move { soft, .. }
        | ModelOperation::Rotate { soft, .. }
        | ModelOperation::Scale { soft, .. } = &mut operation
        {
            *soft = self.soft_radius;
        }
        operation
    }

    /// Take back the last point of a cut, if one is being drawn.
    fn take_back_point(&mut self) -> bool {
        self.seen = None;
        match &mut self.running {
            Some(Running::Knife { knife, .. }) => knife.undo(),
            _ => false,
        }
    }

    fn choose(&mut self, session: &mut Session, choice: Choice) {
        let result = session.choose(choice);
        self.note(result);
    }

    pub fn select_all(&mut self, session: &mut Session, on: bool) {
        self.cancel(session);
        if on {
            return self.choose(session, Choice::All);
        }
        let stage = session.now();
        session.select(Selection::none(stage.topology(), stage.selection.kind()));
    }

    pub fn toggle_all(&mut self, session: &mut Session) {
        let all = session.now().is_all_selected();
        self.select_all(session, !all);
    }

    pub fn invert(&mut self, session: &mut Session) {
        self.cancel(session);
        self.choose(session, Choice::Invert);
    }

    pub fn set_mode(&mut self, session: &mut Session, mode: MeshSelectionMode) {
        self.cancel(session);
        self.choose(session, Choice::Kind(element(mode)));
    }

    /// Take over what is finished, and tell why something was not possible.
    pub fn poll(&mut self, session: &mut Session) {
        let Some(refusal) = session.poll() else {
            return;
        };
        self.messages.push(refusal.to_string());
        if matches!(self.running, Some(Running::Drag(_))) && !session.has_preview() {
            self.cancel(session);
        }
    }

    /// Forget keys and clicks that came during work that was given up.
    pub fn forget_waiting(&mut self) {
        self.waiting.clear();
    }

    /// Handle one frame of input, after all that had to wait. What comes when the running
    /// work has taken long already is left out, except the end of a click.
    pub fn step(&mut self, session: &mut Session, input: &Input, view: &Sighting) {
        let mut inputs = std::mem::take(&mut self.waiting);
        let is_soon = session.waited() < PATIENCE && inputs.len() < MOST_WAITING;
        if !session.is_working() || is_soon || input.released {
            inputs.push_back(input.clone());
        }
        let escape = |input: &Input| input.has_key(KeyCode::Escape);
        if session.is_working() && (escape(input) || inputs.iter().any(escape)) {
            self.cancel(session);
            return;
        }
        while let Some(input) = inputs.pop_front() {
            let points = input.pressed || input.released || input.has_key(KeyCode::KeyL);
            if !session.is_working() && (!points || session.finder(false).is_some()) {
                self.act_on(session, &input, view);
                continue;
            }
            inputs.push_front(input);
            inputs.retain(|input| {
                !input.keys.is_empty() || input.pressed || input.released || input.right
            });
            self.waiting = inputs;
            return;
        }
    }

    fn act_on(&mut self, session: &mut Session, input: &Input, view: &Sighting) {
        for press in &input.keys {
            let at_key = Input {
                pointer: press.pointer,
                shift: press.shift,
                ctrl: press.ctrl,
                alt: press.alt,
                ..default()
            };
            self.key(session, press.code, &at_key, view);
            self.refresh(session, &at_key, view);
        }
        self.wait_for_pointer(session);
        if input.wheel != 0 {
            self.wheel(input.wheel);
        }
        let Some(pointer) = input.pointer else {
            // Released over the interface or outside of the window.
            if input.released {
                match self.running {
                    Some(Running::Drag(Drag { held: true, .. })) => self.apply(session),
                    Some(Running::Press { .. } | Running::Box { .. }) => self.running = None,
                    _ => {}
                }
            }
            return;
        };
        if input.right && self.running.is_some() {
            self.cancel(session);
            return;
        }
        if input.pressed {
            self.press(session, pointer, input, view);
        }
        self.follow(session, pointer, input, view);
        if input.released {
            self.release(session, pointer, input, view);
        }
    }

    /// Show a typed number at once, wherever the pointer is.
    fn refresh(&mut self, session: &mut Session, input: &Input, view: &Sighting) {
        if let Some(Running::Drag(drag)) = &self.running {
            let pointer = drag.pointer();
            self.follow(session, pointer, input, view);
        }
    }

    /// Loop cut and knife show where they would cut before any click.
    fn wait_for_pointer(&mut self, session: &Session) {
        if self.running.is_some() {
            return;
        }
        self.running = match self.tool {
            MeshEditTool::LoopCut => Some(loop_cut_tool()),
            MeshEditTool::Knife => Some(knife_tool(session)),
            _ => return,
        };
        self.seen = None;
    }

    fn wheel(&mut self, by: i32) {
        match &mut self.running {
            Some(Running::Drag(drag)) => drag.count(by),
            Some(Running::Loop { cuts, .. }) => {
                *cuts = cuts.saturating_add_signed(by).clamp(1, 1000);
                self.seen = None;
            }
            _ => {}
        }
    }

    fn key(&mut self, session: &mut Session, key: KeyCode, input: &Input, view: &Sighting) {
        if self.menu.is_some() {
            self.menu_key(session, key);
            return;
        }
        match self.running {
            Some(Running::Drag(_)) => return self.drag_key(session, key, input),
            Some(Running::Loop { .. } | Running::Knife { .. }) => {
                if self.cut_key(session, key, input) {
                    return;
                }
            }
            Some(Running::Box { .. } | Running::Press { .. }) => {
                if key == KeyCode::Escape {
                    self.cancel(session);
                }
                return;
            }
            None => {}
        }
        self.idle_key(session, key, input, view);
    }

    fn menu_key(&mut self, session: &mut Session, key: KeyCode) {
        let action = match (self.menu, key) {
            (Some(ModelMenu::Delete), KeyCode::KeyV) => ModelAction::DeleteVertices,
            (Some(ModelMenu::Delete), KeyCode::KeyE) => ModelAction::DeleteEdges,
            (Some(ModelMenu::Delete), KeyCode::KeyF) => ModelAction::DeleteFaces,
            (Some(ModelMenu::Delete), KeyCode::KeyD) => match session.now().selection.kind() {
                Element::Vertex => ModelAction::DissolveVertices,
                Element::Edge => ModelAction::DissolveEdges,
                Element::Face => ModelAction::DissolveFaces,
            },
            (Some(ModelMenu::Merge), KeyCode::KeyC) => ModelAction::MergeAtCenter,
            (Some(ModelMenu::Merge), KeyCode::KeyF) => ModelAction::MergeAtFirst,
            (Some(ModelMenu::Merge), KeyCode::KeyL) => ModelAction::MergeAtLast,
            (Some(ModelMenu::Merge), KeyCode::KeyO) => ModelAction::Collapse,
            (Some(ModelMenu::Merge), KeyCode::KeyB) => {
                self.menu = None;
                let distance = 0.01;
                let operation = ModelOperation::MergeByDistance { distance };
                return self.command(session, ModelingCommand::Run(operation));
            }
            // Any other key belongs to nothing while the menu waits.
            _ => {
                if matches!(
                    key,
                    KeyCode::Escape | KeyCode::KeyM | KeyCode::KeyX | KeyCode::Delete
                ) {
                    self.menu = None;
                }
                return;
            }
        };
        self.command(session, ModelingCommand::Act(action));
    }

    fn drag_key(&mut self, session: &mut Session, key: KeyCode, input: &Input) {
        let Some(Running::Drag(drag)) = &mut self.running else {
            return;
        };
        let axis = match key {
            KeyCode::KeyX => Some(GizmoAxis::X),
            KeyCode::KeyY => Some(GizmoAxis::Y),
            KeyCode::KeyZ => Some(GizmoAxis::Z),
            _ => None,
        };
        if let Some(axis) = axis.filter(|_| drag.takes_axes() && !input.ctrl) {
            handle_axis_key(&mut self.gizmo, axis, input.shift);
            drag.axis = self.gizmo.axis_constraint;
            drag.space = self.gizmo.coordinate_space;
            return;
        }
        match key {
            KeyCode::Enter | KeyCode::NumpadEnter | KeyCode::Space => self.apply(session),
            KeyCode::Escape => self.cancel(session),
            KeyCode::Backspace => {
                drag.typed.pop();
            }
            KeyCode::NumpadAdd | KeyCode::Equal => drag.count(1),
            // Another transform key changes what the drag does.
            KeyCode::KeyG | KeyCode::KeyR | KeyCode::KeyS
                if !input.ctrl && drag.takes_axes() && !drag.held =>
            {
                let start = drag.start();
                self.cancel(session);
                self.transform(session, key, start);
            }
            _ => {
                if let Some(character) = digit(key) {
                    drag.type_character(character);
                }
            }
        }
    }

    /// Keys of loop cut and knife. Returns whether the key was one of them.
    fn cut_key(&mut self, session: &mut Session, key: KeyCode, input: &Input) -> bool {
        let busy = self.is_busy();
        match (&mut self.running, key) {
            (_, KeyCode::Escape) => {
                // The first Esc drops the points, the second leaves the tool.
                if !busy {
                    self.tool = MeshEditTool::Select;
                }
                self.cancel(session);
            }
            (
                Some(Running::Knife { .. }),
                KeyCode::Enter | KeyCode::NumpadEnter | KeyCode::Space,
            ) => {
                self.apply(session);
            }
            (Some(Running::Knife { .. }), KeyCode::Backspace) => {
                self.take_back_point();
            }
            (Some(Running::Knife { .. }), KeyCode::KeyZ) if input.ctrl && !input.shift && busy => {
                self.take_back_point();
            }
            (Some(Running::Loop { cuts, .. }), key) if digit(key).is_some() && !input.ctrl => {
                if let Some(number) = digit(key).and_then(|c| c.to_digit(10)).filter(|n| *n > 0) {
                    *cuts = number;
                    self.seen = None;
                }
            }
            (Some(Running::Loop { .. }), KeyCode::NumpadAdd | KeyCode::Equal) => self.wheel(1),
            (Some(Running::Loop { .. }), KeyCode::NumpadSubtract | KeyCode::Minus) => {
                self.wheel(-1);
            }
            _ => return false,
        }
        true
    }

    fn idle_key(&mut self, session: &mut Session, key: KeyCode, input: &Input, view: &Sighting) {
        let Input {
            shift, ctrl, alt, ..
        } = *input;
        let pointer = input.pointer.unwrap_or(view.size / 2.0);
        let command = match key {
            KeyCode::KeyZ if ctrl && shift => ModelingCommand::Redo,
            KeyCode::KeyZ if ctrl => ModelingCommand::Undo,
            KeyCode::KeyY if ctrl => ModelingCommand::Redo,
            KeyCode::KeyZ if alt => ModelingCommand::SetSeeThrough(!self.see_through),
            KeyCode::KeyI if ctrl && !shift => return self.invert(session),
            KeyCode::KeyL if ctrl => ModelingCommand::SelectLinked,
            KeyCode::NumpadAdd | KeyCode::Equal if ctrl => ModelingCommand::SelectMore,
            KeyCode::NumpadSubtract | KeyCode::Minus if ctrl => ModelingCommand::SelectLess,
            KeyCode::KeyB if ctrl && !shift => {
                let bevel = ModelOperation::Bevel {
                    width: 0.0,
                    segments: 1,
                };
                return self.start(session, bevel, pointer, false);
            }
            KeyCode::KeyR if ctrl => {
                self.cancel(session);
                self.running = Some(loop_cut_tool());
                return;
            }
            // Further shortcuts with Ctrl belong to files and windows.
            _ if ctrl => return,
            KeyCode::KeyA if alt => return self.select_all(session, false),
            KeyCode::KeyA if !shift => return self.toggle_all(session),
            _ if alt => return,
            KeyCode::Digit1 => return self.set_mode(session, MeshSelectionMode::Vertex),
            KeyCode::Digit2 => return self.set_mode(session, MeshSelectionMode::Edge),
            KeyCode::Digit3 => return self.set_mode(session, MeshSelectionMode::Face),
            KeyCode::KeyN if shift => ModelingCommand::Act(ModelAction::FaceOutside),
            _ if shift => return,
            KeyCode::KeyG | KeyCode::KeyR | KeyCode::KeyS => {
                self.cancel(session);
                return self.transform(session, key, pointer);
            }
            KeyCode::KeyE => {
                let extrude = self.extrusion(session);
                return self.start(session, extrude, pointer, false);
            }
            KeyCode::KeyI => {
                let inset = ModelOperation::Inset {
                    width: 0.0,
                    depth: 0.0,
                    each: false,
                };
                return self.start(session, inset, pointer, false);
            }
            KeyCode::KeyK => {
                self.cancel(session);
                self.running = Some(knife_tool(session));
                return;
            }
            KeyCode::KeyL => return self.select_linked_at(session, pointer, view),
            KeyCode::KeyF => ModelingCommand::Act(ModelAction::Fill),
            KeyCode::KeyJ => ModelingCommand::Act(ModelAction::Connect),
            KeyCode::KeyM => return self.open_menu(session, ModelMenu::Merge),
            KeyCode::KeyX | KeyCode::Delete => return self.open_menu(session, ModelMenu::Delete),
            KeyCode::KeyO => {
                let on = self.soft_radius > 0.0;
                ModelingCommand::SetSoftRadius(if on { 0.0 } else { self.soft_before })
            }
            _ => return,
        };
        self.command(session, command);
    }

    fn open_menu(&mut self, session: &mut Session, menu: ModelMenu) {
        self.cancel(session);
        if session.now().selection.is_empty() {
            self.messages.push("Select something first.".into());
        } else {
            self.menu = Some(menu);
        }
    }

    fn transform(&mut self, session: &mut Session, key: KeyCode, pointer: Vec2) {
        let soft = self.soft_radius;
        let operation = match key {
            KeyCode::KeyG => ModelOperation::Move {
                offset: [0.0; 3],
                soft,
            },
            KeyCode::KeyR => ModelOperation::Rotate {
                axis: [0.0, 1.0, 0.0],
                angle: 0.0,
                soft,
            },
            _ => ModelOperation::Scale {
                factors: [1.0; 3],
                local: false,
                soft,
            },
        };
        self.start(session, operation, pointer, false);
    }

    /// Faces are extruded along their direction, open edges with the pointer.
    fn extrusion(&self, session: &Session) -> ModelOperation {
        let stage = session.now();
        if stage.selected().counts[2] > 0 || stage.selection.is_empty() {
            ModelOperation::Extrude {
                distance: 0.0,
                along: ExtrudeAlong::Together,
            }
        } else {
            ModelOperation::ExtrudeEdges { offset: [0.0; 3] }
        }
    }

    /// Let an operation follow the pointer.
    fn start(
        &mut self,
        session: &mut Session,
        operation: ModelOperation,
        pointer: Vec2,
        held: bool,
    ) {
        self.cancel(session);
        let Some(mut drag) = Drag::new(session, operation, pointer) else {
            self.messages.push("Select something first.".into());
            return;
        };
        drag.held = held;
        let shown = session.preview(drag.order);
        if self.note(shown).is_some() {
            self.gizmo.start_operation(GizmoMode::None);
            self.running = Some(Running::Drag(drag));
            self.sync_gizmo();
        }
    }

    fn press(&mut self, session: &mut Session, pointer: Vec2, input: &Input, view: &Sighting) {
        self.menu = None;
        match &mut self.running {
            Some(Running::Drag(drag)) if !drag.held => {
                self.apply(session);
                return;
            }
            Some(Running::Drag(_)) => return,
            Some(Running::Loop { cuts, .. }) => {
                let cuts = *cuts;
                self.seen = None;
                self.follow(session, pointer, input, view);
                let Some(Running::Loop {
                    edge: Some(edge), ..
                }) = self.running
                else {
                    self.messages.push("Click an edge to cut across.".into());
                    return;
                };
                let mut drag = Drag::slide(session, edge, cuts, pointer, view);
                drag.held = true;
                let shown = session.preview(drag.order);
                if self.note(shown).is_some() {
                    self.running = Some(Running::Drag(drag));
                }
                return;
            }
            Some(Running::Knife { .. }) => {
                self.seen = None;
                self.follow(session, pointer, input, view);
                self.cut_to_hover(session, view);
                return;
            }
            _ => {}
        }
        if self.gizmo.hovered_handle != GizmoHandle::None {
            self.drag_handle(session, pointer);
            return;
        }
        self.running = Some(Running::Press { at: pointer });
    }

    fn cut_to_hover(&mut self, session: &Session, view: &Sighting) {
        let sight = view.local(&session.space, self.see_through).sight;
        let Some(Running::Knife { knife, hover, .. }) = &mut self.running else {
            return;
        };
        let Some(point) = *hover else {
            self.messages.push("Click a place on the object.".into());
            return;
        };
        if knife
            .last()
            .is_some_and(|last| last.spot == point.spot && last.place == point.place)
        {
            return;
        }
        let result = knife.add(point, sight);
        self.note(result);
        self.seen = None;
    }

    fn drag_handle(&mut self, session: &mut Session, pointer: Vec2) {
        let handle = self.gizmo.hovered_handle;
        let key = match handle {
            handle if handle.is_translate() => KeyCode::KeyG,
            handle if handle.is_rotate() => KeyCode::KeyR,
            _ => KeyCode::KeyS,
        };
        self.transform(session, key, pointer);
        if let Some(Running::Drag(drag)) = &mut self.running {
            self.gizmo.start_operation_from_handle(handle);
            drag.axis = self.gizmo.axis_constraint;
            drag.held = true;
        }
    }

    fn follow(&mut self, session: &mut Session, pointer: Vec2, input: &Input, view: &Sighting) {
        let moved = self.seen != Some((pointer, view.clip_from_world));
        match &mut self.running {
            Some(Running::Drag(drag)) => {
                let before = drag.order;
                drag.update(pointer, view, input.ctrl);
                let order = drag.order;
                if order != before {
                    let shown = session.preview(order);
                    self.note(shown);
                }
            }
            Some(Running::Press { at }) if at.distance(pointer) > DRAG_START => {
                let at = *at;
                self.begin_drag(session, at, view);
                if self.running.is_some() {
                    self.follow(session, pointer, input, view);
                }
            }
            Some(Running::Box { to, .. }) => *to = pointer,
            Some(Running::Loop {
                cuts, edge, lines, ..
            }) if moved => {
                let seen = view.local(&session.space, self.see_through);
                let Some(finder) = session.finder(false) else {
                    return;
                };
                let found = pick::nearest(finder, &seen, Element::Edge, pointer, 2.0 * REACH);
                *edge = found.map(|(edge, _)| edge);
                *lines = edge.map_or_else(Vec::new, |edge| loop_preview(session, edge, *cuts));
            }
            Some(Running::Knife {
                knife,
                finder,
                hover,
                way,
                blocked,
            }) if moved => {
                let seen = view.local(&session.space, self.see_through);
                let ray = view.local_ray(&session.space, pointer);
                if finder.is_none() {
                    let current = session.finder(false).cloned();
                    *finder = current.map(Box::new);
                }
                let Some(finder) = finder else {
                    return;
                };
                finder.follow(knife.topology());
                *hover = knife_point(finder, &seen, ray, pointer, input.ctrl);
                *way = Vec::new();
                *blocked = false;
                if let Some(point) = hover {
                    match knife.way_to(point, seen.sight) {
                        Ok(places) => *way = places,
                        Err(_) => {
                            *blocked = true;
                            *way = knife.last().map(|last| last.place).into_iter().collect();
                            way.push(point.place);
                        }
                    }
                }
            }
            None if moved => self.hover_handles(pointer, view),
            _ => {}
        }
        self.seen = Some((pointer, view.clip_from_world));
    }

    fn hover_handles(&mut self, pointer: Vec2, view: &Sighting) {
        let hit = self.pivot.and_then(|pivot| {
            let geometry = self.handles(view, pivot)?;
            let (origin, direction) = view.ray(pointer);
            raycast_gizmo(origin, direction, pivot, Quat::IDENTITY, &geometry)
        });
        self.gizmo.hovered_handle = hit.map_or(GizmoHandle::None, |hit| hit.handle);
    }

    /// Shape of the handles, at the same size on screen from any distance. Only those
    /// of the current tool can be hit.
    pub fn handles(&self, view: &Sighting, pivot: Vec3) -> Option<GizmoGeometry> {
        let all = GizmoGeometry::default();
        let size = HANDLE_PIXELS * view.pixel_size(pivot) / all.arrow_length;
        let on = |on: bool, value: f32| if on { value * size } else { 0.0 };
        let arrows = self.gizmo.mode == GizmoMode::Translate;
        let rings = self.gizmo.mode == GizmoMode::Rotate;
        let cubes = self.gizmo.mode == GizmoMode::Scale;
        (arrows || rings || cubes).then(|| GizmoGeometry {
            arrow_length: all.arrow_length * size,
            arrow_shaft_radius: on(arrows, all.arrow_shaft_radius),
            arrow_head_length: on(arrows, all.arrow_head_length),
            arrow_head_radius: on(arrows, all.arrow_head_radius),
            ring_radius: all.ring_radius * size,
            ring_thickness: on(rings, all.ring_thickness),
            scale_cube_size: on(cubes, all.scale_cube_size),
            center_sphere_radius: on(cubes, all.center_sphere_radius),
        })
    }

    /// The pointer moved with the button held down.
    fn begin_drag(&mut self, session: &mut Session, at: Vec2, view: &Sighting) {
        let operation = match self.tool {
            MeshEditTool::Extrude | MeshEditTool::Inset | MeshEditTool::Bevel => {
                if session.now().selection.is_empty() {
                    self.click(session, at, &Input::default(), view);
                }
                match self.tool {
                    MeshEditTool::Extrude => self.extrusion(session),
                    MeshEditTool::Inset => ModelOperation::Inset {
                        width: 0.0,
                        depth: 0.0,
                        each: false,
                    },
                    _ => ModelOperation::Bevel {
                        width: 0.0,
                        segments: 1,
                    },
                }
            }
            _ => {
                self.running = Some(Running::Box { from: at, to: at });
                return;
            }
        };
        self.start(session, operation, at, true);
    }

    fn release(&mut self, session: &mut Session, pointer: Vec2, input: &Input, view: &Sighting) {
        match self.running {
            Some(Running::Press { at }) => {
                self.running = None;
                self.click(session, at, input, view);
            }
            Some(Running::Box { from, .. }) => {
                self.running = None;
                let seen = view.local(&session.space, self.see_through);
                let choice = Choice::Box {
                    view: seen,
                    low: from.min(pointer),
                    high: from.max(pointer),
                    add: input.shift || input.ctrl,
                    remove: input.ctrl,
                };
                self.choose(session, choice);
            }
            Some(Running::Drag(Drag { held: true, .. })) => {
                self.apply(session);
                self.seen = None;
            }
            _ => {}
        }
    }

    fn click(&mut self, session: &mut Session, pointer: Vec2, input: &Input, view: &Sighting) {
        let seen = view.local(&session.space, self.see_through);
        let ray = view.local_ray(&session.space, pointer);
        let Some((stage, finder)) = session.stage_and_finder() else {
            return;
        };
        let topology = stage.topology();
        let kind = stage.selection.kind();
        let mut selection = stage.selection.clone();
        if input.alt {
            // A loop, whatever kind of element is selected.
            let Some((edge, _)) = pick::nearest(finder, &seen, Element::Edge, pointer, 2.0 * REACH)
            else {
                return;
            };
            let found = match kind {
                Element::Face => {
                    let ring = select::edge_ring(topology, edge);
                    let faces = ring.corners.iter().map(|c| topology.face_of(*c));
                    Selection::of(topology, kind, faces)
                }
                _ => {
                    let edges = select::edge_loop(topology, edge);
                    Selection::of(topology, Element::Edge, edges).converted(topology, kind)
                }
            };
            if !input.shift {
                selection = Selection::none(topology, kind);
            }
            for item in found.items() {
                selection.set(item, true);
            }
            session.select(selection);
            return;
        }
        let found = element_at(finder, &seen, ray, kind, pointer);
        match found {
            Some(item) if input.shift => {
                let on = !selection.has(item);
                selection.click(item, on);
            }
            Some(item) => {
                selection = Selection::none(topology, kind);
                selection.click(item, true);
            }
            None if input.shift => return,
            None => selection = Selection::none(topology, kind),
        }
        session.select(selection);
    }

    /// Select everything connected to the element under the pointer.
    fn select_linked_at(&mut self, session: &mut Session, pointer: Vec2, view: &Sighting) {
        let kind = session.now().selection.kind();
        let seen = view.local(&session.space, self.see_through);
        let ray = view.local_ray(&session.space, pointer);
        let finder = session.finder(false);
        let item = finder.and_then(|finder| element_at(finder, &seen, ray, kind, pointer));
        let choice = item.map_or(Choice::Linked, Choice::LinkedTo);
        self.cancel(session);
        self.choose(session, choice);
    }

    /// Work out where the handles belong after the selection or the mesh changed.
    pub fn place_handles(&mut self, session: &Session) {
        self.pivot = center(session.now(), &session.space);
        self.seen = None;
        self.gizmo.hovered_handle = GizmoHandle::None;
    }
}

fn element_at(
    finder: &Finder,
    seen: &pick::View,
    (origin, direction): (Vec3, Vec3),
    kind: Element,
    pointer: Vec2,
) -> Option<u32> {
    match kind {
        Element::Face => pick::face_at(finder, origin, direction).map(|hit| hit.face),
        kind => pick::nearest(finder, seen, kind, pointer, REACH).map(|(item, _)| item),
    }
}

/// The vertex, edge or face that a click of the knife means.
fn knife_point(
    finder: &Finder,
    seen: &pick::View,
    (origin, direction): (Vec3, Vec3),
    pointer: Vec2,
    middle: bool,
) -> Option<KnifePoint> {
    let topology = finder.topology();
    if let Some((vertex, _)) = pick::nearest(finder, seen, Element::Vertex, pointer, SNAP) {
        return Some(KnifePoint {
            spot: Spot::Vertex(vertex),
            place: topology.mesh.position(vertex),
        });
    }
    if let Some((edge, at)) = pick::nearest(finder, seen, Element::Edge, pointer, SNAP) {
        let at = if middle { 0.5 } else { at.clamp(0.001, 0.999) };
        let [low, high] = topology.edge_points(edge);
        return Some(KnifePoint {
            spot: Spot::Edge { edge, at },
            place: low.lerp(high, at),
        });
    }
    let hit = pick::face_at(finder, origin, direction)?;
    Some(KnifePoint {
        spot: Spot::Face(hit.face),
        place: hit.place,
    })
}
