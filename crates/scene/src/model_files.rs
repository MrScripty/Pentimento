//! Commands for models of other programs.

use bevy::prelude::*;
use pentimento_ipc::ModelCommand;

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn dispatch(world: &mut World, command: &ModelCommand) {
    match command {
        ModelCommand::Import { path } => crate::import::import(world, path),
        ModelCommand::Export {
            path,
            selected_only,
            replace,
            own_geometry,
        } => {
            let choice = crate::export::Choice {
                selected_only: *selected_only,
                own_geometry: *own_geometry,
                replace: *replace,
            };
            crate::export::export(world, path, choice);
        }
        ModelCommand::GetDisplaced => crate::export::report_displaced(world),
    }
}

/// The browser gives no access to files, so its interface has no such commands.
#[cfg(target_arch = "wasm32")]
pub(crate) fn dispatch(_: &mut World, command: &ModelCommand) {
    debug!("Model files are available in the native editor: {command:?}");
}
