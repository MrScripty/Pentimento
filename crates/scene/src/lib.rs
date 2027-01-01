//! Shared scene setup for Pentimento
//!
//! This crate provides the common 3D scene setup used by both
//! the native Bevy app and the standalone and Electron WASM builds.

use bevy::core_pipeline::tonemapping::Tonemapping;
use bevy::prelude::*;
use pentimento_ipc::BevyToUi;

#[cfg(all(feature = "atmosphere", not(target_arch = "wasm32")))]
use bevy::camera::Exposure;
#[cfg(all(feature = "atmosphere", not(target_arch = "wasm32")))]
use bevy::light::Atmosphere;
#[cfg(all(feature = "atmosphere", not(target_arch = "wasm32")))]
use bevy::light::AtmosphereEnvironmentMapLight;
#[cfg(all(feature = "atmosphere", not(target_arch = "wasm32")))]
use bevy::pbr::AtmosphereSettings;

mod add_object;
mod ambient_occlusion;
pub mod animation;
mod asset_changes;
#[cfg(all(test, feature = "mesh_painting"))]
mod asset_changes_tests;
mod background;
mod brush_presets;
mod brush_ui;
#[cfg(feature = "mesh_editing")]
mod object_edit;
#[cfg(any(test, all(feature = "agent", not(target_arch = "wasm32"))))]
mod offscreen;
mod paint_pixels;
#[cfg(feature = "mesh_editing")]
mod ui_commands;
#[cfg(feature = "mesh_editing")]
pub use ui_commands::dispatch_ui_commands;
mod camera;
mod canvas_plane;
mod depth_view;
mod direct_uv_tool;
#[cfg(all(test, feature = "mesh_painting"))]
mod direct_uv_tool_tests;
mod edit_mode;
#[cfg(any(
    feature = "mesh_editing",
    feature = "sculpting",
    feature = "atmosphere"
))]
mod editable;
mod export;
pub use export::glb_bytes;
#[cfg(feature = "atmosphere")]
pub use export::tracer::OfflineRender;
#[cfg(all(feature = "atmosphere", not(target_arch = "wasm32")))]
pub use export::tracer::{MaterialX, RenderDevice, RenderOptions, RenderReport};
#[cfg(feature = "atmosphere")]
pub use look::{PictureRender, use_panorama_bytes, use_slide_bytes};
mod file_chooser;
mod frontend_input;
mod gizmo;
#[cfg(feature = "selection")]
mod gizmo_raycast;
mod graphics_limits;
mod import;
mod texture_sampling;
pub use import::{
    ImportPlacement, import_model_bytes, import_model_files, import_model_files_with_placement,
};
mod lighting;
#[cfg(feature = "mesh_painting")]
mod live_gpu;
#[cfg(all(test, feature = "mesh_painting", feature = "selection"))]
mod live_latency;
#[cfg(feature = "mesh_painting")]
mod live_layers;
#[cfg(feature = "mesh_painting")]
mod live_pictures;
#[cfg(feature = "mesh_painting")]
mod live_show;
#[cfg(all(test, feature = "mesh_painting", feature = "selection"))]
mod live_show_tests;
#[cfg(feature = "atmosphere")]
mod look;
#[cfg(feature = "mesh_painting")]
mod material_paint;
#[cfg(feature = "mesh_editing")]
mod mesh_edit;
#[cfg(feature = "mesh_painting")]
mod mesh_paint_mode;
#[cfg(feature = "mesh_painting")]
mod mesh_painting_system;
#[cfg(feature = "mesh_painting")]
mod mesh_uv_history;
mod model_files;
#[cfg(feature = "mesh_painting")]
mod normal_indicator;
#[cfg(feature = "atmosphere")]
mod object_material;
#[cfg(feature = "selection")]
mod outline;
#[cfg(feature = "mesh_painting")]
mod paint_cursor;
mod paint_export;
pub use paint_export::{PaintImage, paint_images};
mod paint_mode;
#[cfg(feature = "mesh_painting")]
mod paint_receivers;
mod paint_tools;
#[cfg(all(test, feature = "mesh_painting", feature = "selection"))]
mod paint_workflow_tests;
#[cfg(feature = "mesh_painting")]
mod painted_height;
#[cfg(feature = "mesh_painting")]
mod painted_relief;
mod painting_system;
#[cfg(feature = "selection")]
mod picking;
pub mod pixel_coverage;
mod project;
mod project_assets;
#[cfg(all(test, feature = "mesh_painting", feature = "atmosphere"))]
mod project_cost;
mod project_file;
mod project_uv;
mod projection_mapping;
mod projection_mode;
mod projection_painting;
mod render_camera;
#[cfg(all(feature = "atmosphere", not(target_arch = "wasm32")))]
mod render_page;
#[cfg(all(feature = "atmosphere", not(target_arch = "wasm32")))]
mod render_queue;
#[cfg(feature = "mesh_painting")]
mod rest_shape;
#[cfg(feature = "mesh_painting")]
mod resting;
#[cfg(feature = "sculpting")]
mod sculpt_mode;
#[cfg(feature = "sculpting")]
mod sculpt_picking;
#[cfg(feature = "selection")]
mod selection;
mod surface_cache;
#[cfg(feature = "mesh_painting")]
mod surface_shading;
#[cfg(feature = "mesh_painting")]
mod uv_layer_scene;
mod uv_layout;
mod uv_textures;
mod waves;
#[cfg(feature = "wireframe")]
mod wireframe;

