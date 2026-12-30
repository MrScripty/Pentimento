//! Depth view mode — replaces scene color with linearized greyscale depth.
//!
//! When enabled, a fullscreen post-process pass reads the depth buffer and
//! outputs greyscale (white = near, black = far). Selection outlines and
//! gizmos still render on top. Shadows and AO are disabled while active
//! since the lit scene output is overwritten.

#[cfg(all(target_arch = "wasm32", feature = "atmosphere"))]
mod web;

use bevy::anti_alias::fxaa::fxaa;
use bevy::asset::embedded_asset;
use bevy::camera::primitives::Aabb;
use bevy::core_pipeline::FullscreenShader;
use bevy::core_pipeline::{Core3dSystems, schedule::Core3d, tonemapping::tonemapping};
use bevy::ecs::{schedule::ScheduleConfigs, system::ScheduleSystem};
use bevy::prelude::*;
use bevy::render::{
    GpuResourceAppExt, Render, RenderApp, RenderStartup, RenderSystems,
    extract_component::{ExtractComponent, ExtractComponentPlugin},
    extract_resource::{ExtractResource, ExtractResourcePlugin},
    render_resource::{
        BindGroupEntries, BindGroupLayoutDescriptor, BindGroupLayoutEntry, BindingType, Buffer,
        BufferBindingType, BufferInitDescriptor, BufferUsages, CachedRenderPipelineId,
        ColorTargetState, ColorWrites, FragmentState, MultisampleState, Operations, PipelineCache,
        PrimitiveState, RenderPassColorAttachment, RenderPassDescriptor, RenderPipelineDescriptor,
        Sampler, SamplerBindingType, SamplerDescriptor, ShaderStages, ShaderType,
        SpecializedRenderPipeline, SpecializedRenderPipelines, TextureFormat, TextureSampleType,
        TextureUsages, TextureViewDimension, VertexState,
    },
    renderer::{RenderAdapterInfo, RenderContext, RenderDevice, ViewQuery},
    view::{ViewDepthStencilTexture, ViewTarget},
};
use bevy::shader::Shader;

#[cfg(test)]
use crate::ambient_occlusion::SceneAmbientOcclusion;
use crate::camera::MainCamera;
use crate::lighting::SunLight;

// ---------------------------------------------------------------------------
// Public types
// ---------------------------------------------------------------------------

/// WebGL lacks the compute passes and multisampled prepass used by the
/// desktop lens and lighting. Both projections use the same depth attachment.
/// Zero values bypass this pass entirely on other backends.
#[derive(Resource, Clone, Copy, Default, PartialEq, ShaderType, ExtractResource)]
#[extract_app(bevy::render::RenderApp)]
struct DepthEffects {
    camera: Vec4,
    lens: Vec4,
    extinction: Vec4,
    haze: Vec4,
    toward: Vec4,
    beam: Vec4,
    dust: Vec4,
}

impl DepthEffects {
    fn active(&self) -> bool {
        self.camera.z > 0. || self.lens.y > 0. || self.extinction.x > 0.
    }
}

/// Render schedule set for the depth view pass.
#[derive(Debug, Hash, PartialEq, Eq, Clone, SystemSet)]
pub struct DepthViewLabel;

/// Marker component added to the main camera so the depth view pass can
/// filter to the correct view.  Extracted to the render world automatically.
#[derive(Component, Clone, ExtractComponent)]
#[extract_app(bevy::render::RenderApp)]
pub struct DepthViewCamera;

/// Settings for depth view mode.  Extracted to the render world each frame.
#[derive(Resource, Clone, ExtractResource)]
#[extract_app(bevy::render::RenderApp)]
pub struct DepthViewSettings {
    pub enabled: bool,
    /// Cached previous shadow state so we can restore on toggle-off.
    shadows_were_enabled: bool,
}

impl Default for DepthViewSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            shadows_were_enabled: true,
        }
    }
}

/// Availability of this implementation on the selected renderer, not a platform guess.
/// Unknown/headless renderers fail closed until plugin finish resolves the adapter.
#[derive(Resource, Clone, Debug)]
pub struct DepthViewCapability {
    pub unavailable_reason: Option<String>,
}

impl Default for DepthViewCapability {
    fn default() -> Self {
        Self {
            unavailable_reason: Some("Depth view is waiting for a compatible renderer".into()),
        }
    }
}

