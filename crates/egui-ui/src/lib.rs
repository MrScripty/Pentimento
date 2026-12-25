//! Pentimento egui UI
//!
//! Immediate-mode native UI components for the experimental Bevy + egui
//! frontend path.

mod add_menu;
mod app;
mod asks;
mod brushes;
mod file_dialog;
mod graph;
mod height;
mod icons;
mod modeling;
mod notices;
mod object;
mod paint;
mod pictures;
mod sculpt;
mod state;
#[cfg(test)]
mod test_render;
#[cfg(test)]
mod tests;
mod theme;
mod toolbar;
mod widgets;

pub use app::show_root_ui;
pub use egui;
pub use state::{EguiUiRuntime, EguiUiSnapshot, apply_bevy_message};
