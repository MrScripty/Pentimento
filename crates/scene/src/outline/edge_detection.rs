//! Edge detection post-process for Surface ID outline rendering
//!
//! This module implements a per-view render system that reads the ID buffer
//! and composites orange outlines onto the scene where entity IDs differ.
//! Uses the standard Bevy post-processing pattern with ViewTarget::post_process_write().

use bevy::anti_alias::fxaa::fxaa;
use bevy::asset::embedded_asset;
use bevy::core_pipeline::FullscreenShader;
use bevy::core_pipeline::{Core3dSystems, schedule::Core3d};
use bevy::ecs::{schedule::ScheduleConfigs, system::ScheduleSystem};
use bevy::prelude::*;
use bevy::render::{
    GpuResourceAppExt, Render, RenderApp, RenderStartup, RenderSystems,
    extract_component::ExtractComponentPlugin,
    extract_resource::ExtractResourcePlugin,
    render_asset::RenderAssets,
    render_resource::{
        BindGroupEntries, BindGroupLayoutDescriptor, BindGroupLayoutEntries, Buffer,
        BufferInitDescriptor, BufferUsages, CachedRenderPipelineId, ColorTargetState, ColorWrites,
        FragmentState, MultisampleState, Operations, PipelineCache, PrimitiveState,
        RenderPassColorAttachment, RenderPassDescriptor, RenderPipelineDescriptor, Sampler,
        SamplerBindingType, SamplerDescriptor, ShaderStages, ShaderType, SpecializedRenderPipeline,
        SpecializedRenderPipelines, TextureFormat, TextureSampleType, VertexState,
        binding_types::{sampler, texture_2d, uniform_buffer},
    },
    renderer::{RenderContext, RenderDevice, ViewQuery},
    texture::GpuImage,
    view::ViewTarget,
};
use bevy::shader::Shader;

use super::OutlineCamera;
use super::OutlineRenderTargets;
use super::outline_settings::OutlineSettings;

/// Plugin for edge detection post-processing
pub struct EdgeDetectionPlugin;

impl Plugin for EdgeDetectionPlugin {
    fn build(&self, app: &mut App) {
        // Embed the shader
        embedded_asset!(app, "shaders/edge_detection.wesl");

        // Extract OutlineCamera component to render world
        app.add_plugins(ExtractComponentPlugin::<OutlineCamera>::default());
        app.add_plugins(ExtractResourcePlugin::<OutlineSettings>::default());
        app.add_plugins(ExtractResourcePlugin::<OutlineRenderTargets>::default());

        let Some(render_app) = app.get_sub_app_mut(RenderApp) else {
            bevy::log::warn!("EdgeDetectionPlugin: No RenderApp available!");
            return;
        };

        // Prepared textures and buffers belong to the previous device on recovery.
        render_app.add_systems(RenderStartup, clear_prepare_edge_detection_resources);

        render_app.add_systems(Core3d, pass());

        render_app.add_systems(
            Render,
            prepare_edge_detection.in_set(RenderSystems::PrepareBindGroups),
        );
    }

    fn finish(&self, app: &mut App) {
        let Some(render_app) = app.get_sub_app_mut(RenderApp) else {
            bevy::log::warn!("EdgeDetectionPlugin::finish: No RenderApp available!");
            return;
        };

        render_app.init_gpu_resource::<EdgeDetectionPipeline>();
        render_app.init_gpu_resource::<SpecializedRenderPipelines<EdgeDetectionPipeline>>();
        bevy::log::info!("EdgeDetectionPlugin: Pipeline initialized");
    }
}

/// Outlines follow depth, both after tone mapping, and are smoothed with the rest.
///
/// Every step that exchanges the two pictures of a view needs its place between all the
/// others. Steps without an order among them run at the same time, but the graphics card
/// gets their work in a fixed order. If the two differ, a step reads a picture that was
/// not drawn yet, and the view shows one from before tone mapping.
fn pass() -> ScheduleConfigs<ScheduleSystem> {
    render_edge_detection
        .in_set(Core3dSystems::PostProcess)
        .in_set(EdgeDetectionLabel)
        .after(crate::DepthViewLabel)
        .before(fxaa)
}

/// Render schedule set for edge detection
#[derive(Debug, Hash, PartialEq, Eq, Clone, SystemSet)]
pub struct EdgeDetectionLabel;

/// Uniform data for edge detection shader
#[derive(Clone, Copy, ShaderType)]
pub struct EdgeDetectionUniform {
    pub outline_color: Vec4,
    pub thickness: f32,
    pub texture_size: Vec2,
    pub _padding: f32,
}

