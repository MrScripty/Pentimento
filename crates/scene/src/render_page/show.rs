//! Shows the traced picture in the place of the view that objects are modeled in.
//!
//! The picture is laid over the finished view, before the outlines of what is selected.
//! Handles and signs of lights would lie under it. A camera of their own draws them
//! apart, and the same pass puts them back on top.
use crate::MainCamera;
use bevy::asset::{RenderAssetUsages, embedded_asset};
use bevy::camera::visibility::RenderLayers;
use bevy::camera::{CameraUpdateSystems, ClearColorConfig, RenderTarget};
use bevy::core_pipeline::tonemapping::{DebandDither, Tonemapping};
use bevy::core_pipeline::{Core3dSystems, FullscreenShader, schedule::Core3d};
use bevy::prelude::*;
use bevy::render::{
    GpuResourceAppExt, Render, RenderApp, RenderSystems,
    extract_resource::{ExtractResource, ExtractResourcePlugin},
    render_asset::RenderAssets,
    render_resource::{
        BindGroupEntries, BindGroupLayoutDescriptor, BindGroupLayoutEntries, BufferInitDescriptor,
        BufferUsages, CachedRenderPipelineId, ColorTargetState, ColorWrites, Extent3d, FilterMode,
        FragmentState, MultisampleState, Operations, PipelineCache, PrimitiveState,
        RenderPassColorAttachment, RenderPassDescriptor, RenderPipelineDescriptor, Sampler,
        SamplerBindingType, SamplerDescriptor, ShaderStages, SpecializedRenderPipeline,
        SpecializedRenderPipelines, TextureDimension, TextureFormat, TextureSampleType,
        TextureUsages, VertexState,
        binding_types::{sampler, texture_2d, uniform_buffer},
    },
    renderer::{RenderContext, RenderDevice, ViewQuery},
    texture::GpuImage,
    view::ViewTarget,
};
use bevy::shader::Shader;
use bevy::window::PrimaryWindow;

/// Handles and signs are drawn on this layer while the picture covers the view.
const HANDLES: usize = 6;

/// The picture on screen; none while the modeling view is shown.
#[derive(Resource, Clone, Default, ExtractResource)]
#[extract_app(bevy::render::RenderApp)]
pub(super) struct Shown(pub Option<Picture>);

#[derive(Clone)]
pub(super) struct Picture {
    pub image: Handle<Image>,
    handles: Handle<Image>,
    /// Left, top, right and bottom, as shares of the view.
    pub place: [f32; 4],
    snapshot: Option<Shared>,
    /// A snapshot holds the image, so the next picture needs another one.
    kept: bool,
}

/// A snapshot beside the picture.
#[derive(Clone, PartialEq)]
struct Shared {
    image: Handle<Image>,
    place: [f32; 4],
    divider: f32,
}

#[derive(Component)]
struct HandlesCamera;

pub(super) struct ShowPlugin;

impl Plugin for ShowPlugin {
    fn build(&self, app: &mut App) {
        embedded_asset!(app, "shaders/traced.wesl");
        app.init_resource::<Shown>()
            .add_plugins(ExtractResourcePlugin::<Shown>::default())
            .add_systems(
                PostUpdate,
                (follow_view, fit_window)
                    .before(TransformSystems::Propagate)
                    .before(CameraUpdateSystems)
                    .run_if(|shown: Res<Shown>| shown.0.is_some()),
            );
        let Some(render) = app.get_sub_app_mut(RenderApp) else {
            return;
        };
        render
            .add_systems(
                Core3d,
                draw.in_set(Core3dSystems::PostProcess)
                    .after(crate::DepthViewLabel)
                    .before(crate::outline::EdgeDetectionLabel),
            )
            .add_systems(Render, prepare.in_set(RenderSystems::PrepareBindGroups));
    }

    fn finish(&self, app: &mut App) {
        if let Some(render) = app.get_sub_app_mut(RenderApp) {
            render
                .init_gpu_resource::<Pipeline>()
                .init_gpu_resource::<SpecializedRenderPipelines<Pipeline>>();
        }
    }
}

fn texture(width: u32, height: u32, data: Vec<u8>) -> Image {
    let size = Extent3d {
        width,
        height,
        depth_or_array_layers: 1,
    };
    Image::new(
        size,
        TextureDimension::D2,
        data,
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::RENDER_WORLD,
    )
}

