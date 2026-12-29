//! Create a project or revise it in a fresh process, without a renderer or window.
//! Run with the selection feature. See docs/project-format-v4.md.

use bevy::prelude::*;
use pentimento_ipc::{AddObjectRequest, BevyToUi, PrimitiveType, ProjectCommand, UiToBevy};
use pentimento_scene::{
    AddObjectEvent, AddObjectPlugin, OutboundUiMessages, Selectable, dispatch_brush_ui_command,
    finish_project_operation,
};
use std::time::Duration;

fn project(app: &mut App, command: ProjectCommand) -> Result<(), String> {
    if !dispatch_brush_ui_command(app.world_mut(), &UiToBevy::ProjectCommand(command)) {
        return Err("Project command unavailable".into());
    }
    // The same completion message covers immediate and background work.
    loop {
        let replies = app.world_mut().resource_mut::<OutboundUiMessages>().drain();
        for reply in replies {
            if let BevyToUi::ProjectOperationFinished {
                success, message, ..
            } = reply
            {
                return if success { Ok(()) } else { Err(message) };
            }
        }
        app.update();
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn main() -> Result<(), String> {
    let mut app = App::new();
    app.init_resource::<Assets<Mesh>>()
        .init_resource::<Assets<Image>>()
        .init_resource::<Assets<StandardMaterial>>()
        .init_resource::<OutboundUiMessages>()
        .add_plugins(AddObjectPlugin)
        .add_systems(First, finish_project_operation);

    let args: Vec<_> = std::env::args().skip(1).collect();
    let (destination, height) = match args.as_slice() {
        [destination] => {
            project(
                &mut app,
                ProjectCommand::New {
                    expected_generation: "0".into(),
                    confirm_discard: true,
                },
            )?;
            for i in 0..257 {
                app.world_mut()
                    .write_message(AddObjectEvent(AddObjectRequest {
                        primitive_type: PrimitiveType::Cube,
                        position: Some([(i % 16) as f32 * 1.5, 0.5, (i / 16) as f32 * 1.5]),
                        name: Some(format!("Cube {}", i + 1)),
                    }));
            }
            app.update();
            (destination, 2.0)
        }
        [source, destination] => {
            project(
                &mut app,
                ProjectCommand::Open {
                    path: source.clone(),
                },
            )?;
            (destination, 4.0)
        }
        _ => return Err("Supply absolute paths [source.pentimento] destination.pentimento".into()),
    };

    let world = app.world_mut();
    let mut objects = world.query::<(&Selectable, &mut Transform)>();
    let (_, mut place) = objects
        .iter_mut(world)
        .find(|(object, _)| object.id == "object_257")
        .ok_or("Missing object_257")?;
    place.translation.y = height;
    project(
        &mut app,
        ProjectCommand::Save {
            path: destination.clone(),
        },
    )?;
    println!("Saved {destination} with object_257 at height {height}");
    Ok(())
}
