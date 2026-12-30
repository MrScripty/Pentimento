//! Commands for models of other programs.

use bevy::prelude::*;
use pentimento_ipc::ModelCommand;

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn dispatch(world: &mut World, command: &ModelCommand) {
    match command {
        ModelCommand::Import { path } => crate::import::import(world, path),
        ModelCommand::ImportAtSource { path } => crate::import::import_at_source(world, path),
        ModelCommand::Export {
            path,
            selected_only,
            replace,
            own_geometry,
        } => {
            let choice = crate::export::Choice {
                selected_only: *selected_only,
                own_geometry: *own_geometry,
                appearance: false,
            };
            crate::export::export(world, path, choice, *replace);
        }
        ModelCommand::GetDisplaced => crate::export::report_displaced(world),
    }
}

/// Browser import and export use byte buffers instead of host paths.
#[cfg(target_arch = "wasm32")]
pub(crate) fn dispatch(world: &mut World, command: &ModelCommand) {
    if matches!(command, ModelCommand::GetDisplaced) {
        crate::export::report_displaced(world);
    } else if let Some(mut messages) = world.get_resource_mut::<crate::OutboundUiMessages>() {
        messages.send(pentimento_ipc::BevyToUi::Error {
            code: "browser_file_required".into(),
            message: "Use File to select a local model or download the scene.".into(),
        });
    }
}
