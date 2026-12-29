//! UI Components

mod add_object_menu;
mod brushes;
mod choice_button;
pub(crate) mod color_picker;
pub(crate) mod dock;
pub(crate) mod files;
pub(crate) mod graph;
mod height;
pub(crate) mod layers_panel;
mod live_layer;
pub(crate) mod modeling_side_panel;
mod paint_actions;
mod paint_panel;
pub(crate) mod panel;
pub(crate) mod pointer;
mod sculpt_rebuild;
mod sculpt_side_panel;
mod side_panel;
mod slider;
mod timeline;
mod toolbar;
pub(crate) mod workspace;

pub use add_object_menu::AddObjectMenu;
pub(crate) use choice_button::ChoiceButton;
pub use modeling_side_panel::ModelingSidePanel;
pub use paint_panel::PaintSidePanel;
pub(crate) use pointer::PressedBox;
pub use sculpt_side_panel::SculptSidePanel;
pub use side_panel::SidePanel;
pub(crate) use slider::Slider;
pub use toolbar::Toolbar;