impl DepthViewCapability {
    fn for_backend(backend: Option<wgpu::Backend>) -> Self {
        match backend {
            Some(
                wgpu::Backend::Gl
                | wgpu::Backend::Vulkan
                | wgpu::Backend::Metal
                | wgpu::Backend::Dx12
                | wgpu::Backend::BrowserWebGpu,
            ) => Self {
                unavailable_reason: None,
            },
            _ => Self::default(),
        }
    }

    pub fn state_message(&self, settings: &DepthViewSettings) -> pentimento_ipc::BevyToUi {
        pentimento_ipc::BevyToUi::DepthViewState {
            available: self.unavailable_reason.is_none(),
            enabled: self.unavailable_reason.is_none() && settings.enabled,
            reason: self.unavailable_reason.clone(),
        }
    }

    /// Both frontends use the same admission check. Rejected requests never mutate settings.
    pub fn set_enabled(
        &self,
        settings: &mut impl std::ops::DerefMut<Target = DepthViewSettings>,
        enabled: bool,
    ) -> Option<pentimento_ipc::BevyToUi> {
        if let Some(reason) = &self.unavailable_reason {
            return Some(pentimento_ipc::BevyToUi::DepthViewRejected {
                reason: reason.clone(),
            });
        }
        // Repeated requests must not recapture already-disabled shadows/AO.
        if settings.enabled != enabled {
            settings.enabled = enabled;
        }
        None
    }
}

fn announce_depth_view(
    capability: Res<DepthViewCapability>,
    settings: Res<DepthViewSettings>,
    mut outbound: ResMut<crate::OutboundUiMessages>,
) {
    outbound.send(capability.state_message(&settings));
}

/// Computed scene depth bounds, updated each frame when depth view is active.
/// Kept separate from `DepthViewSettings` to avoid triggering `is_changed()`
/// on the settings resource every frame.
#[derive(Resource, Clone, ExtractResource)]
#[extract_app(bevy::render::RenderApp)]
pub struct DepthViewBounds {
    /// Camera near clipping plane (for depth linearization).
    pub near_plane: f32,
    /// Nearest scene depth in view-space units (for gradient normalization).
    pub scene_near: f32,
    /// Farthest scene depth in view-space units (for gradient normalization).
    pub scene_far: f32,
}

impl Default for DepthViewBounds {
    fn default() -> Self {
        Self {
            near_plane: 0.1,
            scene_near: 0.1,
            scene_far: 100.0,
        }
    }
}

// ---------------------------------------------------------------------------
// Plugin
// ---------------------------------------------------------------------------

pub struct DepthViewPlugin;

impl Plugin for DepthViewPlugin {
    fn build(&self, app: &mut App) {
        embedded_asset!(app, "shaders/depth_view.wesl");

        #[cfg(all(target_arch = "wasm32", feature = "atmosphere"))]
        app.init_resource::<DepthEffects>()
            .add_plugins(ExtractResourcePlugin::<DepthEffects>::default())
            .add_systems(Last, web::camera_effects.before(sync_depth_access));
        app.init_resource::<DepthViewSettings>();
        app.init_resource::<DepthViewCapability>();
        app.add_systems(Startup, announce_depth_view);
        app.init_resource::<DepthViewBounds>();
        app.add_plugins(ExtractComponentPlugin::<DepthViewCamera>::default());
        app.add_plugins(ExtractResourcePlugin::<DepthViewSettings>::default());
        app.add_plugins(ExtractResourcePlugin::<DepthViewBounds>::default());

        let Some(render_app) = app.get_sub_app_mut(RenderApp) else {
            warn!("DepthViewPlugin: No RenderApp available");
            return;
        };

        // Prepared textures and buffers belong to the previous device on recovery.
        render_app.add_systems(RenderStartup, clear_prepare_depth_view_resources);

        render_app.add_systems(Core3d, pass());
        // Blur and scattering belong in scene-linear light. A depth image
        // bypasses them, and is displayed after tone mapping instead.
        #[cfg(all(target_arch = "wasm32", feature = "atmosphere"))]
        render_app.add_systems(
            Core3d,
            render_depth_view
                .in_set(Core3dSystems::PostProcess)
                .after(bevy::post_process::bloom::bloom)
                .before(tonemapping)
                .run_if(not(show_depth)),
        );

        info!("DepthViewPlugin: per-view render system registered");
    }

