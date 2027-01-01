//! The whole workspace, driven by real pointer and keyboard input. Controls are found
//! by the names that assistive technology reads, so every one of them needs a name.
use crate::{
    egui::{
        self,
        accesskit::{Role, Toggled},
    },
    test_render::Textures,
    *,
};
use pentimento_ipc::*;

mod files;
mod graph;
mod height;
mod layers;
mod modeling;
mod object;
mod objects;
mod paint;
mod pictures;
mod render;
mod sculpt;
mod shell;
mod timeline;
mod widgets;

/// A control as assistive technology sees it.
#[derive(Debug, Clone)]
struct Control {
    name: String,
    role: Role,
    rect: egui::Rect,
    disabled: bool,
    on: bool,
}

struct Harness {
    ctx: egui::Context,
    snapshot: EguiUiSnapshot,
    runtime: EguiUiRuntime,
    time: f64,
    size: egui::Vec2,
    textures: Textures,
    controls: Vec<Control>,
    texts: Vec<(String, egui::Rect)>,
    modifiers: egui::Modifiers,
    told_modifiers: egui::Modifiers,
}

const COMMAND: egui::Modifiers = egui::Modifiers {
    ctrl: true,
    command: true,
    ..egui::Modifiers::NONE
};

fn key(key: egui::Key, modifiers: egui::Modifiers) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    }
}

impl Harness {
    fn new() -> Self {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut harness = Self {
            ctx,
            snapshot: Default::default(),
            runtime: Default::default(),
            time: 0.0,
            size: egui::vec2(1440.0, 2400.0),
            textures: Default::default(),
            controls: Vec::new(),
            texts: Vec::new(),
            modifiers: Default::default(),
            told_modifiers: Default::default(),
        };
        harness.tell(BevyToUi::tool_catalog(true));
        harness
    }
    fn tell(&mut self, message: BevyToUi) {
        apply_bevy_message(&mut self.snapshot, message);
    }

