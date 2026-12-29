//! A second egui host with its own header, context, scene and input loop.
//! Run without a window server. The input below selects a real menu item.
use pentimento_egui_ui::{
    EguiUiRuntime, EguiUiSnapshot, apply_bevy_message, egui,
    ipc::{BevyToUi, UiToBevy},
    show_workspace,
};
use pentimento_scene::agent::{Command, Edit, Session};
use std::error::Error;

#[derive(Default)]
struct Host {
    context: egui::Context,
    snapshot: EguiUiSnapshot,
    tools: EguiUiRuntime,
    project: Session,
    tick: u32,
}

impl Host {
    fn frame(&mut self, events: Vec<egui::Event>) -> Result<egui::FullOutput, Box<dyn Error>> {
        self.tick += 1;
        let input = egui::RawInput {
            time: Some(f64::from(self.tick) / 60.0),
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280., 900.),
            )),
            events,
            ..Default::default()
        };
        let mut commands = Vec::new();
        let mut output = self.context.run_ui(input, |ui| {
            let header = ui.heading("Asset library");
            let workspace = show_workspace(ui, &mut self.snapshot, &mut self.tools);
            assert!(workspace.scene.top() > header.rect.bottom());
            assert!(workspace.scene.width() > 500.);
            assert!(workspace.scene.right() < ui.max_rect().right());
            // A host renderer would draw in workspace.scene here.
            commands.extend(workspace.commands);
        });

        // This example only handles primitive creation. In a complete host,
        // return updated tool and project state through apply_bevy_message.
        for command in commands {
            if let UiToBevy::AddObject(add) = command {
                let edit = Edit::Add {
                    kind: add.primitive_type,
                    position: add.position.unwrap_or_default(),
                    name: add
                        .name
                        .unwrap_or_else(|| format!("{:?}", add.primitive_type)),
                };
                let revision = self.project.revision();
                self.project.execute(
                    Some(&revision),
                    Command::Edit {
                        edits: vec![edit],
                        dry_run: false,
                    },
                    |_, _| true,
                )?;
            }
        }
        // A real renderer uploads these texture updates before drawing.
        output.textures_delta.clear();
        Ok(output)
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut host = Host::default();
    host.context.enable_accesskit();
    host.context.set_theme(egui::Theme::Light);
    apply_bevy_message(&mut host.snapshot, BevyToUi::tool_catalog(true));
    host.frame(vec![])?;
    apply_bevy_message(
        &mut host.snapshot,
        BevyToUi::ShowAddObjectMenu {
            show: true,
            position: Some([120., 150.]),
        },
    );
    host.frame(vec![])?;
    let output = host.frame(vec![])?;
    assert_eq!(host.context.theme(), egui::Theme::Light);
    let tree = output
        .platform_output
        .accesskit_update
        .ok_or("Missing controls")?;
    let bounds = tree
        .nodes
        .iter()
        .find_map(|(_, node)| {
            (node.label() == Some("Torus"))
                .then(|| node.bounds())
                .flatten()
        })
        .ok_or("Torus menu item missing")?;
    let pos = egui::pos2(
        ((bounds.x0 + bounds.x1) * 0.5) as f32,
        ((bounds.y0 + bounds.y1) * 0.5) as f32,
    );
    host.frame(vec![egui::Event::PointerMoved(pos)])?;
    for pressed in [true, false] {
        host.frame(vec![egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        }])?;
    }
    assert!(!host.tools.modal_open());
    let objects = host.project.inspect().objects;
    assert_eq!(objects.len(), 1);
    assert_eq!(objects[0].name.as_deref(), Some("Torus"));
    let revision = host.project.revision();
    host.project
        .execute(Some(&revision), Command::Undo, |_, _| true)?;
    assert!(host.project.inspect().objects.is_empty());
    println!("Embedded editor created and undid a torus in its host's Rust session.");
    Ok(())
}
