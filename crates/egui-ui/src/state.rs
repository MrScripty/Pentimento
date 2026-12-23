use pentimento_frontend_core::{NativeUiState, apply_native_ui_message};
use pentimento_ipc::{BevyToUi, EditMode};

pub type EguiUiSnapshot = NativeUiState;

/// UI-local state owned by the egui presentation layer.
#[derive(Debug, Clone)]
pub struct EguiUiRuntime {
    pub(crate) depth_view_state_requested: bool,
    pub add_object_menu_open: bool,
    pub time_of_day: f32,
    pub cloudiness: f32,
    pub moon_phase_percent: f32,
    pub azimuth_angle: f32,
    pub pollution_percent: f32,
    pub ao_enabled: bool,
    pub ao_quality_level: u8,
    pub ao_thickness: f32,
    pub(crate) last_mode: Option<EditMode>,
    pub(crate) paint_hex_color: Option<([f32; 3], String)>,
    pub(crate) brush_name: String,
    /// Layer being renamed, its accepted name and the edited one.
    layer_name: Option<((bool, u32), String, String)>,
    pub(crate) paint_operation: crate::paint_operations::Draft,
    pub(crate) sculpt_operation: crate::sculpt_panel::Draft,
    pub(crate) samples: crate::brush_panel::Samples,
    pub(crate) project_dialog: Option<crate::project_dialog::ProjectDialog>,
    pub(crate) project_requested: bool,
    pub(crate) ui_regions: Vec<egui::Rect>,
    last_generation: Option<String>,
}

impl Default for EguiUiRuntime {
    fn default() -> Self {
        Self {
            depth_view_state_requested: false,
            add_object_menu_open: false,
            time_of_day: 12.0,
            cloudiness: 0.0,
            moon_phase_percent: 50.0,
            azimuth_angle: 0.0,
            pollution_percent: 0.0,
            ao_enabled: false,
            ao_quality_level: 2,
            ao_thickness: 0.25,
            last_mode: None,
            paint_hex_color: None,
            brush_name: String::new(),
            layer_name: None,
            paint_operation: Default::default(),
            sculpt_operation: Default::default(),
            samples: Default::default(),
            project_dialog: None,
            project_requested: false,
            ui_regions: Vec::new(),
            last_generation: None,
        }
    }
}

impl EguiUiRuntime {
    /// Actual panel/modal rectangles in egui points; the Bevy adapter converts to window coordinates.
    pub fn ui_regions(&self) -> &[egui::Rect] {
        &self.ui_regions
    }
    pub fn modal_open(&self) -> bool {
        self.project_dialog.is_some()
    }

    /// Text of the name field of a layer. It starts over when the renderer
    /// reports another name or another layer is chosen.
    pub(crate) fn layer_name_draft(&mut self, layer: (bool, u32), name: &str) -> &mut String {
        let known = self
            .layer_name
            .as_ref()
            .is_some_and(|(of, accepted, _)| *of == layer && accepted == name);
        if !known {
            self.layer_name = None;
        }
        let start = || (layer, name.to_owned(), name.to_owned());
        &mut self.layer_name.get_or_insert_with(start).2
    }

    pub fn sync_from_snapshot(&mut self, snapshot: &mut EguiUiSnapshot) {
        if self.last_generation.as_ref() != Some(&snapshot.project.generation) {
            self.layer_name = None;
            self.paint_hex_color = None;
            self.last_generation = Some(snapshot.project.generation.clone());
        }
        if self.last_mode != Some(snapshot.edit_mode) {
            self.paint_hex_color = None;
        }
        if snapshot.show_add_menu {
            self.add_object_menu_open = true;
            snapshot.show_add_menu = false;
        }
    }
}

pub fn apply_bevy_message(snapshot: &mut EguiUiSnapshot, message: BevyToUi) {
    apply_native_ui_message(snapshot, &message);
}