    fn finish(&self, app: &mut App) {
        let backend = app
            .get_sub_app(RenderApp)
            .and_then(|render_app| render_app.world().get_resource::<RenderAdapterInfo>())
            .map(|info| info.backend);
        let capability = DepthViewCapability::for_backend(backend);
        let supported = capability.unavailable_reason.is_none();
        if let Some(reason) = &capability.unavailable_reason {
            info!("{reason}; retaining depth graph ordering without a depth pipeline");
        }
        app.insert_resource(capability);
        if !supported {
            return;
        }
        app.add_systems(
            Update,
            (compute_scene_depth_bounds, toggle_expensive_features),
        );
        // The final camera state owns the sample count, after AO and lighting.
        app.add_systems(Last, sync_depth_access);

        let Some(render_app) = app.get_sub_app_mut(RenderApp) else {
            return;
        };
        render_app.add_systems(
            Render,
            prepare_depth_view.in_set(RenderSystems::PrepareBindGroups),
        );

        render_app.init_gpu_resource::<DepthViewPipeline>();
        render_app.init_gpu_resource::<SpecializedRenderPipelines<DepthViewPipeline>>();
        info!("DepthViewPlugin: pipeline initialized");
    }
}

// ---------------------------------------------------------------------------
// Main-world systems
// ---------------------------------------------------------------------------

/// Depth is sampled after the opaque pass. WebGL cannot copy the depth
/// prepass or bind a multisampled attachment as a texture. Use the actual
/// camera attachment with one sample, and return it exactly as we found it.
#[derive(Component)]
struct DepthAccess {
    original: TextureUsages,
    msaa: Msaa,
}

/// The depth image covers the finished picture. Outlines come after it, and smoothing
/// last. See `outline/edge_detection.rs` for why each of them needs its place.
pub(crate) fn pass() -> ScheduleConfigs<ScheduleSystem> {
    render_depth_view
        .in_set(Core3dSystems::PostProcess)
        .in_set(DepthViewLabel)
        .after(tonemapping)
        .before(fxaa)
        .run_if(show_depth)
}

fn show_depth(settings: Option<Res<DepthViewSettings>>) -> bool {
    settings.is_some_and(|s| s.enabled)
}

fn sync_depth_access(
    mut commands: Commands,
    effects: Option<Res<DepthEffects>>,
    settings: Res<DepthViewSettings>,
    mut cameras: Query<
        (
            Entity,
            &mut Camera3d,
            &mut Msaa,
            Option<&DepthAccess>,
            Has<bevy::pbr::ScreenSpaceAmbientOcclusion>,
        ),
        With<DepthViewCamera>,
    >,
) {
    for (entity, mut camera, mut msaa, access, ssao) in &mut cameras {
        let usage = TextureUsages::from(camera.depth_texture_usages);
        if settings.enabled || effects.as_ref().is_some_and(|e| e.active()) {
            if access.is_none() {
                commands.entity(entity).insert(DepthAccess {
                    original: usage,
                    msaa: *msaa,
                });
            }
            if !usage.contains(TextureUsages::TEXTURE_BINDING) {
                camera.depth_texture_usages = (usage | TextureUsages::TEXTURE_BINDING).into();
            }
            msaa.set_if_neq(Msaa::Off);
        } else if let Some(saved) = access {
            camera.depth_texture_usages = saved.original.into();
            // SSAO can also be turned on while the depth image is shown.
            // Bevy rejects a multisampled camera with an active SSAO pass.
            msaa.set_if_neq(if ssao { Msaa::Off } else { saved.msaa });
            commands.entity(entity).remove::<DepthAccess>();
        }
    }
}

/// Disable sun shadows while the view hides them. AO reads the view
/// toggle directly, so the project's saved lighting settings stay intact.
fn toggle_expensive_features(
    mut settings: ResMut<DepthViewSettings>,
    mut sun_query: Query<&mut DirectionalLight, With<SunLight>>,
) {
    if !settings.is_changed() {
        return;
    }

    if settings.enabled {
        // Capture current state before disabling.
        for light in sun_query.iter() {
            settings.shadows_were_enabled = light.shadow_maps_enabled;
        }

        for mut light in sun_query.iter_mut() {
            light.shadow_maps_enabled = false;
        }
    } else {
        // Restore previous state.
        for mut light in sun_query.iter_mut() {
            light.shadow_maps_enabled = settings.shadows_were_enabled;
        }
    }
}