/// What lines are drawn on: as large as the window.
fn handles_target(size: UVec2) -> Image {
    let mut image = Image::new_uninit(
        Extent3d {
            width: size.x.max(1),
            height: size.y.max(1),
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::all(),
    );
    image.texture_descriptor.usage =
        TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST | TextureUsages::RENDER_ATTACHMENT;
    image
}

fn window_size(world: &mut World) -> Option<UVec2> {
    let mut windows = world.query_filtered::<&Window, With<PrimaryWindow>>();
    windows.iter(world).next().map(Window::physical_size)
}

fn lines_layer(world: &mut World, layers: RenderLayers) {
    if let Some(mut store) = world.get_resource_mut::<GizmoConfigStore>() {
        store
            .config_mut::<DefaultGizmoConfigGroup>()
            .0
            .render_layers = layers;
    }
}

/// Put a picture on the screen.
pub(super) fn show(world: &mut World, size: [u32; 2], rgba: Vec<u8>, place: [f32; 4]) {
    let image = texture(size[0], size[1], rgba);
    let shown = world.resource::<Shown>().0.clone();
    if let Some(mut picture) = shown {
        // The asset is replaced as a whole. The renderer keeps no copy of it here.
        let mut images = world.resource_mut::<Assets<Image>>();
        let kept = std::mem::take(&mut picture.kept);
        if kept {
            picture.image = images.add(image);
        } else {
            let _ = images.insert(picture.image.id(), image);
        }
        if kept || picture.place != place {
            picture.place = place;
            world.resource_mut::<Shown>().0 = Some(picture);
        }
        return;
    }
    let Some(window) = window_size(world) else {
        return;
    };
    let mut images = world.resource_mut::<Assets<Image>>();
    let picture = Picture {
        image: images.add(image),
        handles: images.add(handles_target(window)),
        place,
        snapshot: None,
        kept: false,
    };
    world.spawn((
        Camera3d::default(),
        Camera {
            order: -5,
            clear_color: ClearColorConfig::Custom(Color::NONE),
            ..default()
        },
        RenderTarget::Image(picture.handles.clone().into()),
        RenderLayers::layer(HANDLES),
        HandlesCamera,
        Tonemapping::None,
        DebandDither::Disabled,
    ));
    lines_layer(world, RenderLayers::layer(HANDLES));
    world.resource_mut::<Shown>().0 = Some(picture);
}

/// Keep the picture on the screen for comparisons, with its place in the view.
pub(super) fn keep(world: &mut World) -> Option<(Handle<Image>, [f32; 4])> {
    let mut shown = world.resource_mut::<Shown>();
    let picture = shown.0.as_mut()?;
    picture.kept = true;
    Some((picture.image.clone(), picture.place))
}

/// Show a kept picture at the left of the divider.
pub(super) fn compare(world: &mut World, with: Option<(&Handle<Image>, [f32; 4], f32)>) {
    let next = with.map(|(image, place, divider)| Shared {
        image: image.clone(),
        place,
        divider,
    });
    let mut shown = world.resource_mut::<Shown>();
    if shown.0.as_ref().is_some_and(|p| p.snapshot != next)
        && let Some(picture) = &mut shown.0
    {
        picture.snapshot = next;
    }
}

/// Go back to the view that objects are modeled in.
pub(super) fn hide(world: &mut World) {
    let Some(picture) = world.resource_mut::<Shown>().0.take() else {
        return;
    };
    let mut images = world.resource_mut::<Assets<Image>>();
    if !picture.kept {
        images.remove(&picture.image);
    }
    images.remove(&picture.handles);
    let mut cameras = world.query_filtered::<Entity, With<HandlesCamera>>();
    for camera in cameras.iter(world).collect::<Vec<_>>() {
        world.despawn(camera);
    }
    lines_layer(world, RenderLayers::default());
}

type OnlyMain = (With<MainCamera>, Without<HandlesCamera>);

fn follow_view(
    main: Query<(&Transform, &Projection), OnlyMain>,
    mut own: Query<(&mut Transform, &mut Projection), With<HandlesCamera>>,
) {
    let (Ok((place, lens)), Ok((mut own_place, mut own_lens))) = (main.single(), own.single_mut())
    else {
        return;
    };
    own_place.set_if_neq(*place);
    if let (Projection::Perspective(main), Projection::Perspective(own)) =
        (lens, own_lens.bypass_change_detection())
        && own.fov != main.fov
    {
        own.fov = main.fov;
        own_lens.set_changed();
    }
}

fn fit_window(
    windows: Query<&Window, With<PrimaryWindow>>,
    shown: Res<Shown>,
    mut images: ResMut<Assets<Image>>,
) {
    let (Ok(window), Some(picture)) = (windows.single(), &shown.0) else {
        return;
    };
    let size = window.physical_size();
    let fits = |image: &Image| image.size() == size.max(UVec2::ONE);
    if !images.get(&picture.handles).is_none_or(fits) {
        let _ = images.insert(picture.handles.id(), handles_target(size));
    }
}

#[derive(Resource)]
struct Pipeline {
    layout: BindGroupLayoutDescriptor,
    sampler: Sampler,
    shader: Handle<Shader>,
    vertex: VertexState,
}

impl FromWorld for Pipeline {
    fn from_world(world: &mut World) -> Self {
        let color = || texture_2d(TextureSampleType::Float { filterable: true });
        let entries = BindGroupLayoutEntries::sequential(
            ShaderStages::FRAGMENT,
            (
                uniform_buffer::<[Vec4; 3]>(false),
                color(),
                color(),
                color(),
                sampler(SamplerBindingType::Filtering),
                color(),
            ),
        );
        let smooth = SamplerDescriptor {
            mag_filter: FilterMode::Linear,
            min_filter: FilterMode::Linear,
            ..default()
        };
        Self {
            layout: BindGroupLayoutDescriptor::new("traced picture", &entries),
            sampler: world.resource::<RenderDevice>().create_sampler(&smooth),
            shader: world.load_asset("embedded://pentimento_scene/render_page/shaders/traced.wesl"),
            vertex: world.resource::<FullscreenShader>().to_vertex_state(),
        }
    }
}

impl SpecializedRenderPipeline for Pipeline {
    type Key = TextureFormat;

    fn specialize(&self, format: Self::Key) -> RenderPipelineDescriptor {
        RenderPipelineDescriptor {
            label: Some("traced picture".into()),
            layout: vec![self.layout.clone()],
            vertex: self.vertex.clone(),
            fragment: Some(FragmentState {
                constants: vec![],
                shader: self.shader.clone(),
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
}

#[derive(Component)]
struct Prepared(TextureFormat, CachedRenderPipelineId);

fn prepare(
    mut commands: Commands,
    shown: Option<Res<Shown>>,
    pipeline: Res<Pipeline>,
    cache: Res<PipelineCache>,
    mut pipelines: ResMut<SpecializedRenderPipelines<Pipeline>>,
    views: Query<(Entity, &ViewTarget), With<crate::OutlineCamera>>,
) {
    if shown.is_none_or(|shown| shown.0.is_none()) {
        return;
    }
    for (view, target) in &views {
        let format = target.main_texture_format();
        let id = pipelines.specialize(&cache, &pipeline, format);
        commands.entity(view).insert(Prepared(format, id));
    }
}

fn draw(
    view: ViewQuery<(&ViewTarget, Option<&Prepared>), With<crate::OutlineCamera>>,
    shown: Option<Res<Shown>>,
    images: Res<RenderAssets<GpuImage>>,
    pipeline: Option<Res<Pipeline>>,
    cache: Res<PipelineCache>,
    device: Res<RenderDevice>,
    mut context: RenderContext,
) {
    let (Some(shown), Some(pipeline)) = (shown, pipeline) else {
        return;
    };
    let (target, prepared) = view.into_inner();
    let Some(picture) = &shown.0 else { return };
    let (Some(traced), Some(handles)) = (images.get(&picture.image), images.get(&picture.handles))
    else {
        return;
    };
    let ready = prepared.filter(|p| p.0 == target.main_texture_format());
    let Some(program) = ready.and_then(|p| cache.get_render_pipeline(p.1)) else {
        return;
    };
    // A snapshot that is not on the graphics card yet is left out for a frame.
    let kept = picture.snapshot.as_ref();
    let kept = kept.and_then(|s| Some((images.get(&s.image)?, s)));
    let (snapshot, beside, divider) = match kept {
        Some((image, s)) => (image, s.place, s.divider),
        None => (traced, picture.place, 0.0),
    };
    let numbers = [picture.place, beside, [divider; 4]];
    let place: Vec<u8> = numbers
        .as_flattened()
        .iter()
        .flat_map(|v| v.to_ne_bytes())
        .collect();
    let place = device.create_buffer_with_data(&BufferInitDescriptor {
        label: Some("traced picture place"),
        contents: &place,
        usage: BufferUsages::UNIFORM,
    });
    let post = target.post_process_write();
    let group = device.create_bind_group(
        "traced picture",
        &cache.get_bind_group_layout(&pipeline.layout),
        &BindGroupEntries::sequential((
            place.as_entire_binding(),
            post.source,
            &traced.texture_view,
            &handles.texture_view,
            &pipeline.sampler,
            &snapshot.texture_view,
        )),
    );
    let mut pass = context
        .command_encoder()
        .begin_render_pass(&RenderPassDescriptor {
            label: Some("traced picture"),
            color_attachments: &[Some(RenderPassColorAttachment {
                view: post.destination,
                resolve_target: None,
                ops: Operations::default(),
                depth_slice: None,
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
    pass.set_pipeline(program);
    pass.set_bind_group(0, &group, &[]);
    pass.draw(0..3, 0..1);
}