/// Render the outline composite for the current main view.
fn render_edge_detection(
    view: ViewQuery<(&ViewTarget, Option<&EdgeDetectionPreparedPipeline>), With<OutlineCamera>>,
    settings: Option<Res<OutlineSettings>>,
    prepared: Option<Res<EdgeDetectionPrepared>>,
    pipeline: Option<Res<EdgeDetectionPipeline>>,
    pipeline_cache: Res<PipelineCache>,
    render_device: Res<RenderDevice>,
    mut render_context: RenderContext,
) {
    let (Some(settings), Some(prepared), Some(pipeline)) = (settings, prepared, pipeline) else {
        return;
    };
    if !settings.enabled {
        return;
    }
    let (target, prepared_pipeline) = view.into_inner();
    let Some(prepared_pipeline) = prepared_pipeline else {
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
        "edge_detection_bind_group",
        &pipeline_cache.get_bind_group_layout(&pipeline.layout),
        &BindGroupEntries::sequential((
            prepared.uniform_buffer.as_entire_binding(),
            &prepared.id_texture_view,
            &pipeline.sampler,
            post_process.source,
            &pipeline.sampler,
        )),
    );
    let mut render_pass =
        render_context
            .command_encoder()
            .begin_render_pass(&RenderPassDescriptor {
                label: Some("edge_detection_pass"),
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

/// Pipeline for edge detection
#[derive(Resource)]
pub struct EdgeDetectionPipeline {
    pub layout: BindGroupLayoutDescriptor,
    pub sampler: Sampler,
    shader: Handle<Shader>,
    vertex: VertexState,
}

impl FromWorld for EdgeDetectionPipeline {
    fn from_world(world: &mut World) -> Self {
        let render_device = world.resource::<RenderDevice>();

        // Create bind group layout entries
        // Bindings: uniform, id_texture, id_sampler, scene_texture, scene_sampler
        let layout_entries = BindGroupLayoutEntries::sequential(
            ShaderStages::FRAGMENT,
            (
                uniform_buffer::<EdgeDetectionUniform>(false),
                texture_2d(TextureSampleType::Float { filterable: true }), // ID buffer
                sampler(SamplerBindingType::Filtering),                    // ID sampler
                texture_2d(TextureSampleType::Float { filterable: true }), // Scene texture
                sampler(SamplerBindingType::Filtering),                    // Scene sampler
            ),
        );

        // Create the descriptor for the pipeline
        let layout_descriptor = BindGroupLayoutDescriptor::new(
            "edge_detection_bind_group_layout",
            &layout_entries.to_vec(),
        );

        let sampler = render_device.create_sampler(&SamplerDescriptor::default());

        let shader =
            world.load_asset("embedded://pentimento_scene/outline/shaders/edge_detection.wesl");

        let fullscreen_shader = world.resource::<FullscreenShader>();
        let vertex_state = fullscreen_shader.to_vertex_state();

        Self {
            layout: layout_descriptor,
            sampler,
            shader,
            vertex: vertex_state,
        }
    }
}

impl SpecializedRenderPipeline for EdgeDetectionPipeline {
    type Key = TextureFormat;

    fn specialize(&self, format: Self::Key) -> RenderPipelineDescriptor {
        edge_detection_descriptor(
            self.layout.clone(),
            self.vertex.clone(),
            self.shader.clone(),
            format,
        )
    }
}

fn edge_detection_descriptor(
    layout_descriptor: BindGroupLayoutDescriptor,
    vertex_state: VertexState,
    shader: Handle<Shader>,
    format: TextureFormat,
) -> RenderPipelineDescriptor {
    RenderPipelineDescriptor {
        label: Some("edge_detection_pipeline".into()),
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
pub struct EdgeDetectionPreparedPipeline {
    format: TextureFormat,
    id: CachedRenderPipelineId,
}

/// Prepared data for edge detection (created during Prepare phase)
#[derive(Resource)]
pub struct EdgeDetectionPrepared {
    pub uniform_buffer: Buffer,
    pub id_texture_view: bevy::render::render_resource::TextureView,
}

/// Prepare the edge detection data each frame
fn prepare_edge_detection(
    mut commands: Commands,
    render_device: Res<RenderDevice>,
    pipeline: Res<EdgeDetectionPipeline>,
    pipeline_cache: Res<PipelineCache>,
    mut pipelines: ResMut<SpecializedRenderPipelines<EdgeDetectionPipeline>>,
    views: Query<(Entity, &ViewTarget), With<OutlineCamera>>,
    settings: Option<Res<OutlineSettings>>,
    targets: Option<Res<OutlineRenderTargets>>,
    gpu_images: Res<RenderAssets<GpuImage>>,
) {
    for (entity, target) in &views {
        let format = target.main_texture_format();
        let id = pipelines.specialize(&pipeline_cache, &pipeline, format);
        commands
            .entity(entity)
            .insert(EdgeDetectionPreparedPipeline { format, id });
    }
    let Some(settings) = settings else {
        return;
    };
    let Some(targets) = targets else {
        return;
    };

    // Get the GPU texture for the ID buffer
    let Some(id_texture) = gpu_images.get(&targets.id_buffer) else {
        return;
    };

    let uniform = EdgeDetectionUniform {
        outline_color: Vec4::new(
            settings.color.red,
            settings.color.green,
            settings.color.blue,
            1.0,
        ),
        thickness: settings.thickness,
        texture_size: Vec2::new(
            id_texture.texture_descriptor.size.width as f32,
            id_texture.texture_descriptor.size.height as f32,
        ),
        _padding: 0.0,
    };

    // Create uniform buffer using encase for proper alignment
    let mut buffer = bevy::render::render_resource::encase::UniformBuffer::new(Vec::new());
    buffer.write(&uniform).unwrap();
    let uniform_buffer = render_device.create_buffer_with_data(&BufferInitDescriptor {
        label: Some("edge_detection_uniform_buffer"),
        contents: buffer.as_ref(),
        usage: BufferUsages::UNIFORM,
    });

    commands.insert_resource(EdgeDetectionPrepared {
        uniform_buffer,
        id_texture_view: id_texture.texture_view.clone(),
    });
}

fn clear_prepare_edge_detection_resources(mut commands: Commands) {
    commands.remove_resource::<EdgeDetectionPrepared>();
}

impl EdgeDetectionPreparedPipeline {
    fn matches_format(&self, format: TextureFormat) -> bool {
        self.format == format
    }
}

#[cfg(test)]
mod target_format_tests {
    use super::*;

    fn descriptor(format: TextureFormat) -> RenderPipelineDescriptor {
        // Exercise the same descriptor builder used by SpecializedRenderPipeline.
        edge_detection_descriptor(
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
        accepts_texture_format::<EdgeDetectionPipeline>();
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
            .spawn(EdgeDetectionPreparedPipeline {
                format: sdr,
                id: CachedRenderPipelineId::INVALID,
            })
            .id();
        let b = world
            .spawn(EdgeDetectionPreparedPipeline {
                format: hdr,
                id: CachedRenderPipelineId::INVALID,
            })
            .id();
        for (view, own, other) in [(a, sdr, hdr), (b, hdr, sdr)] {
            let prepared = world.get::<EdgeDetectionPreparedPipeline>(view).unwrap();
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
                .get::<EdgeDetectionPreparedPipeline>(a)
                .unwrap()
                .matches_format(hdr)
        );
        world.entity_mut(a).insert(EdgeDetectionPreparedPipeline {
            format: hdr,
            id: CachedRenderPipelineId::INVALID,
        });
        assert!(
            world
                .get::<EdgeDetectionPreparedPipeline>(a)
                .unwrap()
                .matches_format(hdr)
        );
        assert!(
            world
                .get::<EdgeDetectionPreparedPipeline>(b)
                .unwrap()
                .matches_format(hdr)
        );
    }
}

#[cfg(test)]
mod order_tests {
    use super::*;
    use bevy::core_pipeline::tonemapping::tonemapping;
    use std::any::TypeId;

    /// The steps in the order that the graphics card gets them.
    fn order(add: impl FnOnce(&mut Schedule)) -> Vec<TypeId> {
        let mut schedule = Core3d::base_schedule();
        add(&mut schedule);
        schedule.initialize(&mut World::new()).unwrap();
        let steps = schedule.systems().unwrap();
        steps.map(|(_, step)| step.system_type()).collect()
    }

    fn step<M>(system: impl IntoSystem<(), (), M>) -> TypeId {
        IntoSystem::into_system(system).system_type()
    }

    #[test]
    fn steps_that_exchange_pictures_have_one_order() {
        // Systems without an order of their own take that in which they were added.
        let smooth = || fxaa.after(tonemapping).in_set(Core3dSystems::PostProcess);
        let tones = || tonemapping.in_set(Core3dSystems::PostProcess);
        let ours_first = order(|steps| {
            steps.add_systems(pass());
            steps.add_systems(crate::depth_view::pass());
            steps.add_systems(smooth());
            steps.add_systems(tones());
        });
        let ours_last = order(|steps| {
            steps.add_systems(tones());
            steps.add_systems(smooth());
            steps.add_systems(crate::depth_view::pass());
            steps.add_systems(pass());
        });
        let wanted = [
            step(tonemapping),
            step(crate::depth_view::render_depth_view),
            step(render_edge_detection),
            step(fxaa),
        ];
        assert_eq!(ours_first, wanted);
        assert_eq!(ours_last, wanted);
    }
}
