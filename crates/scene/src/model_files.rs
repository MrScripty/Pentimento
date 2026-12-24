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
        } => crate::export::export(world, path, *selected_only, *replace),
    }
}

/// The browser gives no access to files, so its interface has no such commands.
#[cfg(target_arch = "wasm32")]
pub(crate) fn dispatch(_: &mut World, command: &ModelCommand) {
    debug!("Model files are available in the native editor: {command:?}");
}