pub use add_object::{AddObjectEvent, AddObjectPlugin};
pub use ambient_occlusion::{AmbientOcclusionPlugin, SceneAmbientOcclusion};
pub use brush_ui::dispatch_brush_ui_command;
pub use camera::{CameraControllerPlugin, MainCamera, OrbitCamera, frame_object};
pub use canvas_plane::{
    ActiveCanvasPlane, CanvasMaterialUpdated, CanvasPlane, CanvasPlaneEvent,
    CanvasPlaneIdGenerator, CanvasPlanePlugin,
};
pub use depth_view::{
    DepthViewBounds, DepthViewCamera, DepthViewCapability, DepthViewLabel, DepthViewPlugin,
    DepthViewSettings,
};
pub use edit_mode::{EditModeEvent, EditModePlugin, EditModeState};
#[cfg(not(target_arch = "wasm32"))]
pub use export::ExportConfirmation;
pub use frontend_input::{
    FrontendInputBlockState, FrontendSceneKeyboardInput, FrontendScenePointerInput,
    FrontendUiLayout, NativeCanvasHistoryInput, NativeSceneHistoryOwner, touch_pressure,
};
pub use gizmo::{GizmoPlugin, GizmoState};
#[cfg(feature = "selection")]
pub use gizmo_raycast::{GizmoGeometry, GizmoHandle};
#[cfg(all(feature = "atmosphere", not(target_arch = "wasm32")))]
pub use lighting::AtmosphereState;
pub use lighting::{LightingPlugin, SceneLighting, SunLight};
#[cfg(feature = "atmosphere")]
pub use look::{duplicate_objects, remove_objects};
#[cfg(feature = "mesh_editing")]
pub use mesh_edit::{MeshEditEvent, MeshEditModePlugin, MeshEditState, ModelPolygons};
#[cfg(feature = "mesh_painting")]
pub use mesh_paint_mode::{
    MeshIdGenerator, MeshPaintEvent, MeshPaintModePlugin, MeshPaintState, PaintableMesh,
};
#[cfg(feature = "mesh_painting")]
pub use mesh_painting_system::{
    MeshPaintTexture, MeshPaintingResource, MeshPaintingSystemPlugin, redo_mesh_paint,
    undo_mesh_paint,
};
#[cfg(feature = "mesh_painting")]
pub use normal_indicator::{NormalIndicatorPlugin, NormalIndicatorState};
#[cfg(feature = "selection")]
pub use outline::{OutlineCamera, OutlinePlugin};
pub use paint_mode::{PaintEvent, PaintMode, PaintModePlugin, StrokeIdGenerator, StrokeState};
pub use paint_tools::PaintTools;
pub use painting_system::{CanvasTexture, PaintingResource, PaintingSystemPlugin};
pub use pixel_coverage::{PixelCoveragePlugin, PixelCoverageState, estimate_pixel_coverage_cpu};
#[cfg(all(feature = "agent", not(target_arch = "wasm32")))]
pub use project::agent;
#[cfg(not(target_arch = "wasm32"))]
pub use project::{DesktopOpen, DesktopProjectPlugin};
pub use project::{
    ProjectRevision, ProjectState as ProjectOwner, begin_project, finish_project_operation,
    open_project_bytes, project_bytes, project_file_as_json, project_generation,
    project_has_unsaved_changes, project_revision, project_snapshot,
};
pub use projection_mode::{
    ProjectionEvent, ProjectionMode, ProjectionModePlugin, ProjectionTarget,
};
pub use projection_painting::{ProjectionPaintingPlugin, ProjectionTargets};
pub use render_camera::{ActiveRenderCamera, RenderCamera, RenderCameraPlugin};
#[cfg(feature = "sculpting")]
pub use sculpt_mode::{SculptEvent, SculptModePlugin, SculptState};
#[cfg(feature = "selection")]
pub use selection::{Selectable, Selected, SelectionPlugin, SelectionState};
pub use surface_cache::SurfaceCache;
#[cfg(feature = "wireframe")]
pub use wireframe::{WireframeOverlayPlugin, WireframeSettings};