/// Compute the scene depth bounds from mesh AABBs projected into camera
/// view-space.  Updates `DepthViewBounds` each frame so the depth gradient
/// automatically adapts to the actual scene content.
fn compute_scene_depth_bounds(
    settings: Res<DepthViewSettings>,
    mut bounds: ResMut<DepthViewBounds>,
    mesh_query: Query<(&Aabb, &GlobalTransform), With<Mesh3d>>,
    camera_query: Query<(&GlobalTransform, &Projection), With<MainCamera>>,
) {
    if !settings.enabled {
        return;
    }

    let Ok((camera_transform, projection)) = camera_query.single() else {
        return;
    };

    // Read the actual camera near plane from the projection.
    let near_plane = match projection {
        Projection::Perspective(p) => p.near,
        Projection::Orthographic(o) => o.near,
        _ => 0.1,
    };
    bounds.near_plane = near_plane;

    // World-to-view transform.
    let world_to_view = camera_transform.affine().inverse();

    let mut min_depth = f32::MAX;
    let mut max_depth = f32::MIN;
    let mut found_any = false;

    for (aabb, global_transform) in mesh_query.iter() {
        let center = aabb.center;
        let he = aabb.half_extents;

        // 8 corners of the AABB in local space.
        let corners = [
            center + Vec3A::new(-he.x, -he.y, -he.z),
            center + Vec3A::new(-he.x, -he.y, he.z),
            center + Vec3A::new(-he.x, he.y, -he.z),
            center + Vec3A::new(-he.x, he.y, he.z),
            center + Vec3A::new(he.x, -he.y, -he.z),
            center + Vec3A::new(he.x, -he.y, he.z),
            center + Vec3A::new(he.x, he.y, -he.z),
            center + Vec3A::new(he.x, he.y, he.z),
        ];

        // Transform local → world → view and track depth.
        let model = global_transform.affine();
        for corner in &corners {
            let world_pos = model.transform_point3a(*corner);
            let view_pos = world_to_view.transform_point3a(world_pos);
            // Bevy looks along -Z in view space; depth = -z.
            let depth = -view_pos.z;
            if depth > 0.0 {
                min_depth = min_depth.min(depth);
                max_depth = max_depth.max(depth);
                found_any = true;
            }
        }
    }

    if found_any && max_depth > min_depth {
        // 5% padding so boundary objects aren't pure white/black.
        let range = max_depth - min_depth;
        let padding = range * 0.05;
        bounds.scene_near = (min_depth - padding).max(near_plane);
        bounds.scene_far = max_depth + padding;
    } else if found_any {
        // Degenerate: all geometry at the same depth.
        bounds.scene_near = (min_depth * 0.9).max(near_plane);
        bounds.scene_far = max_depth * 1.1;
    } else {
        // No visible geometry — sensible fallback.
        bounds.scene_near = near_plane;
        bounds.scene_far = 100.0;
    }
}

// ---------------------------------------------------------------------------
// Render-world node
// ---------------------------------------------------------------------------

/// Uniform data passed to the depth view shader.
#[derive(Clone, Copy, ShaderType)]
pub struct DepthViewUniform {
    /// Camera near clipping plane (for linearization: linear_z = near_plane / raw_depth).
    pub near_plane: f32,
    /// Nearest scene depth in view-space units (for gradient normalization).
    pub scene_near: f32,
    /// Farthest scene depth in view-space units (for gradient normalization).
    pub scene_far: f32,
    depth_only: u32,
    effects: DepthEffects,
}

