//! The host owns input, the egui context and its event loop. This example
//! runs two views without Bevy, a window server or a GPU.
use pentimento_egui_ui::{EguiUiRuntime, EguiUiSnapshot, apply_bevy_message, egui, show_root_ui};
use pentimento_ipc::{BevyToUi, EditMode, UiToBevy};

#[derive(Default)]
struct View {
    context: egui::Context,
    scene: EguiUiSnapshot,
    ui: EguiUiRuntime,
}

impl View {
    fn frame(&mut self, mut input: egui::RawInput) -> (egui::FullOutput, Vec<UiToBevy>) {
        self.ui.prepare_input(&mut input);
        let mut commands = Vec::new();
        let mut output = self.context.run_ui(input, |ui| {
            commands.extend(show_root_ui(ui.ctx(), &mut self.scene, &mut self.ui));
        });
        // This example has no GPU. A renderer would upload these texture changes.
        output.textures_delta.clear();
        (output, commands)
    }

    fn accepts_stroke(&self, pos: egui::Pos2) -> bool {
        !self.ui.modal_open()
            && self
                .ui
                .ui_regions()
                .iter()
                .all(|region| !region.contains(pos))
    }
}

fn main() {
    let mut editor = View::default();
    let mut reference = View::default();
    let viewport = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280., 800.));
    let input = || egui::RawInput {
        screen_rect: Some(viewport),
        ..Default::default()
    };
    for host in [&mut editor, &mut reference] {
        let (output, requests) = host.frame(input());
        // A native host forwards the requests to the scene and renders the output.
        assert!(!requests.is_empty() && !output.shapes.is_empty());
        assert!(!host.accepts_stroke(egui::pos2(10., 10.)));
        assert!(host.accepts_stroke(viewport.center()));
    }
    apply_bevy_message(
        &mut editor.scene,
        BevyToUi::EditModeChanged {
            mode: EditMode::Paint,
        },
    );
    let (paint, _) = editor.frame(input());
    assert!(!paint.shapes.is_empty());
    assert_eq!(editor.scene.edit_mode, EditMode::Paint);
    assert_eq!(reference.scene.edit_mode, EditMode::None);
    println!("Two independent egui workspaces rendered");
}