/// Resource for queuing messages to send to the UI
/// The rendering layer (app crate) should drain this and send to the webview
#[derive(Resource, Default)]
pub struct OutboundUiMessages {
    pub messages: Vec<BevyToUi>,
}

impl OutboundUiMessages {
    /// Queue a message to be sent to the UI
    pub fn send(&mut self, msg: BevyToUi) {
        self.messages.push(msg);
    }

    /// Take all queued messages, leaving the queue empty
    pub fn drain(&mut self) -> Vec<BevyToUi> {
        std::mem::take(&mut self.messages)
    }
}

pub struct ScenePlugin;

impl Plugin for ScenePlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<OutboundUiMessages>();
        app.init_resource::<project::ProjectState>();
        app.init_resource::<FrontendInputBlockState>();
        app.init_resource::<FrontendUiLayout>();
        app.add_systems(PostUpdate, brush_ui::sync_brush_ui_state);
        app.add_systems(First, project::finish_project_operation);
        app.add_plugins(file_chooser::FileChooserPlugin);

        app.add_plugins(CameraControllerPlugin);
        app.add_plugins(LightingPlugin);
        app.add_plugins(AmbientOcclusionPlugin);
        app.add_plugins(DepthViewPlugin);
        app.add_plugins(AddObjectPlugin);
        app.add_plugins(EditModePlugin);
        app.add_plugins(GizmoPlugin);
        app.add_plugins(CanvasPlanePlugin);
        app.add_plugins(PaintModePlugin);
        app.add_plugins(PaintingSystemPlugin);
        app.add_plugins(ProjectionModePlugin);
        app.add_plugins(ProjectionPaintingPlugin);
        app.add_plugins(RenderCameraPlugin);
        app.add_plugins(PixelCoveragePlugin);

        app.add_plugins(start);

        #[cfg(feature = "mesh_editing")]
        app.add_plugins(MeshEditModePlugin)
            .add_systems(Last, object_edit::publish);

        #[cfg(feature = "mesh_painting")]
        {
            app.add_plugins(MeshPaintModePlugin);
            app.add_plugins(MeshPaintingSystemPlugin);
            app.add_plugins(NormalIndicatorPlugin);
            app.add_plugins(paint_cursor::PaintCursorPlugin);
            app.add_plugins(painted_height::PaintedHeightPlugin);
        }

        #[cfg(feature = "sculpting")]
        {
            app.add_plugins(SculptModePlugin);
        }

        #[cfg(feature = "selection")]
        {
            app.add_plugins(SelectionPlugin);
            app.add_plugins(OutlinePlugin);
        }

        #[cfg(feature = "atmosphere")]
        app.add_plugins(look::LookPlugin);
        #[cfg(all(feature = "atmosphere", not(target_arch = "wasm32")))]
        app.add_plugins((
            render_page::RenderPagePlugin,
            render_queue::RenderQueuePlugin,
        ));

        #[cfg(feature = "wireframe")]
        app.add_plugins(WireframeOverlayPlugin);
    }
}

/// The plane below the objects. It is not selected and belongs to no tool.
#[derive(Component)]
pub(crate) struct Ground;

fn ground(
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<StandardMaterial>,
) -> impl Bundle + use<> {
    let material = StandardMaterial {
        base_color: Color::srgb(0.3, 0.3, 0.3),
        perceptual_roughness: 0.8,
        ..default()
    };
    (
        Mesh3d(meshes.add(Plane3d::default().mesh().size(10.0, 10.0))),
        MeshMaterial3d(materials.add(material)),
        Visibility::Visible,
        Ground,
    )
}

/// Fill the scene that the editor starts with.
fn start(app: &mut App) {
    app.add_systems(Startup, setup_scene);

    // The sky belongs to the camera of the scene and needs the air of the lighting.
    #[cfg(all(feature = "atmosphere", not(target_arch = "wasm32")))]
    app.add_systems(
        Startup,
        setup_atmosphere
            .after(setup_scene)
            .after(lighting::setup_lighting),
    );
}

