//! Adapter between Pentimento world snapshots and the headless renderer.
use super::*;
pub(crate) mod canvases;
#[cfg(not(target_arch = "wasm32"))]
#[cfg(not(target_arch = "wasm32"))]
mod hair;
pub(crate) mod indirect;
mod input;
mod smoke;
#[cfg(test)]
mod tests;
#[cfg(all(feature = "agent", not(target_arch = "wasm32")))]
pub(crate) use indirect::probe;
mod shot;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use input::{Copied, Looks};
pub use pentimento_renderer::RenderSettings;
#[cfg(not(target_arch = "wasm32"))]
pub use pentimento_renderer::{MaterialX, RenderDevice, RenderReport};
pub use shot::OfflineRender;
#[cfg(not(target_arch = "wasm32"))]
pub use shot::RenderOptions;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use shot::{Lighting, Snapshot, live_camera};
