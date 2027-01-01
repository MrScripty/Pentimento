use crate::{
    add_menu::AddMenu, brushes::BrushNames, graph::Editor, height::Height, modeling::OpenMenu,
    notices, object::Object, paint::Paint, pictures::Pictures, sculpt::Sculpt,
};
use pentimento_frontend_core::{NativeUiState, apply_native_ui_message, file_dialog::FileDialog};
use pentimento_ipc::{BevyToUi, EditMode};

pub type EguiUiSnapshot = NativeUiState;

/// UI-local state owned by the egui presentation layer: what is open, typed or chosen
/// but not sent. Everything else is in the snapshot.
#[derive(Default)]
pub struct EguiUiRuntime {
    /// The look is set up, and the first questions are sent.
    pub(crate) started: bool,
    pub(crate) last_mode: Option<EditMode>,
    pub(crate) add_menu: Option<AddMenu>,
    pub(crate) file_dialog: Option<FileDialog>,
    /// The desktop is known to have no file chooser.
    pub(crate) no_file_chooser: bool,
    pub(crate) receipt: notices::ShownReceipt,
    pub(crate) brush_names: BrushNames,
    pub(crate) pictures: Pictures,
    pub(crate) object: Object,
    pub(crate) render: crate::render::Page,
    pub(crate) height: Height,
    pub(crate) paint: Paint,
    pub(crate) sculpt: Sculpt,
    pub(crate) graph: Editor,
    pub(crate) model_menu: Option<OpenMenu>,
    pub(crate) ui_regions: Vec<egui::Rect>,
    last_generation: Option<String>,
    /// Motion and further actions arriving after a completed click.
    after_click: Vec<egui::Event>,
}

impl EguiUiRuntime {
    /// Call once on each raw input batch before the host starts the egui pass.
    ///
    /// egui chooses one hit position for the entire pass. If the pointer
    /// has already moved away after a release, a quick click can land on the
    /// wrong control. Keep the release at its own position and deliver any
    /// subsequent gesture on the next pass, in order. The workspace requests
    /// a repaint for deferred events, including when the pointer comes to rest.
    pub fn prepare_input(&mut self, input: &mut egui::RawInput) {
        use egui::Event;
        if !input.focused
            || input
                .events
                .iter()
                .any(|e| matches!(e, Event::WindowFocused(false)))
        {
            self.after_click.clear();
            return;
        }
        if !self.after_click.is_empty() {
            self.after_click.append(&mut input.events);
            std::mem::swap(&mut input.events, &mut self.after_click);
        }
        let mut released = false;
        let next = input.events.iter().position(|event| match event {
            Event::PointerButton { pressed: false, .. } => {
                released = true;
                false
            }
            Event::PointerMoved(_) | Event::PointerButton { pressed: true, .. } => released,
            _ => false,
        });
        if let Some(next) = next {
            self.after_click.extend(input.events.drain(next..));
        }
    }

    pub(crate) fn has_deferred_input(&self) -> bool {
        !self.after_click.is_empty()
    }

    /// Actual panel/modal rectangles in egui points; the Bevy adapter converts to window coordinates.
    pub fn ui_regions(&self) -> &[egui::Rect] {
        &self.ui_regions
    }
    /// Something waits for an answer, and the scene takes no input until then.
    pub fn modal_open(&self) -> bool {
        self.file_dialog.is_some() || self.add_menu.is_some()
    }

    /// Forgets what belongs to a project or mode that is gone.
    pub(crate) fn sync_from_snapshot(
        &mut self,
        ctx: &egui::Context,
        snapshot: &mut EguiUiSnapshot,
    ) {
        let another = self.last_generation.as_ref() != Some(&snapshot.project.generation);
        if another || self.last_mode != Some(snapshot.edit_mode) {
            self.brush_names = Default::default();
            self.paint.leave();
            self.sculpt = Default::default();
            self.height = Default::default();
            self.graph.leave();
        }
        self.pictures.next_pass();
        if another {
            self.last_generation = Some(snapshot.project.generation.clone());
        }
        if std::mem::take(&mut snapshot.show_add_menu) {
            self.add_menu = Some(AddMenu::open(ctx, snapshot.add_menu_position));
        }
    }
}

pub fn apply_bevy_message(snapshot: &mut EguiUiSnapshot, message: BevyToUi) {
    apply_native_ui_message(snapshot, &message);
}
