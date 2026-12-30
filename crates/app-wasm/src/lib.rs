//! Pentimento Bevy WASM Build
//!
//! This crate compiles Bevy to WebAssembly for running in browsers and webviews.
//! The 3D scene renders to a canvas element while Svelte UI overlays it.

use bevy::prelude::*;
use pentimento_scene::{OutboundUiMessages, ScenePlugin, dispatch_ui_commands};
use wasm_bindgen::prelude::*;

mod bridge;
mod files;

/// Main entry point for the WASM module
#[wasm_bindgen(start)]
pub fn main() {
    // Set up panic hook for better error messages in browser console
    #[cfg(target_arch = "wasm32")]
    console_error_panic_hook::set_once();

    // Initialize the bridge for IPC with the Svelte UI
    bridge::init_bridge();

    App::new()
        .add_plugins(
            DefaultPlugins
                .set(WindowPlugin {
                    primary_window: Some(Window {
                        canvas: Some("#bevy-canvas".to_string()),
                        fit_canvas_to_parent: true,
                        prevent_default_event_handling: false,
                        ..default()
                    }),
                    ..default()
                })
                .set(bevy::log::LogPlugin {
                    level: bevy::log::Level::INFO,
                    ..default()
                }),
        )
        .add_plugins(ScenePlugin)
        .add_plugins(BrowserIpcPlugin)
        .run();
}

/// Plugin for handling IPC between Bevy WASM and the Svelte UI
pub struct BrowserIpcPlugin;

impl Plugin for BrowserIpcPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Update, (handle_ui_messages, flush_ui_messages).chain());
        app.add_systems(Last, (files::begin, files::finish).chain());
    }
}

fn handle_ui_messages(world: &mut World) {
    dispatch_ui_commands(world, std::iter::from_fn(bridge::poll_ui_message));
}

fn flush_ui_messages(mut outbound: ResMut<OutboundUiMessages>) {
    for message in outbound.drain() {
        bridge::send_to_ui(message);
    }
}
