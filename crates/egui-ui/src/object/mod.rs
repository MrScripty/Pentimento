//! What object mode shows at the right: the selected material and painted
//! height, lights and the view.
use crate::{
    asks::Asks,
    egui::Ui,
    height,
    state::{EguiUiRuntime, EguiUiSnapshot},
    widgets::{Section, hint},
};
use pentimento_ipc::Turntable;

mod browser;
mod camera;
mod lights;
mod material;
mod medium;
mod surroundings;
mod timeline;

/// What was chosen in this mode but has nothing to change yet.
pub(crate) struct Object {
    pub(crate) browser: browser::Browser,
    /// The light whose name is being typed.
    renaming: Option<u32>,
    /// How the turntable will turn once it is on.
    turntable: Turntable,
    /// The renderer was asked which nodes there are.
    asked_nodes: bool,
    timeline: timeline::Timeline,
}
impl Default for Object {
    fn default() -> Self {
        Self {
            browser: Default::default(),
            renaming: None,
            turntable: Turntable {
                lights: false,
                seconds: 20.0,
            },
            asked_nodes: false,
            timeline: Default::default(),
        }
    }
}

pub(crate) fn show(
    ui: &mut Ui,
    state: &EguiUiSnapshot,
    runtime: &mut EguiUiRuntime,
    asks: &mut Asks,
) {
    let find = !runtime.modal_open()
        && ui.input_mut(|input| {
            input.consume_key(crate::egui::Modifiers::COMMAND, crate::egui::Key::F)
        });
    runtime.object.browser.show(ui, state, find, asks);
    if let Some(look) = &state.look {
        material::show(ui, state, look, &mut runtime.object, asks);
    }
    height::show(ui, state, &mut runtime.height, true, asks);
    let animate = !runtime.modal_open()
        && ui.input_mut(|input| {
            input.consume_key(crate::egui::Modifiers::COMMAND, crate::egui::Key::K)
        });
    if let Some(dialog) = runtime.object.timeline.show(ui, state, animate, asks) {
        runtime.file_dialog = Some(dialog);
    }
    let Some(look) = &state.look else {
        Section::new("Surroundings").show(ui, |ui| hint(ui, "Waiting for the renderer."));
        return;
    };
    lights::show(ui, state, look, runtime, asks);
    surroundings::show(ui, state, look, runtime, asks);
    medium::show(ui, look, asks);
    camera::show(ui, look, asks);
    camera::present(ui, state, look, runtime, asks);
}
