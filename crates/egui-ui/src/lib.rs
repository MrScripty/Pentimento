//! Pentimento egui UI
//!
//! Immediate-mode native UI components for the experimental Bevy + egui
//! frontend path.

mod app;
mod brush_panel;
mod controls;
mod icons;
mod layers_panel;
mod modeling_panel;
mod paint_color;
mod paint_operations;
mod paint_panel;
mod project_dialog;
mod sculpt_panel;
mod state;
#[cfg(test)]
mod test_render;
#[cfg(test)]
mod tests;

pub use app::show_root_ui;
pub use egui;
pub use state::{EguiUiRuntime, EguiUiSnapshot, apply_bevy_message};
