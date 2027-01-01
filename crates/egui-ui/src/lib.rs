//! Pentimento's workspace for applications that already own an egui event loop.
//!
//! Keep one [EguiUiSnapshot] and [EguiUiRuntime] per editor. Apply incoming
//! messages with [apply_bevy_message], pass each raw input batch through
//! [EguiUiRuntime::prepare_input] before beginning the egui pass and dispatch the commands returned by
//! [show_workspace] after the egui pass. The host supplies the scene and can
//! render it in the rectangle returned in [WorkspaceOutput::scene].
//! This library starts no renderer, window or event loop.

mod add_menu;
mod app;
mod asks;
mod brushes;
mod companions;
mod file_dialog;
mod graph;
mod height;
mod icons;
mod modeling;
mod notices;
mod object;
mod paint;
mod pictures;
mod render;
mod sculpt;
mod state;
#[cfg(test)]
mod test_render;
#[cfg(test)]
mod tests;
mod theme;
mod toolbar;
mod widgets;

pub use app::{WorkspaceOutput, show_root_ui, show_workspace};
pub use egui;
pub use pentimento_ipc as ipc;
pub use state::{EguiUiRuntime, EguiUiSnapshot, apply_bevy_message};
