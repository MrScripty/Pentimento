//! Geometry, tool choices and labels shared by native workspaces.
use crate::NativeToolCatalog;
use pentimento_ipc::{MeshEditTool, PaintTool, SculptBrushSettings, SculptTool};

pub const OPTIONS_HEIGHT: f32 = 40.0;
pub const STRIP_WIDTH: f32 = 44.0;
pub const DOCK_WIDTH: f32 = 304.0;

/// The names of the tools, as buttons in groups.
pub struct Tool<'a, T> {
    pub tool: T,
    pub label: &'a str,
    pub hint: &'a str,
    pub key: Option<&'a str>,
    pub icon: &'a str,
    /// Tools of the same group stand together.
    pub group: u8,
}

pub fn tool_height(window_height: f32) -> f32 {
    if window_height <= 780. { 27. } else { 32. }
}

pub fn option_width(window_width: f32) -> f32 {
    142.0 - ((1440.0 - window_width) / 5.0).clamp(0.0, 42.0)
}

pub fn narrow(window_width: f32) -> bool {
    window_width <= 1350.
}

impl NativeToolCatalog {
    pub fn paint_strip(&self) -> Vec<Tool<'_, PaintTool>> {
        self.paint_tools
            .iter()
            .map(|t| Tool {
                tool: t.tool,
                label: &t.label,
                hint: &t.hint,
                key: t.shortcut.as_deref(),
                icon: &t.icon,
                group: t.group as u8,
            })
            .collect()
    }
    pub fn sculpt_strip(&self) -> Vec<Tool<'_, SculptTool>> {
        self.sculpt_tools
            .iter()
            .map(|t| Tool {
                tool: t.tool,
                label: &t.label,
                hint: &t.hint,
                key: t.shortcut.as_deref(),
                icon: &t.icon,
                group: t.group as u8,
            })
            .collect()
    }
    pub fn modeling_strip(&self) -> Vec<Tool<'_, MeshEditTool>> {
        self.model_tools
            .iter()
            .map(|t| Tool {
                tool: t.tool,
                label: &t.label,
                hint: &t.hint,
                key: t.shortcut.as_deref(),
                icon: &t.icon,
                group: t.group as u8,
            })
            .collect()
    }
}
/// What a tool does, and its opposite. Tools that move or even out have none.
pub fn directions(brush: &SculptBrushSettings, moves: bool) -> Option<[&'static str; 2]> {
    match brush.tool {
        SculptTool::Mask => Some(["Protect", "Release"]),
        SculptTool::Pinch => Some(["Gather", "Spread"]),
        SculptTool::Crease => Some(["Groove", "Ridge"]),
        SculptTool::Smooth | SculptTool::Flatten | SculptTool::Fill | SculptTool::Scrape => None,
        _ if moves => None,
        _ => Some(["Raise", "Carve"]),
    }
}
