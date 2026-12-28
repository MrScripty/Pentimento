//! Build an offscreen render world for both agent captures and graphics checks.
//! The caller supplies device creation and chooses which scene tools to load.

use bevy::prelude::*;
use bevy::render::RenderPlugin;

pub(crate) fn graphics(app: &mut App, renderer: RenderPlugin) -> &mut App {
    // A host application may have enabled window-system or audio plugins on
    // Bevy. Enumerate the graphics dependencies so those features stay idle.
    app.add_plugins((
        MinimalPlugins,
        bevy::transform::TransformPlugin,
        bevy::diagnostic::DiagnosticsPlugin,
        bevy::input::InputPlugin,
        WindowPlugin {
            primary_window: None,
            exit_condition: bevy::window::ExitCondition::DontExit,
            ..default()
        },
        AssetPlugin::default(),
        renderer,
        bevy::image::ImagePlugin::default(),
        bevy::mesh::MeshPlugin,
        bevy::camera::CameraPlugin,
        bevy::light::LightPlugin,
    ))
    .add_plugins((
        bevy::core_pipeline::CorePipelinePlugin,
        bevy::post_process::PostProcessPlugin,
        bevy::anti_alias::AntiAliasPlugin,
        // A desktop host can enable Bevy's glTF feature through Cargo
        // feature unification. This world receives prepared meshes and
        // materials, so it needs no registration with a glTF asset loader.
        bevy::pbr::PbrPlugin {
            gltf_enable_standard_materials: false,
            ..default()
        },
        bevy::gizmos::GizmoPlugin,
    ));
    #[cfg(feature = "selection")]
    app.add_plugins(bevy::picking::DefaultPickingPlugins);
    app
}
