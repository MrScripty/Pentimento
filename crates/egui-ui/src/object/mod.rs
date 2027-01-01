//! What object mode shows at the right: the objects, and the material, painted height or
//! light of what is selected. The Render page has the rest of the look.
use crate::{
    asks::Asks,
    egui::Ui,
    height,
    state::{EguiUiRuntime, EguiUiSnapshot},
};
use pentimento_ipc::Turntable;

mod browser;
pub(crate) mod camera;
pub(crate) mod lights;
pub(crate) mod material;
pub(crate) mod medium;
pub(crate) mod surroundings;
mod timeline;

/// What was chosen in this mode but has nothing to change yet.
pub(crate) struct Object {
    pub(crate) browser: browser::Browser,
    /// The light whose name is being typed.
    renaming: Option<u32>,
    renaming_group: Option<String>,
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
            renaming_group: None,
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
    // All of the lighting is on the Render page.
    if let Some(look) = &state.look
        && look.lights.iter().any(|light| light.selected)
    {
        lights::show(ui, state, look, runtime, asks);
    }
}