    fn output(&mut self, mut events: Vec<egui::Event>) -> (egui::FullOutput, Vec<UiToBevy>) {
        self.time += 0.05;
        if self.told_modifiers != self.modifiers {
            self.told_modifiers = self.modifiers;
            events.insert(0, egui::Event::ModifiersChanged(self.modifiers));
        }
        let mut input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, self.size)),
            time: Some(self.time),
            events,
            ..Default::default()
        };
        self.runtime.prepare_input(&mut input);
        let mut commands = Vec::new();
        let mut output = self.ctx.run_ui(input, |ui| {
            commands.extend(show_root_ui(
                ui.ctx(),
                &mut self.snapshot,
                &mut self.runtime,
            ))
        });
        // Preserve real atlas deltas for the optional pictures, then acknowledge them.
        self.textures.apply(&mut output.textures_delta);
        self.read(&output);
        (output, commands)
    }
    fn frame(&mut self, events: Vec<egui::Event>) -> Vec<UiToBevy> {
        self.output(events).1
    }
    /// Frames without input until everything has its place: a menu measures itself in
    /// its first one, and what is aligned to an end follows a frame later.
    fn settle(&mut self) {
        let places = |h: &Self| h.controls.iter().map(|c| c.rect).collect::<Vec<_>>();
        self.frame(vec![]);
        for _ in 0..12 {
            let before = places(self);
            self.frame(vec![]);
            if places(self) == before {
                return;
            }
        }
        panic!("the controls keep moving");
    }

    fn read(&mut self, output: &egui::FullOutput) {
        // Off only while times are measured.
        let Some(tree) = &output.platform_output.accesskit_update else {
            return;
        };
        let nodes = tree.nodes.iter();
        self.controls = nodes
            .filter_map(|(_, node)| {
                let bounds = node.bounds()?;
                let [x0, y0, x1, y1] = [bounds.x0, bounds.y0, bounds.x1, bounds.y1];
                let min = egui::pos2(x0 as f32, y0 as f32);
                Some(Control {
                    name: node.label()?.to_owned(),
                    role: node.role(),
                    rect: egui::Rect::from_min_max(min, egui::pos2(x1 as f32, y1 as f32)),
                    disabled: node.is_disabled(),
                    on: node.toggled() == Some(Toggled::True),
                })
            })
            .filter(|control| control.role != Role::Label)
            .collect();
        self.texts.clear();
        for clipped in &output.shapes {
            texts(&clipped.shape, clipped.clip_rect, &mut self.texts);
        }
    }
    fn shows(&self, text: &str) -> bool {
        self.texts.iter().any(|(shown, _)| shown == text)
    }

    fn named(&self, name: &str) -> Vec<&Control> {
        self.controls.iter().filter(|c| c.name == name).collect()
    }
    fn has(&self, name: &str) -> bool {
        !self.named(name).is_empty()
    }
    /// The control of this name. Menus and modes may share one with another control,
    /// so ask with a role there.
    fn control(&self, name: &str) -> Control {
        match self.named(name)[..] {
            [one] => one.clone(),
            [] => panic!(
                "No control \"{name}\" among {:?}",
                self.controls.iter().map(|c| &*c.name).collect::<Vec<_>>()
            ),
            ref several => panic!("Several controls \"{name}\": {several:?}"),
        }
    }
    fn control_as(&self, role: Role, name: &str) -> Control {
        let mut found = self.named(name).into_iter().filter(|c| c.role == role);
        let one = found.next().cloned();
        assert!(found.next().is_none(), "several {role:?} \"{name}\"");
        one.unwrap_or_else(|| panic!("No {role:?} \"{name}\""))
    }

    fn button(
        &mut self,
        at: egui::Pos2,
        button: egui::PointerButton,
        pressed: bool,
    ) -> egui::Event {
        let modifiers = self.modifiers;
        egui::Event::PointerButton {
            pos: at,
            button,
            pressed,
            modifiers,
        }
    }
    fn press(&mut self, at: egui::Pos2) -> Vec<UiToBevy> {
        self.press_with(at, egui::PointerButton::Primary)
    }
    fn press_with(&mut self, at: egui::Pos2, button: egui::PointerButton) -> Vec<UiToBevy> {
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, self.size);
        assert!(screen.contains(at), "{at:?} is outside the window");
        let mut commands = self.frame(vec![egui::Event::PointerMoved(at)]);
        let down = self.button(at, button, true);
        commands.extend(self.frame(vec![down]));
        let up = self.button(at, button, false);
        commands.extend(self.frame(vec![up]));
        commands
    }
    fn click(&mut self, name: &str) -> Vec<UiToBevy> {
        self.settle();
        let control = self.control(name);
        self.press(control.rect.center())
    }
    /// The one furthest to the left, such as a tool that shares its name with a section.
    fn click_left(&mut self, name: &str) -> Vec<UiToBevy> {
        self.settle();
        let rects = self.named(name).into_iter().map(|c| c.rect);
        let first = rects.min_by(|a, b| a.left().total_cmp(&b.left()));
        let at = first.unwrap_or_else(|| panic!("No control \"{name}\""));
        self.press(at.center())
    }
    fn click_as(&mut self, role: Role, name: &str) -> Vec<UiToBevy> {
        self.settle();
        let control = self.control_as(role, name);
        self.press(control.rect.center())
    }
    /// Opens a menu and chooses one of its entries.
    fn choose(&mut self, menu: &str, entry: &str) -> Vec<UiToBevy> {
        let mut commands = self.click(menu);
        commands.extend(self.click(entry));
        commands
    }
    fn add_mask(&mut self, kind: &str) -> Vec<UiToBevy> {
        // The layer itself can get a painted mask with a button of the same name.
        let mut commands = self.click_as(Role::ComboBox, "Add mask");
        commands.extend(self.click(kind));
        commands
    }
    fn drag(&mut self, from: egui::Pos2, to: egui::Pos2) -> Vec<UiToBevy> {
        self.drag_with(from, to, egui::PointerButton::Primary)
    }
    fn drag_with(
        &mut self,
        from: egui::Pos2,
        to: egui::Pos2,
        button: egui::PointerButton,
    ) -> Vec<UiToBevy> {
        let mut commands = self.frame(vec![egui::Event::PointerMoved(from)]);
        let down = self.button(from, button, true);
        commands.extend(self.frame(vec![down]));
        for step in 1..=4 {
            let at = from.lerp(to, step as f32 / 4.0);
            commands.extend(self.frame(vec![egui::Event::PointerMoved(at)]));
        }
        let up = self.button(to, button, false);
        commands.extend(self.frame(vec![up]));
        commands
    }
    fn key(&mut self, pressed: egui::Key) -> Vec<UiToBevy> {
        self.key_with(pressed, egui::Modifiers::NONE)
    }
    fn key_with(&mut self, pressed: egui::Key, modifiers: egui::Modifiers) -> Vec<UiToBevy> {
        self.modifiers = modifiers;
        let commands = self.frame(vec![key(pressed, modifiers)]);
        self.modifiers = egui::Modifiers::NONE;
        commands
    }
    /// Replaces the text of the field that has the keyboard and presses Enter.
    fn enter(&mut self, text: &str) -> Vec<UiToBevy> {
        assert!(self.ctx.egui_wants_keyboard_input(), "no field is open");
        let mut commands = self.key_with(egui::Key::A, COMMAND);
        commands.extend(self.frame(vec![egui::Event::Text(text.into())]));
        commands.extend(self.key(egui::Key::Enter));
        commands
    }
    /// Types a number into a slider, by a click on the number that it shows.
    fn number(&mut self, slider: &str, text: &str) -> Vec<UiToBevy> {
        self.settle();
        let rect = self.control_as(Role::Slider, slider).rect;
        let mut commands = self.press(egui::pos2(rect.right() - 22.0, rect.center().y));
        self.frame(vec![]);
        commands.extend(self.enter(text));
        commands
    }
    fn unfold(&mut self, section: &str) {
        self.click(section);
        self.settle();
    }

    fn paint_state(&mut self) -> &mut pentimento_frontend_core::NativePaintState {
        self.snapshot.paint.as_mut().unwrap()
    }
    fn on_object(&mut self, layers: UvLayerState) {
        let target = &mut self.paint_state().target;
        target.mode = PaintTarget::DirectUv;
        target.uv_layers = Some(layers);
    }
    fn paint(&mut self) {
        self.snapshot.edit_mode = EditMode::Paint;
        self.tell(BevyToUi::PaintBrushStateChanged {
            settings: PaintBrushSettings {
                preset_id: 7,
                customized: false,
                color: [0.2, 0.4, 0.6, 1.0],
                size: 20.0,
                opacity: 0.75,
                hardness: 0.8,
                spacing: 0.1,
                blend_mode: BlendMode::Normal,
                ..Default::default()
            },
            presets: ["Round", "Soft", "Ink", "Airbrush", "Pencil", "Marker"]
                .into_iter()
                .zip(7..)
                .map(|(name, id)| PaintBrushPresetInfo {
                    id,
                    name: name.into(),
                })
                .collect(),
            can_undo: true,
            can_redo: true,
            source_visible: true,
            target: PaintTargetState {
                direct_available: true,
                limit_bytes: 1024 * 1024 * 1024,
                ..Default::default()
            },
        });
    }
    fn sculpt(&mut self) {
        self.snapshot.edit_mode = EditMode::Sculpt;
        self.tell(BevyToUi::SculptBrushStateChanged {
            settings: Some(SculptBrushSettings {
                tool: SculptTool::Push,
                radius: 1.0,
                strength: 0.3,
                hardness: 0.7,
                autosmooth: 0.5,
                falloff: SculptFalloff::Smooth,
                spacing: 0.1,
                subtract: false,
                symmetry: [false; 3],
                stabilizer: 0.0,
                front_faces_only: false,
                pressure_size: false,
                pressure_strength: true,
                alpha: SculptAlpha::None,
                detail: SculptDetail::default(),
                shading: SculptShading::Object,
                wireframe: false,
                painted_height: true,
            }),
        });
        self.tell(BevyToUi::SculptHistoryChanged {
            undo_strokes: 3,
            redo_strokes: 1,
            active: false,
            notice: Some("Older strokes expired within the history payload limit.".into()),
        });
    }
    fn project(&mut self) {
        self.tell(BevyToUi::ProjectStateChanged {
            generation: "18446744073709551615".into(),
            path: None,
            available: true,
            active: false,
            blocked: false,
            notice: None,
        });
    }
    fn receipt(&mut self, operation: &str, success: bool, message: &str) {
        self.tell(BevyToUi::ProjectOperationFinished {
            operation: operation.into(),
            success,
            message: message.into(),
        });
    }
    /// The catalog of nodes and masks, and materials to start from, as the renderer
    /// sends them.
    fn materials(&mut self) -> Vec<(String, serde_json::Value)> {
        let text = include_str!("../../../../tests/ui/fixtures/material-catalog.json");
        let fixture: serde_json::Value = serde_json::from_str(text).unwrap();
        let materials: Vec<(String, String, String, serde_json::Value)> =
            serde_json::from_value(fixture["materials"].clone()).unwrap();
        self.tell(BevyToUi::MaterialCatalog {
            catalog: fixture["catalog"].clone(),
            materials: materials
                .iter()
                .map(|(key, label, hint, _)| MaterialInfo {
                    key: key.clone(),
                    label: label.clone(),
                    hint: hint.clone(),
                })
                .collect(),
        });
        materials.into_iter().map(|m| (m.0, m.3)).collect()
    }
}