/// Set up a basic PBR test scene
fn setup_scene(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    // Camera with WebGL2-compatible tonemapping and orbit controls
    // TonyMcMapFace requires tonemapping_luts which needs zstd (not available in WASM)
    let orbit_camera = OrbitCamera::default();
    let camera_position = orbit_camera.calculate_position();
    commands.spawn((
        Camera3d::default(),
        Transform::from_translation(camera_position).looking_at(orbit_camera.target, Vec3::Y),
        Tonemapping::Reinhard,
        MainCamera,
        DepthViewCamera,
        orbit_camera,
        #[cfg(feature = "selection")]
        OutlineCamera,
    ));

    // Sun lighting is handled by LightingPlugin

    commands.spawn(ground(&mut meshes, &mut materials));

    // Test cube
    #[allow(unused_variables)]
    let cube = commands
        .spawn((
            Mesh3d(meshes.add(Cuboid::new(1.0, 1.0, 1.0))),
            MeshMaterial3d(materials.add(StandardMaterial {
                base_color: Color::srgb(0.8, 0.2, 0.2),
                metallic: 0.5,
                perceptual_roughness: 0.3,
                ..default()
            })),
            Transform::from_xyz(0.0, 0.5, 0.0),
            Name::new("Cube"),
        ))
        .id();
    #[cfg(feature = "selection")]
    commands.entity(cube).insert(Selectable {
        id: "cube".to_string(),
    });

    // Test sphere (has UVs from .uv() call)
    #[allow(unused_variables)]
    let sphere = commands
        .spawn((
            Mesh3d(meshes.add(Sphere::new(0.5).mesh().uv(32, 18))),
            MeshMaterial3d(materials.add(StandardMaterial {
                base_color: Color::srgb(0.2, 0.6, 0.8),
                metallic: 0.9,
                perceptual_roughness: 0.1,
                ..default()
            })),
            Transform::from_xyz(2.0, 0.5, 0.0),
            Name::new("Sphere"),
        ))
        .id();
    #[cfg(feature = "selection")]
    commands.entity(sphere).insert(Selectable {
        id: "sphere".to_string(),
    });
    #[cfg(feature = "mesh_painting")]
    commands.entity(sphere).insert(PaintableMesh {
        mesh_id: 1,
        storage_mode: painting::types::MeshStorageMode::UvAtlas {
            resolution: (1024, 1024),
        },
    });

    // Test torus
    #[allow(unused_variables)]
    let torus = commands
        .spawn((
            Mesh3d(meshes.add(Torus::new(0.3, 0.5))),
            MeshMaterial3d(materials.add(StandardMaterial {
                base_color: Color::srgb(0.2, 0.8, 0.2),
                metallic: 0.3,
                perceptual_roughness: 0.5,
                ..default()
            })),
            Transform::from_xyz(-2.0, 0.5, 0.0),
            Name::new("Torus"),
        ))
        .id();
    #[cfg(feature = "selection")]
    commands.entity(torus).insert(Selectable {
        id: "torus".to_string(),
    });

    info!("Scene initialized with test objects");
}

/// Add atmosphere components to the main camera (atmosphere feature only)
#[cfg(all(feature = "atmosphere", not(target_arch = "wasm32")))]
fn setup_atmosphere(
    mut commands: Commands,
    camera_query: Query<Entity, With<MainCamera>>,
    atmosphere_state: Res<lighting::AtmosphereState>,
) {
    // Atmosphere is a world-space planet in Bevy 0.20. Keep its surface at Y=0.
    let atmosphere = Atmosphere::earth(atmosphere_state.medium.clone());
    let planet_center = -Vec3::Y * atmosphere.inner_radius;
    commands.spawn((atmosphere, GlobalTransform::from_translation(planet_center)));
    for camera_entity in camera_query.iter() {
        commands.entity(camera_entity).insert((
            AtmosphereSettings::default(),
            // Enable atmosphere-driven IBL (image-based lighting / reflections)
            AtmosphereEnvironmentMapLight::default(),
            // Proper exposure for outdoor scenes with bright sun
            Exposure { ev100: 13.0 },
            // Better tonemapping for HDR atmospheric scenes
            Tonemapping::AcesFitted,
        ));
        info!("Atmosphere components added to main camera");
    }
}

#[cfg(all(test, feature = "atmosphere"))]
mod start_tests {
    use super::*;

    #[test]
    fn the_sky_finds_the_air_that_the_lighting_makes() {
        // Without an order of their own, systems run in one that depends on this.
        for lighting_first in [true, false] {
            let mut app = App::new();
            app.add_plugins(MinimalPlugins)
                .init_resource::<Assets<Mesh>>()
                .init_resource::<Assets<StandardMaterial>>()
                .init_resource::<Assets<bevy::light::atmosphere::ScatteringMedium>>();
            match lighting_first {
                true => app.add_plugins((LightingPlugin, start)),
                false => app.add_plugins((start, LightingPlugin)),
            };
            app.update();
            let mut skies = app.world_mut().query::<&Atmosphere>();
            assert_eq!(skies.iter(app.world()).count(), 1);
        }
    }
}
