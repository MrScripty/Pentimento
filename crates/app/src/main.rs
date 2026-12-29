//! Native Pentimento editor with an egui, Dioxus or CEF frontend.

use bevy::prelude::*;
use bevy::window::WindowResolution;
use pentimento_config::DisplayConfig;

#[cfg(feature = "wireframe")]
use bevy::render::{
    RenderPlugin as BevyRenderPlugin,
    render_resource::WgpuFeatures,
    settings::{RenderCreation, WgpuSettings},
};

mod config;
#[cfg(any(feature = "webkit", feature = "cef"))]
mod embedded_ui;
#[cfg(all(target_os = "macos", not(feature = "webkit")))]
mod finder;
mod input;
mod render;
mod startup;

use config::{CompositeMode, PentimentoConfig};
use pentimento_scene::ScenePlugin;
use startup::Startup;

fn main() {
    // Parse configuration from environment
    let config = PentimentoConfig::default();
    let project = match Startup::parse(std::env::args_os().skip(1), config.composite_mode) {
        Ok(Startup::Help) => return println!("{}", startup::HELP),
        Ok(Startup::Version) => return println!("Pentimento {}", env!("CARGO_PKG_VERSION")),
        Ok(Startup::Editor(path)) => path,
        Err(reason) => {
            eprintln!("{reason}\n\n{}", startup::HELP);
            std::process::exit(2);
        }
    };

    info!(
        "Starting Pentimento with {:?} compositing mode",
        config.composite_mode
    );

    // Initialize GTK for the WebKit capture/overlay backends on Linux.
    // CEF mode does not use GTK.
    #[cfg(all(target_os = "linux", feature = "webkit"))]
    {
        gtk::init().expect("Failed to initialize GTK");
    }

    // Display configuration - single source of truth for window size
    let display_config = DisplayConfig::default();

    // Configure window based on compositing mode
    let window_config = Window {
        title: "Pentimento".into(),
        // Use the monitor scale reported by winit. UI hit testing happens
        // in logical coordinates even when the backing texture is larger.
        resolution: WindowResolution::new(display_config.width, display_config.height),
        present_mode: bevy::window::PresentMode::AutoVsync,
        // Transparent window helps with overlay mode blending
        transparent: config.composite_mode == CompositeMode::Overlay,
        ..default()
    };

    let mut app = App::new();
    if let Some(path) = project {
        app.insert_resource(pentimento_scene::DesktopOpen(Ok(path)));
    }

    app.insert_resource(config).insert_resource(display_config);

    // Configure plugins with optional wireframe support
    #[cfg(feature = "wireframe")]
    {
        app.add_plugins(
            DefaultPlugins
                .set(WindowPlugin {
                    primary_window: Some(window_config),
                    close_when_requested: false,
                    ..default()
                })
                .set(bevy::log::LogPlugin {
                    level: bevy::log::Level::INFO,
                    ..default()
                })
                .set(BevyRenderPlugin {
                    render_creation: RenderCreation::Automatic(Box::new(WgpuSettings {
                        features: WgpuFeatures::POLYGON_MODE_LINE,
                        ..default()
                    })),
                    ..default()
                }),
        );
    }

    #[cfg(not(feature = "wireframe"))]
    {
        app.add_plugins(
            DefaultPlugins
                .set(WindowPlugin {
                    primary_window: Some(window_config),
                    close_when_requested: false,
                    ..default()
                })
                .set(bevy::log::LogPlugin {
                    level: bevy::log::Level::INFO,
                    ..default()
                }),
        );
    }

    #[cfg(all(target_os = "macos", not(feature = "webkit")))]
    finder::install(&mut app);

    app.add_plugins(ScenePlugin)
        .add_plugins(pentimento_scene::DesktopProjectPlugin)
        .add_plugins(render::RenderPlugin)
        .add_plugins(input::InputPlugin)
        .run();
}