/// Texts whose middle is not cut off.
fn texts(shape: &egui::epaint::Shape, clip: egui::Rect, found: &mut Vec<(String, egui::Rect)>) {
    match shape {
        egui::epaint::Shape::Text(text) => {
            let rect = text.galley.rect.translate(text.pos.to_vec2());
            if clip.contains(rect.center()) {
                found.push((text.galley.text().to_owned(), rect));
            }
        }
        egui::epaint::Shape::Vec(shapes) => {
            for shape in shapes {
                texts(shape, clip, found);
            }
        }
        _ => {}
    }
}

/// An object with these layers from above, and the first or named one active.
fn object_layers(names: &[&str], active: usize) -> UvLayerState {
    UvLayerState {
        receiver: Some(3),
        enabled: true,
        can_undo: true,
        can_redo: true,
        size: [1024; 2],
        receivers: vec![UvReceiverInfo {
            mesh_id: 3,
            name: "Chair".into(),
            layered: true,
        }],
        layers: names
            .iter()
            .enumerate()
            .map(|(index, name)| UvLayerInfo {
                id: index as u32 + 1,
                name: (*name).into(),
                visible: true,
                opacity: 1.0,
                is_active: index == active,
                blend_mode: UvLayerBlendMode::Normal,
                paint_target: UvLayerPaintTarget::Color,
                ..Default::default()
            })
            .collect(),
        ..Default::default()
    }
}
fn canvas_layers() -> Vec<LayerInfo> {
    let layer = |id, name: &str, opacity, is_active| LayerInfo {
        id,
        name: name.into(),
        visible: true,
        opacity,
        is_active,
        ..Default::default()
    };
    vec![
        layer(1, "Base color", 1.0, false),
        layer(2, "Details", 0.8, true),
    ]
}

/// The only command, which must be one for painting.
fn painted(commands: Vec<UiToBevy>) -> PaintCommand {
    match <[_; 1]>::try_from(commands) {
        Ok([UiToBevy::PaintCommand(command)]) => command,
        Ok([other]) => panic!("{other:?}"),
        Err(commands) => panic!("{commands:?}"),
    }
}
fn layered(commands: Vec<UiToBevy>) -> UvLayerCommand {
    match painted(commands) {
        PaintCommand::UvLayers { command } => command,
        other => panic!("{other:?}"),
    }
}
fn operated(commands: Vec<UiToBevy>) -> PaintOperation {
    match painted(commands) {
        PaintCommand::Operation { operation } => operation,
        other => panic!("{other:?}"),
    }
}