pub(crate) fn render_depth_view(
    view: ViewQuery<
        (
            &ViewTarget,
            Option<&DepthViewPreparedPipeline>,
            Option<&DepthViewPrepared>,
        ),
        With<DepthViewCamera>,
    >,
    pipeline: Option<Res<DepthViewPipeline>>,
    pipeline_cache: Res<PipelineCache>,
    render_device: Res<RenderDevice>,
    mut render_context: RenderContext,
) {
    let Some(pipeline) = pipeline else {
        return;
    };
    let (target, prepared_pipeline, prepared) = view.into_inner();
    let (Some(prepared_pipeline), Some(prepared)) = (prepared_pipeline, prepared) else {
        return;
    };
    if !prepared_pipeline.matches_format(target.main_texture_format()) {
        return;
    }
    let Some(render_pipeline) = pipeline_cache.get_render_pipeline(prepared_pipeline.id) else {
        return;
    };

    let post_process = target.post_process_write();
    let bind_group = render_device.create_bind_group(
        "depth_view_bind_group",
        &pipeline_cache.get_bind_group_layout(&pipeline.layout),
        &BindGroupEntries::sequential((
            prepared.uniform_buffer.as_entire_binding(),
            &prepared.depth_texture_view,
            &pipeline.nearest,
            post_process.source,
        )),
    );
    let mut render_pass =
        render_context
            .command_encoder()
            .begin_render_pass(&RenderPassDescriptor {
                label: Some("depth_view_pass"),
                color_attachments: &[Some(RenderPassColorAttachment {
                    view: post_process.destination,
                    resolve_target: None,
                    ops: Operations::default(),
                    depth_slice: None,
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
    render_pass.set_pipeline(render_pipeline);
    render_pass.set_bind_group(0, &bind_group, &[]);
    render_pass.draw(0..3, 0..1);
}

// ---------------------------------------------------------------------------
// Pipeline
// ---------------------------------------------------------------------------

#[derive(Resource)]
pub struct DepthViewPipeline {
    pub layout: BindGroupLayoutDescriptor,
    shader: Handle<Shader>,
    vertex: VertexState,
    nearest: Sampler,
}

impl FromWorld for DepthViewPipeline {
    fn from_world(world: &mut World) -> Self {
        // @binding(0) — uniform buffer
        // A depth32float view also permits unfilterable float access.
        // Bind a nearest sampler explicitly. The GL texture's default filters
        // can make an unfilterable depth attachment return only zeroes.
        let entries_vec = vec![
            BindGroupLayoutEntry {
                binding: 0,
                visibility: ShaderStages::FRAGMENT,
                ty: BindingType::Buffer {
                    ty: BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: Some(DepthViewUniform::min_size()),
                },
                count: None,
            },
            BindGroupLayoutEntry {
                binding: 1,
                visibility: ShaderStages::FRAGMENT,
                ty: BindingType::Texture {
                    sample_type: TextureSampleType::Float { filterable: false },
                    view_dimension: TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
            BindGroupLayoutEntry {
                binding: 2,
                visibility: ShaderStages::FRAGMENT,
                ty: BindingType::Sampler(SamplerBindingType::NonFiltering),
                count: None,
            },
            BindGroupLayoutEntry {
                binding: 3,
                visibility: ShaderStages::FRAGMENT,
                ty: BindingType::Texture {
                    sample_type: TextureSampleType::Float { filterable: false },
                    view_dimension: TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
        ];

        let layout_descriptor =
            BindGroupLayoutDescriptor::new("depth_view_bind_group_layout", &entries_vec);

        let shader =
            world.load_asset("embedded://pentimento_scene/depth_view/shaders/depth_view.wesl");

        let fullscreen_shader = world.resource::<FullscreenShader>();
        let vertex_state = fullscreen_shader.to_vertex_state();

        Self {
            layout: layout_descriptor,
            shader,
            vertex: vertex_state,
            nearest: world
                .resource::<RenderDevice>()
                .create_sampler(&SamplerDescriptor::default()),
        }
    }
}

impl SpecializedRenderPipeline for DepthViewPipeline {
    type Key = TextureFormat;

    fn specialize(&self, format: Self::Key) -> RenderPipelineDescriptor {
        depth_view_descriptor(
            self.layout.clone(),
            self.vertex.clone(),
            self.shader.clone(),
            format,
        )
    }
}

fn depth_view_descriptor(
    layout_descriptor: BindGroupLayoutDescriptor,
    vertex_state: VertexState,
    shader: Handle<Shader>,
    format: TextureFormat,
) -> RenderPipelineDescriptor {
    RenderPipelineDescriptor {
        label: Some("depth_view_pipeline".into()),
        layout: vec![layout_descriptor],
        vertex: vertex_state,
        fragment: Some(FragmentState {
            constants: vec![],
            shader,
            shader_defs: vec![],
            entry_point: Some("fragment".into()),
            targets: vec![Some(ColorTargetState {
                format,
                blend: None,
                write_mask: ColorWrites::ALL,
            })],
        }),
        primitive: PrimitiveState::default(),
        depth_stencil: None,
        multisample: MultisampleState::default(),
        immediate_size: 0,
        zero_initialize_workgroup_memory: false,
    }
}

/// Cached choice belongs to this view, never to the last camera prepared.
#[derive(Component)]
pub struct DepthViewPreparedPipeline {
    format: TextureFormat,
    id: CachedRenderPipelineId,
}

// ---------------------------------------------------------------------------
// Prepare system (render world)
// ---------------------------------------------------------------------------

/// Prepared per-frame data consumed by `render_depth_view`.
#[derive(Component)]
pub struct DepthViewPrepared {
    pub uniform_buffer: Buffer,
    pub depth_texture_view: bevy::render::render_resource::TextureView,
}

/// Runs in the Render schedule's Prepare set.  Creates the uniform buffer and
/// resolves the main depth attachment for the current view.
fn prepare_depth_view(
    mut commands: Commands,
    render_device: Res<RenderDevice>,
    pipeline: Res<DepthViewPipeline>,
    pipeline_cache: Res<PipelineCache>,
    mut pipelines: ResMut<SpecializedRenderPipelines<DepthViewPipeline>>,
    settings: Option<Res<DepthViewSettings>>,
    bounds: Option<Res<DepthViewBounds>>,
    effects: Option<Res<DepthEffects>>,
    views: Query<(Entity, &ViewTarget, Option<&ViewDepthStencilTexture>), With<DepthViewCamera>>,
) {
    // Missing/disabled depth data must not retain a previous frame's texture.
    for (entity, _, _) in &views {
        commands
            .entity(entity)
            .remove::<(DepthViewPrepared, DepthViewPreparedPipeline)>();
    }
    let Some(settings) = settings else {
        return;
    };
    let effects = effects.as_deref().copied().unwrap_or_default();
    if !settings.enabled && !effects.active() {
        return;
    }
    let Some(bounds) = bounds else {
        return;
    };

    let uniform = DepthViewUniform {
        near_plane: bounds.near_plane,
        scene_near: bounds.scene_near,
        scene_far: bounds.scene_far,
        depth_only: u32::from(settings.enabled),
        effects,
    };

    let mut buffer = bevy::render::render_resource::encase::UniformBuffer::new(Vec::new());
    buffer.write(&uniform).unwrap();

    let uniform_buffer = render_device.create_buffer_with_data(&BufferInitDescriptor {
        label: Some("depth_view_uniform_buffer"),
        contents: buffer.as_ref(),
        usage: BufferUsages::UNIFORM,
    });

    for (entity, target, depth) in &views {
        let Some(depth) = depth else { continue };
        let texture = depth.texture();
        if texture.sample_count() != 1 || !texture.usage().contains(TextureUsages::TEXTURE_BINDING)
        {
            continue;
        }
        let Some(view) = depth.attachment.depth_stencil_views().depth_only_view() else {
            continue;
        };
        let format = target.main_texture_format();
        let id = pipelines.specialize(&pipeline_cache, &pipeline, format);
        commands.entity(entity).insert((
            DepthViewPreparedPipeline { format, id },
            DepthViewPrepared {
                uniform_buffer: uniform_buffer.clone(),
                depth_texture_view: view.clone(),
            },
        ));
    }
}

fn clear_prepare_depth_view_resources(
    mut commands: Commands,
    views: Query<Entity, Or<(With<DepthViewPrepared>, With<DepthViewPreparedPipeline>)>>,
) {
    for entity in &views {
        commands
            .entity(entity)
            .remove::<(DepthViewPrepared, DepthViewPreparedPipeline)>();
    }
}

impl DepthViewPreparedPipeline {
    fn matches_format(&self, format: TextureFormat) -> bool {
        self.format == format
    }
}

#[cfg(test)]
mod target_format_tests {
    use super::*;

    fn descriptor(format: TextureFormat) -> RenderPipelineDescriptor {
        // Exercise the same descriptor builder used by SpecializedRenderPipeline.
        depth_view_descriptor(
            BindGroupLayoutDescriptor::new("test_layout", &[]),
            VertexState::default(),
            Handle::default(),
            format,
        )
    }

    #[test]
    fn destination_format_is_the_specialization_key() {
        // Compile-time check that no bool/platform guess replaces the actual format.
        fn accepts_texture_format<P: SpecializedRenderPipeline<Key = TextureFormat>>() {}
        accepts_texture_format::<DepthViewPipeline>();
        for format in [
            TextureFormat::Rgba8UnormSrgb,
            TextureFormat::Bgra8UnormSrgb,
            TextureFormat::Rgba16Float,
        ] {
            let descriptor = descriptor(format);
            let target = descriptor.fragment.as_ref().unwrap().targets[0]
                .as_ref()
                .unwrap();
            assert_eq!(target.format, format);
            assert_eq!(target.blend, None);
            assert_eq!(target.write_mask, ColorWrites::ALL);
            // post_process_write is resolved even when the camera uses MSAA.
            assert_eq!(descriptor.multisample.count, 1);
            assert!(descriptor.depth_stencil.is_none());
        }
    }

    #[test]
    fn mixed_views_and_format_changes_cannot_reuse_another_views_choice() {
        let mut world = World::new();
        let sdr = TextureFormat::Rgba8UnormSrgb;
        let hdr = TextureFormat::Rgba16Float;
        let a = world
            .spawn(DepthViewPreparedPipeline {
                format: sdr,
                id: CachedRenderPipelineId::INVALID,
            })
            .id();
        let b = world
            .spawn(DepthViewPreparedPipeline {
                format: hdr,
                id: CachedRenderPipelineId::INVALID,
            })
            .id();
        for (view, own, other) in [(a, sdr, hdr), (b, hdr, sdr)] {
            let prepared = world.get::<DepthViewPreparedPipeline>(view).unwrap();
            assert!(prepared.matches_format(own));
            assert!(!prepared.matches_format(other));
            assert_eq!(
                descriptor(prepared.format).fragment.unwrap().targets[0]
                    .as_ref()
                    .unwrap()
                    .format,
                own
            );
        }
        // A changed target must be skipped until prepare refreshes this entity.
        assert!(
            !world
                .get::<DepthViewPreparedPipeline>(a)
                .unwrap()
                .matches_format(hdr)
        );
        world.entity_mut(a).insert(DepthViewPreparedPipeline {
            format: hdr,
            id: CachedRenderPipelineId::INVALID,
        });
        assert!(
            world
                .get::<DepthViewPreparedPipeline>(a)
                .unwrap()
                .matches_format(hdr)
        );
        assert!(
            world
                .get::<DepthViewPreparedPipeline>(b)
                .unwrap()
                .matches_format(hdr)
        );
    }
}

#[cfg(test)]
mod capability_tests {
    use super::*;
    use bevy::app::SubApp;
    use pentimento_ipc::BevyToUi;

    #[test]
    fn backend_selection_is_not_a_native_vs_wasm_guess() {
        assert!(
            DepthViewCapability::for_backend(None)
                .unavailable_reason
                .is_some()
        );
        for backend in [
            wgpu::Backend::Gl,
            wgpu::Backend::Vulkan,
            wgpu::Backend::Metal,
            wgpu::Backend::Dx12,
            wgpu::Backend::BrowserWebGpu,
        ] {
            assert!(
                DepthViewCapability::for_backend(Some(backend))
                    .unavailable_reason
                    .is_none()
            );
        }
    }

    #[test]
    fn unsupported_requests_do_not_mutate_settings_or_report_enabled() {
        let mut world = World::new();
        world.init_resource::<DepthViewSettings>();
        world.clear_trackers();
        let unavailable = DepthViewCapability::for_backend(None);
        for enabled in [true, false, true] {
            let mut settings = world.resource_mut::<DepthViewSettings>();
            assert!(matches!(
                unavailable.set_enabled(&mut settings, enabled),
                Some(BevyToUi::DepthViewRejected { .. })
            ));
            assert!(!settings.is_changed());
            assert!(!settings.enabled);
            assert!(matches!(
                unavailable.state_message(&settings),
                BevyToUi::DepthViewState {
                    available: false,
                    enabled: false,
                    reason: Some(_)
                }
            ));
        }
    }

    #[test]
    fn missing_renderer_installs_no_pipeline_or_depth_systems() {
        let mut app = App::new();
        app.init_resource::<DepthViewSettings>();
        app.init_resource::<SceneAmbientOcclusion>();
        app.insert_sub_app(RenderApp, SubApp::new());
        DepthViewPlugin.finish(&mut app);
        assert!(
            app.world()
                .resource::<DepthViewCapability>()
                .unavailable_reason
                .is_some()
        );
        assert!(
            !app.sub_app(RenderApp)
                .world()
                .contains_resource::<DepthViewPipeline>()
        );
        let camera = app
            .world_mut()
            .spawn((
                MainCamera,
                Camera3d::default(),
                DepthViewCamera,
                Msaa::Sample4,
            ))
            .id();
        app.world_mut().resource_mut::<DepthViewSettings>().enabled = true;
        app.update();
        assert!(app.world().get::<DepthAccess>(camera).is_none());
        assert_eq!(app.world().get::<Msaa>(camera), Some(&Msaa::Sample4));
        assert_eq!(
            TextureUsages::from(
                app.world()
                    .get::<Camera3d>(camera)
                    .unwrap()
                    .depth_texture_usages
            ),
            TextureUsages::RENDER_ATTACHMENT
        );
        assert!(!app.world().resource::<SceneAmbientOcclusion>().dirty);
    }

    #[test]
    fn depth_restores_the_sample_count_required_by_current_occlusion() {
        use bevy::pbr::ScreenSpaceAmbientOcclusion;
        let mut app = App::new();
        app.init_resource::<DepthViewSettings>()
            .add_plugins(crate::AmbientOcclusionPlugin)
            .add_systems(Last, sync_depth_access);
        let camera = app
            .world_mut()
            .spawn((
                MainCamera,
                Camera3d::default(),
                DepthViewCamera,
                Msaa::Sample4,
            ))
            .id();
        for (depth, occlusion) in [
            (false, true),
            (true, true),
            (false, true),
            (false, false),
            (true, false),
            (true, true),
            (false, true),
            (true, true),
            (true, false),
            (false, false),
        ] {
            app.world_mut().resource_mut::<DepthViewSettings>().enabled = depth;
            app.world_mut()
                .resource_mut::<SceneAmbientOcclusion>()
                .update(pentimento_ipc::AmbientOcclusionSettings {
                    enabled: occlusion,
                    ..default()
                });
            app.update();
            let expected = if depth || occlusion {
                Msaa::Off
            } else {
                Msaa::Sample4
            };
            assert_eq!(app.world().get::<Msaa>(camera), Some(&expected));
            assert_eq!(
                app.world()
                    .get::<ScreenSpaceAmbientOcclusion>(camera)
                    .is_some(),
                occlusion && !depth
            );
        }
    }

    #[test]
    fn supported_toggle_restores_effects_and_repeated_requests_are_noops() {
        let mut app = App::new();
        app.init_resource::<DepthViewSettings>();
        app.init_resource::<SceneAmbientOcclusion>();
        app.add_systems(Update, toggle_expensive_features);
        app.add_systems(Last, sync_depth_access);
        let camera = app
            .world_mut()
            .spawn((
                MainCamera,
                Camera3d::default(),
                DepthViewCamera,
                Msaa::Sample4,
            ))
            .id();
        let sun = app
            .world_mut()
            .spawn((
                SunLight,
                DirectionalLight {
                    shadow_maps_enabled: true,
                    ..default()
                },
            ))
            .id();
        app.update();
        app.world_mut()
            .resource_mut::<SceneAmbientOcclusion>()
            .settings
            .enabled = true;
        let capability = DepthViewCapability::for_backend(Some(wgpu::Backend::Vulkan));
        assert!(
            capability
                .set_enabled(
                    &mut app.world_mut().resource_mut::<DepthViewSettings>(),
                    true
                )
                .is_none()
        );
        app.update();
        assert!(app.world().get::<DepthAccess>(camera).is_some());
        assert_eq!(app.world().get::<Msaa>(camera), Some(&Msaa::Off));
        assert!(
            TextureUsages::from(
                app.world()
                    .get::<Camera3d>(camera)
                    .unwrap()
                    .depth_texture_usages
            )
            .contains(TextureUsages::TEXTURE_BINDING)
        );
        assert!(
            !app.world()
                .get::<DirectionalLight>(sun)
                .unwrap()
                .shadow_maps_enabled
        );
        assert!(
            app.world()
                .resource::<SceneAmbientOcclusion>()
                .settings
                .enabled
        );
        app.world_mut().clear_trackers();
        let mut settings = app.world_mut().resource_mut::<DepthViewSettings>();
        capability.set_enabled(&mut settings, true);
        assert!(!settings.is_changed());
        drop(settings);
        capability.set_enabled(
            &mut app.world_mut().resource_mut::<DepthViewSettings>(),
            false,
        );
        app.update();
        assert!(app.world().get::<DepthAccess>(camera).is_none());
        assert_eq!(app.world().get::<Msaa>(camera), Some(&Msaa::Sample4));
        assert_eq!(
            TextureUsages::from(
                app.world()
                    .get::<Camera3d>(camera)
                    .unwrap()
                    .depth_texture_usages
            ),
            TextureUsages::RENDER_ATTACHMENT
        );
        assert!(
            app.world()
                .get::<DirectionalLight>(sun)
                .unwrap()
                .shadow_maps_enabled
        );
        assert!(
            app.world()
                .resource::<SceneAmbientOcclusion>()
                .settings
                .enabled
        );
    }
}
